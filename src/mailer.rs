//! E-Mail-Benachrichtigung per SMTP (für den Serverbetrieb).

use crate::config::{Config, EmailConfig, SmtpSecurity};
use crate::deals::{FoundDeal, eur, geizhals_url, idealo_url, reference_rank};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{Message, SmtpTransport, Transport};
use std::time::Duration;

pub struct Mailer {
    transport: SmtpTransport,
    from: Mailbox,
    to: Vec<Mailbox>,
}

/// Soll dieser Deal per Mail gemeldet werden?
/// Ja bei erreichtem Wunschpreis (Merkliste) oder ausreichendem Rabatt
/// gegenüber einem belastbaren Vergleichspreis.
pub fn qualifies(d: &FoundDeal, e: &EmailConfig) -> bool {
    if d.demo {
        return false;
    }
    if d.target_reached {
        return true;
    }
    let Some(x) = d.discount_pct else {
        return false;
    };
    x >= e.min_discount_pct as f64
        && (!e.require_solid_reference || reference_rank(&d.reference_label) >= 2)
}

impl Mailer {
    pub fn new(e: &EmailConfig) -> Result<Self, String> {
        if e.smtp_host.trim().is_empty() {
            return Err("email.smtp_host ist leer".into());
        }
        let from: Mailbox = e
            .from
            .parse()
            .map_err(|err| format!("email.from \"{}\" ungültig: {err}", e.from))?;
        let to =
            e.to.iter()
                .map(|t| {
                    t.parse::<Mailbox>()
                        .map_err(|err| format!("email.to \"{t}\" ungültig: {err}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
        if to.is_empty() {
            return Err("email.to enthält keine Empfänger".into());
        }

        let host = e.smtp_host.trim();
        let builder = match e.security {
            SmtpSecurity::Tls => SmtpTransport::relay(host).map_err(|err| err.to_string())?,
            SmtpSecurity::Starttls => {
                SmtpTransport::starttls_relay(host).map_err(|err| err.to_string())?
            }
            SmtpSecurity::None => SmtpTransport::builder_dangerous(host),
        };
        let mut builder = builder
            .port(e.smtp_port)
            .timeout(Some(Duration::from_secs(30)));
        if !e.username.is_empty() {
            builder = builder.credentials(Credentials::new(e.username.clone(), e.password()));
        }
        Ok(Self {
            transport: builder.build(),
            from,
            to,
        })
    }

    fn send(&self, subject: &str, text: String, html: String) -> Result<(), String> {
        let mut msg = Message::builder().from(self.from.clone()).subject(subject);
        for t in &self.to {
            msg = msg.to(t.clone());
        }
        let msg = msg
            .multipart(MultiPart::alternative_plain_html(text, html))
            .map_err(|e| e.to_string())?;
        self.transport
            .send(&msg)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Prüft die Verbindung und verschickt eine Test-Mail.
    pub fn send_test(&self) -> Result<(), String> {
        self.send(
            "Deal-App: Test-Mail",
            "Die E-Mail-Benachrichtigung der Deal-App funktioniert.".into(),
            "<p>Die E-Mail-Benachrichtigung der <b>Deal-App</b> funktioniert.</p>".into(),
        )
    }

    /// Je Deal eine Mail, höchstens `max_mails_per_run`; der Rest in einer Sammelmail.
    pub fn send_deals(&self, deals: &[&FoundDeal], cfg: &Config) -> Result<usize, String> {
        let max = cfg.email.max_mails_per_run.max(1);
        let mut sent = 0;
        for d in deals.iter().take(max) {
            let (subject, text, html) = render(d, cfg);
            self.send(&subject, text, html)?;
            sent += 1;
        }
        if deals.len() > max {
            let rest = &deals[max..];
            let (subject, text, html) = render_summary(rest, cfg);
            self.send(&subject, text, html)?;
            sent += 1;
        }
        Ok(sent)
    }
}

/// Links zu einem Deal: (Bezeichnung, URL).
fn links(d: &FoundDeal, cfg: &Config) -> Vec<(&'static str, String)> {
    let mut l = Vec::new();
    if !d.asin.is_empty() {
        l.push(("Amazon", cfg.product_url(&d.asin)));
    }
    if let Some(u) = &d.url
        && !u.contains("amazon.")
    {
        l.push(("Beitrag", u.clone()));
    }
    if let Some(k) = d.keepa_url() {
        l.push(("Keepa-Preisverlauf", k));
    }
    l.push(("Geizhals", geizhals_url(&d.title)));
    l.push(("idealo", idealo_url(&d.title)));
    l
}

fn local_time(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%d.%m.%Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Kurzzeile, z. B. "-62 % · 149,99 € statt 399,00 €".
fn headline(d: &FoundDeal) -> String {
    let mut parts = Vec::new();
    if d.target_reached {
        parts.push("Wunschpreis erreicht".to_string());
    }
    if let Some(x) = d.discount_pct
        && x > 0.0
    {
        parts.push(format!("-{x:.0} %"));
    }
    match (d.price, d.reference) {
        (Some(p), Some(r)) => parts.push(format!("{} statt {}", eur(p), eur(r))),
        (Some(p), None) => parts.push(eur(p)),
        _ => {}
    }
    parts.join(" · ")
}

/// Betreff, Text- und HTML-Fassung einer Deal-Mail.
pub fn render(d: &FoundDeal, cfg: &Config) -> (String, String, String) {
    let title: String = d.title.chars().take(90).collect();
    let subject = format!("{} · {title}", headline(d));

    let mut facts: Vec<(String, String)> = Vec::new();
    if let Some(p) = d.price {
        let checked = if d.verified_live {
            " (auf amazon.de geprüft)"
        } else {
            ""
        };
        facts.push(("Preis".into(), format!("{}{checked}", eur(p))));
    }
    if let Some(r) = d.reference {
        facts.push((
            "Vergleich".into(),
            format!("{} – {}", eur(r), d.reference_label),
        ));
    }
    if let (Some(x), Some(p), Some(r)) = (d.discount_pct, d.price, d.reference) {
        facts.push(("Rabatt".into(), format!("{x:.0} % (spart {})", eur(r - p))));
    }
    if let Some(min) = d.all_time_min {
        facts.push(("Tiefstpreis".into(), eur(min)));
    }
    let mut source = d.source.clone();
    if let Some(m) = &d.merchant {
        source.push_str(&format!(" · Händler: {m}"));
    }
    if let Some(s) = &d.seller {
        source.push_str(&format!(" · Verkauf: {s}"));
    }
    facts.push(("Quelle".into(), source));
    facts.push((
        "Kategorie".into(),
        crate::category::classify(&d.title).path(),
    ));
    if let Some(n) = &d.note {
        facts.push(("Hinweis".into(), n.clone()));
    }
    if d.seen_at > 0 {
        facts.push(("Stand".into(), local_time(d.seen_at)));
    }
    let links = links(d, cfg);

    let mut text = format!("{}\n\n", d.title);
    for (k, v) in &facts {
        text.push_str(&format!("{k}: {v}\n"));
    }
    text.push('\n');
    for (k, u) in &links {
        text.push_str(&format!("{k}: {u}\n"));
    }

    let mut html = String::from(
        "<div style=\"font-family:Segoe UI,Arial,sans-serif;font-size:15px;color:#222\">",
    );
    if let Some(img) = &d.image_url {
        html.push_str(&format!(
            "<img src=\"{}\" alt=\"\" style=\"max-width:160px;max-height:160px;float:right;margin-left:12px\">",
            esc(img)
        ));
    }
    html.push_str(&format!(
        "<h2 style=\"margin:0 0 8px\">{}</h2>",
        esc(&d.title)
    ));
    if let Some(p) = d.price {
        html.push_str(&format!(
            "<p style=\"font-size:22px;margin:4px 0\"><b style=\"color:#1a8f4a\">{}</b>",
            eur(p)
        ));
        if let Some(r) = d.reference {
            html.push_str(&format!(" <s style=\"color:#888\">{}</s>", eur(r)));
        }
        if let Some(x) = d.discount_pct {
            html.push_str(&format!(" <b style=\"color:#d9480f\">-{x:.0} %</b>"));
        }
        html.push_str("</p>");
    }
    html.push_str("<table style=\"border-collapse:collapse;margin:8px 0\">");
    for (k, v) in &facts {
        html.push_str(&format!(
            "<tr><td style=\"color:#666;padding:2px 12px 2px 0\">{}</td><td>{}</td></tr>",
            esc(k),
            esc(v)
        ));
    }
    html.push_str("</table><p>");
    let link_html: Vec<String> = links
        .iter()
        .map(|(k, u)| format!("<a href=\"{}\">{}</a>", esc(u), esc(k)))
        .collect();
    html.push_str(&link_html.join(" · "));
    html.push_str("</p></div>");
    (subject, text, html)
}

/// Sammelmail für weitere Deals eines Durchlaufs.
pub fn render_summary(deals: &[&FoundDeal], cfg: &Config) -> (String, String, String) {
    let subject = match deals.len() {
        1 => "Deal-App: 1 weiterer Deal".to_string(),
        n => format!("Deal-App: {n} weitere Deals"),
    };
    let mut text = String::new();
    let mut html =
        String::from("<div style=\"font-family:Segoe UI,Arial,sans-serif;font-size:15px\"><ul>");
    for d in deals {
        let link = links(d, cfg)
            .into_iter()
            .next()
            .map(|(_, u)| u)
            .unwrap_or_default();
        text.push_str(&format!("- {} · {}\n  {link}\n", headline(d), d.title));
        html.push_str(&format!(
            "<li><b>{}</b> · <a href=\"{}\">{}</a></li>",
            esc(&headline(d)),
            esc(&link),
            esc(&d.title)
        ));
    }
    html.push_str("</ul></div>");
    (subject, text, html)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deals::SourceKind;

    fn deal(discount: f64, label: &str) -> FoundDeal {
        let mut d = FoundDeal::new(SourceKind::Feed, "mydealz · SSD", "feed:1");
        d.title = "Beispiel <SSD> 2TB".into();
        d.asin = "B0TEST0001".into();
        d.url = Some("https://www.mydealz.de/deals/x-1".into());
        d.price = Some(10_000);
        d.reference = Some((10_000.0 / (1.0 - discount / 100.0)) as i64);
        d.reference_label = label.into();
        d.recompute_discount();
        d.verified_live = true;
        d
    }

    #[test]
    fn decides_which_deals_are_mailed() {
        let e = EmailConfig::default();
        assert!(qualifies(
            &deal(55.0, "Ø 90 Tage (Keepa-Werte im Beitrag)"),
            &e
        ));
        assert!(!qualifies(
            &deal(45.0, "Ø 90 Tage (Keepa-Werte im Beitrag)"),
            &e
        ));
        // Rabatt gegenüber UVP aus dem Beitrag zählt standardmäßig nicht.
        assert!(!qualifies(&deal(60.0, "UVP laut Beitrag"), &e));
        let loose = EmailConfig {
            require_solid_reference: false,
            ..EmailConfig::default()
        };
        assert!(qualifies(&deal(60.0, "UVP laut Beitrag"), &loose));
        // Ohne Vergleichspreis keine Mail, außer der Wunschpreis ist erreicht.
        let mut none = deal(0.0, "");
        none.reference = None;
        none.recompute_discount();
        assert!(!qualifies(&none, &e));
        none.target_reached = true;
        assert!(qualifies(&none, &e));
    }

    #[test]
    fn renders_mail() {
        let cfg = Config::default();
        let (subject, text, html) = render(&deal(60.0, "Ø 90 Tage (Keepa-Werte im Beitrag)"), &cfg);
        assert!(
            subject.starts_with("-60 % · 100,00 € statt 250,00 €"),
            "{subject}"
        );
        assert!(text.contains("Amazon: https://www.amazon.de/dp/B0TEST0001"));
        assert!(text.contains("Beitrag: https://www.mydealz.de/deals/x-1"));
        assert!(text.contains("auf amazon.de geprüft"));
        assert!(
            html.contains("Beispiel &lt;SSD&gt; 2TB"),
            "HTML wird maskiert"
        );
        assert!(html.contains("<s style=\"color:#888\">250,00 €</s>"));
        let d = deal(70.0, "Ø 90 Tage");
        let (s, t, _) = render_summary(&[&d, &d], &cfg);
        assert_eq!(s, "Deal-App: 2 weitere Deals");
        assert_eq!(t.lines().count(), 4);
    }

    #[test]
    fn validates_addresses() {
        let mut e = EmailConfig {
            to: vec!["kein-gueltiger-empfaenger".into()],
            ..EmailConfig::default()
        };
        assert!(Mailer::new(&e).is_err());
        e.to.clear();
        assert!(Mailer::new(&e).is_err());
        let ok = EmailConfig::default();
        assert!(Mailer::new(&ok).is_ok());
    }
}

//! Preisalarm-Mails per IMAP einlesen (Keepa, idealo, Geizhals, camelcamelcamel,
//! PCGH Preis-Radar …). Die Alarme richtet man kostenlos bei diesen Diensten ein;
//! die App wertet nur die Benachrichtigungs-Mails aus.
//!
//! Gelesen werden ausschließlich ungelesene Mails der eingestellten Absender
//! (`BODY.PEEK[]`, andere Mails bleiben unverändert). Verarbeitete Alarme werden
//! auf Wunsch als gelesen markiert.

use crate::config::{Config, MailAlertConfig};
use crate::deals::{FoundDeal, SourceKind, clean_title, parse_euro};
use crate::feeds::find_amazon_link;
use regex::Regex;
use std::sync::LazyLock;

/// Eine eingelesene Alarm-Mail.
#[derive(Debug, Clone, Default)]
pub struct AlertMail {
    pub uid: u32,
    pub message_id: String,
    pub from: String,
    pub subject: String,
    /// Unix-Sekunden.
    pub date: Option<i64>,
    /// Text der Mail (Klartext oder aus HTML gewonnen) inkl. Links.
    pub text: String,
}

/// IMAP-Suchausdruck: ungelesen, seit `since`, von einem der Absender.
pub fn search_query(senders: &[String], since: chrono::NaiveDate) -> String {
    fn or_chain(s: &[String]) -> String {
        match s {
            [] => String::new(),
            [one] => format!("FROM \"{}\"", one.replace('"', "")),
            [first, rest @ ..] => {
                format!("OR FROM \"{}\" {}", first.replace('"', ""), or_chain(rest))
            }
        }
    }
    let date = since.format("%d-%b-%Y");
    if senders.is_empty() {
        format!("UNSEEN SINCE {date}")
    } else {
        format!("UNSEEN SINCE {date} {}", or_chain(senders))
    }
}

/// Neue Alarm-Mails abrufen. Markiert sie als gelesen, wenn `mark_seen` gesetzt ist.
pub fn fetch(cfg: &MailAlertConfig) -> Result<Vec<AlertMail>, String> {
    let mode = match cfg.security {
        crate::config::SmtpSecurity::Tls => imap::ConnectionMode::Tls,
        crate::config::SmtpSecurity::Starttls => imap::ConnectionMode::StartTls,
        crate::config::SmtpSecurity::None => imap::ConnectionMode::Plaintext,
    };
    let client = imap::ClientBuilder::new(cfg.host.trim(), cfg.port)
        .mode(mode)
        .tls_kind(imap::TlsKind::Rust)
        .connect()
        .map_err(|e| format!("IMAP-Verbindung zu {} fehlgeschlagen: {e}", cfg.host))?;
    let mut session = client
        .login(cfg.username.trim(), cfg.password())
        .map_err(|(e, _)| format!("IMAP-Anmeldung fehlgeschlagen: {e}"))?;
    session
        .select(&cfg.folder)
        .map_err(|e| format!("Ordner \"{}\" nicht verfügbar: {e}", cfg.folder))?;

    let since =
        (chrono::Utc::now() - chrono::Duration::days(cfg.max_age_days.max(1) as i64)).date_naive();
    let query = search_query(&cfg.senders, since);
    let mut uids: Vec<u32> = session
        .uid_search(&query)
        .map_err(|e| format!("IMAP-Suche fehlgeschlagen: {e}"))?
        .into_iter()
        .collect();
    uids.sort_unstable();
    // Höchstens 50 pro Durchlauf, die neuesten zuerst.
    let uids: Vec<u32> = uids.into_iter().rev().take(50).collect();
    let mut mails = Vec::new();
    if !uids.is_empty() {
        let set = uids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let fetches = session
            .uid_fetch(&set, "(UID BODY.PEEK[])")
            .map_err(|e| format!("IMAP-Abruf fehlgeschlagen: {e}"))?;
        for f in fetches.iter() {
            if let (Some(uid), Some(body)) = (f.uid, f.body())
                && let Some(m) = parse_mail(uid, body)
            {
                mails.push(m);
            }
        }
        if cfg.mark_seen && !mails.is_empty() {
            let seen = mails
                .iter()
                .map(|m| m.uid.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let _ = session.uid_store(&seen, "+FLAGS (\\Seen)");
        }
    }
    let _ = session.logout();
    Ok(mails)
}

/// Rohe Mail (RFC 5322) einlesen.
pub fn parse_mail(uid: u32, raw: &[u8]) -> Option<AlertMail> {
    let msg = mail_parser::MessageParser::default().parse(raw)?;
    let from = msg
        .from()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .unwrap_or_default()
        .to_lowercase();
    let mut text = String::new();
    // HTML-Teil bevorzugt, weil er die Links enthält; Links als Text erhalten.
    if let Some(html) = msg.body_html(0) {
        text.push_str(&html_to_text(&html));
    }
    if let Some(plain) = msg.body_text(0) {
        text.push('\n');
        text.push_str(&plain);
    }
    Some(AlertMail {
        uid,
        message_id: msg.message_id().unwrap_or_default().to_string(),
        from,
        subject: msg.subject().unwrap_or_default().to_string(),
        date: msg.date().map(|d| d.to_timestamp()),
        text,
    })
}

static RE_HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)href\s*=\s*["']([^"']+)["']"#).unwrap());
static RE_KEEPA_PRODUCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"keepa\.com/[^"'\s<>]*?product/(\d+)-([A-Z0-9]{10})"#).unwrap());
static RE_PRODUCT_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://(?:www\.)?(?:idealo\.de|geizhals\.(?:de|at|eu)|camelcamelcamel\.com|[a-z]{2}\.camelcamelcamel\.com)/[^\s"'<>]+"#)
        .unwrap()
});
static RE_EURO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:€|EUR)\s*(\d[\d.,]*\d|\d)|(\d[\d.,]*\d|\d)\s*(?:€|EUR|Euro)").unwrap()
});
static RE_SUBJECT_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*((fwd?|wg|aw|re)\s*:\s*|preisalarm\s*:?\s*|price\s*(alert|drop)\s*:?\s*|keepa\s*:?\s*|wunschpreis erreicht\s*:?\s*|geizhals\s*:?\s*|idealo\s*:?\s*)+").unwrap()
});

/// HTML grob in Text umwandeln; Link-Ziele bleiben als Text erhalten.
fn html_to_text(html: &str) -> String {
    let with_links = RE_HREF.replace_all(html, |c: &regex::Captures| format!(">{} <", &c[1]));
    clean_title(&with_links.replace("&euro;", "€"))
}

/// Anzeigename des Dienstes anhand des Absenders.
fn service_name(from: &str) -> &'static str {
    if from.contains("keepa") {
        "Keepa-Alarm (Mail)"
    } else if from.contains("idealo") {
        "idealo-Preisalarm"
    } else if from.contains("geizhals") {
        "Geizhals-Preisalarm"
    } else if from.contains("camelcamelcamel") {
        "camelcamelcamel-Alarm"
    } else if from.contains("pcgameshardware") || from.contains("computec") {
        "PCGH Preis-Radar"
    } else {
        "Preisalarm-Mail"
    }
}

/// Alarm-Mail in einen Deal umwandeln. Alarme gelten als "Wunschpreis erreicht".
pub fn to_deal(mail: &AlertMail, cfg: &Config) -> FoundDeal {
    let key = if mail.message_id.is_empty() {
        format!("mail:{}:{}", mail.from, mail.uid)
    } else {
        format!("mail:{}", mail.message_id)
    };
    let mut d = FoundDeal::new(SourceKind::Feed, service_name(&mail.from), key);
    let title = RE_SUBJECT_PREFIX
        .replace(&mail.subject, "")
        .trim()
        .to_string();
    d.title = if title.is_empty() {
        mail.subject.clone()
    } else {
        title
    };
    d.target_reached = true;
    d.seen_at = mail.date.unwrap_or_else(|| chrono::Utc::now().timestamp());

    // Produkt: Keepa-Link (Domain-ID 3 = amazon.de) oder Amazon-Link; sonst Preisvergleich.
    if let Some(c) = RE_KEEPA_PRODUCT.captures(&mail.text) {
        d.asin = c[2].to_string();
        if &c[1] != "3" {
            d.needs_de_check = true;
        }
    } else if let Some(l) = find_amazon_link(&mail.text) {
        d.asin = l.asin;
        if l.tld != "de" {
            d.needs_de_check = true;
        }
    }
    if !d.asin.is_empty() {
        d.merchant = Some("Amazon".into());
        d.url = Some(cfg.product_url(&d.asin));
    } else if let Some(m) = RE_PRODUCT_LINK.find(&mail.text) {
        d.url = Some(m.as_str().trim_end_matches(['.', ',', ')']).to_string());
    }

    // Preis: zuerst im Betreff, sonst der erste Euro-Betrag im Text.
    let price_of = |s: &str| {
        RE_EURO
            .captures(s)
            .and_then(|c| c.get(1).or(c.get(2)))
            .and_then(|m| parse_euro(m.as_str()))
    };
    if !d.needs_de_check {
        d.price = price_of(&mail.subject).or_else(|| price_of(&mail.text));
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEPA_MAIL: &str = "From: Keepa <notifications@keepa.com>\r\n\
To: ich@example.org\r\n\
Subject: Preisalarm: Samsung 990 PRO 2TB jetzt 139,99 =?utf-8?q?=E2=82=AC?=\r\n\
Message-ID: <abc123@keepa.com>\r\n\
Date: Sun, 13 Dec 2026 10:00:00 +0000\r\n\
MIME-Version: 1.0\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Der Preis ist gefallen auf <b>139,99 &euro;</b>.</p>\
<a href=\"https://keepa.com/#!product/3-B0BHJJ9Y77\">Produkt ansehen</a>\r\n";

    const IDEALO_MAIL: &str = "From: idealo <preisalarm@idealo.de>\r\n\
Subject: Ihr Wunschpreis wurde erreicht: Sony WH-1000XM6\r\n\
Message-ID: <x1@idealo.de>\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Sony WH-1000XM6 gibt es jetzt ab 289,00 EUR.\r\n\
https://www.idealo.de/preisvergleich/OffersOfProduct/123456_-wh-1000xm6-sony.html\r\n";

    #[test]
    fn builds_imap_search() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        assert_eq!(
            search_query(
                &["keepa.com".into(), "idealo.de".into(), "geizhals.de".into()],
                d
            ),
            r#"UNSEEN SINCE 10-Dec-2026 OR FROM "keepa.com" OR FROM "idealo.de" FROM "geizhals.de""#
        );
        assert_eq!(search_query(&[], d), "UNSEEN SINCE 10-Dec-2026");
    }

    #[test]
    fn parses_keepa_alert_mail() {
        let m = parse_mail(7, KEEPA_MAIL.as_bytes()).unwrap();
        assert_eq!(m.from, "notifications@keepa.com");
        let d = to_deal(&m, &Config::default());
        assert_eq!(d.source, "Keepa-Alarm (Mail)");
        assert_eq!(d.asin, "B0BHJJ9Y77");
        assert_eq!(d.price, Some(13_999));
        assert!(d.title.starts_with("Samsung 990 PRO 2TB"), "{}", d.title);
        assert!(d.target_reached);
        assert_eq!(d.key, "mail:abc123@keepa.com");
    }

    #[test]
    fn parses_idealo_alert_mail() {
        let m = parse_mail(8, IDEALO_MAIL.as_bytes()).unwrap();
        let d = to_deal(&m, &Config::default());
        assert_eq!(d.source, "idealo-Preisalarm");
        assert!(d.asin.is_empty());
        assert_eq!(d.price, Some(28_900));
        assert!(
            d.url
                .as_deref()
                .unwrap()
                .starts_with("https://www.idealo.de/preisvergleich/OffersOfProduct/123456")
        );
        assert_eq!(d.title, "Ihr Wunschpreis wurde erreicht: Sony WH-1000XM6");
    }
}

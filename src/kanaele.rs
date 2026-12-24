//! Weitere Meldewege neben der Windows-Benachrichtigung: Telegram-Bot und Discord-Webhook.
//! Genutzt von der Desktop-App und vom Server.

use crate::config::Config;
use crate::deals::{FoundDeal, SourceKind, eur};
use std::time::Duration;

/// Höchstens so viele einzelne Meldungen je Runde, der Rest kommt als Zusammenfassung
pub const MAX_EINZELN: usize = 10;

/// Kopfzeile einer Meldung, z. B. "-32 % · 149,99 € statt 219,00 € (Ø 180 Tage)".
pub fn kopfzeile(deal: &FoundDeal) -> String {
    let mut parts = Vec::new();
    if deal.target_reached {
        parts.push("Wunschpreis erreicht".to_string());
    }
    if let Some(d) = deal.discount_pct
        && d > 0.0
    {
        parts.push(format!("-{d:.0} %"));
    }
    match (deal.price, deal.reference) {
        (Some(p), Some(r)) => parts.push(format!("{} statt {} ({})", eur(p), eur(r), deal.reference_label)),
        (Some(p), None) => parts.push(eur(p)),
        _ => {}
    }
    if deal.is_all_time_low {
        parts.push("Tiefstpreis".into());
    }
    if parts.is_empty() {
        parts.push("Neuer Deal".into());
    }
    parts.join(" · ")
}

/// Link zum Angebot: der Beitrag bei Feed-Deals, der Shop bei EU-Preisen, sonst die Amazon-Seite.
pub fn link(cfg: &Config, d: &FoundDeal) -> Option<String> {
    match (&d.url, d.kind) {
        (Some(u), SourceKind::Feed | SourceKind::EuPrice) => Some(u.clone()),
        _ if !d.asin.is_empty() => Some(cfg.product_url(&d.asin)),
        (Some(u), _) => Some(u.clone()),
        _ => None,
    }
}

/// Text einer Meldung: Kopfzeile, Titel, Link
pub fn text(cfg: &Config, d: &FoundDeal) -> String {
    let mut t = format!("{}\n{}", kopfzeile(d), d.title);
    if let Some(l) = link(cfg, d) {
        t.push('\n');
        t.push_str(&l);
    }
    t
}

/// Ist mindestens ein Weg eingerichtet?
pub fn aktiv(cfg: &Config) -> bool {
    telegram(cfg).is_some() || discord(cfg).is_some()
}

fn telegram(cfg: &Config) -> Option<(&str, &str)> {
    let (t, c) = (cfg.telegram_token.trim(), cfg.telegram_chat.trim());
    (cfg.telegram_enabled && !t.is_empty() && !c.is_empty()).then_some((t, c))
}

fn discord(cfg: &Config) -> Option<&str> {
    let w = cfg.discord_webhook.trim();
    (cfg.discord_enabled && w.starts_with("https://")).then_some(w)
}

/// Discord nimmt höchstens 2000 Zeichen
fn kuerzen(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut t: String = text.chars().take(max - 1).collect();
    t.push('…');
    t
}

pub struct Kanaele {
    agent: ureq::Agent,
}

impl Default for Kanaele {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .user_agent(concat!("DealApp/", env!("CARGO_PKG_VERSION")))
            .http_status_as_error(false)
            .build()
            .into();
        Kanaele { agent }
    }
}

impl Kanaele {
    /// Schickt den Text an alle eingerichteten Wege. Gibt die Fehler zurück, leer heißt alles gesendet.
    pub fn senden(&self, cfg: &Config, text: &str) -> Vec<String> {
        let mut fehler = Vec::new();
        if let Some((token, chat)) = telegram(cfg)
            && let Err(e) = self.telegram(token, chat, text)
        {
            fehler.push(format!("Telegram: {e}"));
        }
        if let Some(url) = discord(cfg)
            && let Err(e) = self.discord(url, text)
        {
            fehler.push(format!("Discord: {e}"));
        }
        fehler
    }

    fn telegram(&self, token: &str, chat: &str, text: &str) -> Result<(), String> {
        let body = serde_json::json!({ "chat_id": chat, "text": text });
        let mut r = self
            .agent
            .post(&format!("https://api.telegram.org/bot{token}/sendMessage"))
            .send_json(&body)
            .map_err(|e| e.to_string())?;
        if r.status().is_success() {
            return Ok(());
        }
        // Telegram erklärt den Fehler im Feld description
        let antwort = r.body_mut().read_to_string().unwrap_or_default();
        let grund = serde_json::from_str::<serde_json::Value>(&antwort)
            .ok()
            .and_then(|v| v["description"].as_str().map(str::to_string))
            .unwrap_or_else(|| format!("HTTP {}", r.status().as_u16()));
        Err(grund)
    }

    fn discord(&self, url: &str, text: &str) -> Result<(), String> {
        let body = serde_json::json!({ "content": kuerzen(text, 2000), "username": "Deal-App" });
        let r = self.agent.post(url).send_json(&body).map_err(|e| e.to_string())?;
        if r.status().is_success() { Ok(()) } else { Err(format!("HTTP {}", r.status().as_u16())) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deal(kind: SourceKind) -> FoundDeal {
        let mut d = FoundDeal::new(kind, "mydealz", "k1");
        d.title = "Samsung 990 Pro 2TB".into();
        d.asin = "B0BHJJ9Y77".into();
        d.price = Some(14_999);
        d.reference = Some(21_900);
        d.reference_label = "Ø 180 Tage".into();
        d.discount_pct = Some(31.5);
        d
    }

    #[test]
    fn text_und_link() {
        let cfg = Config::default();
        let mut d = deal(SourceKind::Feed);
        d.url = Some("https://www.mydealz.de/deals/x-1".into());
        assert_eq!(link(&cfg, &d).as_deref(), Some("https://www.mydealz.de/deals/x-1"));
        let t = text(&cfg, &d);
        assert!(t.starts_with("-32 % · 149,99 € statt 219,00 € (Ø 180 Tage)\nSamsung 990 Pro 2TB\n"), "{t}");
        // Ohne Beitrag: Amazon-Seite
        let d = deal(SourceKind::Keepa);
        assert!(link(&cfg, &d).unwrap().contains("B0BHJJ9Y77"));
    }

    #[test]
    fn nur_eingerichtete_wege() {
        let mut cfg = Config::default();
        assert!(!aktiv(&cfg));
        cfg.telegram_enabled = true;
        cfg.telegram_token = "123:abc".into();
        assert!(!aktiv(&cfg), "ohne Chat-ID");
        cfg.telegram_chat = "42".into();
        assert!(aktiv(&cfg));
        let mut cfg = Config { discord_enabled: true, discord_webhook: "http://unsicher".into(), ..Default::default() };
        assert!(!aktiv(&cfg), "nur https");
        cfg.discord_webhook = "https://discord.com/api/webhooks/1/x".into();
        assert!(aktiv(&cfg));
    }

    #[test]
    fn kuerzen_auf_grenze() {
        assert_eq!(kuerzen("abc", 5), "abc");
        let lang = "x".repeat(2500);
        let k = kuerzen(&lang, 2000);
        assert_eq!(k.chars().count(), 2000);
        assert!(k.ends_with('…'));
    }
}

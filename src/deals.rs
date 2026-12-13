//! Deal-Modell und Bewertung: Ist ein Preis "deutlich günstiger als normal"?
//!
//! Maßstab ist ein Durchschnittspreis (Keepa: gewichteter 90-Tage-Durchschnitt,
//! Merkliste: Durchschnitt der eigenen Messungen). Kurzfristige "Mondpreise"
//! verfälschen diesen Wert kaum, anders als die Streichpreise auf Amazon.

use crate::config::{Config, PriceType};
use crate::keepa::{self, KeepaDeal, KeepaProduct};
use serde::{Deserialize, Serialize};

/// Woher ein Deal stammt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    Keepa,
    Feed,
    Watchlist,
    /// Günstiger in einem anderen EU-Amazon-Shop.
    EuPrice,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoundDeal {
    #[serde(default)]
    pub kind: SourceKind,
    /// Anzeigename der Quelle, z. B. "mydealz · Grafikkarten".
    #[serde(default)]
    pub source: String,
    /// Eindeutiger Schlüssel (ASIN oder Feed-GUID) für die Duplikat-Erkennung.
    #[serde(default)]
    pub key: String,
    /// Amazon-ASIN, leer falls unbekannt.
    #[serde(default)]
    pub asin: String,
    pub title: String,
    /// Link zum Beitrag bzw. Angebot.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub merchant: Option<String>,
    #[serde(default)]
    pub price_type: Option<PriceType>,
    /// Aktueller Preis in Cent.
    #[serde(default)]
    pub price: Option<i64>,
    /// Vergleichspreis in Cent (Durchschnitt oder Streichpreis, siehe `reference_label`).
    #[serde(default, alias = "avg90")]
    pub reference: Option<i64>,
    #[serde(default = "default_reference_label")]
    pub reference_label: String,
    /// 180-Tage-Durchschnitt in Cent.
    #[serde(default)]
    pub avg180: Option<i64>,
    /// Tiefstpreis in Cent.
    #[serde(default)]
    pub all_time_min: Option<i64>,
    /// Rabatt gegenüber dem Vergleichspreis in Prozent.
    #[serde(default)]
    pub discount_pct: Option<f64>,
    /// Preissturz gegenüber den letzten 48 h laut Keepa (Prozent).
    #[serde(default)]
    pub drop_48h_pct: Option<i64>,
    #[serde(default)]
    pub is_lowest90: bool,
    #[serde(default)]
    pub is_all_time_low: bool,
    /// Wunschpreis der Merkliste erreicht.
    #[serde(default)]
    pub target_reached: bool,
    /// Preis wurde unmittelbar vor der Meldung bei Amazon geprüft.
    #[serde(default)]
    pub verified_live: bool,
    /// Verkäufer laut Amazon-Seite.
    #[serde(default)]
    pub seller: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
    /// Unix-Sekunden: Zeitpunkt der Preisangabe bzw. des Beitrags.
    #[serde(default)]
    pub seen_at: i64,
    /// Unix-Sekunden: Ende eines Blitzangebots.
    #[serde(default)]
    pub lightning_end: Option<i64>,
    #[serde(default)]
    pub warehouse_comment: Option<String>,
    #[serde(default)]
    pub demo: bool,
    /// Zusatzinfo der Quelle, z. B. "Preis laut Quelle: $99.99".
    #[serde(default)]
    pub note: Option<String>,
    /// Artikel stammt aus einem ausländischen Amazon-Shop und darf nur mit
    /// geprüftem amazon.de-Preis gemeldet werden.
    #[serde(default)]
    pub needs_de_check: bool,
    /// Noch aufzulösender Amazon-Kurzlink.
    #[serde(default, skip_serializing)]
    pub pending_link: Option<String>,
}

fn default_reference_label() -> String {
    "Ø 90 Tage".into()
}

impl FoundDeal {
    /// Leerer Deal einer Quelle; Felder werden von den Quellen befüllt.
    pub fn new(kind: SourceKind, source: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            kind,
            source: source.into(),
            key: key.into(),
            asin: String::new(),
            title: String::new(),
            url: None,
            merchant: None,
            price_type: None,
            price: None,
            reference: None,
            reference_label: default_reference_label(),
            avg180: None,
            all_time_min: None,
            discount_pct: None,
            drop_48h_pct: None,
            is_lowest90: false,
            is_all_time_low: false,
            target_reached: false,
            verified_live: false,
            seller: None,
            image_url: None,
            seen_at: 0,
            lightning_end: None,
            warehouse_comment: None,
            demo: false,
            note: None,
            needs_de_check: false,
            pending_link: None,
        }
    }

    pub fn keepa_url(&self) -> Option<String> {
        (!self.asin.is_empty()).then(|| {
            format!(
                "https://keepa.com/#!product/{}-{}",
                keepa::DOMAIN_DE,
                self.asin
            )
        })
    }

    /// Schlüssel für die Duplikat-Erkennung (alte Einträge haben nur die ASIN).
    pub fn dedupe_key(&self) -> &str {
        if self.key.is_empty() {
            &self.asin
        } else {
            &self.key
        }
    }

    /// Vergleichspreis übernehmen, wenn er aussagekräftiger ist als der bisherige.
    pub fn offer_reference(&mut self, value: i64, label: &str) {
        if self.reference.is_none() || reference_rank(label) > reference_rank(&self.reference_label)
        {
            self.reference = Some(value);
            self.reference_label = label.to_string();
            self.recompute_discount();
        }
    }

    /// Rabatt neu berechnen, falls Preis und Vergleichspreis bekannt sind.
    pub fn recompute_discount(&mut self) {
        self.discount_pct = match (self.price, self.reference) {
            (Some(p), Some(r)) if r > 0 => Some(discount_pct(p, r)),
            _ => None,
        };
    }
}

/// Warum ein Kandidat verworfen wurde (für die Statistik im Log).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reject {
    NoPrice,
    PriceRange,
    NoAverage,
    TooSmallDiscount,
    Keyword,
    NotLowest90,
    NotAmazon,
    TooOld,
    Duplicate,
    Category,
    Author,
    NoAsin,
    NotOnAmazonDe,
    ExcludedMerchant,
}

impl Reject {
    pub fn label(self) -> &'static str {
        match self {
            Reject::NoPrice => "kein Preis",
            Reject::PriceRange => "Preisgrenze",
            Reject::NoAverage => "kein Ø",
            Reject::TooSmallDiscount => "Rabatt zu klein",
            Reject::Keyword => "Stichwort",
            Reject::NotLowest90 => "kein 90-T.-Tief",
            Reject::NotAmazon => "nicht Amazon",
            Reject::TooOld => "zu alt",
            Reject::Duplicate => "schon gemeldet (anderes Portal)",
            Reject::Category => "andere Kategorie",
            Reject::Author => "anderer Autor",
            Reject::NoAsin => "keine ASIN",
            Reject::NotOnAmazonDe => "nicht auf Amazon.de",
            Reject::ExcludedMerchant => "ausgeschlossener Händler",
        }
    }
}

/// Vergleichsschlüssel für Titel, um denselben Deal aus verschiedenen Portalen
/// zu erkennen: ohne "[…]"-Zusätze, nur Buchstaben/Ziffern, kleingeschrieben, gekürzt.
pub fn title_key(title: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in title.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = (depth - 1).max(0),
            _ if depth == 0 && c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => {}
        }
    }
    out.chars().take(48).collect()
}

/// Aussagekraft eines Vergleichspreises (höher = besser).
pub fn reference_rank(label: &str) -> u8 {
    if label.starts_with("Ø 90") || label.contains("Keepa") {
        5
    } else if label.contains("eigene Messungen") {
        4
    } else if label.contains("idealo")
        || label.contains("Preisvergleich")
        || label.contains("Vergleichspreis")
    {
        3
    } else if label.contains("amazon.de")
        || label.contains("(Amazon)")
        || label.contains("laut Amazon")
        || label.contains("Streichpreis Amazon")
    {
        2
    } else {
        1
    }
}

pub fn discount_pct(price: i64, avg: i64) -> f64 {
    if avg <= 0 {
        return 0.0;
    }
    (avg - price) as f64 / avg as f64 * 100.0
}

// ---------------------------------------------------------------------------
// Keepa
// ---------------------------------------------------------------------------

/// Ersten Filter auf ein Keepa-Deal-Objekt anwenden.
pub fn evaluate(deal: &KeepaDeal, pt: PriceType, cfg: &Config) -> Result<FoundDeal, Reject> {
    let idx = pt.keepa_index();
    let price = deal.current_price(idx).ok_or(Reject::NoPrice)?;
    if !cfg.price_in_range(price) {
        return Err(Reject::PriceRange);
    }

    let avg90 = deal
        .avg_price(keepa::interval::DAYS_90, idx)
        .ok_or(Reject::NoAverage)?;
    let discount = discount_pct(price, avg90);
    if discount < cfg.min_discount_pct as f64 {
        return Err(Reject::TooSmallDiscount);
    }

    let title = clean_title(deal.title.as_deref().unwrap_or(&deal.asin));
    if !cfg.title_matches(&title) {
        return Err(Reject::Keyword);
    }

    let mut d = FoundDeal::new(SourceKind::Keepa, "Keepa", deal.asin.clone());
    d.asin = deal.asin.clone();
    d.url = Some(cfg.product_url(&deal.asin));
    d.title = title;
    d.price_type = Some(pt);
    d.merchant = Some(pt.label().into());
    d.price = Some(price);
    d.reference = Some(avg90);
    d.discount_pct = Some(discount);
    d.drop_48h_pct = deal
        .delta_percent(keepa::interval::DAY, idx)
        .filter(|p| *p > 0);
    d.image_url = deal.image_url();
    d.seen_at = keepa::keepa_minutes_to_unix(deal.last_update.max(deal.creation_date));
    d.lightning_end =
        (deal.lightning_end > 0).then(|| keepa::keepa_minutes_to_unix(deal.lightning_end));
    d.warehouse_comment = deal.warehouse_condition_comment.clone();
    Ok(d)
}

/// Kandidaten mit frischen Keepa-Produktdaten (Live-Preis + Statistik) abgleichen.
pub fn apply_product_stats(
    mut deal: FoundDeal,
    product: &KeepaProduct,
    live: bool,
    cfg: &Config,
) -> Result<FoundDeal, Reject> {
    let Some(stats) = &product.stats else {
        return Ok(deal);
    };
    let idx = deal.price_type.unwrap_or(PriceType::Amazon).keepa_index();

    // Fehlt der aktuelle Preis jetzt, ist das Angebot weg (ausverkauft o. Ä.).
    let price = stats.current(idx).ok_or(Reject::NoPrice)?;
    if !cfg.price_in_range(price) {
        return Err(Reject::PriceRange);
    }
    deal.price = Some(price);
    if let Some(avg) = stats.avg90(idx) {
        deal.reference = Some(avg);
    }
    deal.avg180 = stats.avg180(idx);
    deal.all_time_min = stats.all_time_min(idx);
    deal.is_lowest90 = stats.is_lowest90(idx);
    deal.is_all_time_low = stats.is_lowest(idx);
    deal.recompute_discount();
    deal.verified_live = live;
    if product.last_update > 0 {
        deal.seen_at = keepa::keepa_minutes_to_unix(product.last_update);
    }

    if deal.discount_pct.unwrap_or(0.0) < cfg.min_discount_pct as f64 {
        return Err(Reject::TooSmallDiscount);
    }
    if cfg.only_lowest_90 && !deal.is_lowest90 {
        return Err(Reject::NotLowest90);
    }
    Ok(deal)
}

/// Titel können vereinzelt HTML-Markup oder Entities enthalten.
pub fn clean_title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&#8211;", "–")
        .replace("&#038;", "&")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// Formatierung und Preis-Parsing
// ---------------------------------------------------------------------------

/// Cent-Betrag im deutschen Format, z. B. `1.249,99 €`.
pub fn eur(cents: i64) -> String {
    let neg = cents < 0;
    let c = cents.unsigned_abs();
    let euros = (c / 100).to_string();
    let mut grouped = String::new();
    for (i, ch) in euros.chars().enumerate() {
        if i > 0 && (euros.len() - i).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    format!("{}{},{:02} €", if neg { "-" } else { "" }, grouped, c % 100)
}

/// Euro-Betrag aus Text lesen, deutsch ("1.249,99 €", "84€") oder
/// englisch notiert ("€ 330.66", "1,234.56"). Ergebnis in Cent.
pub fn parse_euro(s: &str) -> Option<i64> {
    // Zahl ab der ersten Ziffer; Leerzeichen (auch geschützte, z. B. im
    // französischen "1 149,99 €") gelten zwischen Ziffern als Tausendertrenner.
    let chars: Vec<char> = s.chars().skip_while(|c| !c.is_ascii_digit()).collect();
    let mut num = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_digit() || *c == '.' || *c == ',' {
            num.push(*c);
        } else if matches!(c, ' ' | '\u{a0}' | '\u{202f}')
            && num.ends_with(|p: char| p.is_ascii_digit())
            && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())
            && chars[i + 1..]
                .iter()
                .take_while(|n| n.is_ascii_digit())
                .count()
                == 3
        {
            continue;
        } else {
            break;
        }
    }
    let num = num.trim_end_matches(['.', ',']);
    if num.is_empty() {
        return None;
    }
    let last_sep = num.rfind(['.', ',']);
    let (int_part, frac_part) = match last_sep {
        Some(i) => {
            let frac = &num[i + 1..];
            let has_both = num.contains('.') && num.contains(',');
            // Dezimaltrenner, wenn beide Trenner vorkommen oder 1–2 Nachkommastellen folgen.
            if has_both || frac.len() <= 2 {
                (&num[..i], frac)
            } else {
                (num, "")
            }
        }
        None => (num, ""),
    };
    let euros: i64 = int_part
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()?;
    let cents: i64 = match frac_part.len() {
        0 => 0,
        1 => frac_part.parse::<i64>().ok()? * 10,
        _ => frac_part[..2].parse().ok()?,
    };
    Some(euros * 100 + cents)
}

/// Suchbegriff für Preisvergleiche: Titel ohne Händler-/Preis-Zusätze, gekürzt.
pub fn search_query(title: &str) -> String {
    let cleaned: String = title
        .split(['|', '(', '–'])
        .next()
        .unwrap_or(title)
        .replace("[Amazon]", "")
        .replace("[DEMO]", "");
    let words: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|w| !w.starts_with('[') && !w.contains('€') && !w.contains('$'))
        .take(8)
        .collect();
    url_encode(&words.join(" "))
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Preisvergleich bei Geizhals für einen Artikeltitel.
pub fn geizhals_url(title: &str) -> String {
    format!("https://geizhals.de/?fs={}", search_query(title))
}

/// Preisvergleich bei idealo für einen Artikeltitel.
pub fn idealo_url(title: &str) -> String {
    format!(
        "https://www.idealo.de/preisvergleich/MainSearchProductCategory.html?q={}",
        search_query(title)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deal(current: i64, avg90: i64) -> KeepaDeal {
        KeepaDeal {
            asin: "B0TEST".into(),
            title: Some("Samsung 990 PRO <b>2TB</b> NVMe SSD".into()),
            current: vec![current],
            avg: vec![Some(vec![current]), None, None, Some(vec![avg90])],
            delta_percent: vec![Some(vec![30])],
            ..Default::default()
        }
    }

    #[test]
    fn accepts_big_discount() {
        let cfg = Config::default();
        let d = evaluate(&deal(14_999, 22_000), PriceType::Amazon, &cfg).unwrap();
        assert!((d.discount_pct.unwrap() - 31.8).abs() < 0.1);
        assert_eq!(d.title, "Samsung 990 PRO 2TB NVMe SSD");
        assert_eq!(d.drop_48h_pct, Some(30));
        assert_eq!(d.dedupe_key(), "B0TEST");
    }

    #[test]
    fn rejects_small_discount_and_filters() {
        let mut cfg = Config::default();
        assert_eq!(
            evaluate(&deal(20_000, 22_000), PriceType::Amazon, &cfg).unwrap_err(),
            Reject::TooSmallDiscount
        );
        assert_eq!(
            evaluate(&deal(1_000, 5_000), PriceType::Amazon, &cfg).unwrap_err(),
            Reject::PriceRange
        );
        cfg.exclude_keywords = "ssd".into();
        assert_eq!(
            evaluate(&deal(14_999, 22_000), PriceType::Amazon, &cfg).unwrap_err(),
            Reject::Keyword
        );
        cfg.exclude_keywords.clear();
        cfg.include_keywords = "grafikkarte, rtx".into();
        assert_eq!(
            evaluate(&deal(14_999, 22_000), PriceType::Amazon, &cfg).unwrap_err(),
            Reject::Keyword
        );
    }

    #[test]
    fn live_check_updates_price() {
        let cfg = Config::default();
        let d = evaluate(&deal(14_999, 22_000), PriceType::Amazon, &cfg).unwrap();
        let product = KeepaProduct {
            asin: "B0TEST".into(),
            stats: Some(keepa::KeepaStats {
                current: vec![19_999],
                avg90: vec![22_000],
                ..Default::default()
            }),
            ..Default::default()
        };
        // Preis ist inzwischen wieder gestiegen -> verwerfen
        assert_eq!(
            apply_product_stats(d, &product, true, &cfg).unwrap_err(),
            Reject::TooSmallDiscount
        );
    }

    #[test]
    fn old_stored_deals_still_load() {
        let old = r#"{"asin":"B0X","title":"T","price_type":"Amazon","price":100,"avg90":200,
            "avg180":null,"all_time_min":null,"discount_pct":50.0,"drop_48h_pct":null,
            "is_lowest90":false,"is_all_time_low":false,"verified_live":true,"image_url":null,
            "seen_at":0,"lightning_end":null,"warehouse_comment":null,"demo":false}"#;
        let d: FoundDeal = serde_json::from_str(old).unwrap();
        assert_eq!(d.reference, Some(200));
        assert_eq!(d.kind, SourceKind::Keepa);
        assert_eq!(d.dedupe_key(), "B0X");
    }

    #[test]
    fn builds_search_queries() {
        assert_eq!(
            search_query("[Amazon] ASUS TUF Gaming 750W Bronze EVO Gaming Netzteil | Prime"),
            "ASUS+TUF+Gaming+750W+Bronze+EVO+Gaming+Netzteil"
        );
        assert_eq!(
            search_query("Samsung 990 Pro für 99,99€ (statt 149€)"),
            "Samsung+990+Pro+f%C3%BCr"
        );
        assert!(geizhals_url("Samsung 990 Pro").ends_with("fs=Samsung+990+Pro"));
    }

    #[test]
    fn title_keys_match_across_portals() {
        assert_eq!(
            title_key("[Amazon] ASUS TUF Gaming 850W Gold EVO Gaming-Netzteil"),
            title_key("ASUS TUF Gaming 850W Gold EVO Gaming Netzteil")
        );
        assert_ne!(title_key("RTX 5070"), title_key("RTX 5080"));
    }

    #[test]
    fn formats_euro() {
        assert_eq!(eur(124_999), "1.249,99 €");
        assert_eq!(eur(5), "0,05 €");
        assert_eq!(eur(10_000_000), "100.000,00 €");
    }

    #[test]
    fn parses_euro() {
        assert_eq!(parse_euro("2.039,90€"), Some(203_990));
        assert_eq!(parse_euro("84€"), Some(8_400));
        assert_eq!(parse_euro("€ 330.66"), Some(33_066));
        assert_eq!(parse_euro("1,234.56 €"), Some(123_456));
        assert_eq!(parse_euro("1.249 €"), Some(124_900));
        assert_eq!(parse_euro("57,8 €"), Some(5_780));
        assert_eq!(parse_euro("für 59,99€ (statt 69€)"), Some(5_999));
        assert_eq!(parse_euro("kostenlos"), None);
        assert_eq!(parse_euro("1\u{202f}149,99\u{a0}€"), Some(114_999));
        assert_eq!(parse_euro("1 149,99 €"), Some(114_999));
        assert_eq!(parse_euro("ab 99 € bis 120 €"), Some(9_900));
        assert_eq!(
            parse_euro("81,98 USD mit 19 Prozent Einsparungen"),
            Some(8_198)
        );
    }
}

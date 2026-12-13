//! Deal-Modell und Bewertung: Ist ein Preis "deutlich günstiger als normal"?
//!
//! Maßstab ist der gewichtete 90-Tage-Durchschnittspreis desselben Preistyps.
//! Kurzfristige "Mondpreise" (UVP, künstlich erhöhte Preise kurz vor einer
//! Aktion) verfälschen diesen Wert kaum, anders als die Streichpreise auf Amazon.

use crate::config::{Config, PriceType};
use crate::keepa::{self, KeepaDeal, KeepaProduct};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoundDeal {
    pub asin: String,
    pub title: String,
    pub price_type: PriceType,
    /// Aktueller Preis in Cent.
    pub price: i64,
    /// 90-Tage-Durchschnitt in Cent.
    pub avg90: i64,
    /// 180-Tage-Durchschnitt in Cent (nur nach Live-Prüfung).
    pub avg180: Option<i64>,
    /// Allzeit-Tiefstpreis in Cent (nur nach Live-Prüfung).
    pub all_time_min: Option<i64>,
    /// Rabatt gegenüber dem 90-Tage-Durchschnitt in Prozent.
    pub discount_pct: f64,
    /// Preissturz gegenüber den letzten 48 h laut Keepa (Prozent).
    pub drop_48h_pct: Option<i64>,
    pub is_lowest90: bool,
    pub is_all_time_low: bool,
    /// Preis wurde unmittelbar vor der Meldung live bei Amazon geprüft.
    pub verified_live: bool,
    pub image_url: Option<String>,
    /// Unix-Sekunden: wann Keepa die Preisänderung erkannt hat.
    pub seen_at: i64,
    /// Unix-Sekunden: Ende eines Blitzangebots.
    pub lightning_end: Option<i64>,
    pub warehouse_comment: Option<String>,
    pub demo: bool,
}

impl FoundDeal {
    pub fn keepa_url(&self) -> String {
        format!(
            "https://keepa.com/#!product/{}-{}",
            keepa::DOMAIN_DE,
            self.asin
        )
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
}

pub fn discount_pct(price: i64, avg: i64) -> f64 {
    if avg <= 0 {
        return 0.0;
    }
    (avg - price) as f64 / avg as f64 * 100.0
}

/// Ersten Filter auf ein Keepa-Deal-Objekt anwenden.
pub fn evaluate(deal: &KeepaDeal, pt: PriceType, cfg: &Config) -> Result<FoundDeal, Reject> {
    let idx = pt.keepa_index();
    let price = deal.current_price(idx).ok_or(Reject::NoPrice)?;
    check_price_range(price, cfg)?;

    let avg90 = deal
        .avg_price(keepa::interval::DAYS_90, idx)
        .ok_or(Reject::NoAverage)?;
    let discount = discount_pct(price, avg90);
    if discount < cfg.min_discount_pct as f64 {
        return Err(Reject::TooSmallDiscount);
    }

    let title = clean_title(deal.title.as_deref().unwrap_or(&deal.asin));
    check_keywords(&title, cfg)?;

    let seen_at = keepa::keepa_minutes_to_unix(deal.last_update.max(deal.creation_date));
    Ok(FoundDeal {
        asin: deal.asin.clone(),
        title,
        price_type: pt,
        price,
        avg90,
        avg180: None,
        all_time_min: None,
        discount_pct: discount,
        drop_48h_pct: deal
            .delta_percent(keepa::interval::DAY, idx)
            .filter(|p| *p > 0),
        is_lowest90: false,
        is_all_time_low: false,
        verified_live: false,
        image_url: deal.image_url(),
        seen_at,
        lightning_end: (deal.lightning_end > 0)
            .then(|| keepa::keepa_minutes_to_unix(deal.lightning_end)),
        warehouse_comment: deal.warehouse_condition_comment.clone(),
        demo: false,
    })
}

/// Kandidaten mit frischen Produktdaten (Live-Preis + Statistik) abgleichen.
pub fn apply_product_stats(
    mut deal: FoundDeal,
    product: &KeepaProduct,
    live: bool,
    cfg: &Config,
) -> Result<FoundDeal, Reject> {
    let Some(stats) = &product.stats else {
        return Ok(deal);
    };
    let idx = deal.price_type.keepa_index();

    // Fehlt der aktuelle Preis jetzt, ist das Angebot weg (ausverkauft o. Ä.).
    let price = stats.current(idx).ok_or(Reject::NoPrice)?;
    check_price_range(price, cfg)?;
    let avg90 = stats.avg90(idx).unwrap_or(deal.avg90);

    deal.price = price;
    deal.avg90 = avg90;
    deal.avg180 = stats.avg180(idx);
    deal.all_time_min = stats.all_time_min(idx);
    deal.is_lowest90 = stats.is_lowest90(idx);
    deal.is_all_time_low = stats.is_lowest(idx);
    deal.discount_pct = discount_pct(price, avg90);
    deal.verified_live = live;
    if product.last_update > 0 {
        deal.seen_at = keepa::keepa_minutes_to_unix(product.last_update);
    }

    if deal.discount_pct < cfg.min_discount_pct as f64 {
        return Err(Reject::TooSmallDiscount);
    }
    if cfg.only_lowest_90 && !deal.is_lowest90 {
        return Err(Reject::NotLowest90);
    }
    Ok(deal)
}

fn check_price_range(price: i64, cfg: &Config) -> Result<(), Reject> {
    let eur = price as f64 / 100.0;
    if eur < cfg.min_price_eur || (cfg.max_price_eur > 0.0 && eur > cfg.max_price_eur) {
        return Err(Reject::PriceRange);
    }
    Ok(())
}

fn check_keywords(title: &str, cfg: &Config) -> Result<(), Reject> {
    let lower = title.to_lowercase();
    let include = cfg.include_words();
    if !include.is_empty() && !include.iter().any(|w| lower.contains(w.as_str())) {
        return Err(Reject::Keyword);
    }
    if cfg
        .exclude_words()
        .iter()
        .any(|w| lower.contains(w.as_str()))
    {
        return Err(Reject::Keyword);
    }
    Ok(())
}

/// Keepa-Titel können vereinzelt HTML-Markup oder Entities enthalten.
fn clean_title(s: &str) -> String {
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
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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
        assert!((d.discount_pct - 31.8).abs() < 0.1);
        assert_eq!(d.title, "Samsung 990 PRO 2TB NVMe SSD");
        assert_eq!(d.drop_48h_pct, Some(30));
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
}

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

#[cfg(test)]
mod eur_tests {
    #[test]
    fn formats() {
        assert_eq!(super::eur(124_999), "1.249,99 €");
        assert_eq!(super::eur(5), "0,05 €");
        assert_eq!(super::eur(100_000_00), "100.000,00 €");
    }
}

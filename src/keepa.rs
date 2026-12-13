//! Minimaler Client für die Keepa-API (https://keepa.com/#!discuss/t/api).
//!
//! Genutzt werden zwei Endpunkte:
//! * `POST /deal`    – "Browsing Deals": Produkte, deren Preis sich kürzlich geändert hat.
//! * `GET  /product` – Produktdaten inkl. Statistiken; mit `update=0` holt Keepa
//!   den Preis live von Amazon (kostet ggf. einen zusätzlichen Token).

use serde::{Deserialize, Serialize};
use std::time::Duration;

const BASE_URL: &str = "https://api.keepa.com";
/// Keepa-Domain-ID für amazon.de.
pub const DOMAIN_DE: u8 = 3;

/// Index der Deal-Zeitintervalle (erste Dimension von `avg`, `delta`, `deltaPercent`).
pub mod interval {
    pub const DAY: usize = 0;
    #[allow(dead_code)]
    pub const WEEK: usize = 1;
    #[allow(dead_code)]
    pub const MONTH: usize = 2;
    pub const DAYS_90: usize = 3;
}

/// Keepa-Zeit (Minuten seit 2011-01-01 UTC) in Unix-Sekunden umrechnen.
pub fn keepa_minutes_to_unix(km: i64) -> i64 {
    (km + 21_564_000) * 60
}

#[derive(Debug)]
pub enum KeepaError {
    /// Nicht genug Tokens; Keepa füllt in `refill_in_ms` wieder auf.
    NotEnoughTokens {
        refill_in_ms: u64,
    },
    /// API-Key ungültig oder Abo abgelaufen.
    Unauthorized(String),
    Http(u16, String),
    Network(String),
    Parse(String),
}

impl std::fmt::Display for KeepaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeepaError::NotEnoughTokens { refill_in_ms } => write!(
                f,
                "Keine Keepa-Tokens mehr (Nachschub in {} s)",
                refill_in_ms / 1000
            ),
            KeepaError::Unauthorized(m) => write!(f, "Keepa: Zugriff verweigert ({m})"),
            KeepaError::Http(code, m) => write!(f, "Keepa HTTP {code}: {m}"),
            KeepaError::Network(m) => write!(f, "Netzwerkfehler: {m}"),
            KeepaError::Parse(m) => write!(f, "Antwort nicht lesbar: {m}"),
        }
    }
}

impl std::error::Error for KeepaError {}

/// Token-Stand nach einer Anfrage.
#[derive(Debug, Clone, Copy, Default)]
pub struct TokenStatus {
    pub tokens_left: i64,
    pub refill_in_ms: u64,
    pub refill_rate: i64,
}

// ---------------------------------------------------------------------------
// Anfrage- und Antwortstrukturen
// ---------------------------------------------------------------------------

/// Query für den Deal-Endpunkt (Feldnamen wie in der Keepa-API).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DealQuery {
    pub page: u32,
    pub domain_id: u8,
    /// Genau ein Preistyp pro Anfrage (Keepa-Einschränkung).
    pub price_types: [usize; 1],
    /// 0 = Tag, 1 = Woche, 2 = Monat, 3 = 90 Tage.
    pub date_range: u8,
    /// [min, max] Prozent Preisänderung (Minimum 10).
    pub delta_percent_range: [i64; 2],
    /// [min, max] aktueller Preis in Cent.
    pub current_range: [i64; 2],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include_categories: Vec<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude_categories: Vec<u64>,
    pub is_range_enabled: bool,
    pub is_filter_enabled: bool,
    pub is_lowest: bool,
    pub is_lowest90: bool,
    pub filter_erotic: bool,
    pub single_variation: bool,
    pub has_reviews: bool,
    /// 0..50 (45 = 4,5 Sterne), -1 = aus.
    pub min_rating: i32,
    /// 1 = neueste zuerst, 4 = höchster Prozent-Rabatt zuerst.
    pub sort_type: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_search: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawResponse {
    #[serde(default)]
    tokens_left: i64,
    #[serde(default)]
    refill_in: u64,
    #[serde(default)]
    refill_rate: i64,
    #[serde(default)]
    deals: Option<DealList>,
    #[serde(default)]
    products: Option<Vec<KeepaProduct>>,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DealList {
    #[serde(default)]
    pub dr: Vec<KeepaDeal>,
}

/// Ein Deal-Objekt aus der Keepa-Antwort.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeepaDeal {
    pub asin: String,
    pub title: Option<String>,
    /// [Intervall][Preistyp], Werte in Cent.
    pub avg: Vec<Option<Vec<i64>>>,
    /// [Intervall][Preistyp], Prozent.
    pub delta_percent: Vec<Option<Vec<i64>>>,
    /// [Preistyp], Cent; -1 = nicht verfügbar.
    pub current: Vec<i64>,
    /// Bildname als ASCII-Codes.
    pub image: Option<Vec<u8>>,
    pub categories: Option<Vec<u64>>,
    pub root_cat: u64,
    pub creation_date: i64,
    pub last_update: i64,
    pub lightning_end: i64,
    pub min_rating: i64,
    pub warehouse_condition_comment: Option<String>,
}

impl KeepaDeal {
    pub fn current_price(&self, pt: usize) -> Option<i64> {
        self.current.get(pt).copied().filter(|p| *p > 0)
    }

    pub fn avg_price(&self, iv: usize, pt: usize) -> Option<i64> {
        self.avg
            .get(iv)?
            .as_ref()?
            .get(pt)
            .copied()
            .filter(|p| *p > 0)
    }

    pub fn delta_percent(&self, iv: usize, pt: usize) -> Option<i64> {
        self.delta_percent.get(iv)?.as_ref()?.get(pt).copied()
    }

    pub fn image_url(&self) -> Option<String> {
        let bytes = self.image.as_ref()?;
        let name = String::from_utf8(bytes.clone()).ok()?;
        (!name.is_empty()).then(|| format!("https://m.media-amazon.com/images/I/{name}"))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeepaProduct {
    pub asin: String,
    pub title: Option<String>,
    pub last_update: i64,
    pub stats: Option<KeepaStats>,
}

/// Auszug aus dem Keepa-`Stats`-Objekt (alle Arrays nach Preistyp indiziert).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KeepaStats {
    pub current: Vec<i64>,
    pub avg30: Vec<i64>,
    pub avg90: Vec<i64>,
    pub avg180: Vec<i64>,
    /// Allzeit-Tiefstpreis: [Zeit, Preis] oder null.
    pub min: Vec<Option<Vec<i64>>>,
    pub is_lowest: Vec<bool>,
    pub is_lowest90: Vec<bool>,
}

impl KeepaStats {
    fn pick(v: &[i64], pt: usize) -> Option<i64> {
        v.get(pt).copied().filter(|p| *p > 0)
    }
    pub fn current(&self, pt: usize) -> Option<i64> {
        Self::pick(&self.current, pt)
    }
    pub fn avg90(&self, pt: usize) -> Option<i64> {
        Self::pick(&self.avg90, pt)
    }
    pub fn avg180(&self, pt: usize) -> Option<i64> {
        Self::pick(&self.avg180, pt)
    }
    pub fn all_time_min(&self, pt: usize) -> Option<i64> {
        self.min
            .get(pt)?
            .as_ref()?
            .get(1)
            .copied()
            .filter(|p| *p > 0)
    }
    pub fn is_lowest(&self, pt: usize) -> bool {
        self.is_lowest.get(pt).copied().unwrap_or(false)
    }
    pub fn is_lowest90(&self, pt: usize) -> bool {
        self.is_lowest90.get(pt).copied().unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct KeepaClient {
    agent: ureq::Agent,
    key: String,
}

impl KeepaClient {
    pub fn new(key: impl Into<String>) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("DealApp/0.1")
            .build()
            .into();
        Self {
            agent,
            key: key.into(),
        }
    }

    /// Eine Seite Deals abrufen (max. 150 Einträge, ca. 5 Tokens).
    pub fn deals(&self, query: &DealQuery) -> Result<(Vec<KeepaDeal>, TokenStatus), KeepaError> {
        let resp = self
            .agent
            .post(format!("{BASE_URL}/deal"))
            .query("key", &self.key)
            .send_json(query)
            .map_err(|e| KeepaError::Network(e.to_string()))?;
        let raw = Self::read(resp)?;
        let status = Self::status(&raw);
        Ok((raw.deals.unwrap_or_default().dr, status))
    }

    /// Produktdaten mit 90/180-Tage-Statistik für bis zu 100 ASINs.
    /// `live = true` erzwingt einen frischen Abruf bei Amazon (`update=0`).
    pub fn products(
        &self,
        asins: &[String],
        live: bool,
    ) -> Result<(Vec<KeepaProduct>, TokenStatus), KeepaError> {
        let resp = self
            .agent
            .get(format!("{BASE_URL}/product"))
            .query("key", &self.key)
            .query("domain", DOMAIN_DE.to_string())
            .query("asin", asins.join(","))
            .query("stats", "180")
            .query("history", "0")
            .query("update", if live { "0" } else { "1" })
            .call()
            .map_err(|e| KeepaError::Network(e.to_string()))?;
        let raw = Self::read(resp)?;
        let status = Self::status(&raw);
        Ok((raw.products.unwrap_or_default(), status))
    }

    /// Nur den Token-Stand abfragen (kostet keine Tokens).
    pub fn token_status(&self) -> Result<TokenStatus, KeepaError> {
        let resp = self
            .agent
            .get(format!("{BASE_URL}/token"))
            .query("key", &self.key)
            .call()
            .map_err(|e| KeepaError::Network(e.to_string()))?;
        Ok(Self::status(&Self::read(resp)?))
    }

    fn read(mut resp: ureq::http::Response<ureq::Body>) -> Result<RawResponse, KeepaError> {
        let code = resp.status().as_u16();
        let text = resp
            .body_mut()
            .with_config()
            .limit(50 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| KeepaError::Network(e.to_string()))?;
        let parsed: Result<RawResponse, _> = serde_json::from_str(&text);
        match code {
            200 => {
                let raw = parsed.map_err(|e| KeepaError::Parse(e.to_string()))?;
                if let Some(err) = &raw.error {
                    return Err(KeepaError::Http(code, err.to_string()));
                }
                Ok(raw)
            }
            429 => Err(KeepaError::NotEnoughTokens {
                refill_in_ms: parsed.map(|r| r.refill_in).unwrap_or(60_000),
            }),
            401..=403 => Err(KeepaError::Unauthorized(short(&text))),
            _ => Err(KeepaError::Http(code, short(&text))),
        }
    }

    fn status(raw: &RawResponse) -> TokenStatus {
        TokenStatus {
            tokens_left: raw.tokens_left,
            refill_in_ms: raw.refill_in,
            refill_rate: raw.refill_rate,
        }
    }
}

fn short(s: &str) -> String {
    s.chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_deal_response() {
        let json = r#"{
            "timestamp": 1, "tokensLeft": 95, "refillIn": 1000, "refillRate": 20, "tokensConsumed": 5,
            "deals": { "dr": [ {
                "asin": "B0TEST1234",
                "title": "Test SSD 2TB",
                "avg": [[100,10000], [100,11000], null, [100,12000]],
                "deltaPercent": [[0,25], [0,30], [0,0], [0,40]],
                "current": [-1, 7999],
                "image": [54,49,107,51,76,46,106,112,103],
                "rootCat": 340843031,
                "creationDate": 7000000,
                "lastUpdate": 7000010
            } ] }
        }"#;
        let raw: RawResponse = serde_json::from_str(json).unwrap();
        let deal = &raw.deals.unwrap().dr[0];
        assert_eq!(deal.current_price(1), Some(7999));
        assert_eq!(deal.current_price(0), None);
        assert_eq!(deal.avg_price(interval::DAYS_90, 1), Some(12000));
        assert_eq!(deal.avg_price(2, 1), None);
        assert_eq!(deal.delta_percent(interval::DAY, 1), Some(25));
        assert_eq!(
            deal.image_url().as_deref(),
            Some("https://m.media-amazon.com/images/I/61k3L.jpg")
        );
        assert_eq!(raw.tokens_left, 95);
    }

    #[test]
    fn keepa_time() {
        // Keepa-Minute 0 = 2011-01-01T00:00:00Z
        assert_eq!(keepa_minutes_to_unix(0), 1_293_840_000);
    }

    #[test]
    fn serializes_query_with_keepa_names() {
        let q = DealQuery {
            page: 0,
            domain_id: DOMAIN_DE,
            price_types: [0],
            date_range: 0,
            delta_percent_range: [20, 100],
            current_range: [2000, 300000],
            include_categories: vec![340843031],
            exclude_categories: vec![],
            is_range_enabled: true,
            is_filter_enabled: false,
            is_lowest: false,
            is_lowest90: false,
            filter_erotic: true,
            single_variation: true,
            has_reviews: false,
            min_rating: -1,
            sort_type: 1,
            title_search: None,
        };
        let v = serde_json::to_value(&q).unwrap();
        assert_eq!(v["domainId"], 3);
        assert_eq!(v["priceTypes"][0], 0);
        assert_eq!(v["deltaPercentRange"][0], 20);
        assert_eq!(v["isLowest90"], false);
        assert!(v.get("excludeCategories").is_none());
    }
}

//! SQLite-Speicher für gefundene Deals (Verlauf + Duplikat-Erkennung).

use crate::config::PriceType;
use crate::deals::FoundDeal;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS deals (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                asin        TEXT    NOT NULL,
                price_type  TEXT    NOT NULL,
                price       INTEGER NOT NULL,
                found_at    INTEGER NOT NULL,
                data        TEXT    NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_deals_asin ON deals(asin, price_type, found_at);",
        )?;
        Ok(Self { conn })
    }

    pub fn insert(&self, deal: &FoundDeal, found_at: i64) -> rusqlite::Result<()> {
        let data = serde_json::to_string(deal).unwrap_or_default();
        self.conn.execute(
            "INSERT INTO deals (asin, price_type, price, found_at, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![deal.asin, pt_key(deal.price_type), deal.price, found_at, data],
        )?;
        Ok(())
    }

    /// Niedrigster gemeldeter Preis für diesen Artikel seit `since` (Unix-Sekunden).
    pub fn lowest_reported_since(
        &self,
        asin: &str,
        pt: PriceType,
        since: i64,
    ) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT MIN(price) FROM deals WHERE asin = ?1 AND price_type = ?2 AND found_at >= ?3",
                params![asin, pt_key(pt), since],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Die neuesten Deals, jeweils mit Fundzeitpunkt.
    pub fn recent(&self, limit: usize) -> rusqlite::Result<Vec<(i64, FoundDeal)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT found_at, data FROM deals ORDER BY found_at DESC, id DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok(rows
            .filter_map(Result::ok)
            .filter_map(|(t, json)| serde_json::from_str(&json).ok().map(|d| (t, d)))
            .collect())
    }

    pub fn clear(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM deals", [])?;
        Ok(())
    }
}

fn pt_key(pt: PriceType) -> &'static str {
    match pt {
        PriceType::Amazon => "amazon",
        PriceType::New => "new",
        PriceType::Warehouse => "warehouse",
        PriceType::BuyBox => "buybox",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(price: i64) -> FoundDeal {
        FoundDeal {
            asin: "B0TEST".into(),
            title: "Test".into(),
            price_type: PriceType::Amazon,
            price,
            avg90: 20_000,
            avg180: None,
            all_time_min: None,
            discount_pct: 25.0,
            drop_48h_pct: None,
            is_lowest90: false,
            is_all_time_low: false,
            verified_live: false,
            image_url: None,
            seen_at: 0,
            lightning_end: None,
            warehouse_comment: None,
            demo: false,
        }
    }

    #[test]
    fn dedupe_lookup() {
        let s = Store::in_memory().unwrap();
        assert_eq!(
            s.lowest_reported_since("B0TEST", PriceType::Amazon, 0)
                .unwrap(),
            None
        );
        s.insert(&sample(15_000), 100).unwrap();
        s.insert(&sample(14_000), 200).unwrap();
        assert_eq!(
            s.lowest_reported_since("B0TEST", PriceType::Amazon, 0)
                .unwrap(),
            Some(14_000)
        );
        assert_eq!(
            s.lowest_reported_since("B0TEST", PriceType::Amazon, 150)
                .unwrap(),
            Some(14_000)
        );
        assert_eq!(
            s.lowest_reported_since("B0TEST", PriceType::Amazon, 300)
                .unwrap(),
            None
        );
        assert_eq!(
            s.lowest_reported_since("B0TEST", PriceType::New, 0)
                .unwrap(),
            None
        );
        assert_eq!(s.recent(10).unwrap().len(), 2);
    }
}

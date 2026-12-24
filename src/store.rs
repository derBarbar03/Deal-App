//! SQLite-Speicher: gemeldete Deals (Verlauf + Duplikat-Erkennung),
//! Merkliste und selbst gemessener Preisverlauf.

use crate::deals::{FoundDeal, SourceKind};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// Ein gespeicherter (gemeldeter) Deal.
#[derive(Debug, Clone)]
pub struct StoredDeal {
    pub id: i64,
    /// Unix-Sekunden der Meldung.
    pub found_at: i64,
    /// Als gelesen markiert.
    pub read: bool,
    /// Aus dem Titel erkannte Kategorie.
    pub category: crate::category::Category,
    pub deal: FoundDeal,
}

impl StoredDeal {
    pub fn new(id: i64, found_at: i64, read: bool, deal: FoundDeal) -> Self {
        Self {
            id,
            found_at,
            read,
            category: crate::category::classify(&deal.title),
            deal,
        }
    }
}

/// Ein Artikel der Merkliste inkl. Statistik aus den eigenen Messungen.
#[derive(Debug, Clone, Default)]
pub struct WatchItem {
    pub asin: String,
    pub title: Option<String>,
    pub image: Option<String>,
    /// Wunschpreis in Cent.
    pub target: Option<i64>,
    pub last_checked: Option<i64>,
    pub last_price: Option<i64>,
    pub last_error: Option<String>,
    pub seller: Option<String>,
    pub stats: PriceStats,
}

/// Statistik über die eigenen Messungen der letzten 90 Tage.
#[derive(Debug, Clone, Copy, Default)]
pub struct PriceStats {
    pub samples: u32,
    pub avg: Option<i64>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// Zeitspanne der Messungen in Sekunden.
    pub span_secs: i64,
}

pub struct Store {
    conn: Connection,
}

const STATS_WINDOW_SECS: i64 = 90 * 24 * 3600;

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
        // Spalte `asin` enthält den Duplikat-Schlüssel (ASIN oder Feed-GUID),
        // `price_type` die Gruppe (Preistyp, "feed" oder "watch").
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS deals (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                asin        TEXT    NOT NULL,
                price_type  TEXT    NOT NULL,
                price       INTEGER NOT NULL,
                found_at    INTEGER NOT NULL,
                data        TEXT    NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_deals_asin ON deals(asin, price_type, found_at);
            CREATE TABLE IF NOT EXISTS deal_asins (
                asin     TEXT    NOT NULL,
                price    INTEGER NOT NULL,
                found_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_deal_asins ON deal_asins(asin, found_at);
            CREATE TABLE IF NOT EXISTS watch (
                asin         TEXT PRIMARY KEY,
                title        TEXT,
                image        TEXT,
                target       INTEGER,
                added_at     INTEGER NOT NULL,
                last_checked INTEGER,
                last_price   INTEGER,
                last_error   TEXT,
                seller       TEXT
            );
            CREATE TABLE IF NOT EXISTS price_history (
                asin  TEXT    NOT NULL,
                ts    INTEGER NOT NULL,
                price INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_history ON price_history(asin, ts);",
        )?;
        // Spalte "read" (gelesen) nachrüsten, falls die Datenbank älter ist.
        let has_read: bool = conn
            .prepare("SELECT 1 FROM pragma_table_info('deals') WHERE name = 'read'")?
            .exists([])?;
        if !has_read {
            conn.execute_batch("ALTER TABLE deals ADD COLUMN read INTEGER NOT NULL DEFAULT 0;")?;
        }
        Ok(Self { conn })
    }

    // -----------------------------------------------------------------------
    // Gemeldete Deals
    // -----------------------------------------------------------------------

    /// Speichert einen gemeldeten Deal und gibt seine ID zurück.
    pub fn insert(&self, deal: &FoundDeal, found_at: i64) -> rusqlite::Result<i64> {
        let data = serde_json::to_string(deal).unwrap_or_default();
        let price = deal.price.unwrap_or(-1);
        self.conn.execute(
            "INSERT INTO deals (asin, price_type, price, found_at, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![deal.dedupe_key(), group_of(deal), price, found_at, data],
        )?;
        let id = self.conn.last_insert_rowid();
        if !deal.asin.is_empty() && price > 0 {
            self.conn.execute(
                "INSERT INTO deal_asins (asin, price, found_at) VALUES (?1, ?2, ?3)",
                params![deal.asin, price, found_at],
            )?;
        }
        Ok(id)
    }

    /// Deals als gelesen bzw. ungelesen markieren.
    pub fn set_read(&self, ids: &[i64], read: bool) -> rusqlite::Result<()> {
        let mut stmt = self
            .conn
            .prepare("UPDATE deals SET read = ?2 WHERE id = ?1")?;
        for id in ids {
            stmt.execute(params![id, read as i64])?;
        }
        Ok(())
    }

    /// Niedrigster gemeldeter Preis für diesen Schlüssel/diese Gruppe seit `since`.
    pub fn lowest_reported_since(
        &self,
        deal: &FoundDeal,
        since: i64,
    ) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT MIN(price) FROM deals WHERE asin = ?1 AND price_type = ?2 AND found_at >= ?3",
                params![deal.dedupe_key(), group_of(deal), since],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Alte Einträge löschen: Deals und Meldungen nach 180 Tagen, Preisverlauf der Merkliste nach einem Jahr.
    /// Die Liste zeigt höchstens die neuesten 500, die Doppelt-Prüfung schaut nur Stunden bis Tage zurück.
    /// Gibt die Zahl der gelöschten Zeilen zurück.
    pub fn aufraeumen(&self, now: i64) -> rusqlite::Result<usize> {
        const TAG: i64 = 86_400;
        let deals_vor = now - 180 * TAG;
        let mut n = self.conn.execute("DELETE FROM deals WHERE found_at < ?1", params![deals_vor])?;
        n += self.conn.execute("DELETE FROM deal_asins WHERE found_at < ?1", params![deals_vor])?;
        n += self.conn.execute("DELETE FROM price_history WHERE ts < ?1", params![now - 365 * TAG])?;
        Ok(n)
    }

    /// Wurde dieser Schlüssel jemals gemeldet? (für Feed-Beiträge)
    pub fn key_known(&self, key: &str) -> rusqlite::Result<bool> {
        self.conn
            .query_row(
                "SELECT 1 FROM deals WHERE asin = ?1 LIMIT 1",
                params![key],
                |_| Ok(()),
            )
            .optional()
            .map(|r| r.is_some())
    }

    /// Niedrigster gemeldeter Preis einer ASIN seit `since`, quellenübergreifend.
    pub fn lowest_asin_reported_since(
        &self,
        asin: &str,
        since: i64,
    ) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row(
                "SELECT MIN(price) FROM deal_asins WHERE asin = ?1 AND found_at >= ?2",
                params![asin, since],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Die neuesten Deals.
    pub fn recent(&self, limit: usize) -> rusqlite::Result<Vec<StoredDeal>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, found_at, read, data FROM deals ORDER BY found_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)? != 0,
                r.get::<_, String>(3)?,
            ))
        })?;
        Ok(rows
            .filter_map(Result::ok)
            .filter_map(|(id, found_at, read, json)| {
                serde_json::from_str(&json)
                    .ok()
                    .map(|deal| StoredDeal::new(id, found_at, read, deal))
            })
            .collect())
    }

    pub fn clear(&self) -> rusqlite::Result<()> {
        self.conn
            .execute_batch("DELETE FROM deals; DELETE FROM deal_asins;")
    }

    // -----------------------------------------------------------------------
    // Merkliste
    // -----------------------------------------------------------------------

    /// Artikel hinzufügen; `false`, falls schon vorhanden.
    pub fn add_watch(
        &self,
        asin: &str,
        target: Option<i64>,
        title: Option<&str>,
        now: i64,
    ) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO watch (asin, target, title, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![asin, target, title, now],
        )?;
        Ok(n > 0)
    }

    /// Anzahl der Artikel auf der Merkliste
    pub fn watch_count(&self) -> rusqlite::Result<usize> {
        self.conn.query_row("SELECT COUNT(*) FROM watch", [], |r| r.get::<_, i64>(0)).map(|n| n as usize)
    }

    pub fn remove_watch(&self, asin: &str) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM watch WHERE asin = ?1", params![asin])?;
        self.conn
            .execute("DELETE FROM price_history WHERE asin = ?1", params![asin])?;
        Ok(())
    }

    pub fn set_target(&self, asin: &str, target: Option<i64>) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE watch SET target = ?2 WHERE asin = ?1",
            params![asin, target],
        )?;
        Ok(())
    }

    /// Erzwingt eine baldige Prüfung.
    pub fn mark_due(&self, asin: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE watch SET last_checked = NULL WHERE asin = ?1",
            params![asin],
        )?;
        Ok(())
    }

    /// Der am längsten nicht geprüfte Artikel, falls er fällig ist.
    pub fn next_due(&self, now: i64, interval_secs: i64) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT asin FROM watch
                 WHERE last_checked IS NULL OR last_checked <= ?1
                 ORDER BY COALESCE(last_checked, 0) ASC LIMIT 1",
                params![now - interval_secs],
                |r| r.get(0),
            )
            .optional()
    }

    /// Ergebnis einer Prüfung speichern. `price = None` → kein Angebot.
    #[allow(clippy::too_many_arguments)]
    pub fn record_check(
        &self,
        asin: &str,
        now: i64,
        title: Option<&str>,
        image: Option<&str>,
        seller: Option<&str>,
        price: Option<i64>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE watch SET last_checked = ?2, last_price = ?3, last_error = NULL,
                title = COALESCE(?4, title), image = COALESCE(?5, image), seller = ?6
             WHERE asin = ?1",
            params![asin, now, price, title, image, seller],
        )?;
        if let Some(p) = price {
            self.conn.execute(
                "INSERT INTO price_history (asin, ts, price) VALUES (?1, ?2, ?3)",
                params![asin, now, p],
            )?;
        }
        Ok(())
    }

    pub fn record_error(&self, asin: &str, now: i64, error: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE watch SET last_checked = ?2, last_error = ?3 WHERE asin = ?1",
            params![asin, now, error],
        )?;
        Ok(())
    }

    /// Statistik über die Messungen vor `before` (die aktuelle Messung ausgenommen).
    pub fn stats(&self, asin: &str, now: i64, before: i64) -> rusqlite::Result<PriceStats> {
        self.conn.query_row(
            "SELECT COUNT(*), AVG(price), MIN(price), MAX(price), MAX(ts) - MIN(ts)
             FROM price_history WHERE asin = ?1 AND ts >= ?2 AND ts < ?3",
            params![asin, now - STATS_WINDOW_SECS, before],
            |r| {
                Ok(PriceStats {
                    samples: r.get::<_, i64>(0)? as u32,
                    avg: r.get::<_, Option<f64>>(1)?.map(|a| a.round() as i64),
                    min: r.get(2)?,
                    max: r.get(3)?,
                    span_secs: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                })
            },
        )
    }

    pub fn watchlist(&self, now: i64) -> rusqlite::Result<Vec<WatchItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT asin, title, image, target, last_checked, last_price, last_error, seller
             FROM watch ORDER BY added_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(WatchItem {
                asin: r.get(0)?,
                title: r.get(1)?,
                image: r.get(2)?,
                target: r.get(3)?,
                last_checked: r.get(4)?,
                last_price: r.get(5)?,
                last_error: r.get(6)?,
                seller: r.get(7)?,
                stats: PriceStats::default(),
            })
        })?;
        let mut items: Vec<WatchItem> = rows.filter_map(Result::ok).collect();
        for it in &mut items {
            it.stats = self.stats(&it.asin, now, i64::MAX)?;
        }
        Ok(items)
    }

    /// Preisverlauf (Zeit, Preis) der letzten 90 Tage für Diagramme.
    pub fn history(&self, asin: &str, now: i64) -> rusqlite::Result<Vec<(i64, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT ts, price FROM price_history WHERE asin = ?1 AND ts >= ?2 ORDER BY ts",
        )?;
        let rows = stmt.query_map(params![asin, now - STATS_WINDOW_SECS], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}

fn group_of(deal: &FoundDeal) -> String {
    match deal.kind {
        SourceKind::Feed => "feed".into(),
        SourceKind::Watchlist => "watch".into(),
        SourceKind::EuPrice => "eu".into(),
        SourceKind::Keepa => match deal.price_type {
            Some(crate::config::PriceType::New) => "new",
            Some(crate::config::PriceType::Warehouse) => "warehouse",
            Some(crate::config::PriceType::BuyBox) => "buybox",
            _ => "amazon",
        }
        .into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn aufraeumen_loescht_nur_altes() {
        let s = Store::in_memory().unwrap();
        let now = 400 * 86_400;
        s.insert(&sample(1), now - 200 * 86_400).unwrap();
        s.insert(&sample(2), now - 10 * 86_400).unwrap();
        let n = s.aufraeumen(now).unwrap();
        assert!(n >= 1, "alter Deal gelöscht");
        assert_eq!(s.recent(10).unwrap().len(), 1, "neuer Deal bleibt");
    }

    use super::*;

    fn sample(price: i64) -> FoundDeal {
        let mut d = FoundDeal::new(SourceKind::Keepa, "Keepa", "B0TEST");
        d.asin = "B0TEST".into();
        d.price = Some(price);
        d
    }

    #[test]
    fn dedupe_lookup() {
        let s = Store::in_memory().unwrap();
        assert_eq!(s.lowest_reported_since(&sample(1), 0).unwrap(), None);
        s.insert(&sample(15_000), 100).unwrap();
        s.insert(&sample(14_000), 200).unwrap();
        assert_eq!(
            s.lowest_reported_since(&sample(1), 0).unwrap(),
            Some(14_000)
        );
        assert_eq!(s.lowest_reported_since(&sample(1), 300).unwrap(), None);
        assert_eq!(
            s.lowest_asin_reported_since("B0TEST", 0).unwrap(),
            Some(14_000)
        );
        assert!(s.key_known("B0TEST").unwrap());
        assert!(!s.key_known("feed:x").unwrap());
        let recent = s.recent(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert!(recent.iter().all(|d| !d.read));
        s.set_read(&[recent[0].id], true).unwrap();
        let recent = s.recent(10).unwrap();
        assert!(recent[0].read && !recent[1].read);
    }

    #[test]
    fn watchlist_and_stats() {
        let s = Store::in_memory().unwrap();
        assert!(s.add_watch("B0A", Some(10_000), None, 0).unwrap());
        assert!(!s.add_watch("B0A", None, None, 0).unwrap());
        let now = 1_000_000;
        assert_eq!(s.next_due(now, 3600).unwrap().as_deref(), Some("B0A"));
        s.record_check(
            "B0A",
            now,
            Some("Titel"),
            None,
            Some("Amazon"),
            Some(12_000),
        )
        .unwrap();
        s.record_check("B0A", now + 3600, None, None, None, Some(14_000))
            .unwrap();
        assert_eq!(s.next_due(now + 3600, 3600).unwrap(), None);
        assert_eq!(
            s.next_due(now + 7200, 3600).unwrap().as_deref(),
            Some("B0A")
        );

        let st = s.stats("B0A", now + 3600, now + 3600).unwrap();
        assert_eq!(st.samples, 1);
        assert_eq!(st.avg, Some(12_000));
        let items = s.watchlist(now + 3600).unwrap();
        assert_eq!(items[0].title.as_deref(), Some("Titel"));
        assert_eq!(items[0].stats.samples, 2);
        assert_eq!(items[0].stats.avg, Some(13_000));
        assert_eq!(items[0].stats.span_secs, 3600);
        assert_eq!(s.history("B0A", now + 3600).unwrap().len(), 2);
        s.remove_watch("B0A").unwrap();
        assert!(s.watchlist(now).unwrap().is_empty());
    }
}

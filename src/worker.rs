//! Hintergrund-Thread: fragt regelmäßig Keepa ab, filtert, prüft live nach,
//! speichert und benachrichtigt. Kommuniziert mit der UI über Kanäle.

use crate::config::Config;
use crate::deals::{self, FoundDeal, Reject};
use crate::keepa::{DOMAIN_DE, DealQuery, KeepaClient, KeepaDeal, KeepaError, TokenStatus};
use crate::store::Store;
use crate::{demo, notifier};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Max. Anzahl einzelner Toasts pro Abfrage; der Rest wird zusammengefasst.
const MAX_SINGLE_TOASTS: usize = 3;
/// Zeitraum, in dem ein Artikel nicht erneut gemeldet wird (außer bei weiterem Preissturz).
const DEDUPE_WINDOW_SECS: i64 = 24 * 3600;

pub enum Command {
    UpdateConfig(Config),
    PollNow,
    ClearHistory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

pub enum Event {
    /// Gespeicherte Deals beim Start.
    History(Vec<(i64, FoundDeal)>),
    /// Neu gefundene Deals (Fundzeitpunkt, Deal).
    NewDeals(Vec<(i64, FoundDeal)>),
    Tokens(TokenStatus),
    Polling(bool),
    NextPoll(Instant),
    Log(Level, String),
}

pub struct WorkerHandle {
    pub tx: Sender<Command>,
    pub rx: Receiver<Event>,
}

pub fn spawn(cfg: Config, db_path: PathBuf, ctx: eframe::egui::Context) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("deal-worker".into())
        .spawn(move || {
            let emitter = Emitter { tx: ev_tx, ctx };
            match Store::open(&db_path) {
                Ok(store) => Worker::new(cfg, store, emitter).run(cmd_rx),
                Err(e) => emitter.log(Level::Error, format!("Datenbank nicht nutzbar: {e}")),
            }
        })
        .expect("Worker-Thread konnte nicht gestartet werden");
    WorkerHandle {
        tx: cmd_tx,
        rx: ev_rx,
    }
}

struct Emitter {
    tx: Sender<Event>,
    ctx: eframe::egui::Context,
}

impl Emitter {
    fn send(&self, ev: Event) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }
    fn log(&self, level: Level, msg: impl Into<String>) {
        self.send(Event::Log(level, msg.into()));
    }
}

struct Worker {
    cfg: Config,
    store: Store,
    out: Emitter,
    client: Option<KeepaClient>,
    tokens: Option<TokenStatus>,
}

impl Worker {
    fn new(cfg: Config, store: Store, out: Emitter) -> Self {
        Self {
            cfg,
            store,
            out,
            client: None,
            tokens: None,
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        match self.store.recent(300) {
            Ok(h) => self.out.send(Event::History(h)),
            Err(e) => self
                .out
                .log(Level::Error, format!("Verlauf nicht lesbar: {e}")),
        }
        self.rebuild_client();
        self.refresh_tokens();

        let mut next = Instant::now() + Duration::from_secs(2);
        self.out.send(Event::NextPoll(next));
        loop {
            let wait = next.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(Command::UpdateConfig(c)) => {
                    let key_changed = c.keepa_api_key != self.cfg.keepa_api_key;
                    let mode_changed = c.demo_mode != self.cfg.demo_mode;
                    self.cfg = c;
                    if key_changed {
                        self.rebuild_client();
                        self.refresh_tokens();
                    }
                    if key_changed || mode_changed {
                        next = Instant::now();
                    }
                }
                Ok(Command::PollNow) => next = Instant::now(),
                Ok(Command::ClearHistory) => match self.store.clear() {
                    Ok(()) => self.out.log(Level::Info, "Verlauf gelöscht"),
                    Err(e) => self
                        .out
                        .log(Level::Error, format!("Löschen fehlgeschlagen: {e}")),
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= next {
                self.out.send(Event::Polling(true));
                let delay = self.poll();
                self.out.send(Event::Polling(false));
                next = Instant::now() + delay;
                self.out.send(Event::NextPoll(next));
            }
        }
    }

    fn rebuild_client(&mut self) {
        let key = self.cfg.keepa_api_key.trim();
        self.client = (!key.is_empty()).then(|| KeepaClient::new(key));
        self.tokens = None;
    }

    fn refresh_tokens(&mut self) {
        if self.cfg.demo_mode {
            return;
        }
        if let Some(client) = &self.client {
            match client.token_status() {
                Ok(t) => self.set_tokens(t),
                Err(e) => self.out.log(Level::Error, e.to_string()),
            }
        }
    }

    fn set_tokens(&mut self, t: TokenStatus) {
        self.tokens = Some(t);
        self.out.send(Event::Tokens(t));
    }

    /// Ein Abfragedurchlauf. Gibt die Wartezeit bis zum nächsten zurück.
    fn poll(&mut self) -> Duration {
        let interval = Duration::from_secs(self.cfg.poll_interval_secs.max(30));
        if self.cfg.price_types.is_empty() {
            self.out.log(Level::Warn, "Kein Preistyp ausgewählt");
            return interval;
        }
        if !self.cfg.demo_mode && self.client.is_none() {
            self.out.log(
                Level::Warn,
                "Kein Keepa-API-Key hinterlegt – Einstellungen öffnen oder Demo-Modus aktivieren",
            );
            return interval;
        }

        let mut candidates: Vec<FoundDeal> = Vec::new();
        let mut rejects: HashMap<Reject, usize> = HashMap::new();
        let mut raw_total = 0;

        for pt in self.cfg.price_types.clone() {
            let raw = if self.cfg.demo_mode {
                demo::generate(pt.keepa_index())
            } else {
                match self.fetch_deals(pt.keepa_index()) {
                    Ok(d) => d,
                    Err(KeepaError::NotEnoughTokens { refill_in_ms }) => {
                        self.out.log(
                            Level::Warn,
                            format!("Keepa-Tokens aufgebraucht, warte {} s", refill_in_ms / 1000),
                        );
                        return Duration::from_millis(refill_in_ms.max(10_000)).max(interval);
                    }
                    Err(e) => {
                        self.out.log(Level::Error, e.to_string());
                        return interval;
                    }
                }
            };
            raw_total += raw.len();
            for d in &raw {
                match deals::evaluate(d, pt, &self.cfg) {
                    Ok(mut fd) => {
                        fd.demo = self.cfg.demo_mode;
                        if self.is_new(&fd) {
                            candidates.push(fd);
                        }
                    }
                    Err(r) => *rejects.entry(r).or_default() += 1,
                }
            }
        }

        if !self.cfg.demo_mode && !candidates.is_empty() {
            candidates = self.verify(candidates, &mut rejects);
            // Nach der Prüfung kann sich der Preis geändert haben -> erneut auf Duplikate prüfen.
            candidates.retain(|d| self.is_new(d));
        }

        candidates.sort_by(|a, b| b.discount_pct.total_cmp(&a.discount_pct));
        let now = chrono::Utc::now().timestamp();
        for d in &candidates {
            if let Err(e) = self.store.insert(d, now) {
                self.out
                    .log(Level::Error, format!("Speichern fehlgeschlagen: {e}"));
            }
        }

        self.out.log(
            Level::Info,
            format!(
                "Abfrage: {raw_total} Preisänderungen, {} neue Deals{}",
                candidates.len(),
                format_rejects(&rejects)
            ),
        );

        if self.cfg.notifications && !candidates.is_empty() {
            for d in candidates.iter().take(MAX_SINGLE_TOASTS) {
                notifier::notify_deal(d);
            }
            if candidates.len() > MAX_SINGLE_TOASTS {
                notifier::notify_summary(candidates.len());
            }
        }
        if !candidates.is_empty() {
            self.out.send(Event::NewDeals(
                candidates.into_iter().map(|d| (now, d)).collect(),
            ));
        }
        interval
    }

    fn fetch_deals(&mut self, price_type_index: usize) -> Result<Vec<KeepaDeal>, KeepaError> {
        let cfg = &self.cfg;
        let query = DealQuery {
            page: 0,
            domain_id: DOMAIN_DE,
            price_types: [price_type_index],
            // Preisänderungen der letzten 24 h, neueste zuerst. Der Vergleich mit dem
            // 90-Tage-Durchschnitt erfolgt lokal in `deals::evaluate`.
            date_range: 0,
            delta_percent_range: [10, 100],
            current_range: [
                (cfg.min_price_eur * 100.0).round() as i64,
                if cfg.max_price_eur > 0.0 {
                    (cfg.max_price_eur * 100.0).round() as i64
                } else {
                    i32::MAX as i64
                },
            ],
            include_categories: cfg.enabled_category_ids(),
            exclude_categories: vec![],
            is_range_enabled: true,
            is_filter_enabled: cfg.min_rating_stars > 0.0,
            is_lowest: false,
            is_lowest90: cfg.only_lowest_90,
            filter_erotic: true,
            single_variation: true,
            has_reviews: false,
            min_rating: if cfg.min_rating_stars > 0.0 {
                (cfg.min_rating_stars * 10.0).round() as i32
            } else {
                -1
            },
            sort_type: 1,
            title_search: None,
        };
        let client = self.client.as_ref().expect("Client vorhanden");
        let (deals, tokens) = client.deals(&query)?;
        self.set_tokens(tokens);
        Ok(deals)
    }

    /// Kandidaten mit Produktdaten abgleichen. Bei aktivierter Live-Prüfung
    /// holt Keepa den Preis unmittelbar von Amazon (`update=0`).
    fn verify(
        &mut self,
        candidates: Vec<FoundDeal>,
        rejects: &mut HashMap<Reject, usize>,
    ) -> Vec<FoundDeal> {
        let mut asins: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for c in &candidates {
            if seen.insert(c.asin.clone()) {
                asins.push(c.asin.clone());
            }
        }
        asins.truncate(100);

        // Kosten: ca. 1 Token pro Produkt, live ggf. 1 weiterer.
        let live_wanted = self.cfg.live_verify;
        let tokens_left = self.tokens.map(|t| t.tokens_left).unwrap_or(i64::MAX);
        let needed = asins.len() as i64 * if live_wanted { 2 } else { 1 };
        if tokens_left < needed {
            self.out.log(
                Level::Warn,
                format!(
                    "Zu wenig Tokens für Nachprüfung ({tokens_left} < {needed}) – Deals ungeprüft gemeldet"
                ),
            );
            return candidates;
        }

        let client = self.client.as_ref().expect("Client vorhanden");
        let (products, tokens) = match client.products(&asins, live_wanted) {
            Ok(r) => r,
            Err(e) => {
                self.out.log(
                    Level::Warn,
                    format!("Nachprüfung fehlgeschlagen ({e}) – Deals ungeprüft gemeldet"),
                );
                return candidates;
            }
        };
        self.set_tokens(tokens);

        let by_asin: HashMap<&str, _> = products.iter().map(|p| (p.asin.as_str(), p)).collect();
        candidates
            .into_iter()
            .filter_map(|c| match by_asin.get(c.asin.as_str()) {
                Some(p) => match deals::apply_product_stats(c, p, live_wanted, &self.cfg) {
                    Ok(d) => Some(d),
                    Err(r) => {
                        *rejects.entry(r).or_default() += 1;
                        None
                    }
                },
                None => Some(c),
            })
            .collect()
    }

    /// Wurde dieser Artikel in den letzten 24 h schon zu einem ähnlichen Preis gemeldet?
    fn is_new(&self, d: &FoundDeal) -> bool {
        let since = chrono::Utc::now().timestamp() - DEDUPE_WINDOW_SECS;
        match self
            .store
            .lowest_reported_since(&d.asin, d.price_type, since)
        {
            Ok(Some(prev)) => {
                let threshold = prev as f64 * (1.0 - self.cfg.renotify_drop_pct as f64 / 100.0);
                (d.price as f64) < threshold
            }
            _ => true,
        }
    }
}

fn format_rejects(r: &HashMap<Reject, usize>) -> String {
    if r.is_empty() {
        return String::new();
    }
    let label = |k: &Reject| match k {
        Reject::NoPrice => "kein Preis",
        Reject::PriceRange => "Preisgrenze",
        Reject::NoAverage => "kein Ø90",
        Reject::TooSmallDiscount => "Rabatt zu klein",
        Reject::Keyword => "Stichwort",
        Reject::NotLowest90 => "kein 90-T.-Tief",
    };
    let mut parts: Vec<_> = r.iter().collect();
    parts.sort_by(|a, b| b.1.cmp(a.1));
    let s: Vec<String> = parts
        .iter()
        .map(|(k, v)| format!("{} {v}", label(k)))
        .collect();
    format!(" (verworfen: {})", s.join(", "))
}

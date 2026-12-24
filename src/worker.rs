//! Hintergrund-Thread: fragt die Quellen nach eigenen Zeitplänen ab, filtert,
//! prüft nach, speichert und benachrichtigt. Kommuniziert mit der UI über Kanäle.
//!
//! * Feeds (kostenlos): alle `feed_interval_secs`.
//! * Amazon (kostenlos): höchstens ein Abruf pro `amazon_min_gap_secs` –
//!   zuerst Nachprüfungen von Feed-Deals, dann fällige Merklisten-Artikel.
//! * Keepa (optional, kostenpflichtig): alle `poll_interval_secs`.

use crate::amazon::{AmazonClient, AmazonError, extract_asin};
use crate::config::Config;
use crate::deals::{self, FoundDeal, Reject, SourceKind};
use crate::demo;
use crate::feeds::{self, FeedClient};
use crate::keepa::{DOMAIN_DE, DealQuery, KeepaClient, KeepaDeal, KeepaError, TokenStatus};
#[cfg(feature = "gui")]
use crate::notifier;
use crate::store::{Store, StoredDeal, WatchItem};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// Max. Anzahl einzelner Toasts pro Durchlauf; der Rest wird zusammengefasst.
#[cfg(feature = "gui")]
const MAX_SINGLE_TOASTS: usize = 3;
/// Automatisch übernimmt die Merkliste Feed-Deals nur bis zu dieser Größe, um Amazon nicht zu oft abzufragen
const MERKLISTE_AUTO_MAX: usize = 60;
/// Zeitraum, in dem ein Artikel nicht erneut gemeldet wird (außer bei weiterem Preissturz).
const DEDUPE_WINDOW_SECS: i64 = 24 * 3600;
/// Pause nach einer Bot-Abfrage von Amazon (verdoppelt sich bis zum Maximum).
const AMAZON_PAUSE_MIN: Duration = Duration::from_secs(30 * 60);
const AMAZON_PAUSE_MAX: Duration = Duration::from_secs(4 * 3600);
/// Mindestzeitraum der eigenen Messungen, bevor deren Durchschnitt zählt.
const WATCH_MIN_SPAN_SECS: i64 = 12 * 3600;
/// Zeitraum, in dem ein Deal mit gleichem Titel (anderes Portal) nicht erneut gemeldet wird.
const TITLE_DEDUPE_SECS: i64 = 72 * 3600;
/// Höchstzahl wartender Amazon-Nachprüfungen.
const MAX_VERIFY_QUEUE: usize = 300;

pub enum Command {
    UpdateConfig(Box<Config>),
    PollNow,
    ClearHistory,
    /// Deals (IDs) als gelesen (`true`) bzw. ungelesen markieren.
    MarkRead(Vec<i64>, bool),
    AddWatch {
        input: String,
        target: Option<i64>,
        title: Option<String>,
    },
    RemoveWatch(String),
    SetTarget(String, Option<i64>),
    CheckWatch(String),
    LoadPriceHistory(String),
    /// Testnachricht über Telegram und Discord mit diesen Einstellungen
    TestNachricht(Box<Config>),
    /// Händler auf die Ausschlussliste. Erledigt die Oberfläche selbst, sie speichert die Einstellungen
    HaendlerAusschliessen(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Zustand der Amazon-Abfragen für die Statusanzeige.
#[derive(Debug, Clone, Default)]
pub struct AmazonState {
    /// Unix-Sekunden, bis wann pausiert wird (nach Bot-Abfrage).
    pub paused_until: Option<i64>,
    /// Offene Nachprüfungen von Feed-Deals.
    pub queue: usize,
    /// Unix-Sekunden des letzten erfolgreichen Abrufs.
    pub last_ok: Option<i64>,
}

pub enum Event {
    /// Gespeicherte Deals beim Start.
    History(Vec<StoredDeal>),
    /// Neu gefundene Deals (Fundzeitpunkt, Deal).
    NewDeals(Vec<StoredDeal>),
    Tokens(TokenStatus),
    Busy(bool),
    Schedule {
        feeds: Option<Instant>,
        keepa: Option<Instant>,
    },
    Amazon(AmazonState),
    Watchlist(Vec<WatchItem>),
    PriceHistory(String, Vec<(i64, i64)>),
    Log(Level, String),
}

pub struct WorkerHandle {
    pub tx: Sender<Command>,
    pub rx: Receiver<Event>,
}

/// Wird nach jedem Ereignis aufgerufen, z. B. um die Oberfläche neu zu zeichnen.
pub type Waker = Box<dyn Fn() + Send>;

pub fn spawn(cfg: Config, db_path: PathBuf, waker: Option<Waker>) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (ev_tx, ev_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("deal-worker".into())
        .spawn(move || {
            let emitter = Emitter { tx: ev_tx, waker };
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
    waker: Option<Waker>,
}

impl Emitter {
    fn send(&self, ev: Event) {
        let _ = self.tx.send(ev);
        if let Some(w) = &self.waker {
            w();
        }
    }
    fn log(&self, level: Level, msg: impl Into<String>) {
        self.send(Event::Log(level, msg.into()));
    }
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

struct Worker {
    cfg: Config,
    store: Store,
    out: Emitter,
    keepa: Option<KeepaClient>,
    tokens: Option<TokenStatus>,
    feed_client: FeedClient,
    amazon: AmazonClient,
    keepa_next: Instant,
    feeds_next: Instant,
    amazon_next: Instant,
    mail_next: Instant,
    aufraeumen_next: Instant,
    amazon_last_request: Option<Instant>,
    amazon_backoff: Duration,
    amazon_paused_until: Option<(Instant, i64)>,
    amazon_last_ok: Option<i64>,
    verify_queue: VecDeque<FoundDeal>,
    /// Bereits aufgelöste ASINs von Feed-Beiträgen (Schlüssel → ASIN).
    asin_cache: HashMap<String, Option<String>>,
    /// Titel-Schlüssel kürzlich gemeldeter Deals (→ Fundzeitpunkt), um denselben
    /// Deal aus mydealz und preisjaeger nur einmal zu melden.
    recent_titles: HashMap<String, i64>,
    /// Ausstehende Preisvergleiche in anderen EU-Amazon-Shops.
    eu_queue: VecDeque<EuTask>,
    /// Letzter EU-Vergleich je ASIN (Unix-Sekunden), höchstens einmal pro Tag.
    eu_checked: HashMap<String, i64>,
    /// Warnung zum falschen Amazon-Standort bereits ausgegeben.
    location_warned: bool,
    /// Telegram und Discord
    kanaele: crate::kanaele::Kanaele,
}

/// Preisvergleich eines Artikels in weiteren EU-Shops (ein Abruf pro Shop).
struct EuTask {
    asin: String,
    title: String,
    image: Option<String>,
    de_price: i64,
    markets: VecDeque<String>,
    best: Option<(String, i64)>,
}

const EU_RECHECK_SECS: i64 = 24 * 3600;
const MAX_EU_QUEUE: usize = 100;

impl Worker {
    fn new(cfg: Config, store: Store, out: Emitter) -> Self {
        let now = Instant::now();
        Self {
            cfg,
            store,
            out,
            keepa: None,
            tokens: None,
            feed_client: FeedClient::default(),
            amazon: AmazonClient::default(),
            keepa_next: now + Duration::from_secs(2),
            feeds_next: now + Duration::from_secs(1),
            amazon_next: now + Duration::from_secs(5),
            mail_next: now + Duration::from_secs(3),
            aufraeumen_next: now + Duration::from_secs(60),
            amazon_last_request: None,
            amazon_backoff: Duration::ZERO,
            amazon_paused_until: None,
            amazon_last_ok: None,
            verify_queue: VecDeque::new(),
            asin_cache: HashMap::new(),
            recent_titles: HashMap::new(),
            eu_queue: VecDeque::new(),
            eu_checked: HashMap::new(),
            location_warned: false,
            kanaele: crate::kanaele::Kanaele::default(),
        }
    }

    fn run(mut self, rx: Receiver<Command>) {
        match self.store.recent(500) {
            Ok(h) => {
                for s in &h {
                    self.recent_titles
                        .insert(deals::title_key(&s.deal.title), s.found_at);
                }
                self.out.send(Event::History(h))
            }
            Err(e) => self
                .out
                .log(Level::Error, format!("Verlauf nicht lesbar: {e}")),
        }
        self.emit_watchlist();
        self.rebuild_keepa();
        self.refresh_tokens();
        self.emit_schedule();

        loop {
            let wait = self.next_wake().saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.run_due();
        }
    }

    fn next_wake(&self) -> Instant {
        let mut next = Instant::now() + Duration::from_secs(60);
        if self.cfg.keepa_active() {
            next = next.min(self.keepa_next);
        }
        if self.cfg.feeds_enabled {
            next = next.min(self.feeds_next);
        }
        if self.cfg.amazon_enabled {
            next = next.min(self.amazon_next);
        }
        if self.cfg.mail_alerts.enabled {
            next = next.min(self.mail_next);
        }
        next
    }

    fn handle(&mut self, cmd: Command) {
        let now = unix_now();
        match cmd {
            Command::UpdateConfig(c) => {
                let key_changed = c.keepa_api_key != self.cfg.keepa_api_key;
                let keepa_toggled = c.keepa_active() != self.cfg.keepa_active();
                let feeds_changed = c.active_feeds() != self.cfg.active_feeds() || c.feeds_enabled != self.cfg.feeds_enabled;
                self.cfg = *c;
                if key_changed {
                    self.rebuild_keepa();
                    self.refresh_tokens();
                }
                if key_changed || keepa_toggled {
                    self.keepa_next = Instant::now();
                }
                if feeds_changed {
                    self.feeds_next = Instant::now();
                }
                if !self.cfg.amazon_enabled {
                    self.flush_verify_queue("Amazon-Abfrage ausgeschaltet", true);
                } else if !self.cfg.verify_feed_deals {
                    self.flush_verify_queue("Amazon-Nachprüfung ausgeschaltet", false);
                }
            }
            Command::PollNow => {
                self.keepa_next = Instant::now();
                self.feeds_next = Instant::now();
                self.mail_next = Instant::now();
                // Eine manuelle Prüfung hebt eine Amazon-Pause nicht auf.
                self.amazon_next = self.amazon_earliest();
            }
            Command::MarkRead(ids, read) => {
                if let Err(e) = self.store.set_read(&ids, read) {
                    self.out.log(Level::Error, format!("Speichern fehlgeschlagen: {e}"));
                }
            }
            Command::ClearHistory => match self.store.clear() {
                Ok(()) => self.out.log(Level::Info, "Verlauf gelöscht"),
                Err(e) => self.out.log(Level::Error, format!("Löschen fehlgeschlagen: {e}")),
            },
            Command::AddWatch { input, target, title } => match extract_asin(&input) {
                Some(asin) => {
                    match self.store.add_watch(&asin, target, title.as_deref(), now) {
                        Ok(true) => self.out.log(Level::Info, format!("{asin} zur Merkliste hinzugefügt")),
                        Ok(false) => self.out.log(Level::Info, format!("{asin} ist schon auf der Merkliste")),
                        Err(e) => self.out.log(Level::Error, format!("Merkliste: {e}")),
                    }
                    self.amazon_next = self.amazon_earliest();
                    self.emit_watchlist();
                }
                None => self.out.log(
                    Level::Warn,
                    format!("Keine ASIN erkannt in \"{input}\" – Amazon-Produktlink oder 10-stellige ASIN eingeben"),
                ),
            },
            Command::RemoveWatch(asin) => {
                if let Err(e) = self.store.remove_watch(&asin) {
                    self.out.log(Level::Error, format!("Merkliste: {e}"));
                }
                self.emit_watchlist();
            }
            Command::SetTarget(asin, target) => {
                if let Err(e) = self.store.set_target(&asin, target) {
                    self.out.log(Level::Error, format!("Merkliste: {e}"));
                }
                self.emit_watchlist();
            }
            Command::CheckWatch(asin) => {
                let _ = self.store.mark_due(&asin);
                self.amazon_next = self.amazon_earliest();
                self.emit_watchlist();
            }
            Command::LoadPriceHistory(asin) => {
                let h = self.store.history(&asin, now).unwrap_or_default();
                self.out.send(Event::PriceHistory(asin, h));
            }
            Command::HaendlerAusschliessen(_) => {}
            Command::TestNachricht(cfg) => {
                if !crate::kanaele::aktiv(&cfg) {
                    self.out.log(Level::Warn, "Testnachricht: kein Weg eingerichtet");
                } else {
                    let fehler = self.kanaele.senden(&cfg, "Testnachricht von der Deal-App");
                    if fehler.is_empty() {
                        self.out.log(Level::Info, "Testnachricht gesendet");
                    }
                    for f in fehler {
                        self.out.log(Level::Error, format!("Testnachricht · {f}"));
                    }
                }
            }
        }
        self.emit_schedule();
    }

    fn run_due(&mut self) {
        let now = Instant::now();
        // Einmal täglich alte Deals und alten Preisverlauf löschen, die Datenbank wächst sonst ohne Grenze
        if now >= self.aufraeumen_next {
            self.aufraeumen_next = now + Duration::from_secs(86_400);
            match self.store.aufraeumen(unix_now()) {
                Ok(0) => {}
                Ok(n) => self.out.log(Level::Info, format!("Aufgeräumt · {n} alte Einträge gelöscht")),
                Err(e) => self.out.log(Level::Warn, format!("Aufräumen fehlgeschlagen: {e}")),
            }
        }
        if self.cfg.feeds_enabled && now >= self.feeds_next {
            self.out.send(Event::Busy(true));
            self.poll_feeds();
            self.out.send(Event::Busy(false));
            self.feeds_next =
                Instant::now() + Duration::from_secs(self.cfg.feed_interval_secs.max(60));
            self.emit_schedule();
        }
        if self.cfg.keepa_active() && now >= self.keepa_next {
            self.out.send(Event::Busy(true));
            let delay = self.poll_keepa();
            self.out.send(Event::Busy(false));
            self.keepa_next = Instant::now() + delay;
            self.emit_schedule();
        }
        if self.cfg.mail_alerts.enabled && now >= self.mail_next {
            self.out.send(Event::Busy(true));
            self.poll_mail();
            self.out.send(Event::Busy(false));
            self.mail_next = Instant::now()
                + Duration::from_secs(self.cfg.mail_alerts.interval_mins.max(2) as u64 * 60);
        }
        if self.cfg.amazon_enabled && now >= self.amazon_next {
            self.amazon_tick();
            self.amazon_next = self
                .amazon_earliest()
                .max(Instant::now() + Duration::from_secs(5));
            self.emit_amazon();
        }
    }

    // -----------------------------------------------------------------------
    // Gemeinsame Meldelogik
    // -----------------------------------------------------------------------

    /// Speichern, benachrichtigen und an die UI senden.
    fn report(&mut self, mut deals: Vec<FoundDeal>) {
        if deals.is_empty() {
            return;
        }
        deals.sort_by(|a, b| {
            b.discount_pct
                .unwrap_or(0.0)
                .total_cmp(&a.discount_pct.unwrap_or(0.0))
        });
        for d in &deals {
            if d.kind != SourceKind::EuPrice
                && !d.demo
                && let Some(p) = d.price
                && !d.asin.is_empty()
            {
                self.queue_eu_check(&d.asin, &d.title, d.image_url.clone(), p);
            }
        }
        let now = unix_now();
        for d in &deals {
            self.recent_titles.insert(deals::title_key(&d.title), now);
        }

        let mut stored = Vec::with_capacity(deals.len());
        for d in &deals {
            match self.store.insert(d, now) {
                Ok(id) => stored.push(StoredDeal::new(id, now, false, d.clone())),
                Err(e) => self
                    .out
                    .log(Level::Error, format!("Speichern fehlgeschlagen: {e}")),
            }
        }
        let ruhe = self.cfg.ruhezeit(chrono::Timelike::hour(&chrono::Local::now()));
        if ruhe && !deals.is_empty() {
            self.out.log(Level::Info, format!("Ruhezeit · {} neue Deals nur in der Liste, ohne Meldung", deals.len()));
        }
        #[cfg(feature = "gui")]
        if self.cfg.notifications && !ruhe {
            for d in deals.iter().take(MAX_SINGLE_TOASTS) {
                notifier::notify_deal(d, crate::kanaele::link(&self.cfg, d));
            }
            if deals.len() > MAX_SINGLE_TOASTS {
                notifier::notify_summary(deals.len());
            }
        }
        if !ruhe {
            self.kanaele_melden(&deals);
        }
        self.feed_deals_merken(&deals, now);
        self.out.send(Event::NewDeals(stored));
    }

    /// Neue Deals an Telegram und Discord, höchstens `MAX_EINZELN` einzeln, den Rest zusammengefasst.
    fn kanaele_melden(&mut self, deals: &[FoundDeal]) {
        if !crate::kanaele::aktiv(&self.cfg) {
            return;
        }
        let echte: Vec<&FoundDeal> = deals.iter().filter(|d| !d.demo).collect();
        let mut texte: Vec<String> = echte.iter().take(crate::kanaele::MAX_EINZELN).map(|d| crate::kanaele::text(&self.cfg, d)).collect();
        if echte.len() > crate::kanaele::MAX_EINZELN {
            texte.push(format!("{} weitere Deals in der Deal-App", echte.len() - crate::kanaele::MAX_EINZELN));
        }
        for t in texte {
            for f in self.kanaele.senden(&self.cfg, &t) {
                self.out.log(Level::Warn, f);
            }
        }
    }

    /// Feed-Deals mit ASIN auf die Merkliste setzen, wenn eingeschaltet. So fallen weitere Preisstürze auf.
    fn feed_deals_merken(&mut self, deals: &[FoundDeal], now: i64) {
        if !self.cfg.feed_auf_merkliste || !self.cfg.amazon_enabled {
            return;
        }
        let mut anzahl = self.store.watch_count().unwrap_or(usize::MAX);
        let mut neu = 0;
        for d in deals.iter().filter(|d| d.kind == SourceKind::Feed && !d.asin.is_empty() && !d.demo) {
            if anzahl >= MERKLISTE_AUTO_MAX {
                self.out.log(Level::Info, format!("Merkliste hat {MERKLISTE_AUTO_MAX} Artikel · keine weiteren Feed-Deals übernommen"));
                break;
            }
            if let Ok(true) = self.store.add_watch(&d.asin, None, Some(&d.title), now) {
                anzahl += 1;
                neu += 1;
            }
        }
        if neu > 0 {
            self.out.log(Level::Info, format!("{neu} Feed-Deals auf die Merkliste gesetzt"));
            self.amazon_next = self.amazon_earliest();
            self.emit_watchlist();
        }
    }

    /// Wurde dieser Artikel in den letzten 24 h schon zu einem ähnlichen Preis gemeldet?
    fn is_new(&self, d: &FoundDeal) -> bool {
        let since = unix_now() - DEDUPE_WINDOW_SECS;
        let factor = 1.0 - self.cfg.renotify_drop_pct as f64 / 100.0;
        let cheaper_than = |prev: i64| match d.price {
            Some(p) => (p as f64) < prev as f64 * factor,
            None => false,
        };
        if let Ok(Some(prev)) = self.store.lowest_reported_since(d, since)
            && !cheaper_than(prev)
        {
            return false;
        }
        if !d.asin.is_empty()
            && let Ok(Some(prev)) = self.store.lowest_asin_reported_since(&d.asin, since)
            && !cheaper_than(prev)
        {
            return false;
        }
        true
    }

    // -----------------------------------------------------------------------
    // Feeds
    // -----------------------------------------------------------------------

    fn poll_feeds(&mut self) {
        let feeds = self.cfg.active_feeds();
        if feeds.is_empty() {
            return;
        }
        let now = unix_now();
        let mut seen_keys: HashSet<String> =
            self.verify_queue.iter().map(|d| d.key.clone()).collect();
        let mut rejects: HashMap<Reject, usize> = HashMap::new();
        let mut candidates = Vec::new();
        let mut seen_titles: HashSet<String> = HashSet::new();
        let (mut total, mut failed) = (0, 0);

        for (i, feed) in feeds.iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(700));
            }
            let entries = match self.feed_client.fetch(&feed.url) {
                Ok(e) => e,
                Err(e) => {
                    failed += 1;
                    self.out.log(Level::Warn, format!("{}: {e}", feed.name));
                    continue;
                }
            };
            total += entries.len();
            for entry in &entries {
                let key = format!("feed:{}", entry.guid);
                if seen_keys.contains(&key) || self.store.key_known(&key).unwrap_or(false) {
                    continue;
                }
                if !feeds::matches_authors(entry, &feed.authors) {
                    *rejects.entry(Reject::Author).or_default() += 1;
                    continue;
                }
                if !feeds::matches_categories(entry, &feed.categories) {
                    *rejects.entry(Reject::Category).or_default() += 1;
                    continue;
                }
                let converted = if feeds::is_keepa_feed(&feed.url) {
                    feeds::keepa_alert_to_deal(entry, &feed.name, &self.cfg, now)
                } else {
                    feeds::to_deal(entry, &feed.name, &self.cfg, now)
                };
                match converted {
                    Ok(mut d) => {
                        seen_keys.insert(key);
                        let tk = deals::title_key(&d.title);
                        if seen_titles.contains(&tk)
                            || self
                                .recent_titles
                                .get(&tk)
                                .is_some_and(|t| now - t < TITLE_DEDUPE_SECS)
                        {
                            *rejects.entry(Reject::Duplicate).or_default() += 1;
                            continue;
                        }
                        seen_titles.insert(tk);
                        if d.asin.is_empty()
                            && (d.pending_link.is_some() || d.merchant.as_deref() == Some("Amazon"))
                        {
                            d.asin = self.resolve_asin(&d).unwrap_or_default();
                        }
                        if d.needs_de_check && d.asin.is_empty() {
                            *rejects.entry(Reject::NoAsin).or_default() += 1;
                            continue;
                        }
                        if self.is_new(&d) {
                            candidates.push(d);
                        }
                    }
                    Err(r) => *rejects.entry(r).or_default() += 1,
                }
            }
        }

        let verify = self.cfg.amazon_enabled && self.cfg.verify_feed_deals && !self.amazon_paused();
        let mut to_verify = Vec::new();
        let mut ready = Vec::new();
        for d in candidates {
            if d.needs_de_check {
                // Artikel aus ausländischen Amazon-Shops nur mit amazon.de-Preis melden.
                if self.cfg.amazon_enabled {
                    to_verify.push(d);
                } else {
                    *rejects.entry(Reject::NotOnAmazonDe).or_default() += 1;
                }
            } else if verify && !d.asin.is_empty() {
                to_verify.push(d);
            } else {
                ready.push(d);
            }
        }
        let queued = to_verify.len();
        self.verify_queue.extend(to_verify);
        while self.verify_queue.len() > MAX_VERIFY_QUEUE {
            self.verify_queue.pop_front();
        }

        self.out.log(
            Level::Info,
            format!(
                "Feeds: {total} Beiträge aus {} Feeds{}, {} neue Deals{}{}",
                feeds.len() - failed,
                if failed > 0 {
                    format!(" ({failed} fehlgeschlagen)")
                } else {
                    String::new()
                },
                ready.len(),
                if queued > 0 {
                    format!(", {queued} warten auf Amazon-Nachprüfung")
                } else {
                    String::new()
                },
                format_rejects(&rejects)
            ),
        );
        self.report(ready);
        if queued > 0 {
            self.amazon_next = self.amazon_earliest();
            self.emit_amazon();
        }
    }

    // -----------------------------------------------------------------------
    // Preisalarm-Mails (IMAP)
    // -----------------------------------------------------------------------

    fn poll_mail(&mut self) {
        let mails = match crate::mailalerts::fetch(&self.cfg.mail_alerts) {
            Ok(m) => m,
            Err(e) => {
                self.out.log(Level::Warn, format!("Preisalarm-Mails: {e}"));
                return;
            }
        };
        let total = mails.len();
        let mut ready = Vec::new();
        let mut queued = 0;
        for m in &mails {
            let d = crate::mailalerts::to_deal(m, &self.cfg);
            if self.store.key_known(&d.key).unwrap_or(false) || !self.is_new(&d) {
                continue;
            }
            if d.needs_de_check && !self.cfg.amazon_enabled {
                continue;
            }
            let verify =
                self.cfg.amazon_enabled && self.cfg.verify_feed_deals && !d.asin.is_empty();
            if d.needs_de_check || verify {
                self.verify_queue.push_back(d);
                queued += 1;
            } else {
                ready.push(d);
            }
        }
        if total > 0 {
            self.out.log(
                Level::Info,
                format!(
                    "Preisalarm-Mails: {total} neue, {} gemeldet, {queued} warten auf Amazon-Nachprüfung",
                    ready.len()
                ),
            );
        }
        self.report(ready);
        if queued > 0 {
            self.amazon_next = self.amazon_earliest();
        }
    }

    /// ASIN eines Feed-Beitrags ermitteln: über einen Amazon-Kurzlink oder den
    /// mydealz-Weiterleitungslink (jeweils nur das Weiterleitungsziel).
    fn resolve_asin(&mut self, d: &FoundDeal) -> Option<String> {
        if let Some(cached) = self.asin_cache.get(&d.key) {
            return cached.clone();
        }
        std::thread::sleep(Duration::from_millis(300));
        let asin = match &d.pending_link {
            Some(short) => self.feed_client.resolve_short_link(short),
            None => d.url.as_deref().and_then(|u| {
                feeds::mydealz_thread_id(u)?;
                self.feed_client.resolve_mydealz_asin(u)
            }),
        };
        if self.asin_cache.len() > 5000 {
            self.asin_cache.clear();
        }
        self.asin_cache.insert(d.key.clone(), asin.clone());
        asin
    }

    // -----------------------------------------------------------------------
    // Amazon (Merkliste + Nachprüfung)
    // -----------------------------------------------------------------------

    fn amazon_paused(&self) -> bool {
        self.amazon_paused_until
            .is_some_and(|(until, _)| Instant::now() < until)
    }

    /// Frühester erlaubter Zeitpunkt für den nächsten Amazon-Abruf.
    fn amazon_earliest(&self) -> Instant {
        let gap = Duration::from_secs(self.cfg.amazon_min_gap_secs.max(10) as u64);
        let mut t = self
            .amazon_last_request
            .map(|l| l + gap)
            .unwrap_or_else(Instant::now);
        if let Some((until, _)) = self.amazon_paused_until {
            t = t.max(until);
        }
        t
    }

    fn amazon_tick(&mut self) {
        if self.amazon_paused() {
            return;
        }
        if self.amazon_paused_until.take().is_some() {
            self.out
                .log(Level::Info, "Amazon-Pause beendet, versuche es erneut");
        }
        if let Some(d) = self.verify_queue.pop_front() {
            self.verify_feed_deal(d);
            return;
        }
        let interval = self.cfg.watch_interval_mins.max(5) as i64 * 60;
        if let Ok(Some(asin)) = self.store.next_due(unix_now(), interval) {
            self.check_watch(&asin);
            return;
        }
        if let Some(task) = self.eu_queue.pop_front() {
            self.eu_step(task);
        }
    }

    /// EU-Preisvergleich für einen Artikel einplanen (höchstens einmal pro Tag).
    fn queue_eu_check(&mut self, asin: &str, title: &str, image: Option<String>, de_price: i64) {
        if !self.cfg.amazon_enabled || !self.cfg.eu_compare || self.cfg.eu_markets.is_empty() {
            return;
        }
        let now = unix_now();
        if self
            .eu_checked
            .get(asin)
            .is_some_and(|t| now - t < EU_RECHECK_SECS)
            || self.eu_queue.iter().any(|t| t.asin == asin)
        {
            return;
        }
        self.eu_checked.insert(asin.to_string(), now);
        if self.eu_queue.len() >= MAX_EU_QUEUE {
            self.eu_queue.pop_front();
        }
        self.eu_queue.push_back(EuTask {
            asin: asin.to_string(),
            title: title.to_string(),
            image,
            de_price,
            markets: self.cfg.eu_markets.iter().cloned().collect(),
            best: None,
        });
    }

    /// Einen Shop des EU-Vergleichs abfragen; nach dem letzten Shop auswerten.
    fn eu_step(&mut self, mut task: EuTask) {
        let Some(market) = task.markets.pop_front() else {
            return;
        };
        match self.amazon_fetch_market(&market, &task.asin) {
            Ok(page) => {
                if let Some(p) = page.price.filter(|_| page.available)
                    && task.best.as_ref().is_none_or(|(_, b)| p < *b)
                {
                    task.best = Some((market, p));
                }
            }
            // Bot-Prüfung: Shop später erneut versuchen.
            Err(AmazonError::Blocked) => task.markets.push_back(market),
            Err(_) => {}
        }
        if !task.markets.is_empty() {
            self.eu_queue.push_front(task);
            return;
        }
        let Some((market, best)) = task.best else {
            return;
        };
        let savings = task.de_price - best;
        let pct = deals::discount_pct(best, task.de_price);
        if pct < self.cfg.eu_min_savings_pct as f64
            || (savings as f64) < self.cfg.eu_min_savings_eur * 100.0
        {
            return;
        }
        let mut d = FoundDeal::new(
            SourceKind::EuPrice,
            "EU-Preisvergleich",
            format!("eu:{}:{market}", task.asin),
        );
        d.asin = task.asin.clone();
        d.title = task.title;
        d.url = Some(format!("https://www.amazon.{market}/dp/{}", task.asin));
        d.merchant = Some(format!("Amazon.{market}"));
        d.price = Some(best);
        d.reference = Some(task.de_price);
        d.reference_label = "Preis auf amazon.de".into();
        d.recompute_discount();
        d.image_url = task.image;
        d.verified_live = true;
        d.seen_at = unix_now();
        d.note = Some(format!(
            "Bestellung bei amazon.{market} mit deinem Amazon-Konto möglich – Versandkosten nach Deutschland beachten"
        ));
        if self.is_new(&d) {
            self.report(vec![d]);
        }
    }

    fn amazon_fetch(&mut self, asin: &str) -> Result<crate::amazon::AmazonPage, AmazonError> {
        self.amazon_fetch_market("de", asin)
    }

    fn amazon_fetch_market(
        &mut self,
        market: &str,
        asin: &str,
    ) -> Result<crate::amazon::AmazonPage, AmazonError> {
        self.amazon_last_request = Some(Instant::now());
        let res = self.amazon.fetch_market(market, asin);
        match &res {
            Ok(_) => {
                self.amazon_backoff = Duration::ZERO;
                self.amazon_last_ok = Some(unix_now());
            }
            Err(AmazonError::Blocked) => {
                self.amazon_backoff = (self.amazon_backoff * 2)
                    .max(AMAZON_PAUSE_MIN)
                    .min(AMAZON_PAUSE_MAX);
                let mins = self.amazon_backoff.as_secs() / 60;
                self.amazon_paused_until = Some((
                    Instant::now() + self.amazon_backoff,
                    unix_now() + self.amazon_backoff.as_secs() as i64,
                ));
                self.out.log(
                    Level::Warn,
                    format!(
                        "Amazon verlangt eine Bot-Prüfung – Amazon-Abfragen pausieren {mins} Min."
                    ),
                );
                self.flush_verify_queue("Amazon pausiert", false);
            }
            Err(AmazonError::WrongLocation) if !self.location_warned => {
                self.location_warned = true;
                self.out.log(
                    Level::Warn,
                    format!(
                        "amazon.{market}: Amazon ordnet diesen Rechner einem Lieferort im Ausland zu (z. B. VPN/VPS). \
                         Preise können nicht geprüft werden – Feed-Deals werden ungeprüft gemeldet. \
                         Abhilfe: Amazon-Abrufe direkt über den Heimanschluss leiten oder Amazon in den Einstellungen ausschalten."
                    ),
                );
            }
            Err(_) => {}
        }
        res
    }

    /// Wartende Feed-Deals ungeprüft melden. Deals aus ausländischen Shops
    /// bleiben in der Warteschlange (oder werden mit `drop_de_checks` verworfen),
    /// da sie nur mit amazon.de-Preis gemeldet werden.
    fn flush_verify_queue(&mut self, reason: &str, drop_de_checks: bool) {
        if self.verify_queue.is_empty() {
            return;
        }
        let (de_checks, pending): (VecDeque<FoundDeal>, VecDeque<FoundDeal>) =
            self.verify_queue.drain(..).partition(|d| d.needs_de_check);
        let pending: Vec<FoundDeal> = pending.into();
        if !pending.is_empty() {
            self.out.log(
                Level::Info,
                format!(
                    "{reason}: {} Deals werden ungeprüft gemeldet",
                    pending.len()
                ),
            );
            self.report(pending);
        }
        if drop_de_checks {
            if !de_checks.is_empty() {
                self.out.log(
                    Level::Info,
                    format!(
                        "{reason}: {} Deals aus ausländischen Amazon-Shops verworfen",
                        de_checks.len()
                    ),
                );
            }
        } else {
            self.verify_queue = de_checks;
        }
    }

    fn verify_feed_deal(&mut self, mut d: FoundDeal) {
        let asin = d.asin.clone();
        match self.amazon_fetch(&asin) {
            Ok(page) => {
                let feed_price = d.price;
                match page.price {
                    None if page.unavailable || page.no_buybox || d.needs_de_check => {
                        let why = if page.unavailable {
                            format!("bei Amazon nicht verfügbar: „{}“", page.availability)
                        } else if page.no_buybox {
                            "bei Amazon nur Angebote anderer Händler".into()
                        } else {
                            "kein Preis auf amazon.de gefunden".into()
                        };
                        self.save_debug_page(&asin, &page);
                        self.out
                            .log(Level::Info, format!("Verworfen ({why}): {}", d.title));
                        return;
                    }
                    None => {
                        // Seitenaufbau unbekannt: lieber ungeprüft melden.
                        self.save_debug_page(&asin, &page);
                        self.report(vec![d]);
                        return;
                    }
                    Some(p) if d.needs_de_check => {
                        if !self.cfg.price_in_range(p) {
                            self.out.log(
                                Level::Info,
                                format!(
                                    "Verworfen (amazon.de-Preis {} außerhalb der Preisgrenze): {}",
                                    deals::eur(p),
                                    d.title
                                ),
                            );
                            return;
                        }
                        d.price = Some(p);
                        // Vergleich mit eigenen Messungen, falls der Artikel auf der Merkliste steht.
                        let now = unix_now();
                        if let Ok(st) = self.store.stats(&asin, now, now)
                            && st.samples >= self.cfg.watch_min_samples
                        {
                            d.reference = st.avg;
                            d.reference_label =
                                format!("Ø eigene Messungen ({} Werte)", st.samples);
                            d.all_time_min = st.min;
                        } else {
                            d.reference = None;
                        }
                        if page.title.is_some() {
                            d.note = Some(match d.note.take() {
                                Some(n) => format!(
                                    "{n} · Titel auf amazon.de: {}",
                                    page.title.clone().unwrap_or_default()
                                ),
                                None => format!(
                                    "Titel auf amazon.de: {}",
                                    page.title.clone().unwrap_or_default()
                                ),
                            });
                        }
                        if !self.is_new(&d) {
                            return;
                        }
                    }
                    Some(p) => {
                        if let Some(fp) = feed_price
                            && p as f64 > fp as f64 * 1.03
                        {
                            self.out.log(
                                Level::Info,
                                format!(
                                    "Verworfen (Amazon-Preis jetzt {} statt {}): {}",
                                    deals::eur(p),
                                    deals::eur(fp),
                                    d.title
                                ),
                            );
                            return;
                        }
                        d.price = Some(p);
                    }
                }
                d.verified_live = true;
                if let Some((lp, label)) = &page.list_price {
                    d.offer_reference(*lp, label);
                }
                d.seller = page.seller.clone();
                if d.image_url.is_none() {
                    d.image_url = page.image.clone();
                }
                d.recompute_discount();
                d.seen_at = unix_now();
                self.report(vec![d]);
            }
            // Deals aus ausländischen Shops: ohne amazon.de-Preis keine Meldung.
            Err(AmazonError::Blocked) if d.needs_de_check => {
                self.verify_queue.push_front(d);
            }
            Err(e) if d.needs_de_check => {
                let why = if e == AmazonError::NotFound {
                    "nicht auf Amazon.de erhältlich".to_string()
                } else {
                    e.to_string()
                };
                self.out
                    .log(Level::Info, format!("Verworfen ({why}): {}", d.title));
            }
            // Sonst lieber ungeprüft melden als einen Deal verpassen.
            Err(e) => {
                if !matches!(e, AmazonError::Blocked | AmazonError::WrongLocation) {
                    self.out
                        .log(Level::Warn, format!("Nachprüfung {asin}: {e}"));
                }
                self.report(vec![d]);
            }
        }
    }

    /// Amazon-Seite ohne erkennbaren Preis zur Diagnose speichern.
    fn save_debug_page(&self, asin: &str, page: &crate::amazon::AmazonPage) {
        let Some(html) = &page.debug_html else {
            return;
        };
        let dir = Config::dir().join("debug");
        let path = dir.join(format!("amazon_{asin}.html"));
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, html).is_ok() {
            self.out.log(
                Level::Warn,
                format!(
                    "Kein Preis auf amazon.de/dp/{asin} erkannt – Seite gespeichert: {}",
                    path.display()
                ),
            );
        }
    }

    fn check_watch(&mut self, asin: &str) {
        let now = unix_now();
        let target = self
            .store
            .watchlist(now)
            .ok()
            .and_then(|l| l.into_iter().find(|w| w.asin == asin))
            .and_then(|w| w.target);
        match self.amazon_fetch(asin) {
            Ok(page) => {
                self.save_debug_page(asin, &page);
                let before = self.store.stats(asin, now, now).unwrap_or_default();
                let _ = self.store.record_check(
                    asin,
                    now,
                    page.title.as_deref(),
                    page.image.as_deref(),
                    page.seller.as_deref(),
                    page.price,
                );
                if let Some(p) = page.price {
                    if let Some(t) = &page.title {
                        self.queue_eu_check(asin, t, page.image.clone(), p);
                    }
                    let mut d = FoundDeal::new(SourceKind::Watchlist, "Merkliste", asin);
                    d.asin = asin.to_string();
                    d.title = page.title.clone().unwrap_or_else(|| asin.to_string());
                    d.url = Some(self.cfg.product_url(asin));
                    d.price = Some(p);
                    d.seller = page.seller.clone();
                    d.merchant = page.seller.clone();
                    d.image_url = page.image.clone();
                    d.seen_at = now;
                    d.verified_live = true;
                    d.target_reached = target.is_some_and(|t| p <= t);
                    let enough_history = before.samples >= self.cfg.watch_min_samples
                        && before.span_secs >= WATCH_MIN_SPAN_SECS;
                    if enough_history {
                        d.reference = before.avg;
                        d.reference_label =
                            format!("Ø eigene Messungen ({} Werte)", before.samples);
                        d.all_time_min = before.min;
                        d.is_all_time_low = before.min.is_some_and(|m| p < m);
                        d.recompute_discount();
                    }
                    // Ausgelöst wird nur über Wunschpreis oder eigene Messungen;
                    // Amazons Streichpreis dient lediglich der Anzeige.
                    let big_drop = d
                        .discount_pct
                        .is_some_and(|x| x >= self.cfg.min_discount_pct as f64);
                    if let Some((lp, label)) = &page.list_price {
                        d.offer_reference(*lp, label);
                    }
                    if (d.target_reached || big_drop) && self.is_new(&d) {
                        self.report(vec![d]);
                    }
                }
            }
            Err(e) => {
                let _ = self.store.record_error(asin, now, &e.to_string());
                if !matches!(e, AmazonError::Blocked | AmazonError::WrongLocation) {
                    self.out.log(Level::Warn, format!("Merkliste {asin}: {e}"));
                }
            }
        }
        self.emit_watchlist();
    }

    // -----------------------------------------------------------------------
    // Keepa (optional)
    // -----------------------------------------------------------------------

    fn rebuild_keepa(&mut self) {
        let key = self.cfg.keepa_api_key.trim();
        self.keepa = (!key.is_empty()).then(|| KeepaClient::new(key));
        self.tokens = None;
    }

    fn refresh_tokens(&mut self) {
        if self.cfg.demo_mode || !self.cfg.keepa_enabled {
            return;
        }
        if let Some(client) = &self.keepa {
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

    /// Ein Keepa-Durchlauf. Gibt die Wartezeit bis zum nächsten zurück.
    fn poll_keepa(&mut self) -> Duration {
        let interval = Duration::from_secs(self.cfg.poll_interval_secs.max(30));
        if self.cfg.price_types.is_empty() {
            self.out.log(Level::Warn, "Keepa: kein Preistyp ausgewählt");
            return interval;
        }
        let demo = self.cfg.demo_mode;
        if !demo && self.keepa.is_none() {
            return interval;
        }

        let mut candidates: Vec<FoundDeal> = Vec::new();
        let mut rejects: HashMap<Reject, usize> = HashMap::new();
        let mut raw_total = 0;

        for pt in self.cfg.price_types.clone() {
            let raw = if demo {
                demo::generate(pt.keepa_index())
            } else {
                match self.fetch_keepa_deals(pt.keepa_index()) {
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
                        fd.demo = demo;
                        if demo {
                            fd.source = "Demo".into();
                            fd.url = None;
                        }
                        if self.is_new(&fd) {
                            candidates.push(fd);
                        }
                    }
                    Err(r) => *rejects.entry(r).or_default() += 1,
                }
            }
        }

        if !demo && !candidates.is_empty() {
            candidates = self.verify_keepa(candidates, &mut rejects);
            candidates.retain(|d| self.is_new(d));
        }

        self.out.log(
            Level::Info,
            format!(
                "{}: {raw_total} Preisänderungen, {} neue Deals{}",
                if demo { "Demo" } else { "Keepa" },
                candidates.len(),
                format_rejects(&rejects)
            ),
        );
        self.report(candidates);
        interval
    }

    fn fetch_keepa_deals(&mut self, price_type_index: usize) -> Result<Vec<KeepaDeal>, KeepaError> {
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
        let client = self.keepa.as_ref().expect("Client vorhanden");
        let (deals, tokens) = client.deals(&query)?;
        self.set_tokens(tokens);
        Ok(deals)
    }

    /// Kandidaten mit Keepa-Produktdaten abgleichen. Bei aktivierter Live-Prüfung
    /// holt Keepa den Preis unmittelbar von Amazon (`update=0`).
    fn verify_keepa(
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
                format!("Zu wenig Tokens für Nachprüfung ({tokens_left} < {needed}) – Deals ungeprüft gemeldet"),
            );
            return candidates;
        }

        let client = self.keepa.as_ref().expect("Client vorhanden");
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

    // -----------------------------------------------------------------------
    // Statusmeldungen an die UI
    // -----------------------------------------------------------------------

    fn emit_watchlist(&self) {
        match self.store.watchlist(unix_now()) {
            Ok(l) => self.out.send(Event::Watchlist(l)),
            Err(e) => self.out.log(Level::Error, format!("Merkliste: {e}")),
        }
    }

    fn emit_schedule(&self) {
        self.out.send(Event::Schedule {
            feeds: self.cfg.feeds_enabled.then_some(self.feeds_next),
            keepa: self.cfg.keepa_active().then_some(self.keepa_next),
        });
        self.emit_amazon();
    }

    fn emit_amazon(&self) {
        self.out.send(Event::Amazon(AmazonState {
            paused_until: self
                .amazon_paused_until
                .filter(|(until, _)| Instant::now() < *until)
                .map(|(_, unix)| unix),
            queue: self.verify_queue.len(),
            last_ok: self.amazon_last_ok,
        }));
    }
}

fn format_rejects(r: &HashMap<Reject, usize>) -> String {
    if r.is_empty() {
        return String::new();
    }
    let mut parts: Vec<_> = r.iter().collect();
    parts.sort_by(|a, b| b.1.cmp(a.1));
    let s: Vec<String> = parts
        .iter()
        .map(|(k, v)| format!("{} {v}", k.label()))
        .collect();
    format!(" (verworfen: {})", s.join(", "))
}

//! Oberfläche im Design Minimal Dark: Kopfleiste mit Aktion und Suche, Seitenleiste mit
//! Deals, Gelesen, Merkliste, Einstellungen und Protokoll. Läuft allein und als Tab in der App-Umgebung.

use crate::config::{Category, Config, FeedSource, PriceType, SmtpSecurity, SortOrder};
use crate::deals::{FoundDeal, SourceKind, eur, parse_euro};
use crate::keepa::TokenStatus;
use crate::store::{Store, StoredDeal, WatchItem};
use crate::umgebung::theme::{self, BLUE, BORDER, PROGRESS as GREEN, RED, TEXT, TEXT_MUTED, YELLOW};
use crate::worker::{self, AmazonState, Command, Event, Level, WorkerHandle};
use deal_app::category::{self as cat, MainCategory};
use eframe::egui::{self, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const MAX_LOG: usize = 300;
const MAX_DEALS: usize = 500;
const APP_NAME: &str = "Deal-App";

#[derive(PartialEq, Eq, Clone, Copy)]
enum Seite {
    Deals,
    Gelesen,
    Merkliste,
    Einstellungen,
    Protokoll,
}

/// Kategorie-Filter der Deal-Liste.
#[derive(PartialEq, Eq, Clone, Copy)]
enum CatFilter {
    All,
    Main(MainCategory),
    Sub(cat::Category),
}

impl CatFilter {
    fn matches(self, c: cat::Category) -> bool {
        match self {
            CatFilter::All => true,
            CatFilter::Main(m) => c.main() == m,
            CatFilter::Sub(s) => c == s,
        }
    }

    fn label(self) -> String {
        match self {
            CatFilter::All => "Alle Kategorien".into(),
            CatFilter::Main(m) => m.label().into(),
            CatFilter::Sub(s) => s.path(),
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum SourceFilter {
    All,
    Feeds,
    Watchlist,
    Keepa,
    Eu,
}

impl SourceFilter {
    const ALL: [SourceFilter; 5] = [SourceFilter::All, SourceFilter::Feeds, SourceFilter::Watchlist, SourceFilter::Keepa, SourceFilter::Eu];

    fn label(self) -> &'static str {
        match self {
            SourceFilter::All => "Alle Quellen",
            SourceFilter::Feeds => "Deal-Feeds",
            SourceFilter::Watchlist => "Merkliste",
            SourceFilter::Keepa => "Keepa",
            SourceFilter::Eu => "EU-Preise",
        }
    }
}

pub struct DealApp {
    cfg: Config,
    draft: Config,
    worker: WorkerHandle,
    seite: Seite,
    accent: Color32,
    deals: Vec<StoredDeal>,
    /// Eigene Datenbankverbindung, um "gelesen" sofort zu speichern.
    store: Option<Store>,
    watchlist: Vec<WatchItem>,
    watch_asins: HashSet<String>,
    started_at: i64,
    log: VecDeque<(chrono::DateTime<chrono::Local>, Level, String)>,
    /// Fehler im Protokoll, seit es zuletzt offen war
    neue_fehler: usize,
    tokens: Option<TokenStatus>,
    busy: bool,
    feeds_next: Option<Instant>,
    keepa_next: Option<Instant>,
    amazon: AmazonState,
    search: String,
    source_filter: SourceFilter,
    cat_filter: CatFilter,
    min_view_discount: f32,
    new_cat_name: String,
    new_cat_id: String,
    new_feed_name: String,
    new_feed_url: String,
    watch_input: String,
    watch_target_input: String,
    target_edit: Option<(String, String)>,
    chart: Option<(String, Vec<(i64, i64)>)>,
    save_msg: Option<(Instant, String)>,
    fenstertitel: String,
    /// Gemessene Höhe jeder Deal-Karte. Karten außer Sicht werden nicht gezeichnet, nur ihre Höhe reserviert.
    kartenhoehen: HashMap<i64, f32>,
    /// Ergebnis des CSV-Exports der Merkliste
    export_msg: Option<(Instant, String, bool)>,
    /// Sortierung der Merkliste
    merk_sort: MerkSort,
    /// Deals ausgeschlossener Händler. Die Prüfung kostet viele Zeichenketten, also nur neu,
    /// wenn sich die Deals (Zähler `deals_stand`) oder die Händlerliste ändern.
    ausgeschlossen: HashSet<i64>,
    ausgeschlossen_fuer: (u64, String),
    deals_stand: u64,
}

impl DealApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let cfg = Config::load();
        let db_path = Config::dir().join("deals.db");
        let ctx = cc.egui_ctx.clone();
        let worker = worker::spawn(cfg.clone(), db_path.clone(), Some(Box::new(move || ctx.request_repaint())));
        let store = Store::open(&db_path).ok();
        // Schrift und Design hat umgebung::run_native schon angewendet.
        Self {
            draft: cfg.clone(),
            cfg,
            worker,
            seite: Seite::Deals,
            accent: theme::accent(None),
            deals: Vec::new(),
            store,
            watchlist: Vec::new(),
            watch_asins: HashSet::new(),
            started_at: chrono::Utc::now().timestamp(),
            log: VecDeque::new(),
            neue_fehler: 0,
            tokens: None,
            busy: false,
            feeds_next: None,
            keepa_next: None,
            amazon: AmazonState::default(),
            search: String::new(),
            source_filter: SourceFilter::All,
            cat_filter: CatFilter::All,
            min_view_discount: 0.0,
            new_cat_name: String::new(),
            new_cat_id: String::new(),
            new_feed_name: String::new(),
            new_feed_url: String::new(),
            watch_input: String::new(),
            watch_target_input: String::new(),
            target_edit: None,
            chart: None,
            save_msg: None,
            fenstertitel: String::new(),
            kartenhoehen: HashMap::new(),
            export_msg: None,
            merk_sort: MerkSort::Neueste,
            ausgeschlossen: HashSet::new(),
            ausgeschlossen_fuer: (u64::MAX, String::new()),
            deals_stand: 0,
        }
    }

    fn handle_events(&mut self) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                Event::History(h) => {
                    self.deals = h;
                    self.deals_stand += 1;
                }
                Event::NewDeals(mut new) => {
                    new.append(&mut self.deals);
                    self.deals = new;
                    self.deals.truncate(MAX_DEALS);
                    self.deals_stand += 1;
                }
                Event::Tokens(t) => self.tokens = Some(t),
                Event::Busy(b) => self.busy = b,
                Event::Schedule { feeds, keepa } => {
                    self.feeds_next = feeds;
                    self.keepa_next = keepa;
                }
                Event::Amazon(a) => self.amazon = a,
                Event::Watchlist(w) => {
                    self.watch_asins = w.iter().map(|i| i.asin.clone()).collect();
                    // Offenes Diagramm aktualisieren.
                    if let Some((asin, _)) = &self.chart {
                        self.send(Command::LoadPriceHistory(asin.clone()));
                    }
                    self.watchlist = w;
                }
                Event::PriceHistory(asin, h) => {
                    if self.chart.as_ref().is_some_and(|(a, _)| *a == asin) {
                        self.chart = Some((asin, h));
                    }
                }
                Event::Log(level, msg) => {
                    if level == Level::Error && self.seite != Seite::Protokoll {
                        self.neue_fehler += 1;
                    }
                    self.log.push_front((chrono::Local::now(), level, msg));
                    self.log.truncate(MAX_LOG);
                }
            }
        }
    }

    fn send(&self, cmd: Command) {
        let _ = self.worker.tx.send(cmd);
    }

    /// Deal anzeigen? Ausgeschlossene Händler werden auch nachträglich ausgeblendet.
    fn shown(&self, s: &StoredDeal) -> bool {
        !self.ausgeschlossen.contains(&s.id)
    }

    /// Ausgeschlossene Händler neu bestimmen, wenn sich Deals oder Händlerliste geändert haben
    fn ausschluss_aktualisieren(&mut self) {
        let schluessel = (self.deals_stand, self.cfg.excluded_merchants.clone());
        if self.ausgeschlossen_fuer == schluessel {
            return;
        }
        self.ausgeschlossen = self
            .deals
            .iter()
            .filter(|s| self.cfg.merchant_excluded(s.deal.merchant.as_deref(), &s.deal.title))
            .map(|s| s.id)
            .collect();
        self.ausgeschlossen_fuer = schluessel;
    }

    fn unread_count(&self) -> usize {
        self.deals.iter().filter(|s| !s.read && self.shown(s)).count()
    }

    fn read_count(&self) -> usize {
        self.deals.iter().filter(|s| s.read && self.shown(s)).count()
    }

    /// Sichtbare Deals (Indizes) nach der gewählten Reihenfolge sortieren.
    fn sort_visible(&self, idx: &mut [usize]) {
        let deals = &self.deals;
        match self.cfg.view_sort {
            SortOrder::Newest => idx.sort_by(|a, b| {
                let (a, b) = (&deals[*a], &deals[*b]);
                b.found_at.cmp(&a.found_at).then(b.id.cmp(&a.id))
            }),
            SortOrder::HighestDiscount => idx.sort_by(|a, b| {
                let da = deals[*a].deal.discount_pct.unwrap_or(-1.0);
                let db = deals[*b].deal.discount_pct.unwrap_or(-1.0);
                db.total_cmp(&da)
            }),
            SortOrder::TitleAz | SortOrder::TitleZa => {
                let key = |i: &usize| deal_app::deals::title_key(&deals[*i].deal.title);
                idx.sort_by_cached_key(key);
                if self.cfg.view_sort == SortOrder::TitleZa {
                    idx.reverse();
                }
            }
        }
    }

    /// Lokal markieren und dem Worker zum Speichern melden.
    fn mark_read(&mut self, ids: Vec<i64>, read: bool) {
        if ids.is_empty() {
            return;
        }
        for s in &mut self.deals {
            if ids.contains(&s.id) {
                s.read = read;
            }
        }
        // Sofort speichern; nur falls das nicht geht, über den Worker.
        let saved = self.store.as_ref().is_some_and(|s| s.set_read(&ids, read).is_ok());
        if !saved {
            self.send(Command::MarkRead(ids, read));
        }
    }

    /// Händler an die Ausschlussliste hängen, speichern und dem Worker geben
    fn haendler_ausschliessen(&mut self, haendler: &str) {
        if self.cfg.merchant_excluded(Some(haendler), "") {
            return;
        }
        let liste = self.cfg.excluded_merchants.trim().trim_end_matches(',').trim().to_string();
        let neu = if liste.is_empty() { haendler.to_string() } else { format!("{liste}, {haendler}") };
        // Nur dieses Feld ändern: Ungespeichertes auf der Einstellungsseite bleibt im Entwurf
        self.cfg.excluded_merchants = neu.clone();
        self.draft.excluded_merchants = neu;
        let msg = match self.cfg.save() {
            Ok(()) => format!("{haendler} ausgeschlossen · Einstellungen, Deal-Kriterien"),
            Err(e) => format!("Nicht gespeichert · {e}"),
        };
        self.save_msg = Some((Instant::now(), msg));
        self.send(Command::UpdateConfig(Box::new(self.cfg.clone())));
    }

    fn apply_settings(&mut self) {
        self.cfg = self.draft.clone();
        let msg = match self.cfg.save() {
            Ok(()) => "Gespeichert".to_string(),
            Err(e) => format!("Nicht gespeichert · {e}"),
        };
        self.save_msg = Some((Instant::now(), msg));
        self.send(Command::UpdateConfig(Box::new(self.cfg.clone())));
    }

    fn demo_beenden(&mut self) {
        self.draft = self.cfg.clone();
        self.draft.demo_mode = false;
        self.apply_settings();
    }

    // -----------------------------------------------------------------------
    // Kopfleiste und Seitenleiste
    // -----------------------------------------------------------------------

    fn kopfleiste(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.busy {
                ui.add_space(4.0);
                ui.add(egui::Spinner::new().size(16.0).color(BLUE));
                ui.label(RichText::new("Prüft gerade").color(TEXT_MUTED));
            } else if theme::action_button(ui, "Jetzt prüfen", BLUE).clicked() {
                self.send(Command::PollNow);
            }
            if self.cfg.demo_mode && ui.button(RichText::new("Demo-Modus beenden").color(YELLOW)).clicked() {
                self.demo_beenden();
            }
            if matches!(self.seite, Seite::Deals | Seite::Gelesen) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let suche = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Titel filtern, etwa SSD, RTX · Strg+F").desired_width(300.0));
                    // Strg+F springt in die Suche, Esc leert sie
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                        suche.request_focus();
                    }
                    if (suche.has_focus() || suche.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.search.clear();
                        suche.surrender_focus();
                    }
                });
            }
        });
    }

    fn seitenleiste(&mut self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(APP_NAME).size(17.0).strong().color(self.accent));
        });
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Amazon.de · PC und Elektronik").small().color(TEXT_MUTED));
        });
        ui.add_space(14.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        let seiten = [
            (Seite::Deals, "Deals"),
            (Seite::Gelesen, "Gelesen"),
            (Seite::Merkliste, "Merkliste"),
            (Seite::Einstellungen, "Einstellungen"),
            (Seite::Protokoll, "Protokoll"),
        ];
        for (s, name) in seiten {
            if theme::nav_item(ui, self.seite == s, name, self.accent).clicked() {
                self.seite = s;
                if s == Seite::Protokoll {
                    self.neue_fehler = 0;
                }
            }
        }
        ui.add_space(18.0);
        let unread = self.unread_count();
        zaehler(ui, unread, "ungelesen", if unread > 0 { BLUE } else { TEXT });
        zaehler(ui, self.read_count(), "gelesen", TEXT);
        zaehler(ui, self.watchlist.len(), "auf der Merkliste", TEXT);
        if self.neue_fehler > 0 {
            zaehler(ui, self.neue_fehler, "Fehler im Protokoll", RED);
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 3.0;
            // Von unten nach oben: Keepa, Amazon, Feeds
            if self.cfg.demo_mode {
                status_zeile(ui, "Demo-Modus", YELLOW);
            } else if self.cfg.keepa_active() {
                let next = self.keepa_next.map(|n| format!(" · {}", countdown(n))).unwrap_or_default();
                match self.tokens {
                    Some(t) => {
                        let farbe = if t.tokens_left < 10 { YELLOW } else { GREEN };
                        status_zeile(ui, &format!("Keepa · {} Tokens{next}", t.tokens_left), farbe).on_hover_text(format!(
                            "Nachschub {} pro Minute · nächster in {} s",
                            t.refill_rate,
                            t.refill_in_ms / 1000
                        ));
                    }
                    None => {
                        status_zeile(ui, &format!("Keepa aktiv{next}"), TEXT_MUTED);
                    }
                }
            }
            if !self.cfg.amazon_enabled {
                status_zeile(ui, "Amazon aus", TEXT_MUTED);
            } else if let Some(until) = self.amazon.paused_until {
                status_zeile(ui, &format!("Amazon pausiert bis {}", local_hm(until)), YELLOW)
                    .on_hover_text("Amazon hat eine Bot-Prüfung gezeigt. Die App wartet und versucht es später erneut.");
            } else {
                let text = if self.amazon.queue > 0 { format!("Amazon · {} Prüfungen offen", self.amazon.queue) } else { "Amazon bereit".to_string() };
                let hover = match self.amazon.last_ok {
                    Some(t) => format!("Letzter Abruf {}", local_hm(t)),
                    None => "Noch kein erfolgreicher Abruf".into(),
                };
                status_zeile(ui, &text, TEXT_MUTED).on_hover_text(hover);
            }
            if self.cfg.feeds_enabled {
                let n = self.cfg.active_feeds().len();
                let next = self.feeds_next.map(countdown).unwrap_or_default();
                status_zeile(ui, &format!("{n} Feeds · {next}"), TEXT_MUTED);
            } else {
                status_zeile(ui, "Feeds aus", TEXT_MUTED);
            }
        });
    }

    // -----------------------------------------------------------------------
    // Deal-Liste
    // -----------------------------------------------------------------------

    /// Deal-Liste; `read_tab` zeigt nur gelesene, sonst nur ungelesene Deals.
    fn deal_list(&mut self, ui: &mut egui::Ui, read_tab: bool) {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("source_filter").selected_text(self.source_filter.label()).show_ui(ui, |ui| {
                for f in SourceFilter::ALL {
                    ui.selectable_value(&mut self.source_filter, f, f.label());
                }
            });

            // Anzahl je Kategorie im aktuellen Tab für die Auswahlliste.
            let mut counts: std::collections::HashMap<cat::Category, usize> = Default::default();
            for s in self.deals.iter().filter(|s| s.read == read_tab && self.shown(s)) {
                *counts.entry(s.category).or_default() += 1;
            }
            let main_count = |m: MainCategory| -> usize { m.subs().map(|c| counts.get(&c).copied().unwrap_or(0)).sum() };
            let total: usize = counts.values().sum();
            egui::ComboBox::from_id_salt("cat_filter").width(240.0).height(560.0).selected_text(self.cat_filter.label()).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.cat_filter, CatFilter::All, format!("Alle Kategorien · {total}"));
                for m in MainCategory::ALL {
                    let n = main_count(m);
                    ui.selectable_value(&mut self.cat_filter, CatFilter::Main(m), RichText::new(format!("{} · {n}", m.label())).strong());
                    let subs: Vec<_> = m.subs().collect();
                    if subs.len() > 1 {
                        for c in subs {
                            let n = counts.get(&c).copied().unwrap_or(0);
                            ui.selectable_value(&mut self.cat_filter, CatFilter::Sub(c), format!("      {} · {n}", c.label()));
                        }
                    }
                }
            });

            let mut sort = self.cfg.view_sort;
            egui::ComboBox::from_id_salt("sort_order").selected_text(sort.label()).show_ui(ui, |ui| {
                for o in SortOrder::ALL {
                    ui.selectable_value(&mut sort, o, o.label());
                }
            });
            if sort != self.cfg.view_sort {
                self.cfg.view_sort = sort;
                self.draft.view_sort = sort;
                let _ = self.cfg.save();
            }

            ui.add_space(8.0);
            ui.label(RichText::new("Mindestrabatt").color(TEXT_MUTED));
            ui.add(egui::Slider::new(&mut self.min_view_discount, 0.0..=80.0).fixed_decimals(0).suffix(" %"))
                .on_hover_text("Deals ohne bekannten Vergleichspreis erscheinen nur bei 0 %.");
        });

        let needle = self.search.to_lowercase();
        let mut visible: Vec<usize> = self
            .deals
            .iter()
            .enumerate()
            .filter(|(_, s)| s.read == read_tab && self.shown(s) && self.cat_filter.matches(s.category))
            .map(|(i, s)| (i, &s.deal))
            .filter(|(_, d)| {
                let source_ok = match self.source_filter {
                    SourceFilter::All => true,
                    SourceFilter::Feeds => d.kind == SourceKind::Feed,
                    SourceFilter::Watchlist => d.kind == SourceKind::Watchlist,
                    SourceFilter::Keepa => d.kind == SourceKind::Keepa,
                    SourceFilter::Eu => d.kind == SourceKind::EuPrice,
                };
                let discount_ok = self.min_view_discount <= 0.0 || d.discount_pct.unwrap_or(0.0) >= self.min_view_discount as f64;
                source_ok && discount_ok && (needle.is_empty() || d.title.to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        self.sort_visible(&mut visible);

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let ids: Vec<i64> = visible.iter().map(|i| self.deals[*i].id).collect();
            let label = if read_tab { "Alle angezeigten als ungelesen" } else { "Alle angezeigten als gelesen" };
            let w = ((ui.available_width() - 3.0 * ui.spacing().item_spacing.x) / 4.0).clamp(200.0, 280.0);
            let r = ui.add_enabled_ui(!ids.is_empty(), |ui| theme::wide_button(ui, label, w)).inner;
            if r.clicked() {
                self.mark_read(ids, !read_tab);
            }
            ui.add_space(8.0);
            let n = visible.len();
            ui.label(RichText::new(if n == 1 { "1 Deal".to_string() } else { format!("{n} Deals") }).color(TEXT_MUTED));
        });
        ui.add_space(8.0);

        if visible.is_empty() {
            ui.add_space(30.0);
            let (titel, text) = if read_tab {
                ("Noch keine gelesenen Deals", "Mit Gelesen an einem Deal landet er hier.")
            } else if self.deals.is_empty() {
                ("Noch keine Deals gefunden", "Die App prüft im Hintergrund und meldet sich per Windows-Benachrichtigung.")
            } else {
                ("Keine ungelesenen Deals", "Oder keiner passt zum Filter.")
            };
            ui.label(RichText::new(titel).size(15.0).color(TEXT));
            ui.label(RichText::new(text).color(TEXT_MUTED));
            return;
        }

        let now = chrono::Utc::now().timestamp();
        let mut actions = Vec::new();
        let mut gemessen = Vec::new();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for i in visible {
                let s = &self.deals[i];
                // Außer Sicht: nur Platz in der zuletzt gemessenen Höhe, spart Zeichnen und Bilder
                let hoehe = self.kartenhoehen.get(&s.id).copied().unwrap_or(170.0);
                let platz = egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), hoehe));
                if !ui.is_rect_visible(platz) {
                    ui.allocate_space(vec2(ui.available_width(), hoehe));
                    ui.add_space(8.0);
                    continue;
                }
                let oben = ui.cursor().min.y;
                let ctx = CardCtx {
                    cfg: &self.cfg,
                    category: s.category,
                    now,
                    id: s.id,
                    found_at: s.found_at,
                    read: s.read,
                    is_new: !s.read && s.found_at >= self.started_at,
                    on_watchlist: self.watch_asins.contains(&s.deal.asin),
                    accent: self.accent,
                };
                if let Some(a) = deal_card(ui, &ctx, &s.deal) {
                    actions.push(a);
                }
                gemessen.push((s.id, ui.min_rect().bottom() - oben));
                ui.add_space(8.0);
            }
        });
        self.kartenhoehen.extend(gemessen);
        for a in actions {
            match a {
                Command::MarkRead(ids, read) => self.mark_read(ids, read),
                Command::HaendlerAusschliessen(m) => self.haendler_ausschliessen(&m),
                other => self.send(other),
            }
        }
    }

    // -----------------------------------------------------------------------
    // Merkliste
    // -----------------------------------------------------------------------

    fn watchlist_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let input = ui.add(egui::TextEdit::singleline(&mut self.watch_input).hint_text("Amazon-Link oder ASIN einfügen").desired_width(380.0));
            let target = ui.add(egui::TextEdit::singleline(&mut self.watch_target_input).hint_text("Wunschpreis €").desired_width(130.0));
            let enter = (input.lost_focus() || target.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can_add = !self.watch_input.trim().is_empty();
            let clicked = ui.add_enabled_ui(can_add, |ui| haupt_knopf(ui, "Hinzufügen", self.accent)).inner.clicked();
            if (clicked || enter) && can_add {
                self.send(Command::AddWatch {
                    input: self.watch_input.trim().to_string(),
                    target: parse_euro(&self.watch_target_input),
                    title: None,
                });
                self.watch_input.clear();
                self.watch_target_input.clear();
            }
        });
        ui.add_space(4.0);
        if !self.cfg.amazon_enabled {
            ui.label(RichText::new("Die Amazon-Abfrage ist in den Einstellungen aus").color(YELLOW));
        }
        ui.label(
            RichText::new(format!(
                "Prüfung etwa alle {} min, höchstens ein Abruf pro {} s. Meldung bei Wunschpreis oder {} % unter dem eigenen Ø, ab {} Messungen über 12 h.",
                self.cfg.watch_interval_mins, self.cfg.amazon_min_gap_secs, self.cfg.min_discount_pct, self.cfg.watch_min_samples
            ))
            .small()
            .color(TEXT_MUTED),
        );
        if !self.watchlist.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("merk_sort").selected_text(self.merk_sort.name()).show_ui(ui, |ui| {
                    for s in MerkSort::ALLE {
                        ui.selectable_value(&mut self.merk_sort, s, s.name());
                    }
                });
                if ui.small_button("Preisverlauf als CSV").on_hover_text("Alle Messungen der Merkliste, gespeichert unter Downloads").clicked() {
                    self.csv_exportieren();
                }
                if let Some((t, m, ok)) = &self.export_msg
                    && t.elapsed() < Duration::from_secs(6)
                {
                    ui.label(RichText::new(m).small().color(if *ok { GREEN } else { YELLOW }));
                }
            });
        }
        ui.add_space(10.0);

        if self.watchlist.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("Die Merkliste ist leer").size(15.0).color(TEXT));
            ui.label(RichText::new("Artikel per Amazon-Link hinzufügen oder bei einem Deal Auf Merkliste wählen.").color(TEXT_MUTED));
            return;
        }

        let now = chrono::Utc::now().timestamp();
        let accent = self.accent;
        let mut actions: Vec<Command> = Vec::new();
        let mut open_chart: Option<String> = None;
        let mut close_chart = false;
        let reihenfolge = merk_reihenfolge(&self.watchlist, self.merk_sort);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for item in reihenfolge.iter().map(|&i| &self.watchlist[i]) {
                karte(ui, egui::Id::unique(("merkliste", &item.asin)), accent, None, |ui, hover| {
                    ui.horizontal(|ui| {
                        thumbnail(ui, item.image.as_deref(), 64.0);
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            watch_item_header(ui, item, if hover { accent } else { TEXT });
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Wunschpreis").color(TEXT_MUTED));
                                let editing = self.target_edit.as_ref().is_some_and(|(a, _)| *a == item.asin);
                                if editing {
                                    let (_, text) = self.target_edit.as_mut().expect("editing");
                                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(90.0).hint_text("€"));
                                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    if ui.button("Übernehmen").clicked() || enter {
                                        actions.push(Command::SetTarget(item.asin.clone(), parse_euro(text)));
                                        self.target_edit = None;
                                    }
                                } else {
                                    let label = item.target.map(eur).unwrap_or_else(|| "keiner".into());
                                    if ui.button(label).on_hover_text("Bearbeiten").clicked() {
                                        let current = item.target.map(|t| format!("{},{:02}", t / 100, t % 100)).unwrap_or_default();
                                        self.target_edit = Some((item.asin.clone(), current));
                                    }
                                }
                                ui.add_space(8.0);
                                if haupt_knopf(ui, "Bei Amazon öffnen", accent).clicked() {
                                    let _ = open::that(self.cfg.product_url(&item.asin));
                                }
                                if ui.button("Jetzt prüfen").clicked() {
                                    actions.push(Command::CheckWatch(item.asin.clone()));
                                }
                                let chart_open = self.chart.as_ref().is_some_and(|(a, _)| *a == item.asin);
                                if ui.selectable_label(chart_open, "Verlauf").clicked() {
                                    if chart_open {
                                        close_chart = true;
                                    } else {
                                        open_chart = Some(item.asin.clone());
                                    }
                                }
                                if ui.button("Entfernen").clicked() {
                                    actions.push(Command::RemoveWatch(item.asin.clone()));
                                }
                                let checked = item.last_checked.map(|t| format!("geprüft {}", ago(now, t))).unwrap_or_else(|| "wartet auf erste Prüfung".into());
                                ui.label(RichText::new(checked).small().color(TEXT_MUTED));
                            });
                            if let Some(err) = &item.last_error {
                                ui.label(RichText::new(format!("Letzter Abruf · {err}")).small().color(YELLOW));
                            }
                            if let Some((asin, points)) = &self.chart
                                && *asin == item.asin
                            {
                                ui.add_space(6.0);
                                price_chart(ui, points, item.target);
                            }
                        });
                    });
                });
                ui.add_space(8.0);
            }
        });
        if close_chart {
            self.chart = None;
        }
        if let Some(asin) = open_chart {
            self.chart = Some((asin.clone(), Vec::new()));
            actions.push(Command::LoadPriceHistory(asin));
        }
        for a in actions {
            self.send(a);
        }
    }

    /// Preisverlauf der Merkliste als CSV unter Downloads, danach den Ordner öffnen
    fn csv_exportieren(&mut self) {
        let Some(store) = &self.store else {
            self.export_msg = Some((Instant::now(), "Datenbank nicht geöffnet".into(), false));
            return;
        };
        let now = chrono::Utc::now().timestamp();
        let csv = deal_app::export::merkliste_csv(&self.watchlist, |asin| store.history(asin, now).unwrap_or_default());
        let dir = directories::UserDirs::new().and_then(|u| u.download_dir().map(std::path::Path::to_path_buf)).unwrap_or_else(Config::dir);
        let pfad = dir.join(format!("merkliste-{}.csv", chrono::Local::now().format("%Y-%m-%d")));
        // Mit BOM, damit Excel UTF-8 erkennt und € und Umlaute richtig zeigt
        self.export_msg = Some(match std::fs::write(&pfad, format!("\u{feff}{csv}")) {
            Ok(()) => {
                let _ = open::that(&dir);
                (Instant::now(), format!("Gespeichert · {}", pfad.display()), true)
            }
            Err(e) => (Instant::now(), format!("Nicht gespeichert · {e}"), false),
        });
    }

    // -----------------------------------------------------------------------
    // Einstellungen
    // -----------------------------------------------------------------------

    /// Speichern und Verwerfen, oben und unten in den Einstellungen.
    fn save_bar(&mut self, ui: &mut egui::Ui) {
        let dirty = self.draft != self.cfg;
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(dirty, |ui| theme::action_button(ui, "Speichern", self.accent)).inner.clicked() {
                self.apply_settings();
            }
            if ui.add_enabled(dirty, egui::Button::new("Verwerfen").min_size(vec2(110.0, 32.0))).clicked() {
                self.draft = self.cfg.clone();
            }
            ui.add_space(6.0);
            if dirty {
                ui.label(RichText::new("Nicht gespeichert").color(YELLOW));
            } else if let Some((t, msg)) = &self.save_msg
                && t.elapsed() < Duration::from_secs(3)
            {
                ui.label(RichText::new(msg).color(GREEN));
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        self.save_bar(ui);
        let accent = self.accent;
        let mut test_senden = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let d = &mut self.draft;

            abschnitt(ui, "Was ist ein Deal", accent, |ui| {
                ui.label("Rabatt");
                ui.add(egui::Slider::new(&mut d.min_discount_pct, 5..=80).suffix(" % unter Ø"));
                ui.end_row();
                ui.label("Preis");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut d.min_price_eur).range(0.0..=100_000.0).speed(1.0).suffix(" €"));
                    ui.label(RichText::new("bis").color(TEXT_MUTED));
                    ui.add(egui::DragValue::new(&mut d.max_price_eur).range(0.0..=100_000.0).speed(10.0).suffix(" €"));
                });
                ui.end_row();
                ui.label("Titel enthält eines");
                ui.add(egui::TextEdit::singleline(&mut d.include_keywords).hint_text("ssd, rtx, ryzen, monitor · leer für alle").desired_width(f32::INFINITY));
                ui.end_row();
                oben(ui, "Titel enthält keines");
                ui.add(egui::TextEdit::multiline(&mut d.exclude_keywords).desired_rows(2).desired_width(f32::INFINITY));
                ui.end_row();
                ui.label("Händler ausblenden");
                ui.add(egui::TextEdit::singleline(&mut d.excluded_merchants).hint_text("Google Play, App Store").desired_width(f32::INFINITY));
                ui.end_row();
            });

            abschnitt(ui, "Deal-Feeds · kostenlos", accent, |ui| {
                ui.label("Abfrage");
                ui.checkbox(&mut d.feeds_enabled, "Feeds abfragen");
                ui.end_row();
                ui.label("Intervall");
                let mut mins = d.feed_interval_secs as f32 / 60.0;
                if ui.add(egui::Slider::new(&mut mins, 2.0..=60.0).fixed_decimals(0).suffix(" min")).changed() {
                    d.feed_interval_secs = (mins * 60.0) as u64;
                }
                ui.end_row();
                ui.label("Händler");
                ui.checkbox(&mut d.feeds_only_amazon, "Nur Angebote von Amazon.de");
                ui.end_row();
                ui.label("Höchstalter");
                ui.add(egui::Slider::new(&mut d.feed_max_age_hours, 1..=72).suffix(" h"));
                ui.end_row();
            });

            liste(ui, "Feeds", |ui| {
                let mut remove = None;
                for (i, f) in d.feeds.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let mut hover = f.url.clone();
                        if !f.authors.is_empty() {
                            hover.push_str(&format!("\nNur Autoren: {}", f.authors.join(", ")));
                        }
                        if !f.categories.is_empty() {
                            hover.push_str(&format!("\nNur Kategorien: {}", f.categories.join(", ")));
                        }
                        ui.checkbox(&mut f.enabled, &f.name).on_hover_text(hover);
                        if ui.small_button("Entfernen").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    d.feeds.remove(i);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.new_feed_name).hint_text("Name").desired_width(120.0));
                    ui.add(egui::TextEdit::singleline(&mut self.new_feed_url).hint_text("RSS-Adresse").desired_width(260.0));
                    let ok = self.new_feed_url.trim().starts_with("http");
                    if ui.add_enabled(ok, egui::Button::new("Hinzufügen")).clicked() {
                        let name = self.new_feed_name.trim();
                        d.feeds.push(FeedSource {
                            name: if name.is_empty() { self.new_feed_url.trim().into() } else { name.into() },
                            url: self.new_feed_url.trim().into(),
                            enabled: true,
                            categories: Vec::new(),
                            authors: Vec::new(),
                        });
                        self.new_feed_name.clear();
                        self.new_feed_url.clear();
                    }
                });
                hinweis(ui, "Weitere mydealz-Gruppen: https://www.mydealz.de/rss/gruppe/<name>, Namen unter mydealz.de/gruppe");
                if ui.small_button("Standard-Feeds wiederherstellen").clicked() {
                    d.feeds = crate::config::default_feeds();
                }
            });

            abschnitt(ui, "Preisalarm-Mails · IMAP, kostenlos", accent, |ui| {
                let m = &mut d.mail_alerts;
                ui.label("Abruf");
                ui.checkbox(&mut m.enabled, "Postfach nach Preisalarm-Mails durchsuchen");
                ui.end_row();
                ui.label("");
                hinweis(
                    ui,
                    "Preisalarme bei Keepa, idealo, Geizhals, camelcamelcamel oder dem PCGH Preis-Radar einrichten. Die App liest nur ungelesene Mails dieser Absender.",
                );
                ui.end_row();
                ui.label("Server");
                ui.add(egui::TextEdit::singleline(&mut m.host).hint_text("imap.gmail.com"));
                ui.end_row();
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut m.port).range(1..=65535));
                ui.end_row();
                ui.label("Verschlüsselung");
                let sec_label = |s: SmtpSecurity| match s {
                    SmtpSecurity::Tls => "TLS · Port 993",
                    SmtpSecurity::Starttls => "STARTTLS · Port 143",
                    SmtpSecurity::None => "Keine · nur lokal",
                };
                egui::ComboBox::from_id_salt("imap_sec").selected_text(sec_label(m.security)).show_ui(ui, |ui| {
                    for s in [SmtpSecurity::Tls, SmtpSecurity::Starttls, SmtpSecurity::None] {
                        ui.selectable_value(&mut m.security, s, sec_label(s));
                    }
                });
                ui.end_row();
                ui.label("Benutzer");
                ui.add(egui::TextEdit::singleline(&mut m.username));
                ui.end_row();
                ui.label("Passwort");
                ui.add(egui::TextEdit::singleline(&mut m.password).password(true));
                ui.end_row();
                ui.label("Ordner");
                ui.add(egui::TextEdit::singleline(&mut m.folder));
                ui.end_row();
                oben(ui, "Absender");
                let mut senders = m.senders.join(", ");
                if ui
                    .add(egui::TextEdit::multiline(&mut senders).desired_rows(2).desired_width(f32::INFINITY).hint_text("kommagetrennt"))
                    .changed()
                {
                    m.senders = senders.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                }
                ui.end_row();
                ui.label("Intervall");
                ui.add(egui::Slider::new(&mut m.interval_mins, 2..=60).suffix(" min"));
                ui.end_row();
                ui.label("Nach dem Lesen");
                ui.checkbox(&mut m.mark_seen, "Alarm-Mails als gelesen markieren");
                ui.end_row();
            });

            abschnitt(ui, "Amazon direkt · kostenlos, experimentell", accent, |ui| {
                ui.label("Abruf");
                ui.checkbox(&mut d.amazon_enabled, "Produktseiten auf amazon.de abrufen");
                ui.end_row();
                ui.label("Nachprüfen");
                ui.checkbox(&mut d.verify_feed_deals, "Feed-Deals vor der Meldung auf Amazon prüfen");
                ui.end_row();
                ui.label("Merkliste prüfen");
                ui.add(egui::Slider::new(&mut d.watch_interval_mins, 15..=360).prefix("alle ").suffix(" min"));
                ui.end_row();
                ui.label("Abstand je Abruf");
                ui.add(egui::Slider::new(&mut d.amazon_min_gap_secs, 15..=300).prefix("mind. ").suffix(" s"));
                ui.end_row();
                ui.label("Ø zählt ab");
                ui.add(egui::Slider::new(&mut d.watch_min_samples, 2..=50).suffix(" Messungen"));
                ui.end_row();
                ui.label("Merkliste füllen");
                ui.checkbox(&mut d.feed_auf_merkliste, "Feed-Deals automatisch übernehmen, bis 60 Artikel")
                    .on_hover_text("So meldet die App weitere Preisstürze eines Artikels, den ein Feed schon einmal gebracht hat.");
                ui.end_row();
                ui.label("EU-Preise");
                ui.checkbox(&mut d.eu_compare, "In anderen EU-Shops vergleichen · fr, it, es, nl, be")
                    .on_hover_text("Je Artikel höchstens einmal am Tag, ein Abruf pro Shop.");
                ui.end_row();
                ui.label("Melden ab");
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(&mut d.eu_min_savings_pct, 5..=50).suffix(" %"));
                    ui.label(RichText::new("und").color(TEXT_MUTED));
                    ui.add(egui::DragValue::new(&mut d.eu_min_savings_eur).range(0.0..=500.0).speed(1.0).suffix(" € Ersparnis"));
                });
                ui.end_row();
                ui.label("");
                hinweis(
                    ui,
                    "Amazon erlaubt automatisierte Abrufe laut AGB nicht und zeigt bei zu vielen eine Bot-Prüfung. Die App fragt daher langsam ab und pausiert bei einer Bot-Prüfung.",
                );
                ui.end_row();
            });

            abschnitt(ui, "Keepa-Preisalarme · kostenlos", accent, |ui| {
                ui.label("");
                hinweis(
                    ui,
                    "Auf keepa.com mit kostenlosem Konto Preisalarme anlegen und unter Einstellungen, Benachrichtigungen den RSS-Feed einschalten. Dessen Adresse hier eintragen.",
                );
                ui.end_row();
                ui.label("Feed-Adresse");
                ui.add(egui::TextEdit::singleline(&mut d.keepa_alert_feed).hint_text("https://rss.keepa.com/…").password(true).desired_width(f32::INFINITY));
                ui.end_row();
                ui.label("");
                hinweis(ui, "Die Adresse ist persönlich, nicht weitergeben. Alarme erscheinen als Wunschpreis erreicht und werden auf amazon.de nachgeprüft.");
                ui.end_row();
            });

            abschnitt(ui, "Keepa-API · kostenpflichtig, optional", accent, |ui| {
                ui.label("API");
                ui.checkbox(&mut d.keepa_enabled, "Keepa-API nutzen");
                ui.end_row();
                ui.label("Demo");
                ui.checkbox(&mut d.demo_mode, "Beispieldaten statt Keepa");
                ui.end_row();
                if d.keepa_enabled {
                    ui.label("API-Key");
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut d.keepa_api_key).password(true).desired_width(320.0));
                        ui.hyperlink_to("Key erstellen ->", "https://keepa.com/#!api");
                    });
                    ui.end_row();
                    ui.label("Abfrage");
                    let mut mins = d.poll_interval_secs as f32 / 60.0;
                    let regler = egui::Slider::new(&mut mins, 1.0..=60.0)
                        .prefix("alle ")
                        .suffix(" min")
                        .step_by(0.5)
                        .custom_formatter(|n, _| komma(n, 1))
                        .custom_parser(|t| t.trim().replace(',', ".").parse().ok());
                    if ui.add(regler).changed() {
                        d.poll_interval_secs = (mins * 60.0) as u64;
                    }
                    ui.end_row();
                    oben(ui, "Prüfung");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut d.live_verify, "Kandidaten live über Keepa nachprüfen");
                        ui.checkbox(&mut d.only_lowest_90, "Nur Tiefstpreise der letzten 90 Tage");
                    });
                    ui.end_row();
                    ui.label("Mindestbewertung");
                    ui.add(
                        egui::Slider::new(&mut d.min_rating_stars, 0.0..=5.0)
                            .step_by(0.5)
                            .suffix(" ★")
                            .custom_formatter(|n, _| komma(n, 1))
                            .custom_parser(|t| t.trim().replace(',', ".").parse().ok()),
                    );
                    ui.end_row();
                    ui.end_row();
                }
            });

            if d.keepa_enabled {
                liste(ui, "Preistypen", |ui| {
                    for pt in PriceType::ALL {
                        let mut on = d.price_types.contains(&pt);
                        if ui.checkbox(&mut on, pt.label()).on_hover_text(pt.description()).changed() {
                            if on {
                                d.price_types.push(pt);
                            } else {
                                d.price_types.retain(|p| *p != pt);
                            }
                        }
                    }
                });
                liste(ui, "Kategorien", |ui| {
                    let mut remove = None;
                    for (i, c) in d.categories.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut c.enabled, &c.name);
                            ui.label(RichText::new(c.id.to_string()).small().color(TEXT_MUTED));
                            if ui.small_button("Entfernen").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        d.categories.remove(i);
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.new_cat_name).hint_text("Name").desired_width(140.0));
                        ui.add(egui::TextEdit::singleline(&mut self.new_cat_id).hint_text("Browse-Node-ID").desired_width(130.0));
                        let id = self.new_cat_id.trim().parse::<u64>();
                        if ui.add_enabled(id.is_ok(), egui::Button::new("Hinzufügen")).clicked()
                            && let Ok(id) = id
                        {
                            let name = self.new_cat_name.trim();
                            d.categories.push(Category {
                                id,
                                name: if name.is_empty() { self.new_cat_id.clone() } else { name.to_string() },
                                enabled: true,
                            });
                            self.new_cat_name.clear();
                            self.new_cat_id.clear();
                        }
                    });
                });
            }

            abschnitt(ui, "Telegram und Discord", accent, |ui| {
                ui.label("Telegram");
                ui.checkbox(&mut d.telegram_enabled, "Neue Deals an einen Telegram-Bot schicken");
                ui.end_row();
                ui.label("Bot-Token");
                ui.add(egui::TextEdit::singleline(&mut d.telegram_token).password(true).hint_text("von @BotFather").desired_width(320.0));
                ui.end_row();
                ui.label("Chat-ID");
                ui.add(egui::TextEdit::singleline(&mut d.telegram_chat).hint_text("etwa 123456789").desired_width(160.0));
                ui.end_row();
                ui.label("Discord");
                ui.checkbox(&mut d.discord_enabled, "Neue Deals an einen Discord-Webhook schicken");
                ui.end_row();
                ui.label("Webhook");
                ui.add(
                    egui::TextEdit::singleline(&mut d.discord_webhook)
                        .password(true)
                        .hint_text("https://discord.com/api/webhooks/…")
                        .desired_width(f32::INFINITY),
                );
                ui.end_row();
                ui.label("");
                hinweis(
                    ui,
                    "Telegram: Bot bei @BotFather anlegen und ihm einmal schreiben, die Chat-ID zeigt etwa @userinfobot. Discord: Kanal bearbeiten, Integrationen, Webhooks. Höchstens zehn Meldungen je Runde, der Rest als Zusammenfassung.",
                );
                ui.end_row();
                ui.label("");
                if ui.button("Testnachricht senden").on_hover_text("Mit den Angaben oben, auch ungespeichert. Ergebnis im Protokoll").clicked() {
                    test_senden = true;
                }
                ui.end_row();
            });

            abschnitt(ui, "Benachrichtigungen", accent, |ui| {
                ui.label("Windows");
                ui.checkbox(&mut d.notifications, "Benachrichtigungen anzeigen");
                ui.end_row();
                ui.label("Ruhezeit");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut d.ruhe_an, "von");
                    ui.add_enabled(d.ruhe_an, egui::DragValue::new(&mut d.ruhe_von).range(0..=23).suffix(" Uhr"));
                    ui.label("bis");
                    ui.add_enabled(d.ruhe_an, egui::DragValue::new(&mut d.ruhe_bis).range(0..=23).suffix(" Uhr"));
                })
                .response
                .on_hover_text("Keine Windows-Meldungen, Telegram- oder Discord-Nachrichten. Neue Deals landen trotzdem in der Liste");
                ui.end_row();
                ui.label("Gelesen");
                ui.checkbox(&mut d.gelesen_beim_oeffnen, "Deal beim Öffnen im Browser als gelesen markieren");
                ui.end_row();
                ui.label("Erneut melden");
                ui.add(egui::Slider::new(&mut d.renotify_drop_pct, 0..=30).prefix("ab weiteren ").suffix(" %"));
                ui.end_row();
                ui.label("Partner-Tag");
                ui.add(egui::TextEdit::singleline(&mut d.partner_tag).hint_text("optional, etwa meintag-21"));
                ui.end_row();
            });

            ui.add_space(22.0);
            self.save_bar(ui);
            ui.add_space(22.0);
            theme::section_title(ui, "Daten", accent);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if theme::action_button(ui, "Gemeldete Deals löschen", RED).clicked() {
                    self.send(Command::ClearHistory);
                    self.deals.clear();
                    self.deals_stand += 1;
                }
                ui.add_space(8.0);
                ui.label(RichText::new(Config::dir().display().to_string()).small().color(TEXT_MUTED));
            });
            ui.add_space(12.0);
        });
        if test_senden {
            self.send(Command::TestNachricht(Box::new(self.draft.clone())));
            self.save_msg = Some((Instant::now(), "Testnachricht unterwegs · Ergebnis im Protokoll".into()));
        }
    }

    fn log_view(&mut self, ui: &mut egui::Ui) {
        if self.log.is_empty() {
            ui.label(RichText::new("Noch keine Einträge").color(TEXT_MUTED));
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (t, level, msg) in &self.log {
                let color = match level {
                    Level::Info => theme::TEXT_SOFT,
                    Level::Warn => YELLOW,
                    Level::Error => RED,
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(t.format("%H:%M:%S").to_string()).monospace().size(12.0).color(TEXT_MUTED));
                    ui.label(RichText::new(msg).monospace().size(12.0).color(color));
                });
            }
        });
    }
}

impl eframe::App for DealApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        self.ausschluss_aktualisieren();
        // Countdowns in der Seitenleiste aktualisieren.
        ui.ctx().request_repaint_after(Duration::from_secs(1));

        // Der Titel erscheint auch im Tab der App-Umgebung.
        let unread = self.unread_count();
        let title = if unread > 0 { format!("{APP_NAME} · {unread} ungelesen") } else { APP_NAME.to_string() };
        if title != self.fenstertitel {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.fenstertitel = title;
        }

        let bar = egui::Frame::new().fill(theme::BAR).inner_margin(egui::Margin::symmetric(10, 6));
        egui::Panel::top("top").frame(bar).show(ui, |ui| self.kopfleiste(ui));
        let side = egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(8, 0));
        egui::Panel::left("nav").frame(side).resizable(false).exact_size(200.0).show(ui, |ui| self.seitenleiste(ui));
        let central = egui::Frame::central_panel(&ui.ctx().global_style()).inner_margin(egui::Margin { left: 20, right: 16, top: 14, bottom: 10 });
        egui::CentralPanel::default().frame(central).show(ui, |ui| {
            let titel = match self.seite {
                Seite::Deals => "Deals",
                Seite::Gelesen => "Gelesen",
                Seite::Merkliste => "Merkliste",
                Seite::Einstellungen => "Einstellungen",
                Seite::Protokoll => "Protokoll",
            };
            theme::page_title(ui, titel, self.accent);
            ui.add_space(8.0);
            match self.seite {
                Seite::Deals => self.deal_list(ui, false),
                Seite::Gelesen => self.deal_list(ui, true),
                Seite::Merkliste => self.watchlist_view(ui),
                Seite::Einstellungen => self.settings(ui),
                Seite::Protokoll => self.log_view(ui),
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Bausteine
// ---------------------------------------------------------------------------

/// Zahl in der Seitenleiste wie in PC-Check: Zahl kräftig, Text leise
fn zaehler(ui: &mut egui::Ui, n: usize, text: &str, farbe: Color32) {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.label(RichText::new(n.to_string()).strong().color(farbe));
        ui.label(RichText::new(text).color(TEXT_MUTED));
    });
}

fn status_zeile(ui: &mut egui::Ui, text: &str, farbe: Color32) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.label(RichText::new(text).small().color(farbe))
    })
    .inner
}

/// Breite der Beschriftungsspalte in den Einstellungen
const SPALTE: f32 = 170.0;
const SPALTEN_ABSTAND: f32 = 24.0;

/// Abschnitt der Einstellungen: Titel im Akzent, darunter Formular in zwei Spalten
fn abschnitt(ui: &mut egui::Ui, titel: &str, accent: Color32, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(18.0);
    theme::section_title(ui, titel, accent);
    ui.add_space(4.0);
    egui::Grid::new(titel).num_columns(2).spacing([SPALTEN_ABSTAND, 8.0]).min_col_width(SPALTE).show(ui, body);
}

/// Lange Liste unter einem Abschnitt, Beschriftung oben und auf der Linie der Formularfelder.
/// Ein Grid zentriert jede Zelle senkrecht, die Beschriftung wäre dort mitten in der Liste.
fn liste(ui: &mut egui::Ui, titel: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(8.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = SPALTEN_ABSTAND;
        ui.allocate_ui_with_layout(vec2(SPALTE, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(SPALTE);
            ui.label(titel);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            body(ui);
        });
    });
}

/// Beschriftung oben in der Zeile, für Felder über mehrere Zeilen
fn oben(ui: &mut egui::Ui, text: &str) {
    ui.vertical(|ui| {
        ui.add_space(3.0);
        ui.label(text);
    });
}

/// Zahl mit Dezimalkomma für Schieberegler
fn komma(n: f64, stellen: usize) -> String {
    format!("{n:.stellen$}").replace('.', ",")
}

fn hinweis(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small().color(TEXT_MUTED)).wrap());
}

/// Hauptaktion in Zeilenhöhe: Fläche #2e2e2f, Text in `farbe`, bei Hover gefüllt.
/// Wie `theme::action_button`, nur so hoch wie normale Schaltflächen.
fn haupt_knopf(ui: &mut egui::Ui, text: &str, farbe: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(13.5), Color32::PLACEHOLDER);
    let h = ui.spacing().interact_size.y;
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 24.0, h), Sense::click());
    let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), theme::EASE);
    let fill = theme::HOVER.lerp_to_gamma(farbe, t);
    let text_farbe = if resp.is_pointer_button_down_on() { Color32::WHITE } else { farbe.lerp_to_gamma(Color32::WHITE, t) };
    ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS), fill);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, text_farbe);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Kleines Etikett: 1-px-Rahmen, Text 11 px. Farbig nur, wenn es etwas bedeutet.
fn chip(ui: &mut egui::Ui, text: &str, farbe: Option<Color32>) {
    let (rahmen, schrift) = match farbe {
        Some(f) => (theme::mix(BORDER, f, 0.55), f),
        None => (BORDER, TEXT_MUTED),
    };
    egui::Frame::new()
        .stroke(Stroke::new(1.0, rahmen))
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).color(schrift));
        });
}

/// Karte wie im Theme: Fläche #141414, Rahmen #262626, bei Hover heller mit Rahmen im Akzent.
/// `kante` zeichnet eine farbige Kante links, etwa Blau für neue Deals.
fn karte<R>(ui: &mut egui::Ui, id: egui::Id, accent: Color32, kante: Option<Color32>, inhalt: impl FnOnce(&mut egui::Ui, bool) -> R) -> R {
    let hover = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let t = ui.ctx().animate_bool_with_time(id.with("h"), hover, theme::EASE);
    let r = egui::Frame::new()
        .fill(theme::CARD.lerp_to_gamma(theme::CARD_HOVER, t))
        .stroke(Stroke::new(1.0, BORDER.lerp_to_gamma(accent, t)))
        .corner_radius(theme::RADIUS)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            inhalt(ui, hover)
        });
    let rect = r.response.rect;
    if let Some(k) = kante {
        ui.painter().rect_filled(Rect::from_min_max(rect.min + vec2(1.0, 8.0), pos2(rect.min.x + 3.0, rect.max.y - 8.0)), 0.0, k);
    }
    let jetzt = ui.rect_contains_pointer(rect);
    if jetzt != hover {
        ui.ctx().data_mut(|d| d.insert_temp(id, jetzt));
        ui.ctx().request_repaint();
    }
    r.inner
}

fn thumbnail(ui: &mut egui::Ui, url: Option<&str>, size: f32) {
    let size = Vec2::splat(size);
    match url {
        Some(url) => {
            ui.add(egui::Image::new(url).fit_to_exact_size(size).corner_radius(theme::RADIUS));
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect(rect, CornerRadius::same(theme::RADIUS), theme::SURFACE, Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Kein Bild", FontId::proportional(10.0), TEXT_MUTED);
        }
    }
}

fn watch_item_header(ui: &mut egui::Ui, item: &WatchItem, titel_farbe: Color32) {
    let title = item.title.clone().unwrap_or_else(|| format!("{} · noch nicht geprüft", item.asin));
    ui.add(egui::Label::new(RichText::new(title).size(14.0).color(titel_farbe)).wrap());
    ui.horizontal_wrapped(|ui| {
        match item.last_price {
            Some(p) => {
                let hit = item.target.is_some_and(|t| p <= t);
                let color = if hit { GREEN } else { theme::TEXT_STRONG };
                ui.label(RichText::new(eur(p)).size(18.0).strong().color(color));
            }
            None if item.last_checked.is_some() && item.last_error.is_none() => {
                ui.label(RichText::new("nicht verfügbar").color(YELLOW));
            }
            None => {}
        }
        let s = &item.stats;
        let mut teile = Vec::new();
        if let Some(avg) = s.avg {
            teile.push(format!("Ø {}", eur(avg)));
        }
        if let (Some(min), Some(max)) = (s.min, s.max) {
            teile.push(format!("Tief {} · Hoch {}", eur(min), eur(max)));
        }
        teile.push(format!("{} Messungen", s.samples));
        if let Some(seller) = &item.seller {
            teile.push(format!("Verkauf {seller}"));
        }
        ui.label(RichText::new(teile.join(" · ")).color(TEXT_MUTED));
    });
}

fn ago(now: i64, t: i64) -> String {
    let s = (now - t).max(0);
    match s {
        0..60 => "gerade eben".into(),
        60..3600 => format!("vor {} Min.", s / 60),
        3600..86400 => format!("vor {} Std.", s / 3600),
        _ => format!("vor {} Tagen", s / 86400),
    }
}

fn countdown(next: Instant) -> String {
    let secs = next.saturating_duration_since(Instant::now()).as_secs();
    if secs == 0 { "läuft".into() } else { format!("nächste in {}:{:02}", secs / 60, secs % 60) }
}

fn local_hm(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default()
}

fn local_date(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%d.%m. %H:%M").to_string())
        .unwrap_or_default()
}

/// Einfaches Liniendiagramm des eigenen Preisverlaufs.
fn price_chart(ui: &mut egui::Ui, points: &[(i64, i64)], target: Option<i64>) {
    if points.len() < 2 {
        ui.label(RichText::new("Noch zu wenige Messungen für ein Diagramm").small().color(TEXT_MUTED));
        return;
    }
    let (w, h) = (ui.available_width().min(700.0), 120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(rect, CornerRadius::same(theme::RADIUS), theme::BG, Stroke::new(1.0, BORDER), egui::StrokeKind::Inside);

    let t0 = points[0].0;
    let t1 = points[points.len() - 1].0.max(t0 + 1);
    let mut lo = points.iter().map(|p| p.1).min().unwrap_or(0);
    let mut hi = points.iter().map(|p| p.1).max().unwrap_or(0);
    if let Some(t) = target {
        lo = lo.min(t);
        hi = hi.max(t);
    }
    let pad = ((hi - lo) / 10).max(100);
    let (lo, hi) = (lo - pad, hi + pad);
    let inner = rect.shrink2(Vec2::new(8.0, 14.0));
    let to_pos = |t: i64, p: i64| {
        pos2(
            inner.left() + (t - t0) as f32 / (t1 - t0) as f32 * inner.width(),
            inner.bottom() - (p - lo) as f32 / (hi - lo) as f32 * inner.height(),
        )
    };
    if let Some(t) = target {
        let y = to_pos(t0, t).y;
        painter.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], Stroke::new(1.0, GREEN.gamma_multiply(0.6)));
    }
    // Treppenlinie: ein Preis gilt bis zur nächsten Messung.
    let mut line = Vec::with_capacity(points.len() * 2);
    for (i, (t, p)) in points.iter().enumerate() {
        if i > 0 {
            line.push(to_pos(*t, points[i - 1].1));
        }
        line.push(to_pos(*t, *p));
    }
    painter.add(egui::Shape::line(line, Stroke::new(2.0, BLUE)));
    let font = FontId::proportional(11.0);
    painter.text(rect.left_top() + Vec2::new(6.0, 2.0), egui::Align2::LEFT_TOP, eur(hi - pad), font.clone(), TEXT_MUTED);
    painter.text(rect.left_bottom() + Vec2::new(6.0, -2.0), egui::Align2::LEFT_BOTTOM, eur(lo + pad), font.clone(), TEXT_MUTED);
    painter.text(
        rect.right_bottom() + Vec2::new(-6.0, -2.0),
        egui::Align2::RIGHT_BOTTOM,
        format!("{} Messungen seit {}", points.len(), local_date(t0)),
        font,
        TEXT_MUTED,
    );
}

struct CardCtx<'a> {
    cfg: &'a Config,
    category: cat::Category,
    now: i64,
    id: i64,
    found_at: i64,
    read: bool,
    is_new: bool,
    on_watchlist: bool,
    accent: Color32,
}

/// Zeichnet eine Deal-Karte; gibt ggf. einen Befehl an den Worker zurück.
fn deal_card(ui: &mut egui::Ui, c: &CardCtx, d: &FoundDeal) -> Option<Command> {
    let mut action = None;
    let mut geoeffnet = false;
    let kante = c.is_new.then_some(BLUE);
    karte(ui, egui::Id::unique(("deal", c.id)), c.accent, kante, |ui, hover| {
        ui.horizontal(|ui| {
            thumbnail(ui, d.image_url.as_deref(), 88.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                let titel_farbe = if hover { c.accent } else { TEXT };
                // Rechtsklick auf den Titel: Link oder Titel kopieren. Feste ID, damit das Menü beim Verschieben offen bleibt
                let titel = ui.push_id(("titel", c.id), |ui| ui.add(egui::Label::new(RichText::new(&d.title).size(15.0).color(titel_farbe)).wrap().sense(Sense::click()))).inner;
                titel.context_menu(|ui| {
                    if let Some(link) = deal_app::kanaele::link(c.cfg, d)
                        && ui.button("Link kopieren").clicked()
                    {
                        ui.ctx().copy_text(link);
                        ui.close();
                    }
                    if ui.button("Titel kopieren").clicked() {
                        ui.ctx().copy_text(d.title.clone());
                        ui.close();
                    }
                });
                ui.add_space(2.0);
                price_row(ui, d);
                ui.add_space(2.0);
                if let Some(m) = badges(ui, c, d) {
                    action = Some(Command::HaendlerAusschliessen(m));
                }
                if let Some(w) = &d.warehouse_comment {
                    ui.label(RichText::new(w).italics().small().color(TEXT_MUTED));
                }
                if let Some(n) = &d.note {
                    ui.label(RichText::new(n).small().color(TEXT_MUTED));
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    // Hauptaktion: das Angebot öffnen
                    let haupt = hauptaktion(d);
                    match &haupt {
                        Haupt::Suche => {
                            if haupt_knopf(ui, "Auf Amazon suchen", c.accent).clicked() {
                                let q = d.title.replace("[DEMO] ", "").replace(' ', "+");
                                geoeffnet = true;
                            let _ = open::that(format!("https://www.amazon.de/s?k={q}"));
                            }
                        }
                        Haupt::Link(label, url) => {
                            if haupt_knopf(ui, label, c.accent).clicked() {
                                geoeffnet = true;
                            let _ = open::that(url);
                            }
                        }
                        Haupt::Amazon => {
                            if haupt_knopf(ui, "Bei Amazon öffnen", c.accent).clicked() {
                                geoeffnet = true;
                            let _ = open::that(c.cfg.product_url(&d.asin));
                            }
                        }
                        Haupt::Keine => {}
                    }

                    let (label, hover_text) =
                        if c.read { ("Ungelesen", "Zurück in Deals verschieben") } else { ("Gelesen", "In Gelesen verschieben") };
                    if ui.button(label).on_hover_text(hover_text).clicked() {
                        action = Some(Command::MarkRead(vec![c.id], !c.read));
                    }
                    if !d.demo && !d.asin.is_empty() {
                        if !matches!(haupt, Haupt::Amazon) && ui.button("Bei Amazon öffnen").clicked() {
                            geoeffnet = true;
                            let _ = open::that(c.cfg.product_url(&d.asin));
                        }
                        if let Some(k) = d.keepa_url()
                            && ui.button("Keepa-Verlauf").clicked()
                        {
                            let _ = open::that(k);
                        }
                        if ui.button("Geizhals").on_hover_text("Preisvergleich bei Geizhals").clicked() {
                            let _ = open::that(crate::deals::geizhals_url(&d.title));
                        }
                        if ui.button("idealo").on_hover_text("Preisvergleich bei idealo").clicked() {
                            let _ = open::that(crate::deals::idealo_url(&d.title));
                        }
                        if c.cfg.amazon_enabled && !c.on_watchlist && ui.button("Auf Merkliste").clicked() {
                            action = Some(Command::AddWatch { input: d.asin.clone(), target: None, title: Some(d.title.clone()) });
                        }
                    }
                    let when = if d.seen_at > 0 && (d.seen_at - c.found_at).abs() > 60 {
                        format!("gefunden {} · Beitrag {}", ago(c.now, c.found_at), ago(c.now, d.seen_at))
                    } else {
                        format!("gefunden {}", ago(c.now, c.found_at))
                    };
                    ui.add_space(4.0);
                    ui.label(RichText::new(when).small().color(TEXT_MUTED));
                });
            });
        });
    });
    // Geöffnet heißt gesehen: auf Wunsch gleich nach Gelesen
    if geoeffnet && c.cfg.gelesen_beim_oeffnen && !c.read && action.is_none() {
        action = Some(Command::MarkRead(vec![c.id], true));
    }
    action
}

enum Haupt {
    /// Demo: Titel auf Amazon suchen
    Suche,
    /// Beitrag oder ausländischer Shop
    Link(String, String),
    Amazon,
    Keine,
}

fn hauptaktion(d: &FoundDeal) -> Haupt {
    if d.demo {
        return Haupt::Suche;
    }
    match (d.kind, &d.url, &d.merchant) {
        (SourceKind::Feed, Some(url), _) => Haupt::Link("Deal öffnen".into(), url.clone()),
        (SourceKind::EuPrice, Some(url), Some(m)) => Haupt::Link(format!("Bei {m} öffnen"), url.clone()),
        _ if !d.asin.is_empty() => Haupt::Amazon,
        _ => Haupt::Keine,
    }
}

/// Preis, durchgestrichener Vergleichspreis und Rabatt, darunter die Herkunft des Vergleichspreises.
fn price_row(ui: &mut egui::Ui, d: &FoundDeal) {
    ui.horizontal_wrapped(|ui| {
        if let Some(p) = d.price {
            ui.label(RichText::new(eur(p)).size(22.0).strong().color(GREEN));
        }
        if let Some(r) = d.reference {
            ui.label(RichText::new("statt").color(TEXT_MUTED));
            ui.label(RichText::new(eur(r)).size(15.0).strikethrough().color(TEXT_MUTED));
        }
        if let Some(x) = d.discount_pct
            && x > 0.0
        {
            ui.label(RichText::new(format!("-{x:.0} %")).size(17.0).strong().color(if x >= 35.0 { RED } else { YELLOW }));
        }
        if let (Some(p), Some(r)) = (d.price, d.reference)
            && p < r
        {
            ui.label(RichText::new(format!("spart {}", eur(r - p))).color(theme::TEXT_SOFT));
        }
    });
    let mut parts = Vec::new();
    if d.reference.is_some() {
        // "Vergleichspreis laut Beitrag" nicht als "Vergleich Vergleichspreis …" zeigen
        let l = &d.reference_label;
        parts.push(if l.to_lowercase().starts_with("vergleich") { l.clone() } else { format!("Vergleich {l}") });
    } else if d.price.is_some() {
        parts.push("kein Vergleichspreis bekannt".to_string());
    }
    if let Some(a180) = d.avg180 {
        parts.push(format!("Ø 180 Tage {}", eur(a180)));
    }
    if let Some(min) = d.all_time_min {
        parts.push(format!("Tiefstpreis {}", eur(min)));
    }
    if !parts.is_empty() {
        ui.label(RichText::new(parts.join(" · ")).small().color(TEXT_MUTED));
    }
}

/// Etiketten: Zustände farbig, Herkunft und Kategorie leise.
/// Etiketten des Deals. Rechtsklick auf den Händler bietet an, ihn auszuschließen: dann dessen Name.
fn badges(ui: &mut egui::Ui, c: &CardCtx, d: &FoundDeal) -> Option<String> {
    let mut ausschliessen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if d.demo {
            chip(ui, "Demo", Some(YELLOW));
        }
        if c.is_new {
            chip(ui, "Neu", Some(BLUE));
        }
        if d.target_reached {
            chip(ui, "Wunschpreis", Some(GREEN));
        }
        if d.is_all_time_low {
            chip(ui, "★ Tiefstpreis", Some(RED));
        } else if d.is_lowest90 {
            chip(ui, "Tiefstpreis 90 Tage", Some(YELLOW));
        }
        if let Some(end) = d.lightning_end
            && end > c.now
        {
            chip(ui, &format!("Blitzangebot bis {}", local_hm(end)), Some(RED));
        }
        if d.verified_live {
            let label = if d.kind == SourceKind::Keepa { "Live geprüft · Keepa" } else { "Auf Amazon geprüft" };
            chip(ui, label, Some(GREEN));
        }
        chip(ui, &c.category.path(), None);
        chip(ui, &d.source, None);
        if let Some(m) = &d.merchant
            && d.kind == SourceKind::Feed
        {
            // Feste ID je Deal: Kommen neue Deals dazu, verschiebt sich die Karte, das Menü bleibt trotzdem offen
            let r = ui
                .push_id(("haendler", c.id), |ui| {
                    egui::Frame::new()
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(theme::RADIUS)
                        .inner_margin(egui::Margin::symmetric(6, 1))
                        .show(ui, |ui| ui.add(egui::Label::new(RichText::new(m).size(11.0).color(TEXT_MUTED)).sense(Sense::click())))
                        .inner
                })
                .inner;
            r.on_hover_text("Rechtsklick: Händler ausschließen").context_menu(|ui| {
                if ui.button(format!("{m} ausschließen")).clicked() {
                    ausschliessen = Some(m.clone());
                    ui.close();
                }
            });
        }
        if let Some(pt) = d.price_type
            && d.kind == SourceKind::Keepa
        {
            chip(ui, pt.label(), None);
        }
        if let Some(seller) = &d.seller {
            chip(ui, &format!("Verkauf {seller}"), None);
        }
        if let Some(p) = d.drop_48h_pct {
            chip(ui, &format!("-{p} % in 48 h"), None);
        }
    });
    ausschliessen
}

/// Sortierung der Merkliste
#[derive(Clone, Copy, PartialEq, Debug)]
enum MerkSort {
    Neueste,
    Wunschpreis,
    UnterSchnitt,
    Titel,
}

impl MerkSort {
    const ALLE: [MerkSort; 4] = [MerkSort::Neueste, MerkSort::Wunschpreis, MerkSort::UnterSchnitt, MerkSort::Titel];
    fn name(self) -> &'static str {
        match self {
            MerkSort::Neueste => "Zuletzt hinzugefügt",
            MerkSort::Wunschpreis => "Am nächsten am Wunschpreis",
            MerkSort::UnterSchnitt => "Am weitesten unter Ø",
            MerkSort::Titel => "Titel A–Z",
        }
    }
}

/// Reihenfolge der Merkliste als Indizes. Artikel ohne die nötigen Werte stehen hinten.
fn merk_reihenfolge(items: &[WatchItem], sort: MerkSort) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..items.len()).collect();
    let verhaeltnis = |it: &WatchItem, bezug: Option<i64>| match (it.last_price, bezug) {
        (Some(p), Some(b)) if b > 0 => p as f64 / b as f64,
        _ => f64::INFINITY,
    };
    match sort {
        MerkSort::Neueste => {}
        MerkSort::Wunschpreis => idx.sort_by(|&a, &b| verhaeltnis(&items[a], items[a].target).total_cmp(&verhaeltnis(&items[b], items[b].target))),
        MerkSort::UnterSchnitt => idx.sort_by(|&a, &b| verhaeltnis(&items[a], items[a].stats.avg).total_cmp(&verhaeltnis(&items[b], items[b].stats.avg))),
        MerkSort::Titel => idx.sort_by_cached_key(|&i| items[i].title.as_deref().unwrap_or(&items[i].asin).to_lowercase()),
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(asin: &str, preis: Option<i64>, wunsch: Option<i64>, schnitt: Option<i64>) -> WatchItem {
        let mut it = WatchItem { asin: asin.into(), title: Some(asin.into()), last_price: preis, target: wunsch, ..Default::default() };
        it.stats.avg = schnitt;
        it
    }

    #[test]
    fn merkliste_sortieren() {
        let items = vec![
            item("c", Some(150), Some(100), Some(200)),
            item("a", Some(105), Some(100), Some(100)),
            item("b", None, Some(100), None),
        ];
        assert_eq!(merk_reihenfolge(&items, MerkSort::Neueste), vec![0, 1, 2]);
        assert_eq!(merk_reihenfolge(&items, MerkSort::Wunschpreis), vec![1, 0, 2], "1,05 vor 1,5, ohne Preis hinten");
        assert_eq!(merk_reihenfolge(&items, MerkSort::UnterSchnitt), vec![0, 1, 2], "0,75 vor 1,05");
        assert_eq!(merk_reihenfolge(&items, MerkSort::Titel), vec![1, 2, 0]);
    }
}

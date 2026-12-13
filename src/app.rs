//! egui-Oberfläche: Deal-Liste, Merkliste, Einstellungen, Status und Protokoll.

use crate::config::{Category, Config, FeedSource, PriceType, SortOrder};
use crate::deals::{FoundDeal, SourceKind, eur, parse_euro};
use crate::keepa::TokenStatus;
use crate::store::{Store, StoredDeal, WatchItem};
use crate::worker::{self, AmazonState, Command, Event, Level, WorkerHandle};
use deal_app::category::{self as cat, MainCategory};
use eframe::egui::{self, Color32, RichText, Vec2};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const GREEN: Color32 = Color32::from_rgb(80, 200, 120);
const ORANGE: Color32 = Color32::from_rgb(255, 170, 60);
const RED: Color32 = Color32::from_rgb(240, 90, 90);
const BLUE: Color32 = Color32::from_rgb(100, 160, 255);
const MAX_LOG: usize = 300;
const MAX_DEALS: usize = 500;

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Deals,
    Read,
    Watchlist,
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

pub struct DealApp {
    cfg: Config,
    draft: Config,
    worker: WorkerHandle,
    tab: Tab,
    deals: Vec<StoredDeal>,
    /// Eigene Datenbankverbindung, um "gelesen" sofort zu speichern.
    store: Option<Store>,
    watchlist: Vec<WatchItem>,
    watch_asins: HashSet<String>,
    started_at: i64,
    log: VecDeque<(chrono::DateTime<chrono::Local>, Level, String)>,
    tokens: Option<TokenStatus>,
    busy: bool,
    feeds_next: Option<Instant>,
    keepa_next: Option<Instant>,
    amazon: AmazonState,
    show_settings: bool,
    show_log: bool,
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
}

impl DealApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let cfg = Config::load();
        let db_path = Config::dir().join("deals.db");
        let ctx = cc.egui_ctx.clone();
        let worker = worker::spawn(
            cfg.clone(),
            db_path.clone(),
            Some(Box::new(move || ctx.request_repaint())),
        );
        let store = Store::open(&db_path).ok();
        Self {
            draft: cfg.clone(),
            cfg,
            worker,
            tab: Tab::Deals,
            deals: Vec::new(),
            store,
            watchlist: Vec::new(),
            watch_asins: HashSet::new(),
            started_at: chrono::Utc::now().timestamp(),
            log: VecDeque::new(),
            tokens: None,
            busy: false,
            feeds_next: None,
            keepa_next: None,
            amazon: AmazonState::default(),
            show_settings: false,
            show_log: false,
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
        }
    }

    fn handle_events(&mut self) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                Event::History(h) => self.deals = h,
                Event::NewDeals(mut new) => {
                    new.append(&mut self.deals);
                    self.deals = new;
                    self.deals.truncate(MAX_DEALS);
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
                    if level == Level::Error {
                        self.show_log = true;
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

    /// Deal anzeigen? (ausgeschlossene Händler werden auch nachträglich ausgeblendet)
    fn shown(&self, d: &FoundDeal) -> bool {
        !self.cfg.merchant_excluded(d.merchant.as_deref(), &d.title)
    }

    fn unread_count(&self) -> usize {
        self.deals
            .iter()
            .filter(|s| !s.read && self.shown(&s.deal))
            .count()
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
        let saved = self
            .store
            .as_ref()
            .is_some_and(|s| s.set_read(&ids, read).is_ok());
        if !saved {
            self.send(Command::MarkRead(ids, read));
        }
    }

    fn apply_settings(&mut self) {
        self.cfg = self.draft.clone();
        let msg = match self.cfg.save() {
            Ok(()) => "Gespeichert".to_string(),
            Err(e) => format!("Speichern fehlgeschlagen: {e}"),
        };
        self.save_msg = Some((Instant::now(), msg));
        self.send(Command::UpdateConfig(Box::new(self.cfg.clone())));
    }

    // -----------------------------------------------------------------------
    // Kopfzeile
    // -----------------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Deal-App");
            ui.label(RichText::new("Amazon.de · PC & Elektronik").weak());
            ui.separator();

            if self.cfg.feeds_enabled {
                let n = self.cfg.active_feeds().len();
                let next = self.feeds_next.map(countdown).unwrap_or_default();
                ui.label(format!("Feeds: {n} aktiv · {next}"));
            } else {
                ui.label(RichText::new("Feeds: aus").weak());
            }
            ui.separator();

            if self.cfg.amazon_enabled {
                if let Some(until) = self.amazon.paused_until {
                    ui.label(
                        RichText::new(format!("Amazon: pausiert bis {}", local_hm(until)))
                            .color(ORANGE),
                    )
                    .on_hover_text(
                        "Amazon hat eine Bot-Prüfung angezeigt. Die App wartet und versucht es später erneut.",
                    );
                } else {
                    let mut s = format!("Amazon: {} auf Merkliste", self.watchlist.len());
                    if self.amazon.queue > 0 {
                        s.push_str(&format!(" · {} Prüfungen offen", self.amazon.queue));
                    }
                    let hover = match self.amazon.last_ok {
                        Some(t) => format!("Letzter erfolgreicher Abruf: {}", local_hm(t)),
                        None => "Noch kein erfolgreicher Abruf".into(),
                    };
                    ui.label(s).on_hover_text(hover);
                }
            } else {
                ui.label(RichText::new("Amazon: aus").weak());
            }

            if self.cfg.demo_mode {
                ui.separator();
                if ui
                    .button(RichText::new("DEMO-MODUS ✕").color(ORANGE).strong())
                    .on_hover_text("Klicken, um den Demo-Modus auszuschalten")
                    .clicked()
                {
                    self.draft = self.cfg.clone();
                    self.draft.demo_mode = false;
                    self.apply_settings();
                }
            } else if self.cfg.keepa_active() {
                ui.separator();
                match self.tokens {
                    Some(t) => {
                        let color = if t.tokens_left < 10 { ORANGE } else { GREEN };
                        ui.label(
                            RichText::new(format!("Keepa: {} Tokens", t.tokens_left)).color(color),
                        )
                        .on_hover_text(format!(
                            "Nachschub: {} pro Minute (nächster in {} s)",
                            t.refill_rate,
                            t.refill_in_ms / 1000
                        ));
                    }
                    None => {
                        ui.label("Keepa: aktiv");
                    }
                }
                if let Some(next) = self.keepa_next {
                    ui.label(RichText::new(countdown(next)).weak());
                }
            }
            if self.busy {
                ui.spinner();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .selectable_label(self.show_settings, "⚙ Einstellungen")
                    .clicked()
                {
                    self.show_settings = !self.show_settings;
                    self.draft = self.cfg.clone();
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("⟳ Jetzt prüfen"))
                    .clicked()
                {
                    self.send(Command::PollNow);
                }
                if ui.selectable_label(self.show_log, "Protokoll").clicked() {
                    self.show_log = !self.show_log;
                }
            });
        });
    }

    // -----------------------------------------------------------------------
    // Deal-Liste
    // -----------------------------------------------------------------------

    /// Deal-Liste; `read_tab` = Tab "Gelesen" (nur gelesene), sonst nur ungelesene.
    fn deal_list(&mut self, ui: &mut egui::Ui, read_tab: bool) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Titel filtern, z. B. SSD, RTX, Monitor")
                    .desired_width(220.0),
            );
            egui::ComboBox::from_id_salt("source_filter")
                .selected_text(match self.source_filter {
                    SourceFilter::All => "Alle Quellen",
                    SourceFilter::Feeds => "Deal-Feeds",
                    SourceFilter::Watchlist => "Merkliste",
                    SourceFilter::Keepa => "Keepa",
                    SourceFilter::Eu => "EU-Preise",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.source_filter, SourceFilter::All, "Alle Quellen");
                    ui.selectable_value(&mut self.source_filter, SourceFilter::Feeds, "Deal-Feeds");
                    ui.selectable_value(
                        &mut self.source_filter,
                        SourceFilter::Watchlist,
                        "Merkliste",
                    );
                    ui.selectable_value(&mut self.source_filter, SourceFilter::Keepa, "Keepa");
                    ui.selectable_value(&mut self.source_filter, SourceFilter::Eu, "EU-Preise");
                });
            ui.label("Mind.-Rabatt:");
            ui.add(egui::Slider::new(&mut self.min_view_discount, 0.0..=80.0).suffix(" %"))
                .on_hover_text(
                    "Deals ohne bekannten Vergleichspreis werden nur bei 0 % angezeigt.",
                );
        });
        ui.horizontal(|ui| {
            // Anzahl je Kategorie (im aktuellen Tab) für die Auswahlliste.
            let mut counts: std::collections::HashMap<cat::Category, usize> = Default::default();
            for s in self
                .deals
                .iter()
                .filter(|s| s.read == read_tab && self.shown(&s.deal))
            {
                *counts.entry(s.category).or_default() += 1;
            }
            let main_count = |m: MainCategory| -> usize {
                m.subs().map(|c| counts.get(&c).copied().unwrap_or(0)).sum()
            };
            let total: usize = counts.values().sum();
            ui.label("Kategorie:");
            egui::ComboBox::from_id_salt("cat_filter")
                .width(260.0)
                .height(560.0)
                .selected_text(self.cat_filter.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.cat_filter,
                        CatFilter::All,
                        format!("Alle Kategorien ({total})"),
                    );
                    for m in MainCategory::ALL {
                        let n = main_count(m);
                        ui.selectable_value(
                            &mut self.cat_filter,
                            CatFilter::Main(m),
                            RichText::new(format!("{} ({n})", m.label())).strong(),
                        );
                        let subs: Vec<_> = m.subs().collect();
                        if subs.len() > 1 {
                            for c in subs {
                                let n = counts.get(&c).copied().unwrap_or(0);
                                ui.selectable_value(
                                    &mut self.cat_filter,
                                    CatFilter::Sub(c),
                                    format!("      {} ({n})", c.label()),
                                );
                            }
                        }
                    }
                });
            ui.label("Sortierung:");
            let mut sort = self.cfg.view_sort;
            egui::ComboBox::from_id_salt("sort_order")
                .selected_text(sort.label())
                .show_ui(ui, |ui| {
                    for o in SortOrder::ALL {
                        ui.selectable_value(&mut sort, o, o.label());
                    }
                });
            if sort != self.cfg.view_sort {
                self.cfg.view_sort = sort;
                self.draft.view_sort = sort;
                let _ = self.cfg.save();
            }
        });

        let needle = self.search.to_lowercase();
        let visible: Vec<usize> = self
            .deals
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.read == read_tab && self.shown(&s.deal) && self.cat_filter.matches(s.category)
            })
            .map(|(i, s)| (i, &s.deal))
            .filter(|(_, d)| {
                let source_ok = match self.source_filter {
                    SourceFilter::All => true,
                    SourceFilter::Feeds => d.kind == SourceKind::Feed,
                    SourceFilter::Watchlist => d.kind == SourceKind::Watchlist,
                    SourceFilter::Keepa => d.kind == SourceKind::Keepa,
                    SourceFilter::Eu => d.kind == SourceKind::EuPrice,
                };
                let discount_ok = self.min_view_discount <= 0.0
                    || d.discount_pct.unwrap_or(0.0) >= self.min_view_discount as f64;
                source_ok
                    && discount_ok
                    && (needle.is_empty() || d.title.to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        let mut visible = visible;
        self.sort_visible(&mut visible);

        ui.horizontal(|ui| {
            let ids: Vec<i64> = visible.iter().map(|i| self.deals[*i].id).collect();
            let (label, hover) = if read_tab {
                (
                    "↺ Alle angezeigten als ungelesen",
                    "Zurück in den Tab „Deals“ verschieben",
                )
            } else {
                (
                    "✓ Alle angezeigten als gelesen",
                    "In den Tab „Gelesen“ verschieben",
                )
            };
            if ui
                .add_enabled(!ids.is_empty(), egui::Button::new(label))
                .on_hover_text(hover)
                .clicked()
            {
                self.mark_read(ids, !read_tab);
            }
        });
        ui.separator();

        if visible.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                if read_tab {
                    ui.label(RichText::new("Noch keine gelesenen Deals.").size(18.0));
                    ui.label("Mit „✓ Gelesen“ an einem Deal landet er hier.");
                } else if self.deals.is_empty() {
                    ui.label(RichText::new("Noch keine Deals gefunden.").size(18.0));
                    ui.label("Die App prüft regelmäßig im Hintergrund und meldet sich per Windows-Benachrichtigung.");
                } else {
                    ui.label("Keine ungelesenen Deals (bzw. keine passen zum Filter).");
                }
            });
            return;
        }

        let now = chrono::Utc::now().timestamp();
        let mut actions = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in visible {
                    let s = &self.deals[i];
                    let ctx = CardCtx {
                        cfg: &self.cfg,
                        category: s.category,
                        now,
                        id: s.id,
                        found_at: s.found_at,
                        read: s.read,
                        is_new: !s.read && s.found_at >= self.started_at,
                        on_watchlist: self.watch_asins.contains(&s.deal.asin),
                    };
                    if let Some(a) = deal_card(ui, &ctx, &s.deal) {
                        actions.push(a);
                    }
                    ui.add_space(6.0);
                }
            });
        for a in actions {
            match a {
                Command::MarkRead(ids, read) => self.mark_read(ids, read),
                other => self.send(other),
            }
        }
    }

    // -----------------------------------------------------------------------
    // Merkliste
    // -----------------------------------------------------------------------

    fn watchlist_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.watch_input)
                    .hint_text("Amazon-Link oder ASIN einfügen")
                    .desired_width(380.0),
            );
            ui.label("Wunschpreis:");
            let target = ui.add(
                egui::TextEdit::singleline(&mut self.watch_target_input)
                    .hint_text("optional, z. B. 499")
                    .desired_width(110.0),
            );
            let enter = (input.lost_focus() || target.lost_focus())
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can_add = !self.watch_input.trim().is_empty();
            let clicked = ui
                .add_enabled(can_add, egui::Button::new("+ Hinzufügen"))
                .clicked();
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
        if !self.cfg.amazon_enabled {
            ui.label(
                RichText::new("Die Amazon-Abfrage ist in den Einstellungen ausgeschaltet.")
                    .color(ORANGE),
            );
        }
        ui.label(
            RichText::new(format!(
                "Jeder Artikel wird etwa alle {} Min. direkt auf amazon.de geprüft (höchstens ein Abruf pro {} s). \
                 Gemeldet wird bei erreichtem Wunschpreis oder mind. {} % unter dem Durchschnitt der eigenen \
                 Messungen (ab {} Messungen über 12 h).",
                self.cfg.watch_interval_mins,
                self.cfg.amazon_min_gap_secs,
                self.cfg.min_discount_pct,
                self.cfg.watch_min_samples
            ))
            .weak()
            .small(),
        );
        ui.separator();

        if self.watchlist.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Die Merkliste ist leer.").size(18.0));
                ui.label("Füge Artikel per Amazon-Link hinzu oder klicke bei einem Deal auf „Auf Merkliste“.");
            });
            return;
        }

        let now = chrono::Utc::now().timestamp();
        let mut actions: Vec<Command> = Vec::new();
        let mut open_chart: Option<String> = None;
        let mut close_chart = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for item in &self.watchlist {
                    egui::Frame::group(ui.style())
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                thumbnail(ui, item.image.as_deref(), 64.0);
                                ui.vertical(|ui| {
                                    watch_item_header(ui, item);
                                    ui.horizontal(|ui| {
                                        ui.label("Wunschpreis:");
                                        let editing = self
                                            .target_edit
                                            .as_ref()
                                            .is_some_and(|(a, _)| *a == item.asin);
                                        if editing {
                                            let (_, text) =
                                                self.target_edit.as_mut().expect("editing");
                                            let r = ui.add(
                                                egui::TextEdit::singleline(text)
                                                    .desired_width(80.0),
                                            );
                                            let enter = r.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            if ui.small_button("✓").clicked() || enter {
                                                actions.push(Command::SetTarget(
                                                    item.asin.clone(),
                                                    parse_euro(text),
                                                ));
                                                self.target_edit = None;
                                            }
                                        } else {
                                            let label =
                                                item.target.map(eur).unwrap_or_else(|| "–".into());
                                            if ui
                                                .small_button(label)
                                                .on_hover_text("Bearbeiten")
                                                .clicked()
                                            {
                                                let current = item
                                                    .target
                                                    .map(|t| format!("{},{:02}", t / 100, t % 100))
                                                    .unwrap_or_default();
                                                self.target_edit =
                                                    Some((item.asin.clone(), current));
                                            }
                                        }
                                        ui.separator();
                                        if ui.small_button("Bei Amazon öffnen").clicked() {
                                            let _ = open::that(self.cfg.product_url(&item.asin));
                                        }
                                        if ui.small_button("Jetzt prüfen").clicked() {
                                            actions.push(Command::CheckWatch(item.asin.clone()));
                                        }
                                        let chart_open = self
                                            .chart
                                            .as_ref()
                                            .is_some_and(|(a, _)| *a == item.asin);
                                        if ui.selectable_label(chart_open, "Verlauf").clicked() {
                                            if chart_open {
                                                close_chart = true;
                                            } else {
                                                open_chart = Some(item.asin.clone());
                                            }
                                        }
                                        if ui.small_button("Entfernen").clicked() {
                                            actions.push(Command::RemoveWatch(item.asin.clone()));
                                        }
                                        let checked = item
                                            .last_checked
                                            .map(|t| format!("geprüft {}", ago(now, t)))
                                            .unwrap_or_else(|| "wartet auf erste Prüfung".into());
                                        ui.label(RichText::new(checked).weak().small());
                                    });
                                    if let Some(err) = &item.last_error {
                                        ui.label(
                                            RichText::new(format!("Letzter Abruf: {err}"))
                                                .color(ORANGE)
                                                .small(),
                                        );
                                    }
                                    if let Some((asin, points)) = &self.chart
                                        && *asin == item.asin
                                    {
                                        price_chart(ui, points, item.target);
                                    }
                                });
                            });
                        });
                    ui.add_space(6.0);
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

    // -----------------------------------------------------------------------
    // Einstellungen
    // -----------------------------------------------------------------------

    /// Speichern/Verwerfen-Leiste (oben und unten in den Einstellungen).
    fn save_bar(&mut self, ui: &mut egui::Ui) {
        let dirty = self.draft != self.cfg;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    dirty,
                    egui::Button::new(RichText::new("💾 Speichern").strong()),
                )
                .clicked()
            {
                self.apply_settings();
            }
            if ui
                .add_enabled(dirty, egui::Button::new("Verwerfen"))
                .clicked()
            {
                self.draft = self.cfg.clone();
            }
            if dirty {
                ui.label(
                    RichText::new("ungespeicherte Änderungen")
                        .color(ORANGE)
                        .small(),
                );
            } else if let Some((t, msg)) = &self.save_msg
                && t.elapsed() < Duration::from_secs(3)
            {
                ui.label(RichText::new(msg).color(GREEN));
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Einstellungen");
        ui.add_space(2.0);
        self.save_bar(ui);
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let d = &mut self.draft;

            section(ui, "Was ist ein Deal?", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Mind.");
                    ui.add(egui::Slider::new(&mut d.min_discount_pct, 5..=80).suffix(" %"));
                    ui.label("unter Ø");
                });
                ui.horizontal(|ui| {
                    ui.label("Preis von");
                    ui.add(
                        egui::DragValue::new(&mut d.min_price_eur)
                            .range(0.0..=100_000.0)
                            .speed(1.0)
                            .suffix(" €"),
                    );
                    ui.label("bis");
                    ui.add(
                        egui::DragValue::new(&mut d.max_price_eur)
                            .range(0.0..=100_000.0)
                            .speed(10.0)
                            .suffix(" €"),
                    );
                });
                ui.label("Titel muss eines enthalten (kommagetrennt, leer = alle):");
                ui.add(
                    egui::TextEdit::singleline(&mut d.include_keywords)
                        .hint_text("ssd, rtx, ryzen, monitor")
                        .desired_width(f32::INFINITY),
                );
                ui.label("Händler/Plattformen ausblenden (kommagetrennt):");
                ui.add(
                    egui::TextEdit::singleline(&mut d.excluded_merchants)
                        .hint_text("Google Play, App Store")
                        .desired_width(f32::INFINITY),
                );
                ui.label("Titel darf keines enthalten:");
                ui.add(
                    egui::TextEdit::multiline(&mut d.exclude_keywords)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
            });

            section(ui, "Quelle: Deal-Feeds (kostenlos)", |ui| {
                ui.checkbox(&mut d.feeds_enabled, "Feeds abfragen");
                ui.horizontal(|ui| {
                    ui.label("Alle");
                    let mut mins = d.feed_interval_secs as f32 / 60.0;
                    if ui
                        .add(egui::Slider::new(&mut mins, 2.0..=60.0).suffix(" min"))
                        .changed()
                    {
                        d.feed_interval_secs = (mins * 60.0) as u64;
                    }
                });
                ui.checkbox(&mut d.feeds_only_amazon, "Nur Amazon.de-Angebote");
                ui.horizontal(|ui| {
                    ui.label("Beiträge bis");
                    ui.add(egui::Slider::new(&mut d.feed_max_age_hours, 1..=72).suffix(" h"));
                    ui.label("alt");
                });
                ui.add_space(4.0);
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
                        if ui.small_button("✕").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    d.feeds.remove(i);
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_feed_name)
                            .hint_text("Name")
                            .desired_width(90.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_feed_url)
                            .hint_text("RSS-URL")
                            .desired_width(150.0),
                    );
                    let ok = self.new_feed_url.trim().starts_with("http");
                    if ui.add_enabled(ok, egui::Button::new("+")).clicked() {
                        let name = self.new_feed_name.trim();
                        d.feeds.push(FeedSource {
                            name: if name.is_empty() {
                                self.new_feed_url.trim().into()
                            } else {
                                name.into()
                            },
                            url: self.new_feed_url.trim().into(),
                            enabled: true,
                            categories: Vec::new(),
                            authors: Vec::new(),
                        });
                        self.new_feed_name.clear();
                        self.new_feed_url.clear();
                    }
                });
                ui.label(
                    RichText::new(
                        "Weitere mydealz-Gruppen: https://www.mydealz.de/rss/gruppe/<name> (Namen unter mydealz.de/gruppe).",
                    )
                    .weak()
                    .small(),
                );
                if ui.small_button("Standard-Feeds wiederherstellen").clicked() {
                    d.feeds = crate::config::default_feeds();
                }
            });

            section(ui, "Quelle: Preisalarm-Mails (IMAP, kostenlos)", |ui| {
                let m = &mut d.mail_alerts;
                ui.checkbox(&mut m.enabled, "Postfach nach Preisalarm-Mails durchsuchen");
                ui.label(
                    RichText::new(
                        "Preisalarme bei Keepa, idealo, Geizhals, camelcamelcamel oder dem PCGH Preis-Radar \
                         einrichten; die App liest nur ungelesene Mails dieser Absender.",
                    )
                    .weak()
                    .small(),
                );
                egui::Grid::new("imap_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Server");
                    ui.add(egui::TextEdit::singleline(&mut m.host).hint_text("imap.gmail.com"));
                    ui.end_row();
                    ui.label("Port");
                    ui.add(egui::DragValue::new(&mut m.port).range(1..=65535));
                    ui.end_row();
                    ui.label("Verschlüsselung");
                    egui::ComboBox::from_id_salt("imap_sec")
                        .selected_text(match m.security {
                            crate::config::SmtpSecurity::Tls => "TLS (993)",
                            crate::config::SmtpSecurity::Starttls => "STARTTLS (143)",
                            crate::config::SmtpSecurity::None => "keine (nur lokal)",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut m.security, crate::config::SmtpSecurity::Tls, "TLS (993)");
                            ui.selectable_value(&mut m.security, crate::config::SmtpSecurity::Starttls, "STARTTLS (143)");
                            ui.selectable_value(&mut m.security, crate::config::SmtpSecurity::None, "keine (nur lokal)");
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
                });
                ui.label("Absender (kommagetrennt):");
                let mut senders = m.senders.join(", ");
                if ui
                    .add(egui::TextEdit::multiline(&mut senders).desired_rows(2).desired_width(f32::INFINITY))
                    .changed()
                {
                    m.senders = senders
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
                ui.horizontal(|ui| {
                    ui.label("Abruf alle");
                    ui.add(egui::Slider::new(&mut m.interval_mins, 2..=60).suffix(" min"));
                });
                ui.checkbox(&mut m.mark_seen, "Verarbeitete Alarm-Mails als gelesen markieren");
            });

            section(ui, "Quelle: Amazon direkt (kostenlos, experimentell)", |ui| {
                ui.checkbox(&mut d.amazon_enabled, "Produktseiten auf amazon.de abrufen");
                ui.checkbox(
                    &mut d.verify_feed_deals,
                    "Feed-Deals vor der Meldung auf Amazon nachprüfen",
                );
                ui.horizontal(|ui| {
                    ui.label("Merkliste prüfen alle");
                    ui.add(egui::Slider::new(&mut d.watch_interval_mins, 15..=360).suffix(" min"));
                });
                ui.horizontal(|ui| {
                    ui.label("Mindestabstand je Abruf");
                    ui.add(egui::Slider::new(&mut d.amazon_min_gap_secs, 15..=300).suffix(" s"));
                });
                ui.checkbox(
                    &mut d.eu_compare,
                    "Preise in anderen EU-Amazon-Shops vergleichen (fr, it, es, nl, be)",
                )
                .on_hover_text("Je Artikel höchstens einmal pro Tag; ein Abruf pro Shop.");
                ui.horizontal(|ui| {
                    ui.label("Melden ab");
                    ui.add(egui::Slider::new(&mut d.eu_min_savings_pct, 5..=50).suffix(" %"));
                    ui.label("und");
                    ui.add(
                        egui::DragValue::new(&mut d.eu_min_savings_eur)
                            .range(0.0..=500.0)
                            .speed(1.0)
                            .suffix(" €"),
                    );
                    ui.label("Ersparnis");
                });
                ui.horizontal(|ui| {
                    ui.label("Ø zählt ab");
                    ui.add(egui::Slider::new(&mut d.watch_min_samples, 2..=50));
                    ui.label("Messungen");
                });
                ui.label(
                    RichText::new(
                        "Amazon erlaubt automatisierte Abrufe laut AGB nicht und zeigt bei zu vielen Abrufen eine \
                         Bot-Prüfung. Die App fragt daher langsam ab und pausiert bei einer Bot-Prüfung automatisch.",
                    )
                    .weak()
                    .small(),
                );
            });

            section(ui, "Quelle: Keepa-Preisalarme (kostenlos)", |ui| {
                ui.label(
                    "Auf keepa.com (kostenloser Account) Preisalarme für Wunschartikel anlegen und unter \
                     Einstellungen → Benachrichtigungen den RSS-Feed aktivieren. Dessen Adresse hier eintragen:",
                );
                ui.add(
                    egui::TextEdit::singleline(&mut d.keepa_alert_feed)
                        .hint_text("https://rss.keepa.com/…")
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                ui.label(
                    RichText::new("Die Adresse ist persönlich – nicht weitergeben. Alarme werden als „Wunschpreis erreicht“ gemeldet und auf amazon.de nachgeprüft.")
                        .weak()
                        .small(),
                );
            });

            ui.collapsing("Quelle: Keepa-API (kostenpflichtig, optional)", |ui| {
                ui.checkbox(&mut d.keepa_enabled, "Keepa-API nutzen");
                ui.label("Keepa-API-Key:");
                ui.add(
                    egui::TextEdit::singleline(&mut d.keepa_api_key)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                ui.hyperlink_to("API-Key bei Keepa erstellen", "https://keepa.com/#!api");
                ui.checkbox(&mut d.demo_mode, "Demo-Modus (Beispieldaten statt Keepa)");
                ui.horizontal(|ui| {
                    ui.label("Abfrage alle");
                    let mut mins = d.poll_interval_secs as f32 / 60.0;
                    if ui
                        .add(egui::Slider::new(&mut mins, 1.0..=60.0).suffix(" min").step_by(0.5))
                        .changed()
                    {
                        d.poll_interval_secs = (mins * 60.0) as u64;
                    }
                });
                ui.checkbox(&mut d.live_verify, "Kandidaten live über Keepa nachprüfen");
                ui.checkbox(&mut d.only_lowest_90, "Nur Tiefstpreise der letzten 90 Tage");
                ui.horizontal(|ui| {
                    ui.label("Mindestbewertung");
                    ui.add(
                        egui::Slider::new(&mut d.min_rating_stars, 0.0..=5.0)
                            .step_by(0.5)
                            .fixed_decimals(1)
                            .suffix(" ★"),
                    );
                });
                ui.label("Preistypen:");
                for pt in PriceType::ALL {
                    let mut on = d.price_types.contains(&pt);
                    if ui
                        .checkbox(&mut on, pt.label())
                        .on_hover_text(pt.description())
                        .changed()
                    {
                        if on {
                            d.price_types.push(pt);
                        } else {
                            d.price_types.retain(|p| *p != pt);
                        }
                    }
                }
                ui.label("Kategorien (amazon.de Browse-Node-IDs):");
                let mut remove = None;
                for (i, c) in d.categories.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut c.enabled, &c.name);
                        ui.label(RichText::new(c.id.to_string()).weak().small());
                        if ui.small_button("✕").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    d.categories.remove(i);
                }
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_cat_name)
                            .hint_text("Name")
                            .desired_width(110.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_cat_id)
                            .hint_text("Node-ID")
                            .desired_width(90.0),
                    );
                    let id = self.new_cat_id.trim().parse::<u64>();
                    if let Ok(id) = id
                        && ui.button("+").clicked()
                    {
                        let name = self.new_cat_name.trim();
                        d.categories.push(Category {
                            id,
                            name: if name.is_empty() {
                                self.new_cat_id.clone()
                            } else {
                                name.to_string()
                            },
                            enabled: true,
                        });
                        self.new_cat_name.clear();
                        self.new_cat_id.clear();
                    }
                });
            });
            ui.add_space(6.0);

            section(ui, "Benachrichtigungen", |ui| {
                ui.checkbox(&mut d.notifications, "Windows-Benachrichtigungen anzeigen");
                ui.horizontal(|ui| {
                    ui.label("Erneut melden ab weiteren");
                    ui.add(egui::Slider::new(&mut d.renotify_drop_pct, 0..=30).suffix(" %"));
                });
                ui.label("Amazon-Partner-Tag (optional):");
                ui.add(egui::TextEdit::singleline(&mut d.partner_tag).hint_text("meintag-21"));
            });

            ui.add_space(8.0);
            self.save_bar(ui);
            ui.add_space(12.0);
            ui.collapsing("Verlauf", |ui| {
                if ui.button("Gemeldete Deals löschen").clicked() {
                    self.send(Command::ClearHistory);
                    self.deals.clear();
                }
                ui.label(
                    RichText::new(format!("Daten: {}", Config::dir().display()))
                        .weak()
                        .small(),
                );
            });
        });
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (t, level, msg) in &self.log {
                    let color = match level {
                        Level::Info => ui.visuals().text_color(),
                        Level::Warn => ORANGE,
                        Level::Error => RED,
                    };
                    ui.label(
                        RichText::new(format!("{}  {msg}", t.format("%H:%M:%S")))
                            .monospace()
                            .color(color),
                    );
                }
            });
    }
}

impl eframe::App for DealApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
        // Countdown in der Kopfzeile aktualisieren.
        ui.ctx().request_repaint_after(Duration::from_secs(1));

        let unread = self.unread_count();
        let title = if unread > 0 {
            format!("Deal-App ({unread} ungelesen)")
        } else {
            "Deal-App".to_string()
        };
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Title(title));

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        if self.show_log {
            egui::Panel::bottom("log")
                .resizable(true)
                .default_size(160.0)
                .show(ui, |ui| self.log_panel(ui));
        }
        if self.show_settings {
            egui::Panel::right("settings")
                .resizable(true)
                .default_size(380.0)
                .show(ui, |ui| self.settings(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                let deals_label = if unread > 0 {
                    format!("Deals ({unread})")
                } else {
                    "Deals".into()
                };
                ui.selectable_value(
                    &mut self.tab,
                    Tab::Deals,
                    RichText::new(deals_label).size(16.0),
                );
                let read_count = self
                    .deals
                    .iter()
                    .filter(|s| s.read && self.shown(&s.deal))
                    .count();
                ui.selectable_value(
                    &mut self.tab,
                    Tab::Read,
                    RichText::new(format!("Gelesen ({read_count})")).size(16.0),
                );
                ui.selectable_value(
                    &mut self.tab,
                    Tab::Watchlist,
                    RichText::new(format!("Merkliste ({})", self.watchlist.len())).size(16.0),
                );
            });
            ui.separator();
            match self.tab {
                Tab::Deals => self.deal_list(ui, false),
                Tab::Read => self.deal_list(ui, true),
                Tab::Watchlist => self.watchlist_view(ui),
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Hilfsfunktionen
// ---------------------------------------------------------------------------

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).strong());
        ui.add_space(2.0);
        body(ui);
    });
    ui.add_space(6.0);
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.2))
        .stroke(egui::Stroke::new(1.0, color))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).small().strong());
        });
}

fn thumbnail(ui: &mut egui::Ui, url: Option<&str>, size: f32) {
    let size = Vec2::splat(size);
    match url {
        Some(url) => {
            ui.add(
                egui::Image::new(url)
                    .fit_to_exact_size(size)
                    .corner_radius(4.0),
            );
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "🖥",
                egui::FontId::proportional(size.x * 0.36),
                ui.visuals().weak_text_color(),
            );
        }
    }
}

fn watch_item_header(ui: &mut egui::Ui, item: &WatchItem) {
    let title = item
        .title
        .clone()
        .unwrap_or_else(|| format!("{} (noch nicht geprüft)", item.asin));
    ui.add(egui::Label::new(RichText::new(title).strong()).wrap());
    ui.horizontal_wrapped(|ui| {
        match item.last_price {
            Some(p) => {
                let hit = item.target.is_some_and(|t| p <= t);
                let color = if hit {
                    GREEN
                } else {
                    ui.visuals().strong_text_color()
                };
                ui.label(RichText::new(eur(p)).size(18.0).strong().color(color));
            }
            None if item.last_checked.is_some() && item.last_error.is_none() => {
                ui.label(RichText::new("nicht verfügbar").color(ORANGE));
            }
            None => {}
        }
        let s = &item.stats;
        if let Some(avg) = s.avg {
            ui.label(format!("Ø {}", eur(avg)));
        }
        if let (Some(min), Some(max)) = (s.min, s.max) {
            ui.label(RichText::new(format!("Tief {} · Hoch {}", eur(min), eur(max))).weak());
        }
        ui.label(RichText::new(format!("{} Messungen", s.samples)).weak());
        if let Some(seller) = &item.seller {
            ui.label(RichText::new(format!("Verkauf: {seller}")).weak());
        }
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
    if secs == 0 {
        "läuft".into()
    } else {
        format!("nächste in {}:{:02}", secs / 60, secs % 60)
    }
}

fn local_hm(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

fn local_date(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%d.%m. %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// Einfaches Liniendiagramm des eigenen Preisverlaufs.
fn price_chart(ui: &mut egui::Ui, points: &[(i64, i64)], target: Option<i64>) {
    if points.len() < 2 {
        ui.label(
            RichText::new("Noch zu wenige Messungen für ein Diagramm.")
                .weak()
                .small(),
        );
        return;
    }
    let (w, h) = (ui.available_width().min(700.0), 120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);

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
        egui::pos2(
            inner.left() + (t - t0) as f32 / (t1 - t0) as f32 * inner.width(),
            inner.bottom() - (p - lo) as f32 / (hi - lo) as f32 * inner.height(),
        )
    };
    if let Some(t) = target {
        let y = to_pos(t0, t).y;
        painter.line_segment(
            [egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)],
            egui::Stroke::new(1.0, GREEN.gamma_multiply(0.6)),
        );
    }
    // Treppenlinie: ein Preis gilt bis zur nächsten Messung.
    let mut line = Vec::with_capacity(points.len() * 2);
    for (i, (t, p)) in points.iter().enumerate() {
        if i > 0 {
            line.push(to_pos(*t, points[i - 1].1));
        }
        line.push(to_pos(*t, *p));
    }
    painter.add(egui::Shape::line(line, egui::Stroke::new(2.0, BLUE)));
    let font = egui::FontId::proportional(11.0);
    let weak = ui.visuals().weak_text_color();
    painter.text(
        rect.left_top() + Vec2::new(4.0, 1.0),
        egui::Align2::LEFT_TOP,
        eur(hi - pad),
        font.clone(),
        weak,
    );
    painter.text(
        rect.left_bottom() + Vec2::new(4.0, -1.0),
        egui::Align2::LEFT_BOTTOM,
        eur(lo + pad),
        font.clone(),
        weak,
    );
    painter.text(
        rect.right_bottom() + Vec2::new(-4.0, -1.0),
        egui::Align2::RIGHT_BOTTOM,
        format!("{} Messungen seit {}", points.len(), local_date(t0)),
        font,
        weak,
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
}

/// Zeichnet eine Deal-Karte; gibt ggf. einen Befehl an den Worker zurück.
fn deal_card(ui: &mut egui::Ui, c: &CardCtx, d: &FoundDeal) -> Option<Command> {
    let mut action = None;
    let stroke_color = if c.is_new {
        BLUE
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke.color
    };
    egui::Frame::group(ui.style())
        .stroke(egui::Stroke::new(1.0, stroke_color))
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                thumbnail(ui, d.image_url.as_deref(), 88.0);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(&d.title).strong().size(15.0)).wrap());
                    price_row(ui, d);
                    badges(ui, c, d);
                    if let Some(w) = &d.warehouse_comment {
                        ui.label(RichText::new(w).italics().weak().small());
                    }
                    if let Some(n) = &d.note {
                        ui.label(RichText::new(n).weak().small());
                    }
                    ui.horizontal_wrapped(|ui| {
                        let (label, hover) = if c.read {
                            ("↺ Ungelesen", "Zurück in den Tab „Deals“ verschieben")
                        } else {
                            ("✓ Gelesen", "In den Tab „Gelesen“ verschieben")
                        };
                        if ui.button(label).on_hover_text(hover).clicked() {
                            action = Some(Command::MarkRead(vec![c.id], !c.read));
                        }
                        if d.demo {
                            if ui.button("Auf Amazon suchen").clicked() {
                                let q = d.title.replace("[DEMO] ", "").replace(' ', "+");
                                let _ = open::that(format!("https://www.amazon.de/s?k={q}"));
                            }
                        } else {
                            if d.kind == SourceKind::Feed
                                && let Some(url) = &d.url
                                && ui.button(RichText::new("Deal öffnen").strong()).clicked()
                            {
                                let _ = open::that(url);
                            }
                            if d.kind == SourceKind::EuPrice
                                && let (Some(url), Some(m)) = (&d.url, &d.merchant)
                                && ui
                                    .button(RichText::new(format!("Bei {m} öffnen")).strong())
                                    .clicked()
                            {
                                let _ = open::that(url);
                            }
                            if !d.asin.is_empty() {
                                if ui.button("Bei Amazon öffnen").clicked() {
                                    let _ = open::that(c.cfg.product_url(&d.asin));
                                }
                                if let Some(k) = d.keepa_url()
                                    && ui.button("Preisverlauf (Keepa)").clicked()
                                {
                                    let _ = open::that(k);
                                }

                                if ui
                                    .button("Geizhals")
                                    .on_hover_text("Preisvergleich bei Geizhals öffnen")
                                    .clicked()
                                {
                                    let _ = open::that(crate::deals::geizhals_url(&d.title));
                                }
                                if ui
                                    .button("idealo")
                                    .on_hover_text("Preisvergleich bei idealo öffnen")
                                    .clicked()
                                {
                                    let _ = open::that(crate::deals::idealo_url(&d.title));
                                }
                                if c.cfg.amazon_enabled
                                    && !c.on_watchlist
                                    && ui.button("Auf Merkliste").clicked()
                                {
                                    action = Some(Command::AddWatch {
                                        input: d.asin.clone(),
                                        target: None,
                                        title: Some(d.title.clone()),
                                    });
                                }
                            }
                        }
                        let when = if d.seen_at > 0 && (d.seen_at - c.found_at).abs() > 60 {
                            format!(
                                "gefunden {} · Beitrag/Preis {}",
                                ago(c.now, c.found_at),
                                ago(c.now, d.seen_at)
                            )
                        } else {
                            format!("gefunden {}", ago(c.now, c.found_at))
                        };
                        ui.label(RichText::new(when).weak().small());
                    });
                });
            });
        });
    action
}

/// Preis, durchgestrichener Vergleichspreis und Rabatt, darunter die Herkunft
/// des Vergleichspreises.
fn price_row(ui: &mut egui::Ui, d: &FoundDeal) {
    ui.horizontal_wrapped(|ui| {
        if let Some(p) = d.price {
            ui.label(RichText::new(eur(p)).size(22.0).strong().color(GREEN));
        }
        if let Some(r) = d.reference {
            ui.label(RichText::new("statt").weak());
            ui.label(RichText::new(eur(r)).size(16.0).strikethrough());
        }
        if let Some(x) = d.discount_pct
            && x > 0.0
        {
            ui.label(
                RichText::new(format!("-{x:.0} %"))
                    .size(18.0)
                    .strong()
                    .color(if x >= 35.0 { RED } else { ORANGE }),
            );
        }
        if let (Some(p), Some(r)) = (d.price, d.reference)
            && p < r
        {
            ui.label(format!("spart {}", eur(r - p)));
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut parts = Vec::new();
        if d.reference.is_some() {
            parts.push(format!("Vergleich: {}", d.reference_label));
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
            ui.label(RichText::new(parts.join(" · ")).weak().small());
        }
    });
}

fn badges(ui: &mut egui::Ui, c: &CardCtx, d: &FoundDeal) {
    ui.horizontal_wrapped(|ui| {
        if d.demo {
            badge(ui, "DEMO", ORANGE);
        }
        if c.is_new {
            badge(ui, "NEU", BLUE);
        }
        badge(ui, &c.category.path(), Color32::from_rgb(170, 140, 230));
        badge(ui, &d.source, Color32::GRAY);
        if let Some(m) = &d.merchant
            && d.kind == SourceKind::Feed
        {
            badge(ui, m, Color32::GRAY);
        }
        if let Some(pt) = d.price_type
            && d.kind == SourceKind::Keepa
        {
            badge(ui, pt.label(), Color32::GRAY);
        }
        if d.target_reached {
            badge(ui, "WUNSCHPREIS", GREEN);
        }
        if d.is_all_time_low {
            badge(ui, "TIEFSTPREIS", RED);
        } else if d.is_lowest90 {
            badge(ui, "TIEFSTPREIS 90 T.", ORANGE);
        }
        if d.verified_live {
            let label = if d.kind == SourceKind::Keepa {
                "LIVE GEPRÜFT (KEEPA)"
            } else {
                "AUF AMAZON GEPRÜFT"
            };
            badge(ui, label, GREEN);
        }
        if let Some(seller) = &d.seller {
            badge(ui, &format!("Verkauf: {seller}"), Color32::GRAY);
        }
        if let Some(p) = d.drop_48h_pct {
            badge(ui, &format!("-{p} % in 48 h"), Color32::GRAY);
        }
        if let Some(end) = d.lightning_end
            && end > c.now
        {
            badge(ui, &format!("BLITZANGEBOT bis {}", local_hm(end)), RED);
        }
    });
}

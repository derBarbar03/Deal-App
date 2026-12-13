//! egui-Oberfläche: Deal-Liste, Einstellungen, Status und Protokoll.

use crate::config::{Category, Config, PriceType};
use crate::deals::{FoundDeal, eur};
use crate::keepa::TokenStatus;
use crate::worker::{self, Command, Event, Level, WorkerHandle};
use eframe::egui::{self, Color32, RichText, Vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const GREEN: Color32 = Color32::from_rgb(80, 200, 120);
const ORANGE: Color32 = Color32::from_rgb(255, 170, 60);
const RED: Color32 = Color32::from_rgb(240, 90, 90);
const BLUE: Color32 = Color32::from_rgb(100, 160, 255);
const MAX_LOG: usize = 300;
const MAX_DEALS: usize = 500;

pub struct DealApp {
    cfg: Config,
    draft: Config,
    worker: WorkerHandle,
    deals: Vec<(i64, FoundDeal)>,
    started_at: i64,
    unseen: usize,
    log: VecDeque<(chrono::DateTime<chrono::Local>, Level, String)>,
    tokens: Option<TokenStatus>,
    polling: bool,
    next_poll: Option<Instant>,
    show_settings: bool,
    show_log: bool,
    search: String,
    min_view_discount: f32,
    new_cat_name: String,
    new_cat_id: String,
    save_msg: Option<(Instant, String)>,
}

impl DealApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let cfg = Config::load();
        let worker = worker::spawn(
            cfg.clone(),
            Config::dir().join("deals.db"),
            cc.egui_ctx.clone(),
        );
        let first_start = cfg.keepa_api_key.is_empty();
        Self {
            draft: cfg.clone(),
            cfg,
            worker,
            deals: Vec::new(),
            started_at: chrono::Utc::now().timestamp(),
            unseen: 0,
            log: VecDeque::new(),
            tokens: None,
            polling: false,
            next_poll: None,
            show_settings: first_start,
            show_log: false,
            search: String::new(),
            min_view_discount: 0.0,
            new_cat_name: String::new(),
            new_cat_id: String::new(),
            save_msg: None,
        }
    }

    fn handle_events(&mut self) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                Event::History(h) => self.deals = h,
                Event::NewDeals(mut new) => {
                    self.unseen += new.len();
                    new.append(&mut self.deals);
                    self.deals = new;
                    self.deals.truncate(MAX_DEALS);
                }
                Event::Tokens(t) => self.tokens = Some(t),
                Event::Polling(p) => self.polling = p,
                Event::NextPoll(t) => self.next_poll = Some(t),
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

    fn apply_settings(&mut self) {
        self.cfg = self.draft.clone();
        let msg = match self.cfg.save() {
            Ok(()) => "Gespeichert".to_string(),
            Err(e) => format!("Speichern fehlgeschlagen: {e}"),
        };
        self.save_msg = Some((Instant::now(), msg));
        self.send(Command::UpdateConfig(self.cfg.clone()));
    }

    // -----------------------------------------------------------------------
    // Kopfzeile
    // -----------------------------------------------------------------------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Deal-App");
            ui.label(RichText::new("Amazon.de · Elektronik").weak());
            ui.separator();

            if self.cfg.demo_mode {
                ui.label(RichText::new("DEMO-MODUS").color(ORANGE).strong())
                    .on_hover_text("Es werden Beispieldaten erzeugt. Für echte Deals Keepa-API-Key eintragen und Demo-Modus ausschalten.");
            } else if self.cfg.keepa_api_key.is_empty() {
                ui.label(RichText::new("Kein API-Key").color(RED).strong());
            } else if let Some(t) = self.tokens {
                let color = if t.tokens_left < 10 { ORANGE } else { GREEN };
                ui.label(RichText::new(format!("Tokens: {}", t.tokens_left)).color(color))
                    .on_hover_text(format!(
                        "Keepa-Tokens übrig: {}\nNachschub: {} pro Minute (nächster in {} s)",
                        t.tokens_left,
                        t.refill_rate,
                        t.refill_in_ms / 1000
                    ));
            }

            ui.separator();
            if self.polling {
                ui.spinner();
                ui.label("Prüfe…");
            } else if let Some(next) = self.next_poll {
                let secs = next.saturating_duration_since(Instant::now()).as_secs();
                ui.label(format!("Nächste Prüfung in {}:{:02}", secs / 60, secs % 60));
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
                    .add_enabled(!self.polling, egui::Button::new("⟳ Jetzt prüfen"))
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

    fn deal_list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("🔍");
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Titel filtern, z. B. SSD, RTX, Monitor")
                    .desired_width(260.0),
            );
            ui.label("Mindestrabatt Anzeige:");
            ui.add(egui::Slider::new(&mut self.min_view_discount, 0.0..=80.0).suffix(" %"));
            if self.unseen > 0 && ui.button(format!("{} neu ✓", self.unseen)).clicked() {
                self.unseen = 0;
            }
        });
        ui.separator();

        let needle = self.search.to_lowercase();
        let visible: Vec<usize> = self
            .deals
            .iter()
            .enumerate()
            .filter(|(_, (_, d))| {
                d.discount_pct >= self.min_view_discount as f64
                    && (needle.is_empty() || d.title.to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();

        if visible.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                if self.deals.is_empty() {
                    ui.label(RichText::new("Noch keine Deals gefunden.").size(18.0));
                    ui.label("Die App prüft regelmäßig im Hintergrund und meldet sich per Windows-Benachrichtigung.");
                } else {
                    ui.label("Keine Deals passen zum Filter.");
                }
            });
            return;
        }

        let now = chrono::Utc::now().timestamp();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for i in visible {
                    let (found_at, deal) = &self.deals[i];
                    let is_new = *found_at >= self.started_at;
                    deal_card(ui, &self.cfg, deal, *found_at, now, is_new);
                    ui.add_space(6.0);
                }
            });
    }

    // -----------------------------------------------------------------------
    // Einstellungen
    // -----------------------------------------------------------------------

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Einstellungen");
        ui.add_space(4.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            let d = &mut self.draft;

            section(ui, "Datenquelle", |ui| {
                ui.label("Keepa-API-Key:");
                ui.add(
                    egui::TextEdit::singleline(&mut d.keepa_api_key)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                ui.hyperlink_to("API-Key bei Keepa erstellen", "https://keepa.com/#!api");
                ui.checkbox(&mut d.demo_mode, "Demo-Modus (Beispieldaten, kein API-Zugriff)");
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
                ui.checkbox(&mut d.live_verify, "Kandidaten live bei Amazon nachprüfen")
                    .on_hover_text("Holt den aktuellen Preis vor der Meldung frisch von Amazon (Keepa update=0). Genauer, kostet aber zusätzliche Tokens.");
            });

            section(ui, "Was ist ein Deal?", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Mind.");
                    ui.add(egui::Slider::new(&mut d.min_discount_pct, 10..=80).suffix(" %"));
                    ui.label("unter Ø 90 Tage");
                });
                ui.checkbox(&mut d.only_lowest_90, "Nur Tiefstpreise der letzten 90 Tage");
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
                ui.horizontal(|ui| {
                    ui.label("Mindestbewertung");
                    ui.add(
                        egui::Slider::new(&mut d.min_rating_stars, 0.0..=5.0)
                            .step_by(0.5)
                            .fixed_decimals(1)
                            .suffix(" ★"),
                    );
                });
                ui.label(RichText::new("0 ★ = Filter aus").weak().small());
            });

            section(ui, "Preistypen", |ui| {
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
                ui.label(
                    RichText::new("Jeder Preistyp ist eine eigene Keepa-Abfrage (ca. 5 Tokens).")
                        .weak()
                        .small(),
                );
            });

            section(ui, "Kategorien (amazon.de Browse-Node-IDs)", |ui| {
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
                    if ui.add_enabled(id.is_ok(), egui::Button::new("+")).clicked() {
                        let name = self.new_cat_name.trim();
                        d.categories.push(Category {
                            id: id.unwrap(),
                            name: if name.is_empty() { self.new_cat_id.clone() } else { name.to_string() },
                            enabled: true,
                        });
                        self.new_cat_name.clear();
                        self.new_cat_id.clear();
                    }
                });
                ui.label(
                    RichText::new("Keine Kategorie aktiv = alle Kategorien. Die Node-ID steht in Amazon-Links als \"node=…\".")
                        .weak()
                        .small(),
                );
            });

            section(ui, "Stichwörter (kommagetrennt)", |ui| {
                ui.label("Titel muss eines enthalten (leer = alle):");
                ui.add(
                    egui::TextEdit::singleline(&mut d.include_keywords)
                        .hint_text("ssd, rtx, ryzen, monitor")
                        .desired_width(f32::INFINITY),
                );
                ui.label("Titel darf keines enthalten:");
                ui.add(
                    egui::TextEdit::multiline(&mut d.exclude_keywords)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
            });

            section(ui, "Benachrichtigungen", |ui| {
                ui.checkbox(&mut d.notifications, "Windows-Benachrichtigungen anzeigen");
                ui.horizontal(|ui| {
                    ui.label("Erneut melden ab weiteren");
                    ui.add(egui::Slider::new(&mut d.renotify_drop_pct, 0..=30).suffix(" %"));
                });
                ui.label(
                    RichText::new("Ein Artikel wird innerhalb von 24 h nur erneut gemeldet, wenn er nochmals so viel günstiger wird.")
                        .weak()
                        .small(),
                );
                ui.label("Amazon-Partner-Tag (optional):");
                ui.add(egui::TextEdit::singleline(&mut d.partner_tag).hint_text("meintag-21"));
            });

            ui.add_space(8.0);
            let dirty = self.draft != self.cfg;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(dirty, egui::Button::new(RichText::new("Speichern").strong()))
                    .clicked()
                {
                    self.apply_settings();
                }
                if ui.add_enabled(dirty, egui::Button::new("Verwerfen")).clicked() {
                    self.draft = self.cfg.clone();
                }
                if let Some((t, msg)) = &self.save_msg
                    && t.elapsed() < Duration::from_secs(3)
                {
                    ui.label(RichText::new(msg).color(GREEN));
                }
            });
            ui.add_space(12.0);
            ui.collapsing("Verlauf", |ui| {
                if ui.button("Gespeicherte Deals löschen").clicked() {
                    self.send(Command::ClearHistory);
                    self.deals.clear();
                    self.unseen = 0;
                }
                ui.label(RichText::new(format!("Daten: {}", Config::dir().display())).weak().small());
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

        let title = if self.unseen > 0 {
            format!("Deal-App ({} neu)", self.unseen)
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
                .default_size(360.0)
                .show(ui, |ui| self.settings(ui));
        }
        egui::CentralPanel::default().show(ui, |ui| self.deal_list(ui));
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

fn ago(now: i64, t: i64) -> String {
    let s = (now - t).max(0);
    match s {
        0..60 => "gerade eben".into(),
        60..3600 => format!("vor {} Min.", s / 60),
        3600..86400 => format!("vor {} Std.", s / 3600),
        _ => format!("vor {} Tagen", s / 86400),
    }
}

fn deal_card(
    ui: &mut egui::Ui,
    cfg: &Config,
    d: &FoundDeal,
    found_at: i64,
    now: i64,
    is_new: bool,
) {
    let stroke_color = if is_new {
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
                let size = Vec2::splat(88.0);
                match &d.image_url {
                    Some(url) => {
                        ui.add(
                            egui::Image::new(url.as_str())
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
                            egui::FontId::proportional(32.0),
                            ui.visuals().weak_text_color(),
                        );
                    }
                }

                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(&d.title).strong().size(15.0)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(eur(d.price)).size(22.0).strong().color(GREEN));
                        ui.label(
                            RichText::new(format!("-{:.0} %", d.discount_pct))
                                .size(18.0)
                                .strong()
                                .color(if d.discount_pct >= 35.0 { RED } else { ORANGE }),
                        );
                        ui.label(format!(
                            "Ø 90 Tage {} · spart {}",
                            eur(d.avg90),
                            eur(d.avg90 - d.price)
                        ));
                        if let Some(a180) = d.avg180 {
                            ui.label(RichText::new(format!("· Ø 180 Tage {}", eur(a180))).weak());
                        }
                        if let Some(min) = d.all_time_min {
                            ui.label(RichText::new(format!("· Allzeit-Tief {}", eur(min))).weak());
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        if d.demo {
                            badge(ui, "DEMO", ORANGE);
                        }
                        if is_new {
                            badge(ui, "NEU", BLUE);
                        }
                        badge(ui, d.price_type.label(), Color32::GRAY);
                        if d.is_all_time_low {
                            badge(ui, "ALLZEIT-TIEF", RED);
                        } else if d.is_lowest90 {
                            badge(ui, "TIEFSTPREIS 90 T.", ORANGE);
                        }
                        if d.verified_live {
                            badge(ui, "LIVE GEPRÜFT", GREEN);
                        }
                        if let Some(p) = d.drop_48h_pct {
                            badge(ui, &format!("-{p} % in 48 h"), Color32::GRAY);
                        }
                        if let Some(end) = d.lightning_end
                            && end > now
                        {
                            let local = chrono::DateTime::from_timestamp(end, 0)
                                .map(|t| {
                                    t.with_timezone(&chrono::Local).format("%H:%M").to_string()
                                })
                                .unwrap_or_default();
                            badge(ui, &format!("BLITZANGEBOT bis {local}"), RED);
                        }
                    });
                    if let Some(c) = &d.warehouse_comment {
                        ui.label(RichText::new(c).italics().weak().small());
                    }
                    ui.horizontal(|ui| {
                        if d.demo {
                            if ui.button("Auf Amazon suchen").clicked() {
                                let q = d.title.replace("[DEMO] ", "").replace(' ', "+");
                                let _ = open::that(format!("https://www.amazon.de/s?k={q}"));
                            }
                        } else {
                            if ui
                                .button(RichText::new("Bei Amazon öffnen").strong())
                                .clicked()
                            {
                                let _ = open::that(cfg.product_url(&d.asin));
                            }
                            if ui.button("Preisverlauf (Keepa)").clicked() {
                                let _ = open::that(d.keepa_url());
                            }
                        }
                        if ui.small_button("ASIN kopieren").clicked() {
                            ui.ctx().copy_text(d.asin.clone());
                        }
                        ui.label(
                            RichText::new(format!(
                                "gefunden {} · Preis von {}",
                                ago(now, found_at),
                                ago(now, d.seen_at)
                            ))
                            .weak()
                            .small(),
                        );
                    });
                });
            });
        });
}

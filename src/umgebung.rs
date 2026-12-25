//! Rust-App-Umgebung · SDK für Apps, Version 1
//!
//! Diese Datei gehört unverändert in jede App, die in der App-Umgebung laufen soll:
//! als `src/umgebung.rs` kopieren und in `main.rs` `mod umgebung;` eintragen.
//! Quelle: github.com/derBarbar03/Rust-App-Umgebung, Datei `sdk/umgebung.rs`.
//!
//! - `umgebung::run_native` ersetzt `eframe::run_native`. Allein gestartet ändert sich nichts.
//!   In der Umgebung startet das Fenster ohne Rahmen außerhalb des Bildschirms,
//!   die Umgebung setzt es dann als Tab ein.
//! - Strg+Tab, Strg+Umschalt+Tab, Strg+T und Strg+1 bis 9 gehen an die Umgebung,
//!   auch wenn die App den Fokus hat.
//! - Textfelder zeigen ihren Cursor auch eingebettet: Ist die Umgebung das aktive Fenster, gilt die App als fokussiert.
//! - `theme` ist das Design Minimal Dark. `run_native` wendet es beim Start an.
//!   In der Umgebung kommt die Akzentfarbe von der Umgebung.
//!
//! Abhängigkeit: nur `eframe` 0.38. Die Windows-Funktionen sind hier direkt deklariert.
#![allow(dead_code)]

/// Version dieser Datei. Die Umgebung zeigt sie nicht an, sie hilft beim Aktualisieren.
pub const SDK_VERSION: u32 = 2;

/// Fenster-Handle der Umgebung, gesetzt beim Start einer App aus der Umgebung unter Windows
pub const ENV_HOST: &str = "RUST_APP_UMGEBUNG_HWND";
/// Akzentfarbe der Umgebung als `#rrggbb`
pub const ENV_AKZENT: &str = "RUST_APP_UMGEBUNG_AKZENT";
/// Name der Fensternachricht, mit der Apps Befehle an die Umgebung schicken
pub const BEFEHL_NACHRICHT: &str = "RustAppUmgebung.Befehl";

/// Befehle von der App an die Umgebung, als wParam der Fensternachricht
pub mod befehl {
    pub const NAECHSTER_TAB: usize = 1;
    pub const VORHERIGER_TAB: usize = 2;
    pub const START: usize = 3;
    // 4 und 5 nutzt die Umgebung selbst
    /// Aktiven Tab schließen, Strg+W
    pub const TAB_SCHLIESSEN: usize = 6;
    /// Zuletzt geschlossenen Tab wieder öffnen, Strg+Umschalt+T
    pub const WIEDER_OEFFNEN: usize = 7;
    /// Tab 1 bis 9 ist `TAB + n`
    pub const TAB: usize = 10;
}

/// Fenster-Handle der Umgebung, wenn die App als Tab in der Umgebung läuft.
pub fn host_fenster() -> Option<isize> {
    std::env::var(ENV_HOST).ok()?.trim().parse().ok().filter(|h| *h != 0)
}

/// Läuft die App eingebettet in der Umgebung?
pub fn eingebettet() -> bool {
    host_fenster().is_some()
}

/// Akzentfarbe der Umgebung, auch wenn die App unter Linux nur gestartet und nicht eingebettet wird.
pub fn host_akzent() -> Option<[u8; 3]> {
    hex_lesen(&std::env::var(ENV_AKZENT).ok()?)
}

/// `#rrggbb` oder `rrggbb` lesen
pub fn hex_lesen(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

/// Farbe als `#rrggbb`
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Ersetzt `eframe::run_native`. Gleiche Argumente, gleiches Ergebnis.
///
/// Allein gestartet: Design anwenden, sonst nichts.
/// In der Umgebung: Fenster ohne Rahmen, ohne Taskleisten-Eintrag und ohne Mindestgröße
/// außerhalb des Bildschirms öffnen, Tastenkürzel der Tabs an die Umgebung weiterleiten.
pub fn run_native(app_name: &str, mut options: eframe::NativeOptions, app_creator: eframe::AppCreator<'_>) -> eframe::Result {
    if let Some(host) = host_fenster() {
        options.viewport = options
            .viewport
            .with_decorations(false)
            .with_taskbar(false)
            .with_maximized(false)
            .with_active(false)
            .with_position([-32000.0, -32000.0]);
        options.viewport.min_inner_size = None;
        options.viewport.fullscreen = None;
        options.centered = false;
        options.persist_window = false;
        #[cfg(windows)]
        win::tastatur_an_host(host);
        #[cfg(not(windows))]
        let _ = host;
    }
    eframe::run_native(
        app_name,
        options,
        Box::new(move |cc: &eframe::CreationContext<'_>| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx, theme::accent(None));
            if let Some(host) = host_fenster() {
                cc.egui_ctx.add_plugin(FokusInDerUmgebung { host });
            }
            app_creator(cc)
        }),
    )
}

/// egui zeichnet den Cursor in Textfeldern nur, wenn das Fenster den Fokus hat. Ein in die Umgebung eingebettetes
/// Fenster bekommt diese Meldung von Windows nicht zuverlässig: Tippen geht, der Cursor bleibt unsichtbar.
/// Ist die Umgebung (oder ein Fenster von ihr) das aktive Fenster, gilt die App deshalb als fokussiert.
struct FokusInDerUmgebung {
    host: isize,
}

impl eframe::egui::plugin::Plugin for FokusInDerUmgebung {
    fn debug_name(&self) -> &'static str {
        "FokusInDerUmgebung"
    }

    fn input_hook(&mut self, _ctx: &eframe::egui::Context, input: &mut eframe::egui::RawInput) {
        #[cfg(windows)]
        if !input.focused && win::host_aktiv(self.host) {
            input.focused = true;
        }
        #[cfg(not(windows))]
        let _ = (self.host, input);
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowsHookExW(id: i32, hook: unsafe extern "system" fn(i32, usize, isize) -> isize, module: isize, thread: u32) -> isize;
        fn CallNextHookEx(hook: isize, code: i32, w: usize, l: isize) -> isize;
        fn PostMessageW(hwnd: isize, msg: u32, w: usize, l: isize) -> i32;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn GetKeyState(key: i32) -> i16;
        fn GetForegroundWindow() -> isize;
        fn GetAncestor(hwnd: isize, flags: u32) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(key: isize, sub: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
    }

    const WH_KEYBOARD: i32 = 2;
    const VK_TAB: usize = 0x09;
    const VK_SHIFT: i32 = 0x10;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;
    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;

    static HOST: AtomicIsize = AtomicIsize::new(0);
    static NACHRICHT: AtomicU32 = AtomicU32::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Tastatur-Hook nur für den eigenen UI-Thread: fängt die Tab-Kürzel ab und schickt sie an die Umgebung.
    pub fn tastatur_an_host(host: isize) {
        let name = wide(super::BEFEHL_NACHRICHT);
        unsafe {
            let msg = RegisterWindowMessageW(name.as_ptr());
            if msg == 0 {
                return;
            }
            HOST.store(host, Ordering::Relaxed);
            NACHRICHT.store(msg, Ordering::Relaxed);
            SetWindowsHookExW(WH_KEYBOARD, tastatur, 0, GetCurrentThreadId());
        }
    }

    unsafe extern "system" fn tastatur(code: i32, w: usize, l: isize) -> isize {
        use super::befehl::*;
        if code == 0 {
            // Strg ohne Alt: AltGr meldet sich als Strg+Alt und darf nicht abgefangen werden
            let strg = unsafe { GetKeyState(VK_CONTROL) } < 0 && unsafe { GetKeyState(VK_MENU) } >= 0;
            if strg {
                let umschalt = unsafe { GetKeyState(VK_SHIFT) } < 0;
                let befehl = match w {
                    VK_TAB if umschalt => Some(VORHERIGER_TAB),
                    VK_TAB => Some(NAECHSTER_TAB),
                    0x54 if umschalt => Some(WIEDER_OEFFNEN),
                    0x54 => Some(START),
                    0x57 => Some(TAB_SCHLIESSEN),
                    0x31..=0x39 => Some(TAB + (w - 0x30)),
                    _ => None,
                };
                if let Some(b) = befehl {
                    let gedrueckt = (l as u32) >> 31 == 0;
                    if gedrueckt {
                        unsafe { PostMessageW(HOST.load(Ordering::Relaxed), NACHRICHT.load(Ordering::Relaxed), b, 0) };
                    }
                    return 1;
                }
            }
        }
        unsafe { CallNextHookEx(0, code, w, l) }
    }

    /// Ist die Umgebung das aktive Fenster, oder ein Fenster, das ihr gehört (etwa ein Dialog)?
    pub fn host_aktiv(host: isize) -> bool {
        const GA_ROOTOWNER: u32 = 3;
        let fg = unsafe { GetForegroundWindow() };
        fg != 0 && (fg == host || unsafe { GetAncestor(fg, GA_ROOTOWNER) } == host)
    }

    /// Windows-Akzentfarbe aus der Registry (DWM AccentColor, Format 0xAABBGGRR)
    pub fn windows_akzent() -> Option<[u8; 3]> {
        let sub = wide("Software\\Microsoft\\Windows\\DWM");
        let value = wide("AccentColor");
        let mut data: u32 = 0;
        let mut len: u32 = 4;
        let r = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut data as *mut u32).cast(), &mut len)
        };
        (r == 0).then_some([(data & 0xff) as u8, ((data >> 8) & 0xff) as u8, ((data >> 16) & 0xff) as u8])
    }
}

/// Minimal Dark: flaches Dunkel-Design nach dem Steam-Theme von SaiyajinK.
/// Akzentfarbe: in der Umgebung die der Umgebung, sonst eigene Wahl, sonst Windows, sonst Orange.
pub mod theme {
    use eframe::egui::{
        self, vec2, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Mesh, Rect, Sense, Shadow, Stroke,
        StrokeKind,
    };
    use std::sync::Arc;

    /// Hintergrund: Inhalt, Seitenleiste, Schaltflächen in Ruhe (`blacker_alt`)
    pub const BG: Color32 = Color32::from_rgb(0x12, 0x12, 0x12);
    /// Kopfleiste, aktive Navigation, Hover von Menüeinträgen (`blacker`)
    pub const BAR: Color32 = Color32::from_rgb(0x19, 0x19, 0x19);
    /// Hover von Schaltflächen und Listenzeilen (`black`)
    pub const SURFACE: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
    /// Linien, Rahmen, Eingabefelder, Menüfläche, Scroll-Griff (`be_grey`)
    pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
    /// Eingabe bei Hover, Fläche der Hauptaktion (`greyblack`)
    pub const HOVER: Color32 = Color32::from_rgb(0x2e, 0x2e, 0x2f);
    /// Karten und Kacheln
    pub const CARD: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
    pub const CARD_HOVER: Color32 = Color32::from_rgb(0x18, 0x18, 0x18);
    /// Rahmen um Menüs und Popups
    pub const MENU_BORDER: Color32 = Color32::from_rgb(0x39, 0x39, 0x39);
    pub const TEXT: Color32 = Color32::from_rgb(0xdc, 0xdc, 0xdc);
    pub const TEXT_STRONG: Color32 = Color32::WHITE;
    pub const TEXT_SOFT: Color32 = Color32::from_rgb(0xb9, 0xbe, 0xc4);
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x8b, 0x92, 0x9a);
    /// Listeneinträge, die vorhanden oder einsatzbereit sind
    pub const PRESENT: Color32 = Color32::from_rgb(0xd6, 0xca, 0xb7);
    /// Läuft, online, Starten
    pub const RUNNING: Color32 = Color32::from_rgb(0x06, 0xe3, 0x9d);
    /// Fortschritt, Erfolg
    pub const PROGRESS: Color32 = Color32::from_rgb(0x21, 0xd0, 0x83);
    /// Laden, Aktualisieren, Information
    pub const BLUE: Color32 = Color32::from_rgb(0x26, 0x99, 0xff);
    /// Stoppen, Fehler
    pub const RED: Color32 = Color32::from_rgb(0xf1, 0x24, 0x46);
    /// Hinweise
    pub const YELLOW: Color32 = Color32::from_rgb(0xff, 0xc8, 0x2c);
    /// Akzent, wenn Windows keinen liefert: Orange
    pub const ACCENT_DEFAULT: [u8; 3] = [0xca, 0x50, 0x10];
    /// Eckenradius. Theme-Standard "Rounded" = 5, "Square" = 0, "More rounded" = 10.
    pub const RADIUS: u8 = 5;
    /// Übergänge wie im Theme: 0,25 s
    pub const EASE: f32 = 0.25;

    /// Windows-Akzentfarbe aus der Registry
    pub fn system_accent() -> Option<[u8; 3]> {
        #[cfg(windows)]
        return super::win::windows_akzent();
        #[cfg(not(windows))]
        None
    }

    /// Akzentfarbe: in der Umgebung die der Umgebung, sonst `custom`, sonst Windows, sonst Orange.
    pub fn accent(custom: Option<[u8; 3]>) -> Color32 {
        let [r, g, b] = super::host_akzent().or(custom).or_else(system_accent).unwrap_or(ACCENT_DEFAULT);
        Color32::from_rgb(r, g, b)
    }

    /// Mischung a -> b, t = Anteil von b
    pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
        Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
    }

    /// Sucht eine installierte Motiva Sans (Steam-Schrift). Wird nie mitgeliefert.
    fn motiva_sans() -> Option<Vec<u8>> {
        let local = std::env::var("LOCALAPPDATA").map(|p| format!("{p}\\Microsoft\\Windows\\Fonts")).unwrap_or_default();
        let dirs = [
            "C:\\Windows\\Fonts",
            local.as_str(),
            "C:\\Program Files (x86)\\Steam\\clientui\\fonts",
            "C:\\Program Files\\Steam\\clientui\\fonts",
        ];
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for e in entries.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if !(n.contains("motiva") && n.contains("regular") && (n.ends_with(".ttf") || n.ends_with(".otf"))) {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(e.path()) {
                    return Some(bytes);
                }
            }
        }
        None
    }

    /// Motiva Sans, sonst Segoe UI, sonst DejaVu. Die egui-Schriften bleiben als Rückfall für Zeichen wie ★ und ◇.
    pub fn install_fonts(ctx: &egui::Context) {
        let files = ["C:\\Windows\\Fonts\\segoeui.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"];
        let Some(bytes) = motiva_sans().or_else(|| files.iter().find_map(|p| std::fs::read(p).ok())) else { return };
        let mut fonts = FontDefinitions::default();
        fonts.font_data.insert("system".into(), Arc::new(FontData::from_owned(bytes)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
        ctx.set_fonts(fonts);
    }

    /// Wendet Minimal Dark auf alle egui-Stile an.
    pub fn apply(ctx: &egui::Context, accent: Color32) {
        ctx.all_styles_mut(|style| {
            let r = CornerRadius::same(RADIUS);
            let v = &mut style.visuals;
            v.dark_mode = true;
            v.override_text_color = None;
            v.weak_text_color = Some(TEXT_MUTED);
            v.panel_fill = BG;
            // Menüs, Dropdowns und Fenster: Fläche #262626, Rahmen #393939 wie die Kontextmenüs.
            // Für Dialogfenster mit Fläche #121212: egui::Window::new(..).frame(theme::dialog_frame(ctx))
            v.window_fill = BORDER;
            v.window_stroke = Stroke::new(1.0, MENU_BORDER);
            v.window_corner_radius = r;
            v.menu_corner_radius = r;
            v.window_shadow = Shadow { offset: [1, 8], blur: 32, spread: 1, color: Color32::from_black_alpha(153) };
            v.popup_shadow = Shadow { offset: [1, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(153) };
            // Spur von Fortschrittsbalken, Rückfall für Eingaben
            v.extreme_bg_color = BORDER;
            // Eingabefelder: #262626 ohne sichtbaren Rahmen
            v.text_edit_bg_color = Some(BORDER);
            v.faint_bg_color = Color32::from_rgb(0x16, 0x16, 0x16);
            v.hyperlink_color = accent;
            v.warn_fg_color = YELLOW;
            v.error_fg_color = RED;
            // Auswahl: Text und Fokusrahmen im Akzent, Fläche als dunkle Tönung
            v.selection.bg_fill = mix(BG, accent, 0.30);
            v.selection.stroke = Stroke::new(1.0, accent);
            v.text_cursor.stroke = Stroke::new(2.0, accent);
            v.table.header_fill = BAR;
            v.table.stripe_fill = Some(Color32::from_rgb(0x16, 0x16, 0x16));
            v.table.hovered_row_fill = Some(SURFACE);
            v.table.selected_row_fill = Some(mix(BG, accent, 0.22));
            v.table.corner_radius = CornerRadius::ZERO;

            // weak_bg_fill = Fläche von Schaltflächen, bg_fill = Checkbox, Radio, Slider-Griff, Scroll-Griff
            let w = &mut v.widgets;
            // Labels, Trennlinien
            w.noninteractive.bg_fill = BG;
            w.noninteractive.weak_bg_fill = BG;
            w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
            w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
            // Ruhe: #121212 mit Rahmen #262626
            w.inactive.weak_bg_fill = BG;
            w.inactive.bg_fill = BORDER;
            w.inactive.bg_stroke = Stroke::new(1.0, BORDER);
            w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
            // Hover: eine Stufe heller, Rahmen und Text im Akzent
            w.hovered.weak_bg_fill = SURFACE;
            w.hovered.bg_fill = HOVER;
            w.hovered.bg_stroke = Stroke::new(1.0, accent);
            w.hovered.fg_stroke = Stroke::new(1.0, accent);
            w.hovered.expansion = 0.0;
            // Gedrückt: Text weiß. Griffe beim Ziehen im Akzent
            w.active.weak_bg_fill = SURFACE;
            w.active.bg_fill = accent;
            w.active.bg_stroke = Stroke::new(1.0, accent);
            w.active.fg_stroke = Stroke::new(1.0, TEXT_STRONG);
            w.active.expansion = 0.0;
            // Geöffnetes Dropdown
            w.open.weak_bg_fill = BAR;
            w.open.bg_fill = BAR;
            w.open.bg_stroke = Stroke::new(1.0, accent);
            w.open.fg_stroke = Stroke::new(1.0, accent);
            for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                wv.corner_radius = r;
            }

            let s = &mut style.spacing;
            s.item_spacing = vec2(8.0, 6.0);
            s.button_padding = vec2(12.0, 5.0);
            s.interact_size.y = 26.0;
            s.icon_width = 14.0;
            s.icon_width_inner = 9.0;
            s.menu_margin = Margin::same(4);
            s.window_margin = Margin::same(20);
            // Scrollbalken wie im Theme: Spur durchsichtig, Griff #262626, 8 px sichtbar
            s.scroll = egui::style::ScrollStyle::solid();
            s.scroll.bar_width = 8.0;
            s.scroll.bar_inner_margin = 2.0;
            s.scroll.dormant_background_opacity = 0.0;
            s.scroll.active_background_opacity = 0.0;
            s.scroll.interact_background_opacity = 0.0;
            style.animation_time = EASE;
        });
    }

    /// Rahmen für Dialogfenster: Fläche #121212, Rahmen #262626, 20 px Innenabstand.
    pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
        egui::Frame::window(&ctx.global_style()).fill(BG).stroke(Stroke::new(1.0, BORDER))
    }

    /// Navigationspunkt wie die Einstellungs-Tabs: Kasten mit Rahmen #262626.
    /// Hover und aktiv: Rahmen und Text im Akzent, der Kasten rückt 2 bzw. 6 px ein.
    pub fn nav_item(ui: &mut egui::Ui, selected: bool, text: &str, accent: Color32) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
        let hovered = resp.hovered();
        let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), hovered && !selected, EASE);
        let s = ui.ctx().animate_bool_with_time(resp.id.with("s"), selected, EASE);
        let k = h.max(s);
        let inset = 2.0 * h + 6.0 * s;
        let fill = if selected { BAR } else { BG };
        let stroke = BORDER.lerp_to_gamma(accent, k);
        let color = if resp.is_pointer_button_down_on() && !selected { TEXT_STRONG } else { TEXT_SOFT.lerp_to_gamma(accent, k) };
        let painter = ui.painter();
        painter.rect(rect.shrink2(vec2(inset, 0.0)), CornerRadius::same(RADIUS), fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        painter.text(rect.left_center() + vec2(12.0 + inset, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(14.0), color);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp
    }

    /// Seitentitel in Akzentfarbe
    pub fn page_title(ui: &mut egui::Ui, text: &str, accent: Color32) {
        ui.label(egui::RichText::new(text).size(22.0).color(accent));
    }

    /// Abschnittstitel: Akzentfarbe, klein
    pub fn section_title(ui: &mut egui::Ui, text: &str, accent: Color32) {
        ui.label(egui::RichText::new(text).size(15.0).color(accent));
    }

    /// Breite Schaltfläche wie "Install a theme". Farben kommen aus `apply`.
    pub fn wide_button(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
        ui.add_sized([width, 32.0], egui::Button::new(text))
    }

    /// Hauptaktion wie Spielen, Installieren, Stoppen: Fläche #2e2e2f, Text in `color`.
    /// Bei Hover füllt sich die Fläche mit `color`, der Text wird weiß.
    /// Farben: RUNNING zum Starten, BLUE zum Laden, RED zum Stoppen, sonst der Akzent.
    pub fn action_button(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
        action_button_sized(ui, text, color, None)
    }

    /// Hauptaktion mit fester Breite, etwa in einer Reihe breiter Schaltflächen.
    pub fn action_button_sized(ui: &mut egui::Ui, text: &str, color: Color32, width: Option<f32>) -> egui::Response {
        let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::PLACEHOLDER);
        let w = width.unwrap_or(galley.size().x + 32.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
        let t = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), EASE);
        let fill = HOVER.lerp_to_gamma(color, t);
        let text_color = color.lerp_to_gamma(Color32::WHITE, t);
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), fill);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, text_color);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        resp
    }

    /// Waagerechter Ausblend-Verlauf wie bei Listenzeilen im Theme:
    /// links `color` voll bis zur Hälfte, dann nach rechts durchsichtig.
    pub fn fade(painter: &egui::Painter, rect: Rect, color: Color32) {
        painter.add(fade_mesh(rect, color));
    }

    /// Der Verlauf als Mesh, z.B. für `Painter::set`, um ihn unter schon reservierte Inhalte zu legen.
    pub fn fade_mesh(rect: Rect, color: Color32) -> Mesh {
        let mid = rect.left() + rect.width() * 0.5;
        let mut mesh = Mesh::default();
        for (x, c) in [(rect.left(), color), (mid, color), (rect.right(), Color32::TRANSPARENT)] {
            mesh.colored_vertex(egui::pos2(x, rect.top()), c);
            mesh.colored_vertex(egui::pos2(x, rect.bottom()), c);
        }
        for i in 0..2u32 {
            let b = i * 2;
            mesh.add_triangle(b, b + 1, b + 2);
            mesh.add_triangle(b + 1, b + 2, b + 3);
        }
        mesh
    }

    /// Listenzeile wie die Spieleliste. `color` ist die Ruhefarbe, etwa TEXT, PRESENT oder RUNNING.
    /// `edge` zeichnet eine Zustandskante links, etwa Some(RUNNING) für "läuft gerade".
    pub fn list_row(ui: &mut egui::Ui, text: &str, color: Color32, selected: bool, edge: Option<Color32>, accent: Color32) -> egui::Response {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
        let hovered = resp.hovered();
        let painter = ui.painter();
        if hovered || selected {
            fade(painter, rect, SURFACE);
        }
        if let Some(edge) = edge {
            let w = if hovered { 3.0 } else { 1.0 };
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(w, rect.height())), 0.0, edge);
        }
        let text_color = if selected {
            accent
        } else if hovered {
            if color == PRESENT {
                accent
            } else {
                TEXT_STRONG
            }
        } else {
            color
        };
        painter.text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), text_color);
        resp
    }
}

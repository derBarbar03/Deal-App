// Im Release-Build unter Windows kein Konsolenfenster öffnen.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;

// Gemeinsame Module aus der Bibliothek; `crate::config` usw. verweisen darauf.
use deal_app::{config, deals, keepa, store, worker};

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Deal-App")
            .with_inner_size([1150.0, 760.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Deal-App",
        options,
        Box::new(|cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(app::DealApp::new(cc)))
        }),
    )
}

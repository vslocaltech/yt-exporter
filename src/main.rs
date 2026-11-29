#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod models;
mod queue;
mod storage;
mod ytdlp;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("YT Exporter — YouTube & YouTube Music")
            .with_inner_size([920.0, 680.0])
            .with_min_inner_size([720.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "YT Exporter",
        options,
        Box::new(|cc| Ok(Box::new(app::ExporterApp::new(cc)))),
    )
}

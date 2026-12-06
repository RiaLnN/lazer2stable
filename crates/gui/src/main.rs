//! Main entrypoint for lazer2stable graphical interface.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod icons;

use app::Lazer2StableApp;
use eframe::egui;
use std::sync::Arc;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../docs/logo-256.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt::init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([820.0, 620.0])
        .with_min_inner_size([500.0, 400.0])
        .with_title("lazer2stable - Migration Tool");

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "lazer2stable",
        options,
        Box::new(|cc| Ok(Box::new(Lazer2StableApp::new(cc)))),
    )
}

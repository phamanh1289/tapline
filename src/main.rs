#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tapline::{settings, ui};

fn main() -> eframe::Result {
    ui::init_local_time();
    let dir = settings::data_dir();
    tapline::logs::init(&dir);
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Tapline")
            .with_app_id("dev.tapline.Tapline")
            .with_inner_size([1360.0, 840.0])
            .with_min_inner_size([860.0, 520.0])
            .with_icon(icon),
        persistence_path: Some(dir.join("window.ron")),
        ..Default::default()
    };
    eframe::run_native("Tapline", options, Box::new(|cc| Ok(Box::new(ui::App::new(&cc.egui_ctx, dir)?))))
}

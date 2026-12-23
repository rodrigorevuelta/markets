//! Alpaca Chart: gráfica de cotizaciones de una empresa con datos de Alpaca.

mod alpaca;
mod app;
mod chart;
mod config;
mod export;
mod format;
mod guide;
mod indicators;
mod model;
mod storage;
mod stream;
mod theme;

use eframe::egui;

fn main() -> eframe::Result {
    // Carga el archivo `.env` de la carpeta actual (o de sus padres) sin pisar
    // variables de entorno ya definidas.
    let _ = dotenvy::dotenv();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Alpaca Chart · Cotizaciones")
            .with_inner_size([1240.0, 800.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Alpaca Chart",
        options,
        Box::new(|cc| Ok(Box::new(app::AlpacaChartApp::new(cc)))),
    )
}

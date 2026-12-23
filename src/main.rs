//! Markets: gráfica de cotizaciones de una empresa con datos de Alpaca.

mod alpaca;
mod app;
mod chart;
mod config;
mod export;
mod format;
mod fx;
mod guide;
mod indicators;
mod model;
mod news;
mod portfolio;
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
            .with_title("Markets · Cotizaciones")
            .with_decorations(false)
            .with_fullscreen(true)
            .with_maximized(true)
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([840.0, 540.0]),
        // Desactiva la restauración del tamaño de ventana anterior para que
        // la aplicación arranque siempre a pantalla completa en cualquier monitor
        // (las preferencias del usuario se siguen guardando en `eframe::Storage`).
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Markets",
        options,
        Box::new(|cc| Ok(Box::new(app::MarketsApp::new(cc)))),
    )
}

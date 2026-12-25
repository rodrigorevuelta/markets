#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Markets: gráfica de cotizaciones de una empresa con datos de Alpaca.

mod alpaca;
mod app;
mod chart;
mod config;
mod export;
mod format;
mod fx;
mod guide;
mod hours;
mod indicators;
mod model;
mod news;
mod overlay;
mod portfolio;
mod storage;
mod stream;
mod theme;

use std::sync::Arc;

use eframe::egui;

const fn rgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r as f32, g as f32, b as f32]
}

/// Distancia con signo a un rectángulo redondeado (negativa dentro).
fn sd_round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, radius: f32) -> f32 {
    let qx = (x - cx).abs() - (hw - radius);
    let qy = (y - cy).abs() - (hh - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// Icono de la aplicación para la ventana y la barra de tareas: la misma
/// insignia de Markets (fondo azul con degradado y tres velas ascendentes) que
/// se dibuja en la barra de título, rasterizada con supermuestreo.
fn app_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    const SAMPLES: u32 = 4;
    const TOP: [f32; 3] = rgb(0x93, 0xbd, 0xf5);
    const BOTTOM: [f32; 3] = rgb(0x72, 0x9e, 0xe6);

    // (centro x, mecha arriba, cuerpo arriba, cuerpo abajo, mecha abajo, color)
    // en el mismo sistema de 22 unidades que el logotipo vectorial.
    let candles: [(f32, f32, f32, f32, f32, [f32; 3]); 3] = [
        (
            6.3,
            12.6,
            14.2,
            16.8,
            18.2,
            rgb(0xb9, 0xf3, 0xe4),
        ),
        (11.0, 9.0, 10.8, 14.2, 15.6, rgb(0xff, 0xfb, 0xef)),
        (
            15.7,
            4.2,
            6.2,
            11.0,
            12.4,
            rgb(0xff, 0xdd, 0xa8),
        ),
    ];

    let scale = SIZE as f32 / 22.0;
    let center = SIZE as f32 * 0.5;
    let badge_radius = 14.0;
    let step = 1.0 / SAMPLES as f32;
    let total = (SAMPLES * SAMPLES) as f32;

    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    for py in 0..SIZE {
        for px in 0..SIZE {
            let mut sum = [0.0f32; 4];
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = px as f32 + (sx as f32 + 0.5) * step;
                    let y = py as f32 + (sy as f32 + 0.5) * step;
                    if sd_round_rect(x, y, center, center, center, center, badge_radius) > 0.0 {
                        continue;
                    }
                    let t = (y / SIZE as f32).clamp(0.0, 1.0);
                    let mut c = [0.0, 0.0, 0.0, 1.0];
                    for (i, channel) in c.iter_mut().take(3).enumerate() {
                        *channel = TOP[i] + (BOTTOM[i] - TOP[i]) * t;
                    }
                    for &(cx, wick_top, body_top, body_bottom, wick_bottom, col) in &candles {
                        let ux = cx * scale;
                        let wick_half = 0.7 * scale;
                        let wick_cy = (wick_top + wick_bottom) * 0.5 * scale;
                        let wick_hh = (wick_bottom - wick_top) * 0.5 * scale;
                        let body_half = 1.7 * scale;
                        let body_cy = (body_top + body_bottom) * 0.5 * scale;
                        let body_hh = (body_bottom - body_top) * 0.5 * scale;
                        let in_wick =
                            sd_round_rect(x, y, ux, wick_cy, wick_half, wick_hh, wick_half) <= 0.0;
                        let in_body =
                            sd_round_rect(x, y, ux, body_cy, body_half, body_hh, scale) <= 0.0;
                        if in_wick || in_body {
                            c[0] = col[0];
                            c[1] = col[1];
                            c[2] = col[2];
                        }
                    }
                    for (dst, src) in sum.iter_mut().zip(c) {
                        *dst += src;
                    }
                }
            }
            let alpha = sum[3];
            if alpha > 0.0 {
                let idx = ((py * SIZE + px) * 4) as usize;
                rgba[idx] = (sum[0] / alpha).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (sum[1] / alpha).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (sum[2] / alpha).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = (alpha / total * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    egui::IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

fn main() -> eframe::Result {
    // Evita que Windows 11 use la ruta rápida de composición que hace
    // parpadear toda la ventana al mover el ratón (ver `src/overlay.rs`).
    overlay::spawn();

    // Carga el archivo `.env` de la carpeta actual (o de sus padres) sin pisar
    // variables de entorno ya definidas.
    let _ = dotenvy::dotenv();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Markets · Cotizaciones")
            .with_icon(Arc::new(app_icon()))
            .with_app_id("markets")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_is_opaque_in_the_center_and_transparent_at_corners() {
        let icon = app_icon();
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        let center = ((32 * 64 + 32) * 4) as usize;
        assert_eq!(icon.rgba[center + 3], 255);
        let corner = ((0 * 64 + 0) * 4) as usize;
        assert_eq!(icon.rgba[corner + 3], 0);
    }
}

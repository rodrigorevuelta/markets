//! Exportación de datos a CSV y de la vista a PNG.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use chrono::SecondsFormat;
use eframe::egui::ColorImage;

use crate::model::Candle;

/// Cabecera del CSV. Se antepone BOM UTF-8 para que Excel reconozca los acentos.
const CSV_HEADER: &str = "fecha_hora,apertura,maximo,minimo,cierre,volumen,operaciones,vwap";

/// Convierte las velas en CSV. La fecha va en ISO 8601 UTC y los números usan
/// punto decimal (formato estándar para hojas de cálculo y análisis).
pub fn candles_to_csv(candles: &[Candle]) -> String {
    let mut out = String::with_capacity(64 + candles.len() * 80);
    out.push('\u{feff}');
    out.push_str(CSV_HEADER);
    out.push('\n');
    for c in candles {
        out.push_str(&c.t.to_rfc3339_opts(SecondsFormat::Secs, true));
        out.push(',');
        push_num(&mut out, c.o);
        out.push(',');
        push_num(&mut out, c.h);
        out.push(',');
        push_num(&mut out, c.l);
        out.push(',');
        push_num(&mut out, c.c);
        out.push(',');
        push_num(&mut out, c.v);
        out.push(',');
        if let Some(n) = c.n {
            out.push_str(&n.to_string());
        }
        out.push(',');
        if let Some(vw) = c.vw {
            push_num(&mut out, vw);
        }
        out.push('\n');
    }
    out
}

fn push_num(out: &mut String, value: f64) {
    if !value.is_finite() {
        return;
    }
    // `{value}` imprime el número decimal más corto que representa el valor
    // (sin notación científica para precios y volúmenes habituales).
    out.push_str(&format!("{value}"));
}

/// Escribe las velas en `path` como CSV.
pub fn write_csv(path: &Path, candles: &[Candle]) -> Result<(), String> {
    let file = File::create(path).map_err(|e| format!("No se pudo crear el archivo: {e}"))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(candles_to_csv(candles).as_bytes())
        .map_err(|e| format!("No se pudo escribir el CSV: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("No se pudo guardar el CSV: {e}"))
}

/// Guarda una captura de egui como PNG en `path`.
pub fn write_png(path: &Path, image: &ColorImage) -> Result<(), String> {
    let [w, h] = image.size;
    let expected = w.saturating_mul(h);
    if expected == 0 || image.pixels.len() != expected {
        return Err("La captura recibida no tiene un tamaño válido.".to_string());
    }
    let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    let buffer = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
        .ok_or_else(|| "No se pudo preparar la imagen capturada.".to_string())?;
    image::DynamicImage::ImageRgba8(buffer)
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| format!("No se pudo guardar la imagen PNG: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn sample() -> Vec<Candle> {
        vec![
            Candle {
                t: Utc.with_ymd_and_hms(2025, 3, 3, 5, 0, 0).unwrap(),
                o: 100.0,
                h: 101.25,
                l: 99.5,
                c: 100.75,
                v: 1_234_567.0,
                n: Some(42),
                vw: Some(100.6),
            },
            Candle {
                t: Utc.with_ymd_and_hms(2025, 3, 4, 5, 0, 0).unwrap(),
                o: 101.0,
                h: 102.0,
                l: 100.0,
                c: 101.5,
                v: 2_000_000.0,
                n: None,
                vw: None,
            },
        ]
    }

    #[test]
    fn csv_has_bom_header_and_one_row_per_candle() {
        let csv = candles_to_csv(&sample());
        assert!(csv.starts_with('\u{feff}'));
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], CSV_HEADER);
        assert_eq!(
            lines[1],
            "2025-03-03T05:00:00Z,100,101.25,99.5,100.75,1234567,42,100.6"
        );
        // Campos opcionales ausentes quedan vacíos, no como texto.
        assert_eq!(lines[2], "2025-03-04T05:00:00Z,101,102,100,101.5,2000000,,");
    }

    #[test]
    fn csv_of_empty_series_is_just_the_header() {
        let csv = candles_to_csv(&[]);
        assert_eq!(csv.trim_start_matches('\u{feff}').lines().count(), 1);
    }

    #[test]
    fn write_csv_and_png_to_disk() {
        let dir = std::env::temp_dir().join(format!("alpaca-chart-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let csv_path = dir.join("velas.csv");
        write_csv(&csv_path, &sample()).unwrap();
        let text = std::fs::read_to_string(&csv_path).unwrap();
        assert!(text.contains("2025-03-03T05:00:00Z"));

        // Imagen 2x1 con dos colores para comprobar que se codifica como PNG.
        let pixels = vec![
            eframe::egui::Color32::from_rgb(255, 0, 0),
            eframe::egui::Color32::from_rgb(0, 255, 0),
        ];
        let image = ColorImage::new([2, 1], pixels);
        let png_path = dir.join("captura.png");
        write_png(&png_path, &image).unwrap();
        let bytes = std::fs::read(&png_path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::open(&png_path).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 1));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 255, 0, 255]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_png_rejects_bad_dimensions() {
        // Estructura incoherente a propósito: 2×2 pero solo 2 píxeles.
        let image = ColorImage {
            size: [2, 2],
            source_size: eframe::egui::vec2(2.0, 2.0),
            pixels: vec![eframe::egui::Color32::BLACK; 2],
        };
        let path = std::env::temp_dir().join("alpaca-chart-bad.png");
        assert!(write_png(&path, &image).is_err());
    }
}

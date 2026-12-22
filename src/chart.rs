//! Gráfica de velas (candlestick) + volumen, indicadores y paneles auxiliares,
//! dibujada con `egui_plot`.
//!
//! Cada vela se representa con dos barras de `BarChart`: una mecha fina
//! (mínimo → máximo) y un cuerpo ancho (apertura → cierre). Todas las gráficas
//! comparten el eje X (índice de vela) mediante `link_axis`/`link_cursor`, de
//! modo que el zoom y el desplazamiento se aplican a la vez a todos los paneles.

use std::ops::RangeInclusive;

use chrono::{DateTime, Local, Utc};
use eframe::egui::{self, Color32, RichText, Stroke, Ui};
use egui_plot::{
    Bar, BarChart, GridInput, GridMark, HLine, HPlacement, HoverPosition, Line, LineStyle, Plot,
};

use crate::format::{
    self, fmt_date_long, fmt_date_short, fmt_decimal, fmt_hm, fmt_int, fmt_volume_compact,
};
use crate::indicators::{self, MacdSeries};
use crate::model::{Candle, Timeframe};
use crate::storage::IndicatorSettings;

/// Color de las velas alcistas (cierre >= apertura).
pub const BULL: Color32 = Color32::from_rgb(0x26, 0xa6, 0x9a);
/// Color de las velas bajistas (cierre < apertura).
pub const BEAR: Color32 = Color32::from_rgb(0xef, 0x53, 0x50);

// Colores de cada indicador. Son públicos para que la leyenda y la pestaña de
// ayuda usen exactamente los mismos colores que la gráfica.
pub const SMA20_COLOR: Color32 = Color32::from_rgb(0xf5, 0xc5, 0x42);
pub const SMA50_COLOR: Color32 = Color32::from_rgb(0x42, 0xa5, 0xf5);
pub const SMA200_COLOR: Color32 = Color32::from_rgb(0xab, 0x47, 0xbc);
pub const EMA20_COLOR: Color32 = Color32::from_rgb(0xff, 0x98, 0x00);
pub const EMA50_COLOR: Color32 = Color32::from_rgb(0xec, 0x40, 0x7a);
pub const BOLLINGER_COLOR: Color32 = Color32::from_rgb(0x90, 0xca, 0xf9);
pub const VWAP_COLOR: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const VOLUME_MA_COLOR: Color32 = Color32::from_rgb(0xff, 0xb7, 0x4d);
pub const RSI_COLOR: Color32 = Color32::from_rgb(0xb3, 0x88, 0xff);
pub const MACD_COLOR: Color32 = Color32::from_rgb(0x42, 0xa5, 0xf5);
pub const SIGNAL_COLOR: Color32 = Color32::from_rgb(0xff, 0xb7, 0x4d);
pub const STOCH_K_COLOR: Color32 = Color32::from_rgb(0xff, 0x70, 0x43);
pub const STOCH_D_COLOR: Color32 = Color32::from_rgb(0x29, 0xb6, 0xf6);
pub const ATR_COLOR: Color32 = Color32::from_rgb(0x4d, 0xd0, 0xe1);
pub const GUIDE_COLOR: Color32 = Color32::from_rgb(0x4a, 0x55, 0x6e);
const LEGEND_VALUE_COLOR: Color32 = Color32::from_rgb(0x9a, 0xa3, 0xb8);
const LEGEND_SWATCH_SIZE: egui::Vec2 = egui::vec2(18.0, 10.0);
/// Altura reservada para la fila de leyenda de cada gráfica.
const LEGEND_HEIGHT: f32 = 26.0;

const BODY_WIDTH: f64 = 0.68;
const WICK_WIDTH: f64 = 0.12;
/// Misma anchura que el cuerpo para que el eje X automático coincida en ambas gráficas.
const VOLUME_WIDTH: f64 = BODY_WIDTH;

const CHART_BG: Color32 = Color32::from_rgb(0x0f, 0x13, 0x1c);
const GRID_COLOR: Color32 = Color32::from_rgb(0x1f, 0x25, 0x35);
const CURSOR_COLOR: Color32 = Color32::from_rgb(0x6b, 0x77, 0x8f);
/// Ancho mínimo (en puntos) del eje Y; igual en todas las gráficas para que las
/// líneas verticales de la rejilla queden alineadas.
const AXIS_MIN_WIDTH: f32 = 92.0;

/// Pasos "bonitos" para las marcas del eje X (índices de velas).
const NICE_X_STEPS: [f64; 18] = [
    1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 2500.0,
    5000.0, 10000.0, 20000.0, 50000.0,
];

pub struct ChartMeta<'a> {
    pub symbol: &'a str,
    pub timeframe: Timeframe,
}

fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Redondea `min_step` hacia arriba al siguiente paso "bonito": 1, 2, 2,5 o 5
/// multiplicados por una potencia de 10.
fn nice_step(min_step: f64) -> f64 {
    if !min_step.is_finite() || min_step <= 0.0 {
        return 1.0;
    }
    let magnitude = 10f64.powf(min_step.log10().floor());
    let normalized = min_step / magnitude;
    let eps = 1e-9;
    let nice = if normalized <= 1.0 + eps {
        1.0
    } else if normalized <= 2.0 + eps {
        2.0
    } else if normalized <= 2.5 + eps {
        2.5
    } else if normalized <= 5.0 + eps {
        5.0
    } else {
        10.0
    };
    nice * magnitude
}

/// Marcas del eje Y de volumen. El espaciador por defecto de `egui_plot` usa
/// pasos logarítmicos que, en una gráfica baja como la de volumen, dejan
/// etiquetas demasiado juntas y solo se dibuja el «0»; aquí elegimos un paso
/// que deja sitio de sobra entre etiquetas.
fn volume_marks(input: GridInput) -> Vec<GridMark> {
    let (lo, hi) = input.bounds;
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return Vec::new();
    }
    // `base_step_size` equivale a ~8 px en unidades de datos. Con un paso de 4
    // veces eso, las marcas quedan a 32-64 px según cuánto redondee `nice_step`:
    // siempre por encima del mínimo (20 px) que exige `egui_plot` para etiquetar.
    let step = nice_step(input.base_step_size * 4.0);
    let first = (lo / step).ceil() as i64;
    let last = (hi / step).floor() as i64;
    (first..=last)
        .map(|k| GridMark {
            value: k as f64 * step,
            step_size: step,
        })
        .collect()
}

/// Escala vertical de la gráfica de precios.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PriceScale {
    Linear,
    Log,
}

impl PriceScale {
    fn new(log: bool) -> Self {
        if log { Self::Log } else { Self::Linear }
    }

    /// Precio → coordenada Y de la gráfica.
    fn to_plot(self, price: f64) -> f64 {
        match self {
            Self::Linear => price,
            Self::Log => price.max(1e-9).log10(),
        }
    }

    /// Coordenada Y de la gráfica → precio.
    fn to_price(self, value: f64) -> f64 {
        match self {
            Self::Linear => value,
            Self::Log => 10f64.powf(value),
        }
    }
}

/// Marcas del eje Y en escala logarítmica: valores "redondos" 1, 2 y 5 por
/// cada potencia de 10, descartando los que quedarían demasiado juntos.
fn log_price_marks(input: GridInput) -> Vec<GridMark> {
    let (lo, hi) = input.bounds;
    if !lo.is_finite() || !hi.is_finite() || hi <= lo {
        return Vec::new();
    }
    let k0 = lo.floor() as i32 - 1;
    let k1 = hi.ceil() as i32 + 1;
    let mut candidates: Vec<(f64, bool)> = Vec::new();
    for k in k0..=k1 {
        for (m, major) in [(1.0_f64, true), (2.0, false), (5.0, false)] {
            let v = (m * 10f64.powi(k)).log10();
            if v >= lo - 1e-9 && v <= hi + 1e-9 {
                candidates.push((v, major));
            }
        }
    }
    // Primero las décadas (1, 10, 100…) y después 2 y 5.
    candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.total_cmp(&b.0)));

    // `base_step_size` son ~8 px en unidades de datos: se exigen ~26 px entre
    // etiquetas para que el eje Y nunca las oculte.
    let min_gap = input.base_step_size * (26.0 / 8.0);
    let mut kept: Vec<GridMark> = Vec::new();
    for (value, major) in candidates {
        if kept.iter().all(|k| (k.value - value).abs() >= min_gap) {
            kept.push(GridMark {
                value,
                step_size: input.base_step_size * if major { 10.0 } else { 4.0 },
            });
        }
    }
    kept.sort_by(|a, b| a.value.total_cmp(&b.value));
    kept
}

/// Puntos `[índice, valor]` de una serie con huecos (`None`), transformando el
/// valor con la escala de precios.
fn line_points(series: &[Option<f64>], scale: PriceScale) -> Vec<[f64; 2]> {
    series
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            v.filter(|v| v.is_finite())
                .map(|v| [i as f64, scale.to_plot(v)])
        })
        .collect()
}

/// Dibuja las gráficas (precio, volumen y, opcionalmente, RSI y MACD) ocupando
/// el espacio disponible de `ui`.
///
/// `reset_view` fuerza a reencuadrar la vista (por ejemplo, al cargar otro símbolo).
pub fn show(
    ui: &mut Ui,
    candles: &[Candle],
    meta: &ChartMeta<'_>,
    reset_view: bool,
    settings: &IndicatorSettings,
) {
    if candles.is_empty() {
        return;
    }
    let n = candles.len();
    // `Plot` pinta su fondo con `extreme_bg_color`; lo oscurecemos solo dentro de la gráfica.
    ui.visuals_mut().extreme_bg_color = CHART_BG;

    let scale = PriceScale::new(settings.log_scale);

    // ---- Series de indicadores -------------------------------------------------
    let closes: Vec<f64> = candles.iter().map(|c| c.c).collect();
    let volumes: Vec<f64> = candles.iter().map(|c| c.v).collect();
    let sma20 = settings.sma20.then(|| indicators::sma(&closes, 20));
    let sma50 = settings.sma50.then(|| indicators::sma(&closes, 50));
    let sma200 = settings.sma200.then(|| indicators::sma(&closes, 200));
    let ema20 = settings.ema20.then(|| indicators::ema(&closes, 20));
    let ema50 = settings.ema50.then(|| indicators::ema(&closes, 50));
    let bollinger = settings
        .bollinger
        .then(|| indicators::bollinger(&closes, 20, 2.0));
    let vwap_series = settings.vwap.then(|| indicators::vwap(candles));
    let volume_ma = settings.volume_ma.then(|| indicators::sma(&volumes, 20));
    let rsi_series = settings.rsi.then(|| indicators::rsi(&closes, 14));
    let macd_series: Option<MacdSeries> =
        settings.macd.then(|| indicators::macd(&closes, 12, 26, 9));
    let stoch_series = settings
        .stochastic
        .then(|| indicators::stochastic(candles, 14, 3, 3));
    let atr_series = settings.atr.then(|| indicators::atr(candles, 14));

    // ---- Dimensiones ---------------------------------------------------------
    let avail = ui.available_size();
    let gap = 10.0;
    let extras = usize::from(rsi_series.is_some())
        + usize::from(macd_series.is_some())
        + usize::from(stoch_series.is_some())
        + usize::from(atr_series.is_some());
    let plots = 2 + extras;
    let total_gaps = gap * (1 + extras) as f32 + LEGEND_HEIGHT * plots as f32;
    let usable_h = (avail.y - total_gaps).max(240.0);
    let (volume_h, panel_h) = if extras == 0 {
        ((usable_h * 0.24).max(70.0), 0.0)
    } else {
        let volume = (usable_h * 0.13).clamp(48.0, 100.0);
        // Reparte como máximo el 60 % de la altura entre los paneles auxiliares
        // para que la gráfica de precios siempre conserve sitio.
        let panel = ((usable_h * 0.60) / extras as f32).clamp(48.0, 120.0);
        (volume, panel)
    };
    let price_h = (usable_h - volume_h - panel_h * extras as f32).max(140.0);
    let width = avail.x.max(240.0);

    // ---- Datos derivados (en la escala de la gráfica) ---------------------------
    let mut min_p = f64::INFINITY;
    let mut max_p = f64::NEG_INFINITY;
    let mut max_volume = 0.0_f64;
    for c in candles {
        let hi = c.h.max(c.o).max(c.c);
        let lo = c.l.min(c.o).min(c.c);
        min_p = min_p.min(scale.to_plot(lo));
        max_p = max_p.max(scale.to_plot(hi));
        max_volume = max_volume.max(c.v.max(0.0));
    }
    let price_span = (max_p - min_p).max(max_p.abs() * 1e-6).max(1e-9);
    let is_flat = (max_p - min_p) <= max_p.abs() * 1e-9 + f64::EPSILON;
    // Altura mínima del cuerpo para que las velas "doji" sigan siendo visibles.
    let min_body = price_span * 0.0012;

    // Velas: cada una se dibuja con dos barras (mecha fina + cuerpo ancho).
    let mut candle_bars: Vec<Bar> = Vec::with_capacity(n * 2);
    for (i, c) in candles.iter().enumerate() {
        let color = if c.c >= c.o { BULL } else { BEAR };
        let hi = scale.to_plot(c.h.max(c.o).max(c.c));
        let lo = scale.to_plot(c.l.min(c.o).min(c.c));
        let body_lo = scale.to_plot(c.o.min(c.c));
        let body_hi = scale.to_plot(c.o.max(c.c)).max(body_lo + min_body);
        let x = i as f64;

        candle_bars.push(
            Bar::new(x, (hi - lo).max(f64::EPSILON))
                .base_offset(lo)
                .width(WICK_WIDTH)
                .fill(color)
                .stroke(Stroke::NONE),
        );
        candle_bars.push(
            Bar::new(x, body_hi - body_lo)
                .base_offset(body_lo)
                .width(BODY_WIDTH)
                .fill(color)
                .stroke(Stroke::new(1.0, color)),
        );
    }

    let volume_bars: Vec<Bar> = candles
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let base = if c.c >= c.o { BULL } else { BEAR };
            Bar::new(i as f64, c.v.max(0.0))
                .width(VOLUME_WIDTH)
                .fill(with_alpha(base, 120))
                .stroke(Stroke::NONE)
        })
        .collect();

    // ---- Formateadores de ejes y tooltip ---------------------------------------
    let same_local_day = candles
        .first()
        .zip(candles.last())
        .map(|(a, b)| {
            a.t.with_timezone(&Local).date_naive() == b.t.with_timezone(&Local).date_naive()
        })
        .unwrap_or(true);

    let price_decimals = format::decimals_for_price(candles.last().map(|c| c.c).unwrap_or(1.0));
    let y_price_formatter = move |mark: GridMark, _range: &RangeInclusive<f64>| {
        if settings.log_scale {
            let price = scale.to_price(mark.value);
            fmt_decimal(price, format::decimals_for_price(price))
        } else {
            fmt_decimal(mark.value, price_decimals)
        }
    };
    let y_volume_formatter =
        |mark: GridMark, _range: &RangeInclusive<f64>| fmt_volume_compact(mark.value);
    let y_plain_formatter =
        |mark: GridMark, _range: &RangeInclusive<f64>| fmt_decimal(mark.value, 2);

    let x_formatter = move |mark: GridMark, _range: &RangeInclusive<f64>| -> String {
        let idx = (mark.value.round() as isize).clamp(0, n as isize - 1) as usize;
        x_tick_text(candles[idx].t, meta.timeframe, same_local_day)
    };

    // Marcas del eje X en índices enteros (nunca fracciones de vela).
    let x_grid = move |input: GridInput| -> Vec<GridMark> {
        if n == 0 {
            return Vec::new();
        }
        // ~100 px entre marcas: `base_step_size` ya es "8 px" en unidades de datos.
        let target = (input.base_step_size * 12.0).max(1.0);
        let step = NICE_X_STEPS
            .iter()
            .copied()
            .find(|s| *s >= target)
            .unwrap_or_else(|| 10f64.powf(target.log10().floor()) * 10.0);
        let lo = input.bounds.0.max(0.0);
        let hi = input.bounds.1.min((n - 1) as f64);
        if hi < lo {
            return Vec::new();
        }
        let first = (lo / step).ceil() as i64;
        let last = (hi / step).floor() as i64;
        (first..=last)
            .map(|k| GridMark {
                value: k as f64 * step,
                step_size: step,
            })
            .collect()
    };

    // Tooltip de la gráfica de precios: datos de la vela más cercana + indicadores.
    let symbol = meta.symbol;
    let timeframe = meta.timeframe;
    let hovered_index = move |pos: &HoverPosition<'_>| -> Option<usize> {
        let position = match pos {
            HoverPosition::NearDataPoint { position, .. }
            | HoverPosition::Elsewhere { position } => position,
        };
        if position.x < -0.5 || position.x > candles.len() as f64 - 0.5 {
            return None;
        }
        Some((position.x.round() as isize).clamp(0, candles.len() as isize - 1) as usize)
    };

    let sma20_ref = sma20.as_deref();
    let sma50_ref = sma50.as_deref();
    let sma200_ref = sma200.as_deref();
    let ema20_ref = ema20.as_deref();
    let ema50_ref = ema50.as_deref();
    let boll_ref = bollinger.as_ref();
    let vwap_ref = vwap_series.as_deref();
    let price_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let mut text = tooltip_text(candles, idx, symbol, timeframe);
        let dec = format::decimals_for_price(candles[idx].c);
        let mut push_indicator = |name: &str, series: Option<&[Option<f64>]>| {
            if let Some(Some(v)) = series.map(|s| s.get(idx).copied().flatten()) {
                text.push_str(&format!("\n{name}: {}", fmt_decimal(v, dec)));
            }
        };
        push_indicator("SMA 20", sma20_ref);
        push_indicator("SMA 50", sma50_ref);
        push_indicator("SMA 200", sma200_ref);
        push_indicator("EMA 20", ema20_ref);
        push_indicator("EMA 50", ema50_ref);
        if let Some(b) = boll_ref {
            push_indicator("Bollinger sup.", Some(b.upper.as_slice()));
            push_indicator("Bollinger media", Some(b.middle.as_slice()));
            push_indicator("Bollinger inf.", Some(b.lower.as_slice()));
        }
        push_indicator("VWAP", vwap_ref);
        Some(text)
    };

    let volume_ma_ref = volume_ma.as_deref();
    let volume_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let c = &candles[idx];
        let mut text = format!(
            "{symbol} · {}\nVolumen: {}",
            when_text(c.t, timeframe),
            fmt_int(c.v)
        );
        if let Some(Some(v)) = volume_ma_ref.map(|s| s.get(idx).copied().flatten()) {
            text.push_str(&format!("\nMedia 20: {}", fmt_volume_compact(v)));
        }
        Some(text)
    };

    let rsi_ref = rsi_series.as_deref();
    let rsi_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let value = rsi_ref.and_then(|s| s.get(idx).copied().flatten());
        let c = &candles[idx];
        let value_text = value
            .map(|v| fmt_decimal(v, 1))
            .unwrap_or_else(|| "—".to_string());
        Some(format!(
            "{symbol} · {}\nRSI (14): {value_text}",
            when_text(c.t, timeframe)
        ))
    };

    let macd_ref = macd_series.as_ref();
    let macd_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let c = &candles[idx];
        let series = macd_ref?;
        let fmt_opt = |s: &[Option<f64>]| {
            s.get(idx)
                .copied()
                .flatten()
                .map(|v| fmt_decimal(v, 3))
                .unwrap_or_else(|| "—".to_string())
        };
        Some(format!(
            "{symbol} · {}\nMACD: {}\nSeñal: {}\nHistograma: {}",
            when_text(c.t, timeframe),
            fmt_opt(&series.macd),
            fmt_opt(&series.signal),
            fmt_opt(&series.histogram)
        ))
    };

    let stoch_ref = stoch_series.as_ref();
    let stoch_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let c = &candles[idx];
        let series = stoch_ref?;
        let fmt_opt = |s: &[Option<f64>]| {
            s.get(idx)
                .copied()
                .flatten()
                .map(|v| fmt_decimal(v, 1))
                .unwrap_or_else(|| "—".to_string())
        };
        Some(format!(
            "{symbol} · {}\n%K (14, 3): {}\n%D (3): {}",
            when_text(c.t, timeframe),
            fmt_opt(&series.k),
            fmt_opt(&series.d)
        ))
    };

    let atr_ref = atr_series.as_deref();
    let atr_tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
        let idx = hovered_index(pos)?;
        let c = &candles[idx];
        let value = atr_ref
            .and_then(|s| s.get(idx).copied().flatten())
            .map(|v| fmt_decimal(v, format::decimals_for_price(c.c)))
            .unwrap_or_else(|| "—".to_string());
        Some(format!(
            "{symbol} · {}\nATR (14): {value}",
            when_text(c.t, timeframe)
        ))
    };

    let axes_group = egui::Id::new("alpaca_chart_axes");
    let cursor_group = egui::Id::new("alpaca_chart_cursor");

    // Solo la gráfica que queda más abajo muestra las etiquetas de fecha.
    let show_x_on_volume = extras == 0;
    let rsi_is_bottom = rsi_series.is_some() && macd_series.is_none() && stoch_series.is_none() && atr_series.is_none();
    let macd_is_bottom = macd_series.is_some() && stoch_series.is_none() && atr_series.is_none();
    let stoch_is_bottom = stoch_series.is_some() && atr_series.is_none();

    // ---- Gráfica de precios (velas + indicadores superpuestos) -----------------
    ui.horizontal_wrapped(|ui| {
        legend_item(ui, BULL, LegendStyle::Bar, "Alcista", None);
        legend_item(ui, BEAR, LegendStyle::Bar, "Bajista", None);
        for (series, name, color, style) in [
            (sma20_ref, "SMA 20", SMA20_COLOR, LegendStyle::Line),
            (sma50_ref, "SMA 50", SMA50_COLOR, LegendStyle::Line),
            (sma200_ref, "SMA 200", SMA200_COLOR, LegendStyle::Line),
            (ema20_ref, "EMA 20", EMA20_COLOR, LegendStyle::Line),
            (ema50_ref, "EMA 50", EMA50_COLOR, LegendStyle::Line),
        ] {
            if let Some(series) = series {
                legend_item(
                    ui,
                    color,
                    style,
                    name,
                    last_value(series).map(|v| fmt_decimal(v, price_decimals)),
                );
            }
        }
        if let Some(b) = boll_ref {
            legend_item(
                ui,
                BOLLINGER_COLOR,
                LegendStyle::Line,
                "Bollinger sup.",
                last_value(&b.upper).map(|v| fmt_decimal(v, price_decimals)),
            );
            legend_item(
                ui,
                BOLLINGER_COLOR,
                LegendStyle::Dashed,
                "Bollinger media",
                last_value(&b.middle).map(|v| fmt_decimal(v, price_decimals)),
            );
            legend_item(
                ui,
                BOLLINGER_COLOR,
                LegendStyle::Line,
                "Bollinger inf.",
                last_value(&b.lower).map(|v| fmt_decimal(v, price_decimals)),
            );
        }
        if let Some(series) = vwap_ref {
            legend_item(
                ui,
                VWAP_COLOR,
                LegendStyle::Line,
                "VWAP",
                last_value(series).map(|v| fmt_decimal(v, price_decimals)),
            );
        }
    });

    let mut price_plot = base_plot(
        "alpaca_price_plot",
        price_h,
        width,
        axes_group,
        cursor_group,
    )
    .allow_boxed_zoom(true)
    .show_grid([true, true])
    .x_grid_spacer(x_grid)
    .y_axis_formatter(y_price_formatter)
    .label_formatter(price_tooltip);
    if settings.log_scale {
        price_plot = price_plot.y_grid_spacer(log_price_marks);
    }
    if reset_view {
        price_plot = price_plot.reset();
    }
    if is_flat {
        // Con precios planos el rango Y sería de altura cero: damos un margen fijo.
        let margin = if settings.log_scale { 0.01 } else { 0.5 };
        price_plot = price_plot
            .include_y(min_p - margin)
            .include_y(max_p + margin);
    }

    price_plot.show(ui, |plot_ui| {
        plot_ui.bar_chart(
            BarChart::new("velas", candle_bars)
                .allow_hover(false)
                .id("alpaca_candles"),
        );
        for (series, name, color) in [
            (sma20_ref, "SMA 20", SMA20_COLOR),
            (sma50_ref, "SMA 50", SMA50_COLOR),
            (sma200_ref, "SMA 200", SMA200_COLOR),
            (ema20_ref, "EMA 20", EMA20_COLOR),
            (ema50_ref, "EMA 50", EMA50_COLOR),
        ] {
            if let Some(series) = series {
                plot_ui.line(
                    Line::new(name, line_points(series, scale))
                        .color(color)
                        .width(1.6),
                );
            }
        }
        if let Some(b) = boll_ref {
            plot_ui.line(
                Line::new("Bollinger sup.", line_points(&b.upper, scale))
                    .color(BOLLINGER_COLOR)
                    .width(1.3),
            );
            plot_ui.line(
                Line::new("Bollinger media", line_points(&b.middle, scale))
                    .color(BOLLINGER_COLOR)
                    .style(LineStyle::dashed_dense())
                    .width(1.2),
            );
            plot_ui.line(
                Line::new("Bollinger inf.", line_points(&b.lower, scale))
                    .color(BOLLINGER_COLOR)
                    .width(1.3),
            );
        }
        if let Some(series) = vwap_ref {
            plot_ui.line(
                Line::new("VWAP", line_points(series, scale))
                    .color(VWAP_COLOR)
                    .width(1.4),
            );
        }
    });

    ui.add_space(gap);

    // ---- Gráfica de volumen ------------------------------------------------------
    ui.horizontal_wrapped(|ui| {
        legend_item(ui, BULL, LegendStyle::Bar, "Volumen alcista", None);
        legend_item(ui, BEAR, LegendStyle::Bar, "Volumen bajista", None);
        if let Some(series) = volume_ma.as_deref() {
            legend_item(
                ui,
                VOLUME_MA_COLOR,
                LegendStyle::Line,
                "Media 20",
                last_value(series).map(fmt_volume_compact),
            );
        }
    });
    let mut volume_plot = base_plot(
        "alpaca_volume_plot",
        volume_h,
        width,
        axes_group,
        cursor_group,
    )
    .allow_boxed_zoom(false)
    .show_grid([true, false])
    .x_grid_spacer(x_grid)
    .y_grid_spacer(volume_marks)
    .y_axis_formatter(y_volume_formatter)
    .label_formatter(volume_tooltip);
    if show_x_on_volume {
        volume_plot = volume_plot
            .show_x(true)
            .show_axes([true, true])
            .x_axis_formatter(x_formatter);
    }
    if reset_view {
        volume_plot = volume_plot.reset();
    }
    // La base del volumen siempre es 0; si todo el volumen es cero, evita un eje degenerado.
    volume_plot = volume_plot.include_y(if max_volume > 0.0 { 0.0 } else { 1.0 });

    volume_plot.show(ui, |plot_ui| {
        plot_ui.bar_chart(
            BarChart::new("volumen", volume_bars)
                .allow_hover(false)
                .id("alpaca_volume"),
        );
        if let Some(series) = volume_ma.as_deref() {
            plot_ui.line(
                Line::new("Media 20", line_points(series, PriceScale::Linear))
                    .color(VOLUME_MA_COLOR)
                    .width(1.4),
            );
        }
    });

    // ---- RSI ----------------------------------------------------------------------
    if let Some(series) = rsi_series.as_deref() {
        ui.add_space(gap);
        ui.horizontal_wrapped(|ui| {
            legend_item(
                ui,
                RSI_COLOR,
                LegendStyle::Line,
                "RSI (14)",
                last_value(series).map(|v| fmt_decimal(v, 1)),
            );
            legend_item(ui, GUIDE_COLOR, LegendStyle::Dashed, "Guías 30 / 70", None);
        });
        let is_bottom = rsi_is_bottom;
        let mut plot = base_plot("alpaca_rsi_plot", panel_h, width, axes_group, cursor_group)
            .allow_boxed_zoom(false)
            .show_grid([true, true])
            .x_grid_spacer(x_grid)
            .y_axis_formatter(|mark: GridMark, _r: &RangeInclusive<f64>| fmt_decimal(mark.value, 0))
            .label_formatter(rsi_tooltip);
        if is_bottom {
            plot = plot
                .show_x(true)
                .show_axes([true, true])
                .x_axis_formatter(x_formatter);
        }
        if reset_view {
            plot = plot.reset();
        }
        plot = plot.include_y(0.0).include_y(100.0);
        plot.show(ui, |plot_ui| {
            for level in [30.0, 70.0] {
                let name = fmt_decimal(level, 0);
                plot_ui.hline(
                    HLine::new(name, level)
                        .color(GUIDE_COLOR)
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            plot_ui.line(
                Line::new("RSI (14)", line_points(series, PriceScale::Linear))
                    .color(RSI_COLOR)
                    .width(1.6),
            );
        });
    }

    // ---- MACD ---------------------------------------------------------------------
    if let Some(series) = macd_series.as_ref() {
        ui.add_space(gap);
        ui.horizontal_wrapped(|ui| {
            legend_item(
                ui,
                MACD_COLOR,
                LegendStyle::Line,
                "MACD",
                last_value(&series.macd).map(|v| fmt_decimal(v, 3)),
            );
            legend_item(
                ui,
                SIGNAL_COLOR,
                LegendStyle::Line,
                "Señal",
                last_value(&series.signal).map(|v| fmt_decimal(v, 3)),
            );
            legend_item(ui, BULL, LegendStyle::Bar, "Histograma +", None);
            legend_item(ui, BEAR, LegendStyle::Bar, "Histograma −", None);
        });
        let mut plot = base_plot("alpaca_macd_plot", panel_h, width, axes_group, cursor_group)
            .allow_boxed_zoom(false)
            .show_grid([true, true])
            .x_grid_spacer(x_grid)
            .y_axis_formatter(y_plain_formatter)
            .label_formatter(macd_tooltip);
        if macd_is_bottom {
            plot = plot
                .show_x(true)
                .show_axes([true, true])
                .x_axis_formatter(x_formatter);
        }
        if reset_view {
            plot = plot.reset();
        }
        plot = plot.include_y(0.0);

        let hist_bars: Vec<Bar> = series
            .histogram
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let v = (*v)?;
                if !v.is_finite() {
                    return None;
                }
                let color = if v >= 0.0 { BULL } else { BEAR };
                Some(
                    Bar::new(i as f64, v)
                        .width(BODY_WIDTH)
                        .fill(with_alpha(color, 140))
                        .stroke(Stroke::NONE),
                )
            })
            .collect();

        plot.show(ui, |plot_ui| {
            plot_ui.hline(HLine::new("0", 0.0).color(GUIDE_COLOR).width(1.0));
            plot_ui.bar_chart(
                BarChart::new("histograma", hist_bars)
                    .allow_hover(false)
                    .id("alpaca_macd_hist"),
            );
            plot_ui.line(
                Line::new("MACD", line_points(&series.macd, PriceScale::Linear))
                    .color(MACD_COLOR)
                    .width(1.6),
            );
            plot_ui.line(
                Line::new("Señal", line_points(&series.signal, PriceScale::Linear))
                    .color(SIGNAL_COLOR)
                    .width(1.4),
            );
        });
    }

    // ---- Estocástico --------------------------------------------------------------
    if let Some(series) = stoch_ref {
        ui.add_space(gap);
        ui.horizontal_wrapped(|ui| {
            legend_item(
                ui,
                STOCH_K_COLOR,
                LegendStyle::Line,
                "%K (14, 3)",
                last_value(&series.k).map(|v| fmt_decimal(v, 1)),
            );
            legend_item(
                ui,
                STOCH_D_COLOR,
                LegendStyle::Line,
                "%D (3)",
                last_value(&series.d).map(|v| fmt_decimal(v, 1)),
            );
            legend_item(ui, GUIDE_COLOR, LegendStyle::Dashed, "Guías 20 / 80", None);
        });
        let mut plot = base_plot(
            "alpaca_stoch_plot",
            panel_h,
            width,
            axes_group,
            cursor_group,
        )
        .allow_boxed_zoom(false)
        .show_grid([true, true])
        .x_grid_spacer(x_grid)
        .y_axis_formatter(|mark: GridMark, _r: &RangeInclusive<f64>| fmt_decimal(mark.value, 0))
        .label_formatter(stoch_tooltip);
        if stoch_is_bottom {
            plot = plot
                .show_x(true)
                .show_axes([true, true])
                .x_axis_formatter(x_formatter);
        }
        if reset_view {
            plot = plot.reset();
        }
        plot = plot.include_y(0.0).include_y(100.0);
        plot.show(ui, |plot_ui| {
            for level in [20.0, 80.0] {
                let name = fmt_decimal(level, 0);
                plot_ui.hline(
                    HLine::new(name, level)
                        .color(GUIDE_COLOR)
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            plot_ui.line(
                Line::new("%K (14, 3)", line_points(&series.k, PriceScale::Linear))
                    .color(STOCH_K_COLOR)
                    .width(1.6),
            );
            plot_ui.line(
                Line::new("%D (3)", line_points(&series.d, PriceScale::Linear))
                    .color(STOCH_D_COLOR)
                    .width(1.4),
            );
        });
    }

    // ---- ATR ----------------------------------------------------------------------
    if let Some(series) = atr_ref {
        ui.add_space(gap);
        ui.horizontal_wrapped(|ui| {
            legend_item(
                ui,
                ATR_COLOR,
                LegendStyle::Line,
                "ATR (14)",
                last_value(series).map(|v| fmt_decimal(v, price_decimals)),
            );
        });
        let mut plot = base_plot("alpaca_atr_plot", panel_h, width, axes_group, cursor_group)
            .allow_boxed_zoom(false)
            .show_grid([true, true])
            .x_grid_spacer(x_grid)
            .y_axis_formatter(y_plain_formatter)
            .label_formatter(atr_tooltip);
        // Si el ATR está activo siempre es el panel inferior.
        plot = plot
            .show_x(true)
            .show_axes([true, true])
            .x_axis_formatter(x_formatter);
        if reset_view {
            plot = plot.reset();
        }
        plot = plot.include_y(0.0);
        plot.show(ui, |plot_ui| {
            plot_ui.line(
                Line::new("ATR (14)", line_points(series, PriceScale::Linear))
                    .color(ATR_COLOR)
                    .width(1.6),
            );
        });
    }
}

/// Último valor válido de una serie (para mostrarlo en la leyenda).
fn last_value(series: &[Option<f64>]) -> Option<f64> {
    series
        .iter()
        .rev()
        .filter_map(|v| *v)
        .find(|v| v.is_finite())
}

#[derive(Debug, Clone, Copy)]
enum LegendStyle {
    Line,
    Dashed,
    Bar,
}

/// Elemento de leyenda: muestra de color + nombre del indicador + valor actual.
fn legend_item(
    ui: &mut Ui,
    color: Color32,
    style: LegendStyle,
    name: &str,
    value: Option<String>,
) {
    let (rect, _) = ui.allocate_exact_size(LEGEND_SWATCH_SIZE, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let y = rect.center().y;
    match style {
        LegendStyle::Line => {
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                Stroke::new(2.0, color),
            );
        }
        LegendStyle::Dashed => {
            let mut x = rect.left();
            while x < rect.right() {
                let end = (x + 5.0).min(rect.right());
                painter.line_segment(
                    [egui::pos2(x, y), egui::pos2(end, y)],
                    Stroke::new(2.0, color),
                );
                x += 8.0;
            }
        }
        LegendStyle::Bar => {
            painter.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(10.0, 10.0)),
                1.0,
                color,
            );
        }
    }
    ui.label(RichText::new(name).size(12.0).color(color));
    if let Some(value) = value {
        ui.label(RichText::new(value).size(12.0).color(LEGEND_VALUE_COLOR));
    }
    ui.add_space(6.0);
}

/// Configuración común a todas las gráficas: ejes ocultos salvo el Y, zoom y
/// desplazamiento compartidos, rejilla y estilo.
fn base_plot<'a>(
    id: &'a str,
    height: f32,
    width: f32,
    axes_group: egui::Id,
    cursor_group: egui::Id,
) -> Plot<'a> {
    Plot::new(id)
        .height(height)
        .width(width)
        .show_x(false)
        .show_y(true)
        // El eje X (y sus etiquetas) solo se muestra en la gráfica inferior: las
        // fechas aparecen una sola vez. El resto conserva la rejilla vertical.
        .show_axes([false, true])
        .allow_zoom([true, true])
        .allow_drag([true, true])
        .allow_scroll([true, true])
        .allow_double_click_reset(true)
        .y_axis_position(HPlacement::Right)
        .y_axis_min_width(AXIS_MIN_WIDTH)
        .grid_color(GRID_COLOR)
        .cursor_color(CURSOR_COLOR)
        .link_axis(axes_group, [true, false])
        .link_cursor(cursor_group, [true, false])
}

fn when_text(t: DateTime<Utc>, timeframe: Timeframe) -> String {
    if timeframe.is_intraday() {
        let lt = t.with_timezone(&Local);
        format!(
            "{} {} (hora local)",
            fmt_date_long(lt.date_naive()),
            fmt_hm(lt.time())
        )
    } else {
        // Las velas diarias/semanales llevan la fecha de la sesión en UTC (p. ej. 05:00Z).
        fmt_date_long(t.date_naive())
    }
}

fn x_tick_text(t: DateTime<Utc>, timeframe: Timeframe, same_local_day: bool) -> String {
    if timeframe.is_intraday() {
        let lt = t.with_timezone(&Local);
        if same_local_day {
            fmt_hm(lt.time())
        } else {
            format!("{} {}", fmt_date_short(lt.date_naive()), fmt_hm(lt.time()))
        }
    } else {
        fmt_date_short(t.date_naive())
    }
}

fn tooltip_text(candles: &[Candle], idx: usize, symbol: &str, timeframe: Timeframe) -> String {
    let c = &candles[idx];
    let dec = format::decimals_for_price(c.c);
    let mut text = format!(
        "{symbol} · {}\nApertura: {}\nMáximo: {}\nMínimo: {}\nCierre: {}\nVolumen: {}",
        when_text(c.t, timeframe),
        fmt_decimal(c.o, dec),
        fmt_decimal(c.h, dec),
        fmt_decimal(c.l, dec),
        fmt_decimal(c.c, dec),
        fmt_int(c.v),
    );
    if let Some(n) = c.n {
        text.push_str(&format!("\nOperaciones: {}", fmt_int(n as f64)));
    }
    if let Some(vw) = c.vw {
        text.push_str(&format!("\nVWAP: {}", fmt_decimal(vw, dec)));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indicators;
    use chrono::TimeZone;

    #[test]
    fn nice_step_rounds_up_to_friendly_numbers() {
        assert_eq!(nice_step(0.0), 1.0);
        assert_eq!(nice_step(1.0), 1.0);
        assert_eq!(nice_step(1.2), 2.0);
        assert_eq!(nice_step(2.1), 2.5);
        assert_eq!(nice_step(3.0), 5.0);
        assert_eq!(nice_step(6.0), 10.0);
        assert!((nice_step(0.012) - 0.02).abs() < 1e-12);
        assert_eq!(nice_step(12_500_000.0), 20_000_000.0);
    }

    #[test]
    fn volume_marks_leave_room_for_labels() {
        // Rango típico de 0 a 82 M en una gráfica de ~170 px de alto.
        let marks = volume_marks(GridInput {
            bounds: (0.0, 82_000_000.0),
            base_step_size: 3_860_000.0,
        });
        let values: Vec<f64> = marks.iter().map(|m| m.value).collect();
        assert_eq!(
            values,
            vec![0.0, 20_000_000.0, 40_000_000.0, 60_000_000.0, 80_000_000.0]
        );
        assert!(marks.iter().all(|m| m.step_size == 20_000_000.0));
        // A ese paso, cada etiqueta queda a más de 30 px (el máximo de
        // `label_spacing` en el eje Y): se dibujan todas con opacidad completa.
        assert!(3_860_000.0_f64.recip() * 20_000_000.0 * 8.0 > 30.0);
    }

    #[test]
    fn volume_marks_handle_empty_bounds() {
        assert!(
            volume_marks(GridInput {
                bounds: (5.0, 5.0),
                base_step_size: 1.0,
            })
            .is_empty()
        );
    }

    #[test]
    fn log_marks_are_nice_values_within_bounds() {
        // Rango de 80 a 320 → log10 va de ~1.9 a ~2.5.
        let marks = log_price_marks(GridInput {
            bounds: (80.0_f64.log10(), 320.0_f64.log10()),
            base_step_size: 0.02,
        });
        let prices: Vec<f64> = marks.iter().map(|m| 10f64.powf(m.value).round()).collect();
        assert_eq!(prices, vec![100.0, 200.0]);
        // Con más altura (paso base más fino) también aparecen 80/90/300 si están en rango.
        let dense = log_price_marks(GridInput {
            bounds: (80.0_f64.log10(), 320.0_f64.log10()),
            base_step_size: 0.001,
        });
        let dense_prices: Vec<f64> = dense.iter().map(|m| 10f64.powf(m.value)).collect();
        assert!(dense_prices.iter().any(|p| (p - 100.0).abs() < 1e-6));
        assert!(dense_prices.iter().any(|p| (p - 200.0).abs() < 1e-6));
        assert!(
            dense_prices
                .iter()
                .all(|p| *p >= 80.0 - 1e-6 && *p <= 320.0 + 1e-6)
        );
    }

    #[test]
    fn log_marks_handle_degenerate_bounds() {
        assert!(
            log_price_marks(GridInput {
                bounds: (1.0, 1.0),
                base_step_size: 0.1,
            })
            .is_empty()
        );
    }

    #[test]
    fn price_scale_log_roundtrips() {
        let log = PriceScale::Log;
        assert!((log.to_plot(100.0) - 2.0).abs() < 1e-12);
        assert!((log.to_price(2.0) - 100.0).abs() < 1e-9);
        let lin = PriceScale::Linear;
        assert_eq!(lin.to_plot(123.45), 123.45);
        assert_eq!(lin.to_price(123.45), 123.45);
    }

    #[test]
    fn line_points_skip_missing_values_and_apply_scale() {
        let series = [None, Some(100.0), None, Some(10.0)];
        let lin = line_points(&series, PriceScale::Linear);
        assert_eq!(lin, vec![[1.0, 100.0], [3.0, 10.0]]);
        let log = line_points(&series, PriceScale::Log);
        assert_eq!(log.len(), 2);
        assert!((log[0][1] - 2.0).abs() < 1e-12);
        assert!((log[1][1] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn indicator_series_have_one_value_per_candle() {
        // Comprobación de integración ligera: las series que consume la gráfica
        // siempre miden lo mismo que la entrada.
        let closes: Vec<f64> = (0..60).map(|i| 100.0 + (i as f64).sin() * 5.0).collect();
        let volumes = vec![1000.0; 60];
        let candles: Vec<Candle> = closes
            .iter()
            .enumerate()
            .map(|(i, c)| Candle {
                t: "2025-01-02T05:00:00Z".parse::<DateTime<Utc>>().unwrap()
                    + chrono::Duration::days(i as i64),
                o: *c,
                h: *c + 1.0,
                l: *c - 1.0,
                c: *c,
                v: 1000.0,
                n: None,
                vw: None,
            })
            .collect();
        for series in [
            indicators::sma(&closes, 20),
            indicators::sma(&closes, 50),
            indicators::sma(&closes, 200),
            indicators::ema(&closes, 20),
            indicators::ema(&closes, 50),
            indicators::sma(&volumes, 20),
            indicators::rsi(&closes, 14),
            indicators::atr(&candles, 14),
        ] {
            assert_eq!(series.len(), closes.len());
        }
        let b = indicators::bollinger(&closes, 20, 2.0);
        assert_eq!(b.middle.len(), closes.len());
        assert_eq!(b.upper.len(), closes.len());
        assert_eq!(b.lower.len(), closes.len());
        assert_eq!(indicators::vwap(&candles).len(), closes.len());
        let st = indicators::stochastic(&candles, 14, 3, 3);
        assert_eq!(st.k.len(), closes.len());
        assert_eq!(st.d.len(), closes.len());
        let m = indicators::macd(&closes, 12, 26, 9);
        assert_eq!(m.macd.len(), closes.len());
        assert_eq!(m.signal.len(), closes.len());
        assert_eq!(m.histogram.len(), closes.len());
    }

    #[test]
    fn last_value_skips_none_and_picks_the_most_recent() {
        let series = [Some(1.0), None, Some(2.5), None];
        assert_eq!(last_value(&series), Some(2.5));
        assert_eq!(last_value(&[None, None]), None);
        assert_eq!(last_value(&[Some(f64::NAN)]), None);
    }

    #[test]
    fn daily_labels_use_session_date_in_utc() {
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 5, 0, 0).unwrap();
        assert_eq!(x_tick_text(t, Timeframe::Day1, true), "3 mar 25");
        assert_eq!(when_text(t, Timeframe::Day1), "3 mar 2025");
        assert_eq!(x_tick_text(t, Timeframe::Week1, true), "3 mar 25");
    }

    #[test]
    fn intraday_same_day_ticks_show_local_time() {
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 30, 0).unwrap();
        let label = x_tick_text(t, Timeframe::Min5, true);
        assert_eq!(label.len(), 5);
        assert_eq!(label.as_bytes()[2], b':');

        let label = x_tick_text(t, Timeframe::Min5, false);
        assert!(label.contains(' '));
        assert!(label.len() > 5);
    }
}

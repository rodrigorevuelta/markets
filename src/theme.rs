//! Temas visuales (oscuro y claro) y paleta de colores de la aplicación, la
//! gráfica y la guía de indicadores.

use eframe::egui::{self, Color32, Stroke};
use serde::{Deserialize, Serialize};

/// Tema elegido por el usuario (se persiste en las preferencias).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
}

impl ThemeChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Oscuro",
            Self::Light => "Claro",
        }
    }

    /// Nombre del tema al que se cambia al pulsar el botón.
    pub fn other(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Paleta completa de la aplicación para un tema.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    // Interfaz
    pub bg: Color32,
    pub panel: Color32,
    pub input_bg: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub subtle: Color32,
    pub heading: Color32,
    pub error_bg: Color32,
    pub error_border: Color32,
    pub error_text: Color32,
    pub info_bg: Color32,
    pub info_border: Color32,
    pub info_text: Color32,
    pub green: Color32,
    pub warn: Color32,
    // Widgets de egui
    pub faint_bg: Color32,
    pub select_bg: Color32,
    pub selected_text: Color32,
    pub widget_bg: Color32,
    pub widget_border: Color32,
    pub hover_bg: Color32,
    pub hover_border: Color32,
    pub hover_fg: Color32,
    pub active_bg: Color32,
    pub active_border: Color32,
    pub active_fg: Color32,
    pub open_bg: Color32,
    pub open_border: Color32,
    // Gráfica
    pub bull: Color32,
    pub bear: Color32,
    pub chart_bg: Color32,
    pub grid: Color32,
    pub cursor: Color32,
    pub guide: Color32,
    // Indicadores
    pub sma20: Color32,
    pub sma50: Color32,
    pub sma200: Color32,
    pub ema20: Color32,
    pub ema50: Color32,
    pub bollinger: Color32,
    pub vwap: Color32,
    pub volume_ma: Color32,
    pub rsi: Color32,
    pub macd: Color32,
    pub signal: Color32,
    pub stoch_k: Color32,
    pub stoch_d: Color32,
    pub atr: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x13, 0x17, 0x22),
    panel: Color32::from_rgb(0x18, 0x1d, 0x2b),
    input_bg: Color32::from_rgb(0x0d, 0x10, 0x17),
    border: Color32::from_rgb(0x2a, 0x30, 0x40),
    text: Color32::from_rgb(0xd1, 0xd4, 0xdc),
    muted: Color32::from_rgb(0x8b, 0x93, 0xa7),
    subtle: Color32::from_rgb(0x6b, 0x77, 0x8f),
    heading: Color32::WHITE,
    error_bg: Color32::from_rgb(0x3a, 0x1d, 0x22),
    error_border: Color32::from_rgb(0x7a, 0x2e, 0x36),
    error_text: Color32::from_rgb(0xff, 0xb4, 0xab),
    info_bg: Color32::from_rgb(0x16, 0x2a, 0x33),
    info_border: Color32::from_rgb(0x2c, 0x5a, 0x6e),
    info_text: Color32::from_rgb(0xa8, 0xdc, 0xea),
    green: Color32::from_rgb(0x26, 0xa6, 0x9a),
    warn: Color32::from_rgb(0xff, 0xb7, 0x4d),

    faint_bg: Color32::from_rgb(0x1b, 0x21, 0x30),
    select_bg: Color32::from_rgb(0x2c, 0x4f, 0x8a),
    selected_text: Color32::WHITE,
    widget_bg: Color32::from_rgb(0x22, 0x29, 0x3a),
    widget_border: Color32::from_rgb(0x33, 0x3c, 0x52),
    hover_bg: Color32::from_rgb(0x2c, 0x35, 0x4b),
    hover_border: Color32::from_rgb(0x4c, 0x9a, 0xff),
    hover_fg: Color32::WHITE,
    active_bg: Color32::from_rgb(0x36, 0x42, 0x5e),
    active_border: Color32::from_rgb(0x6b, 0xa8, 0xff),
    active_fg: Color32::WHITE,
    open_bg: Color32::from_rgb(0x22, 0x29, 0x3a),
    open_border: Color32::from_rgb(0x33, 0x3c, 0x52),

    bull: Color32::from_rgb(0x26, 0xa6, 0x9a),
    bear: Color32::from_rgb(0xef, 0x53, 0x50),
    chart_bg: Color32::from_rgb(0x0f, 0x13, 0x1c),
    grid: Color32::from_rgb(0x1f, 0x25, 0x35),
    cursor: Color32::from_rgb(0x6b, 0x77, 0x8f),
    guide: Color32::from_rgb(0x4a, 0x55, 0x6e),

    sma20: Color32::from_rgb(0xf5, 0xc5, 0x42),
    sma50: Color32::from_rgb(0x42, 0xa5, 0xf5),
    sma200: Color32::from_rgb(0xab, 0x47, 0xbc),
    ema20: Color32::from_rgb(0xff, 0x98, 0x00),
    ema50: Color32::from_rgb(0xec, 0x40, 0x7a),
    bollinger: Color32::from_rgb(0x90, 0xca, 0xf9),
    vwap: Color32::from_rgb(0xff, 0xff, 0xff),
    volume_ma: Color32::from_rgb(0xff, 0xb7, 0x4d),
    rsi: Color32::from_rgb(0xb3, 0x88, 0xff),
    macd: Color32::from_rgb(0x42, 0xa5, 0xf5),
    signal: Color32::from_rgb(0xff, 0xb7, 0x4d),
    stoch_k: Color32::from_rgb(0xff, 0x70, 0x43),
    stoch_d: Color32::from_rgb(0x29, 0xb6, 0xf6),
    atr: Color32::from_rgb(0x4d, 0xd0, 0xe1),
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xf2, 0xf5, 0xf9),
    panel: Color32::from_rgb(0xff, 0xff, 0xff),
    input_bg: Color32::from_rgb(0xff, 0xff, 0xff),
    border: Color32::from_rgb(0xd3, 0xd9, 0xe3),
    text: Color32::from_rgb(0x1c, 0x23, 0x30),
    muted: Color32::from_rgb(0x5f, 0x6b, 0x80),
    subtle: Color32::from_rgb(0x7c, 0x87, 0x98),
    heading: Color32::from_rgb(0x11, 0x18, 0x26),
    error_bg: Color32::from_rgb(0xfd, 0xec, 0xea),
    error_border: Color32::from_rgb(0xf1, 0xae, 0xb5),
    error_text: Color32::from_rgb(0x84, 0x20, 0x29),
    info_bg: Color32::from_rgb(0xe7, 0xf4, 0xf8),
    info_border: Color32::from_rgb(0x9e, 0xd3, 0xe0),
    info_text: Color32::from_rgb(0x0c, 0x54, 0x60),
    green: Color32::from_rgb(0x0f, 0x8a, 0x7e),
    warn: Color32::from_rgb(0xb2, 0x6a, 0x00),

    faint_bg: Color32::from_rgb(0xee, 0xf2, 0xf7),
    select_bg: Color32::from_rgb(0xbc, 0xd6, 0xfb),
    selected_text: Color32::from_rgb(0x11, 0x18, 0x26),
    widget_bg: Color32::from_rgb(0xf0, 0xf3, 0xf8),
    widget_border: Color32::from_rgb(0xcf, 0xd6, 0xe2),
    hover_bg: Color32::from_rgb(0xe6, 0xed, 0xf8),
    hover_border: Color32::from_rgb(0x4c, 0x9a, 0xff),
    hover_fg: Color32::from_rgb(0x11, 0x18, 0x26),
    active_bg: Color32::from_rgb(0xd7, 0xe3, 0xf7),
    active_border: Color32::from_rgb(0x2f, 0x6f, 0xd0),
    active_fg: Color32::from_rgb(0x11, 0x18, 0x26),
    open_bg: Color32::from_rgb(0xff, 0xff, 0xff),
    open_border: Color32::from_rgb(0xcf, 0xd6, 0xe2),

    bull: Color32::from_rgb(0x0f, 0x8f, 0x7f),
    bear: Color32::from_rgb(0xd6, 0x3f, 0x3b),
    chart_bg: Color32::WHITE,
    grid: Color32::from_rgb(0xe6, 0xea, 0xf0),
    cursor: Color32::from_rgb(0x7c, 0x87, 0x98),
    guide: Color32::from_rgb(0x9a, 0xa5, 0xb8),

    sma20: Color32::from_rgb(0xb8, 0x7d, 0x00),
    sma50: Color32::from_rgb(0x15, 0x65, 0xc0),
    sma200: Color32::from_rgb(0x8e, 0x24, 0xaa),
    ema20: Color32::from_rgb(0xd8, 0x4f, 0x00),
    ema50: Color32::from_rgb(0xc2, 0x18, 0x5b),
    bollinger: Color32::from_rgb(0x2f, 0x7f, 0xc1),
    vwap: Color32::from_rgb(0x26, 0x32, 0x38),
    volume_ma: Color32::from_rgb(0xc9, 0x78, 0x00),
    rsi: Color32::from_rgb(0x6a, 0x3f, 0xd1),
    macd: Color32::from_rgb(0x15, 0x65, 0xc0),
    signal: Color32::from_rgb(0xc9, 0x78, 0x00),
    stoch_k: Color32::from_rgb(0xd8, 0x43, 0x15),
    stoch_d: Color32::from_rgb(0x02, 0x77, 0xbd),
    atr: Color32::from_rgb(0x00, 0x83, 0x8f),
};

/// Paleta correspondiente a un tema.
pub fn palette(theme: ThemeChoice) -> &'static Palette {
    match theme {
        ThemeChoice::Dark => &DARK,
        ThemeChoice::Light => &LIGHT,
    }
}

/// Paleta del tema activo en el contexto de egui.
pub fn palette_for_ui(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// Instala el tema y la paleta en el contexto de egui.
pub fn install_theme(ctx: &egui::Context, theme: ThemeChoice) {
    let pal = palette(theme);
    ctx.set_theme(match theme {
        ThemeChoice::Dark => egui::ThemePreference::Dark,
        ThemeChoice::Light => egui::ThemePreference::Light,
    });

    let mut visuals = match theme {
        ThemeChoice::Dark => egui::Visuals::dark(),
        ThemeChoice::Light => egui::Visuals::light(),
    };
    visuals.panel_fill = pal.bg;
    visuals.window_fill = pal.panel;
    visuals.extreme_bg_color = pal.input_bg;
    visuals.faint_bg_color = pal.faint_bg;
    visuals.override_text_color = Some(pal.text);
    visuals.selection.bg_fill = pal.select_bg;
    visuals.selection.stroke = Stroke::new(1.0, pal.selected_text);

    visuals.widgets.noninteractive.bg_fill = pal.panel;
    visuals.widgets.noninteractive.weak_bg_fill = pal.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.inactive.bg_fill = pal.widget_bg;
    visuals.widgets.inactive.weak_bg_fill = pal.widget_bg;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.widget_border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);

    visuals.widgets.hovered.bg_fill = pal.hover_bg;
    visuals.widgets.hovered.weak_bg_fill = pal.hover_bg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.hover_border);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.hover_fg);

    visuals.widgets.active.bg_fill = pal.active_bg;
    visuals.widgets.active.weak_bg_fill = pal.active_bg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, pal.active_border);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.active_fg);

    visuals.widgets.open.bg_fill = pal.open_bg;
    visuals.widgets.open.weak_bg_fill = pal.open_bg;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, pal.open_border);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, pal.text);

    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 5.0);
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.0));
    });
}

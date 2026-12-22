//! Persistencia local: preferencias del usuario y caché en disco de las velas
//! y de la lista de activos.
//!
//! Las preferencias se guardan con el almacenamiento de `eframe` (el mismo que
//! recuerda el tamaño y la posición de la ventana). La caché son archivos JSON
//! en el directorio de datos locales del usuario.

use std::env;
use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::model::{AssetInfo, Candle, Feed, RangePreset, Timeframe};

/// Clave con la que `eframe` guarda las preferencias de la aplicación.
pub const SETTINGS_KEY: &str = "alpaca_chart_settings_v1";

/// Indicadores técnicos activos y opciones de la gráfica.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IndicatorSettings {
    pub sma20: bool,
    pub sma50: bool,
    pub sma200: bool,
    pub ema20: bool,
    pub ema50: bool,
    pub bollinger: bool,
    pub vwap: bool,
    pub volume_ma: bool,
    pub rsi: bool,
    pub macd: bool,
    pub stochastic: bool,
    pub atr: bool,
    pub log_scale: bool,
}

impl Default for IndicatorSettings {
    fn default() -> Self {
        Self {
            sma20: true,
            sma50: true,
            sma200: false,
            ema20: false,
            ema50: false,
            bollinger: false,
            vwap: false,
            volume_ma: true,
            rsi: false,
            macd: false,
            stochastic: false,
            atr: false,
            log_scale: false,
        }
    }
}

/// Preferencias que se conservan entre ejecuciones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub symbol: String,
    pub timeframe: Timeframe,
    pub range: RangePreset,
    pub feed: Feed,
    pub auto_refresh: bool,
    pub live: bool,
    pub watchlist: Vec<String>,
    pub show_watchlist: bool,
    pub indicators: IndicatorSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            symbol: "AAPL".to_string(),
            timeframe: Timeframe::Day1,
            range: RangePreset::M6,
            feed: Feed::Auto,
            auto_refresh: false,
            live: false,
            watchlist: vec![
                "AAPL".to_string(),
                "MSFT".to_string(),
                "NVDA".to_string(),
                "AMD".to_string(),
                "TSLA".to_string(),
                "AMZN".to_string(),
                "META".to_string(),
            ],
            show_watchlist: true,
            indicators: IndicatorSettings::default(),
        }
    }
}

impl Settings {
    /// Normaliza símbolos y elimina duplicados de la watchlist.
    pub fn normalize(&mut self) {
        self.symbol = self.symbol.trim().to_ascii_uppercase();
        if self.symbol.is_empty() {
            self.symbol = "AAPL".to_string();
        }
        let mut seen: Vec<String> = Vec::new();
        for s in &self.watchlist {
            let s = s.trim().to_ascii_uppercase();
            if !s.is_empty() && !seen.contains(&s) {
                seen.push(s);
            }
        }

        if let Some(sym) = clean_symbol(&self.symbol) {
            self.symbol = sym;
        }
        self.watchlist = seen;
    }
}

/// Devuelve el símbolo normalizado si es válido para Alpaca.
pub fn clean_symbol(input: &str) -> Option<String> {
    let symbol = input.trim().to_ascii_uppercase();
    let valid = !symbol.is_empty()
        && symbol.len() <= 15
        && symbol
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    valid.then_some(symbol)
}

// ------------------------------------------------------------------ caché ----

#[derive(Debug, Serialize, Deserialize)]
struct CachedBars {
    fetched_at: DateTime<Utc>,
    candles: Vec<Candle>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedAssets {
    fetched_at: DateTime<Utc>,
    assets: Vec<AssetInfo>,
}

/// Directorio de caché de la aplicación (`%LOCALAPPDATA%\alpaca-chart\cache` en
/// Windows, `$XDG_CACHE_HOME/alpaca-chart` o `~/.cache/alpaca-chart` en el resto).
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("ALPACA_CHART_CACHE_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return Some(dir);
        }
    }
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("alpaca-chart").join("cache"))
    } else if let Some(dir) = env::var_os("XDG_CACHE_HOME") {
        Some(PathBuf::from(dir).join("alpaca-chart"))
    } else {
        env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache").join("alpaca-chart"))
    }
}

fn sanitize_file_part(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn bars_cache_path(
    symbol: &str,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    adjustment: &str,
) -> Option<PathBuf> {
    let file = format!(
        "{}_{}_{}_{}_{}.json",
        sanitize_file_part(&symbol.to_ascii_uppercase()),
        timeframe.key(),
        range.key(),
        feed.key(),
        sanitize_file_part(adjustment),
    );
    cache_dir().map(|dir| dir.join("bars").join(file))
}

/// Lee las velas guardadas en caché para una consulta concreta.
pub fn load_bars(
    symbol: &str,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    adjustment: &str,
) -> Option<(DateTime<Utc>, Vec<Candle>)> {
    let path = bars_cache_path(symbol, timeframe, range, feed, adjustment)?;
    let bytes = fs::read(path).ok()?;
    let cached: CachedBars = serde_json::from_slice(&bytes).ok()?;
    if cached.candles.is_empty() {
        return None;
    }
    Some((cached.fetched_at, cached.candles))
}

/// Guarda las velas en caché de forma atómica (archivo temporal + renombrado).
pub fn save_bars(
    symbol: &str,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    adjustment: &str,
    fetched_at: DateTime<Utc>,
    candles: &[Candle],
) -> std::io::Result<()> {
    let Some(path) = bars_cache_path(symbol, timeframe, range, feed, adjustment) else {
        return Ok(());
    };
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    let cached = CachedBars {
        fetched_at,
        candles: candles.to_vec(),
    };
    let bytes = serde_json::to_vec(&cached)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_atomically(&path, &bytes)
}

fn write_atomically(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    // En Windows `rename` falla si el destino ya existe.
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Lista de activos guardada en caché si tiene menos de `max_age`.
pub fn load_assets(max_age: Duration) -> Option<Vec<AssetInfo>> {
    let path = cache_dir()?.join("assets.json");
    let bytes = fs::read(path).ok()?;
    let cached: CachedAssets = serde_json::from_slice(&bytes).ok()?;
    if Utc::now().signed_duration_since(cached.fetched_at) > max_age {
        return None;
    }
    Some(cached.assets)
}

/// Guarda la lista de activos en caché.
pub fn save_assets(fetched_at: DateTime<Utc>, assets: &[AssetInfo]) -> std::io::Result<()> {
    let Some(dir) = cache_dir() else {
        return Ok(());
    };
    fs::create_dir_all(&dir)?;
    let cached = CachedAssets {
        fetched_at,
        assets: assets.to_vec(),
    };
    let bytes = serde_json::to_vec(&cached)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    write_atomically(&dir.join("assets.json"), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_symbol_accepts_valid_tickers() {
        assert_eq!(clean_symbol(" aapl ").as_deref(), Some("AAPL"));
        assert_eq!(clean_symbol("brk.b").as_deref(), Some("BRK.B"));
        assert_eq!(clean_symbol("bf-b").as_deref(), Some("BF-B"));
        assert!(clean_symbol("").is_none());
        assert!(clean_symbol("AA PL").is_none());
        assert!(clean_symbol("demasiadolargosimbolo").is_none());
    }

    #[test]
    fn settings_normalize_dedupes_watchlist() {
        let mut s = Settings {
            symbol: " msft ".into(),
            watchlist: vec!["aapl".into(), " AAPL ".into(), "".into(), "nvda".into()],
            ..Settings::default()
        };
        s.normalize();
        assert_eq!(s.symbol, "MSFT");
        assert_eq!(s.watchlist, vec!["AAPL".to_string(), "NVDA".to_string()]);
    }

    #[test]
    fn settings_survive_a_json_roundtrip_and_missing_fields_get_defaults() {
        let mut s = Settings {
            symbol: "AMD".into(),
            ..Settings::default()
        };
        s.indicators.rsi = true;
        s.indicators.log_scale = true;
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);

        // Un archivo de una versión anterior (sin campos nuevos) sigue cargando.
        let old = r#"{"symbol":"TSLA","timeframe":"hour1","range":"y1","feed":"iex"}"#;
        let back: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(back.symbol, "TSLA");
        assert_eq!(back.timeframe, Timeframe::Hour1);
        assert_eq!(back.range, RangePreset::Y1);
        assert_eq!(back.feed, Feed::Iex);
        assert_eq!(back.watchlist, Settings::default().watchlist);
        assert!(back.indicators.sma20);
    }

    #[test]
    fn cache_roundtrip_uses_isolated_directory() {
        // No se usa el directorio real del usuario: se apunta a uno temporal.
        let dir = env::temp_dir().join(format!("alpaca-chart-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // SAFETY: test con una única variable de entorno propia.
        unsafe { env::set_var("ALPACA_CHART_CACHE_DIR", &dir) };

        let candle = Candle {
            t: "2025-01-02T05:00:00Z".parse().unwrap(),
            o: 10.0,
            h: 11.0,
            l: 9.0,
            c: 10.5,
            v: 1000.0,
            n: Some(5),
            vw: Some(10.2),
        };
        let fetched = "2025-01-02T06:00:00Z".parse().unwrap();
        save_bars(
            "aapl",
            Timeframe::Day1,
            RangePreset::M6,
            Feed::Auto,
            "split",
            fetched,
            &[candle],
        )
        .unwrap();
        let (at, bars) = load_bars(
            "AAPL",
            Timeframe::Day1,
            RangePreset::M6,
            Feed::Auto,
            "split",
        )
        .unwrap();
        assert_eq!(at, fetched);
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].c, 10.5);
        // Otra combinación no debe existir.
        assert!(
            load_bars(
                "MSFT",
                Timeframe::Day1,
                RangePreset::M6,
                Feed::Auto,
                "split"
            )
            .is_none()
        );
        assert!(
            load_bars(
                "AAPL",
                Timeframe::Hour1,
                RangePreset::M6,
                Feed::Auto,
                "split"
            )
            .is_none()
        );

        let assets = vec![AssetInfo {
            symbol: "AAPL".into(),
            name: "Apple Inc.".into(),
        }];
        // `load_assets` mide la antigüedad respecto a ahora, no respecto a `fetched`.
        save_assets(Utc::now(), &assets).unwrap();
        let cached = load_assets(Duration::hours(1)).unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].name, "Apple Inc.");

        let _ = fs::remove_dir_all(&dir);
        // SAFETY: se limpia la variable usada solo por este test.
        unsafe { env::remove_var("ALPACA_CHART_CACHE_DIR") };
    }
}

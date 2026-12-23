//! Persistencia local: preferencias del usuario y caché en disco de las velas
//! y de la lista de activos.
//!
//! Las preferencias se guardan con el almacenamiento de `eframe` (el mismo que
//! recuerda el tamaño y la posición de la ventana). La caché es una base de
//! datos SQLite (`cache.db`) en el directorio de datos locales del usuario.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::model::{AssetInfo, Candle, Feed, RangePreset, Timeframe};
use crate::news::{NewsArticle, NewsMarket};
use crate::portfolio::{LotKind, NewPortfolioLot, PortfolioConfig, PortfolioLot};
use crate::theme::ThemeChoice;

/// Clave con la que `eframe` guarda las preferencias de la aplicación.
pub const SETTINGS_KEY: &str = "markets_settings_v1";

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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub theme: ThemeChoice,
    pub fx_base: String,
    pub fx_selected: Vec<String>,
    pub fx_range: RangePreset,
    /// Escala manual de la interfaz (`None` = automática según la resolución de la pantalla).
    pub ui_scale: Option<f32>,
    pub news_market: NewsMarket,
    pub news_company: String,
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
            theme: ThemeChoice::Dark,
            fx_base: "EUR".to_string(),
            fx_selected: vec![
                "USD".to_string(),
                "GBP".to_string(),
                "JPY".to_string(),
                "CHF".to_string(),
                "CAD".to_string(),
                "AUD".to_string(),
            ],
            fx_range: RangePreset::Y1,
            ui_scale: None,
            news_market: NewsMarket::All,
            news_company: String::new(),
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

        self.fx_base = self.fx_base.trim().to_ascii_uppercase();
        if self.fx_base.is_empty() {
            self.fx_base = "EUR".to_string();
        }
        let mut fx_seen: Vec<String> = Vec::new();
        for c in &self.fx_selected {
            let c = c.trim().to_ascii_uppercase();
            if !c.is_empty() && c != self.fx_base && !fx_seen.contains(&c) {
                fx_seen.push(c);
            }
        }
        self.fx_selected = fx_seen;
        if let Some(scale) = self.ui_scale {
            if !scale.is_finite() {
                self.ui_scale = None;
            } else {
                self.ui_scale = Some(scale.clamp(0.75, 1.75));
            }
        }
        self.news_company = self.news_company.trim().to_string();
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
//
// La caché es una base de datos SQLite (`cache.db`) con una serie de velas por
// `(símbolo, temporalidad, feed, ajuste)`, independiente del rango que se esté
// mostrando. Así, cambiar de rango reutiliza las velas ya descargadas y solo se
// piden a Alpaca los huecos que falten.

/// Velas guardadas para una serie y metadatos de cobertura de la serie completa.
#[derive(Debug, Default, Clone)]
pub struct CachedSeries {
    /// Velas de la serie con `t >= from`, en orden ascendente.
    pub candles: Vec<Candle>,
    /// Inicio más antiguo que se ha descargado correctamente para la serie.
    pub covered_from: Option<DateTime<Utc>>,
    /// Vela más reciente guardada de toda la serie.
    pub newest: Option<DateTime<Utc>>,
    /// Momento UTC de la última descarga correcta (aunque no trajera velas nuevas).
    pub last_fetch_at: Option<DateTime<Utc>>,
}

/// Directorio de datos persistentes del usuario (`%LOCALAPPDATA%\markets` en
/// Windows, `$XDG_DATA_HOME/markets` o `~/.local/share/markets` en el resto).
/// Está separado de `cache` para que borrar la caché de velas nunca elimine la cartera.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("MARKETS_DATA_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return Some(dir);
        }
    }
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("markets"))
    } else if let Some(dir) = env::var_os("XDG_DATA_HOME") {
        Some(PathBuf::from(dir).join("markets"))
    } else {
        env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join(".local")
                .join("share")
                .join("markets")
        })
    }
}

/// Ruta de la base de datos SQLite donde se guardan las compras de la cartera.
pub fn portfolio_db_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("portfolio.db"))
}

/// Directorio de caché de la aplicación (`%LOCALAPPDATA%\markets\cache` en
/// Windows, `$XDG_CACHE_HOME/markets` o `~/.cache/markets` en el resto).
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("MARKETS_CACHE_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return Some(dir);
        }
    }
    if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("markets").join("cache"))
    } else if let Some(dir) = env::var_os("XDG_CACHE_HOME") {
        Some(PathBuf::from(dir).join("markets"))
    } else {
        env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache").join("markets"))
    }
}

const CACHE_SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

CREATE TABLE IF NOT EXISTS bars (
    symbol     TEXT    NOT NULL,
    timeframe  TEXT    NOT NULL,
    feed       TEXT    NOT NULL,
    adjustment TEXT    NOT NULL,
    ts         INTEGER NOT NULL,
    open       REAL    NOT NULL,
    high       REAL    NOT NULL,
    low        REAL    NOT NULL,
    close      REAL    NOT NULL,
    volume     REAL    NOT NULL,
    trades     INTEGER,
    vwap       REAL,
    PRIMARY KEY (symbol, timeframe, feed, adjustment, ts)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS series_meta (
    symbol       TEXT    NOT NULL,
    timeframe    TEXT    NOT NULL,
    feed         TEXT    NOT NULL,
    adjustment   TEXT    NOT NULL,
    covered_from INTEGER NOT NULL,
    oldest_ts    INTEGER,
    newest_ts    INTEGER,
    last_fetch_at INTEGER NOT NULL,
    PRIMARY KEY (symbol, timeframe, feed, adjustment)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS assets_cache (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    fetched_at INTEGER NOT NULL,
    payload    TEXT    NOT NULL
);

CREATE TABLE IF NOT EXISTS fx_rates (
    date         TEXT NOT NULL,
    currency     TEXT NOT NULL,
    rate_per_eur REAL NOT NULL,
    PRIMARY KEY (date, currency)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS fx_meta (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    covered_from  TEXT    NOT NULL,
    newest_date   TEXT,
    last_fetch_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS fx_currencies_cache (
    id         INTEGER PRIMARY KEY CHECK (id = 1),
    fetched_at INTEGER NOT NULL,
    payload    TEXT    NOT NULL
);

CREATE TABLE IF NOT EXISTS news_cache (
    cache_key  TEXT    PRIMARY KEY,
    fetched_at INTEGER NOT NULL,
    payload    TEXT    NOT NULL
) WITHOUT ROWID;
";

/// Abre (y crea si hace falta) la base de datos de la caché.
fn open_cache() -> Result<Connection> {
    let dir = cache_dir().context("no se pudo determinar el directorio de caché")?;
    fs::create_dir_all(&dir)
        .with_context(|| format!("no se pudo crear el directorio de caché {}", dir.display()))?;
    let conn = Connection::open(dir.join("cache.db")).context("no se pudo abrir la caché SQLite")?;
    conn.busy_timeout(StdDuration::from_secs(3))?;
    conn.execute_batch(CACHE_SCHEMA)?;
    Ok(conn)
}

fn dt_from_ts(ts: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(ts, 0)
}

fn dt_or_epoch(ts: i64) -> DateTime<Utc> {
    dt_from_ts(ts).unwrap_or_else(|| DateTime::from_timestamp(0, 0).expect("epoch válido"))
}

/// Lee de la caché las velas de una serie con `t >= from`, junto con sus
/// metadatos de cobertura. Si la serie no existe devuelve un `CachedSeries` vacío.
pub fn load_bars(
    symbol: &str,
    timeframe: Timeframe,
    feed: Feed,
    adjustment: &str,
    from: DateTime<Utc>,
) -> Result<CachedSeries> {
    let symbol = symbol.trim().to_ascii_uppercase();
    let conn = open_cache()?;

    let meta: Option<(i64, Option<i64>, Option<i64>, i64)> = conn
        .query_row(
            "SELECT covered_from, oldest_ts, newest_ts, last_fetch_at
             FROM series_meta
             WHERE symbol = ?1 AND timeframe = ?2 AND feed = ?3 AND adjustment = ?4",
            params![symbol, timeframe.key(), feed.key(), adjustment],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    let (covered_from, newest, last_fetch_at) = match meta {
        Some((covered, _old, new, fetched)) => (
            dt_from_ts(covered),
            new.and_then(dt_from_ts),
            dt_from_ts(fetched),
        ),
        None => (None, None, None),
    };

    let mut stmt = conn.prepare(
        "SELECT ts, open, high, low, close, volume, trades, vwap
         FROM bars
         WHERE symbol = ?1 AND timeframe = ?2 AND feed = ?3 AND adjustment = ?4 AND ts >= ?5
         ORDER BY ts ASC",
    )?;
    let rows = stmt.query_map(
        params![symbol, timeframe.key(), feed.key(), adjustment, from.timestamp()],
        |row| {
            let ts: i64 = row.get(0)?;
            let trades: Option<i64> = row.get(6)?;
            Ok(Candle {
                t: dt_or_epoch(ts),
                o: row.get(1)?,
                h: row.get(2)?,
                l: row.get(3)?,
                c: row.get(4)?,
                v: row.get(5)?,
                n: trades.map(|n| n.max(0) as u64),
                vw: row.get(7)?,
            })
        },
    )?;
    let mut candles = Vec::new();
    for candle in rows {
        candles.push(candle?);
    }

    Ok(CachedSeries {
        candles,
        covered_from,
        newest,
        last_fetch_at,
    })
}

/// Inserta o actualiza las velas descargadas en la caché y actualiza la
/// cobertura de la serie. `query_start` es el inicio de la petición a Alpaca
/// (para ampliar la cobertura hacia atrás); `fetched_at` marca la última
/// revalidación aunque `candles` esté vacío.
pub fn upsert_bars(
    symbol: &str,
    timeframe: Timeframe,
    feed: Feed,
    adjustment: &str,
    query_start: DateTime<Utc>,
    fetched_at: DateTime<Utc>,
    candles: &[Candle],
) -> Result<()> {
    let symbol = symbol.trim().to_ascii_uppercase();
    let mut conn = open_cache()?;
    let tx = conn.transaction()?;

    {
        let mut stmt = tx.prepare(
            "INSERT INTO bars
                 (symbol, timeframe, feed, adjustment, ts, open, high, low, close, volume, trades, vwap)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(symbol, timeframe, feed, adjustment, ts) DO UPDATE SET
                 open = excluded.open,
                 high = excluded.high,
                 low = excluded.low,
                 close = excluded.close,
                 volume = excluded.volume,
                 trades = excluded.trades,
                 vwap = excluded.vwap",
        )?;
        for c in candles {
            stmt.execute(params![
                symbol,
                timeframe.key(),
                feed.key(),
                adjustment,
                c.t.timestamp(),
                c.o,
                c.h,
                c.l,
                c.c,
                c.v,
                c.n.map(|n| n as i64),
                c.vw,
            ])?;
        }
    }

    // `oldest`/`newest` se recalculan sobre la tabla para que sigan siendo
    // exactos tras fusionar velas de distintos huecos.
    let (oldest_ts, newest_ts): (Option<i64>, Option<i64>) = tx.query_row(
        "SELECT MIN(ts), MAX(ts) FROM bars
         WHERE symbol = ?1 AND timeframe = ?2 AND feed = ?3 AND adjustment = ?4",
        params![symbol, timeframe.key(), feed.key(), adjustment],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    tx.execute(
        "INSERT INTO series_meta
             (symbol, timeframe, feed, adjustment, covered_from, oldest_ts, newest_ts, last_fetch_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(symbol, timeframe, feed, adjustment) DO UPDATE SET
             covered_from = MIN(series_meta.covered_from, excluded.covered_from),
             oldest_ts = excluded.oldest_ts,
             newest_ts = excluded.newest_ts,
             last_fetch_at = excluded.last_fetch_at",
        params![
            symbol,
            timeframe.key(),
            feed.key(),
            adjustment,
            query_start.timestamp(),
            oldest_ts,
            newest_ts,
            fetched_at.timestamp(),
        ],
    )?;

    tx.commit()?;
    Ok(())
}

/// Lista de activos guardada en caché si tiene menos de `max_age`.
pub fn load_assets(max_age: Duration) -> Option<Vec<AssetInfo>> {
    let conn = open_cache().ok()?;
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT fetched_at, payload FROM assets_cache WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()?;
    let (fetched_at, payload) = row?;
    let fetched_at = dt_from_ts(fetched_at)?;
    if Utc::now().signed_duration_since(fetched_at) > max_age {
        return None;
    }
    serde_json::from_str(&payload).ok()
}

/// Guarda la lista de activos en la caché SQLite.
pub fn save_assets(fetched_at: DateTime<Utc>, assets: &[AssetInfo]) -> Result<()> {
    let conn = open_cache()?;
    let payload = serde_json::to_string(assets)?;
    conn.execute(
        "INSERT INTO assets_cache (id, fetched_at, payload) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET
             fetched_at = excluded.fetched_at,
             payload = excluded.payload",
        params![fetched_at.timestamp(), payload],
    )?;
    Ok(())
}

// ------------------------------------------------------------ caché divisas ----

/// Tipos de cambio guardados en caché (`1 EUR = rate_per_eur DIVISA`) y su cobertura.
#[derive(Debug, Default, Clone)]
pub struct CachedFx {
    pub rates_by_date: BTreeMap<NaiveDate, BTreeMap<String, f64>>,
    pub covered_from: Option<NaiveDate>,
    pub newest_date: Option<NaiveDate>,
    pub last_fetch_at: Option<DateTime<Utc>>,
}

/// Lee de la caché SQLite los tipos de cambio con `date >= from` junto con sus metadatos.
pub fn load_fx_rates(from: NaiveDate) -> Result<CachedFx> {
    let conn = open_cache()?;
    let meta: Option<(String, Option<String>, i64)> = conn
        .query_row(
            "SELECT covered_from, newest_date, last_fetch_at FROM fx_meta WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;

    let (covered_from, newest_date, last_fetch_at) = match meta {
        Some((cov, new_opt, ts)) => (
            NaiveDate::parse_from_str(&cov, "%Y-%m-%d").ok(),
            new_opt.and_then(|s| NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()),
            dt_from_ts(ts),
        ),
        None => (None, None, None),
    };

    let from_str = from.format("%Y-%m-%d").to_string();
    let mut stmt = conn.prepare(
        "SELECT date, currency, rate_per_eur
         FROM fx_rates
         WHERE date >= ?1
         ORDER BY date ASC",
    )?;
    let rows = stmt.query_map(params![from_str], |row| {
        let d: String = row.get(0)?;
        let c: String = row.get(1)?;
        let r: f64 = row.get(2)?;
        Ok((d, c, r))
    })?;

    let mut rates_by_date: BTreeMap<NaiveDate, BTreeMap<String, f64>> = BTreeMap::new();
    for row in rows {
        let (d_str, code, rate) = row?;
        if let Ok(d) = NaiveDate::parse_from_str(&d_str, "%Y-%m-%d")
            && rate.is_finite()
            && rate > 0.0
        {
            let entry = rates_by_date.entry(d).or_default();
            entry.insert("EUR".to_string(), 1.0);
            entry.insert(code, rate);
        }
    }

    Ok(CachedFx {
        rates_by_date,
        covered_from,
        newest_date,
        last_fetch_at,
    })
}

/// Inserta o actualiza sesiones de tipos de cambio en la caché SQLite.
pub fn upsert_fx_rates(
    query_start: NaiveDate,
    fetched_at: DateTime<Utc>,
    rates: &BTreeMap<NaiveDate, BTreeMap<String, f64>>,
) -> Result<()> {
    let mut conn = open_cache()?;
    let tx = conn.transaction()?;

    {
        let mut stmt = tx.prepare(
            "INSERT INTO fx_rates (date, currency, rate_per_eur)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(date, currency) DO UPDATE SET
                 rate_per_eur = excluded.rate_per_eur",
        )?;
        for (date, map) in rates {
            let d_str = date.format("%Y-%m-%d").to_string();
            for (code, &val) in map {
                if val.is_finite() && val > 0.0 {
                    stmt.execute(params![d_str, code.trim().to_ascii_uppercase(), val])?;
                }
            }
        }
    }

    let newest_date: Option<String> =
        tx.query_row("SELECT MAX(date) FROM fx_rates", [], |row| row.get(0))?;
    let query_start_str = query_start.format("%Y-%m-%d").to_string();

    tx.execute(
        "INSERT INTO fx_meta (id, covered_from, newest_date, last_fetch_at)
         VALUES (1, ?1, ?2, ?3)
         ON CONFLICT(id) DO UPDATE SET
             covered_from = MIN(fx_meta.covered_from, excluded.covered_from),
             newest_date = excluded.newest_date,
             last_fetch_at = excluded.last_fetch_at",
        params![query_start_str, newest_date, fetched_at.timestamp()],
    )?;

    tx.commit()?;
    Ok(())
}

/// Catálogo de divisas en caché si tiene menos de `max_age`.
pub fn load_fx_currencies(max_age: Duration) -> Option<BTreeMap<String, String>> {
    let conn = open_cache().ok()?;
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT fetched_at, payload FROM fx_currencies_cache WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()?;
    let (fetched_at, payload) = row?;
    let fetched_at = dt_from_ts(fetched_at)?;
    if Utc::now().signed_duration_since(fetched_at) > max_age {
        return None;
    }
    serde_json::from_str(&payload).ok()
}

/// Guarda el catálogo de divisas en la caché SQLite.
pub fn save_fx_currencies(
    fetched_at: DateTime<Utc>,
    currencies: &BTreeMap<String, String>,
) -> Result<()> {
    let conn = open_cache()?;
    let payload = serde_json::to_string(currencies)?;
    conn.execute(
        "INSERT INTO fx_currencies_cache (id, fetched_at, payload) VALUES (1, ?1, ?2)
         ON CONFLICT(id) DO UPDATE SET
             fetched_at = excluded.fetched_at,
             payload = excluded.payload",
        params![fetched_at.timestamp(), payload],
    )?;
    Ok(())
}

// ----------------------------------------------------------- caché noticias ----

/// Carga de `cache.db` los titulares guardados para una combinación `(mercado, compañía)`.
pub fn load_news_cache(cache_key: &str) -> Option<(Vec<NewsArticle>, DateTime<Utc>)> {
    let conn = open_cache().ok()?;
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT fetched_at, payload FROM news_cache WHERE cache_key = ?1",
            params![cache_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()?;
    let (ts, payload) = row?;
    let fetched_at = dt_from_ts(ts)?;
    let articles: Vec<NewsArticle> = serde_json::from_str(&payload).ok()?;
    Some((articles, fetched_at))
}

/// Guarda en `cache.db` los titulares descargados de Yahoo Finance.
pub fn save_news_cache(
    cache_key: &str,
    fetched_at: DateTime<Utc>,
    articles: &[NewsArticle],
) -> Result<()> {
    let conn = open_cache()?;
    let payload = serde_json::to_string(articles)?;
    conn.execute(
        "INSERT INTO news_cache (cache_key, fetched_at, payload) VALUES (?1, ?2, ?3)
         ON CONFLICT(cache_key) DO UPDATE SET
             fetched_at = excluded.fetched_at,
             payload = excluded.payload",
        params![cache_key, fetched_at.timestamp(), payload],
    )?;
    Ok(())
}

// --------------------------------------------------------------- cartera ----
//
// Las inversiones del usuario y su configuración fiscal se guardan en una base
// de datos SQLite propia (`portfolio.db`), independiente de la caché de velas.

const PORTFOLIO_SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

CREATE TABLE IF NOT EXISTS portfolio_lots (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    symbol           TEXT    NOT NULL,
    shares           REAL    NOT NULL,
    purchase_date    TEXT    NOT NULL,
    manual_price_usd REAL,
    fee_usd          REAL    NOT NULL DEFAULT 0.0,
    currency         TEXT    NOT NULL DEFAULT 'USD',
    kind             TEXT    NOT NULL DEFAULT 'equity',
    created_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS portfolio_config (
    id                     INTEGER PRIMARY KEY CHECK (id = 1),
    usd_to_eur             REAL    NOT NULL,
    other_annual_gains_eur REAL    NOT NULL,
    display_currency       TEXT    NOT NULL,
    use_auto_fx            INTEGER NOT NULL DEFAULT 1,
    use_historical_fx      INTEGER NOT NULL DEFAULT 1
);
";

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate_portfolio_schema(conn: &Connection) -> Result<()> {
    if !table_has_column(conn, "portfolio_lots", "currency")? {
        conn.execute(
            "ALTER TABLE portfolio_lots ADD COLUMN currency TEXT NOT NULL DEFAULT 'USD'",
            [],
        )?;
    }
    if !table_has_column(conn, "portfolio_lots", "kind")? {
        conn.execute(
            "ALTER TABLE portfolio_lots ADD COLUMN kind TEXT NOT NULL DEFAULT 'equity'",
            [],
        )?;
    }
    if !table_has_column(conn, "portfolio_config", "use_auto_fx")? {
        conn.execute(
            "ALTER TABLE portfolio_config ADD COLUMN use_auto_fx INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    if !table_has_column(conn, "portfolio_config", "use_historical_fx")? {
        conn.execute(
            "ALTER TABLE portfolio_config ADD COLUMN use_historical_fx INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    Ok(())
}

fn open_portfolio_at(db_path: &Path) -> Result<Connection> {
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).with_context(|| {
            format!(
                "no se pudo crear el directorio de datos {}",
                parent.display()
            )
        })?;
    }
    let conn = Connection::open(db_path).context("no se pudo abrir la base de datos de cartera")?;
    conn.busy_timeout(StdDuration::from_secs(3))?;
    conn.execute_batch(PORTFOLIO_SCHEMA)?;
    migrate_portfolio_schema(&conn)?;
    Ok(conn)
}

fn open_portfolio() -> Result<Connection> {
    let path =
        portfolio_db_path().context("no se pudo determinar la ruta de datos de la cartera")?;
    open_portfolio_at(&path)
}

pub fn load_portfolio() -> Result<(Vec<PortfolioLot>, PortfolioConfig)> {
    let conn = open_portfolio()?;
    load_portfolio_conn(&conn)
}

fn load_portfolio_conn(conn: &Connection) -> Result<(Vec<PortfolioLot>, PortfolioConfig)> {
    let mut stmt = conn.prepare(
        "SELECT id, symbol, shares, purchase_date, manual_price_usd, fee_usd, currency, kind
         FROM portfolio_lots
         ORDER BY purchase_date ASC, id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        let id: i64 = row.get(0)?;
        let symbol: String = row.get(1)?;
        let shares: f64 = row.get(2)?;
        let date_str: String = row.get(3)?;
        let manual_price: Option<f64> = row.get(4)?;
        let fee: f64 = row.get(5)?;
        let currency: String = row.get(6)?;
        let kind_str: String = row.get(7)?;
        Ok((
            id,
            symbol,
            shares,
            date_str,
            manual_price,
            fee,
            currency,
            kind_str,
        ))
    })?;

    let mut lots = Vec::new();
    for row in rows {
        let (id, symbol, shares, date_str, manual_price, fee, currency, kind_str) = row?;
        let purchase_date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
            .unwrap_or_else(|_| Utc::now().date_naive());
        let clean_ccy = {
            let c = currency.trim().to_ascii_uppercase();
            if c.is_empty() { "USD".to_string() } else { c }
        };
        lots.push(PortfolioLot {
            id,
            kind: LotKind::from_key(&kind_str),
            symbol: symbol.trim().to_ascii_uppercase(),
            shares,
            purchase_date,
            currency: clean_ccy,
            manual_price_usd: manual_price,
            fee_usd: fee,
        });
    }

    let cfg_row: Option<(f64, f64, String, i64, i64)> = conn
        .query_row(
            "SELECT usd_to_eur, other_annual_gains_eur, display_currency, use_auto_fx, use_historical_fx
             FROM portfolio_config WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;

    let config = match cfg_row {
        Some((usd_to_eur, other_annual_gains_eur, cur, use_auto_fx, use_historical_fx)) => {
            let disp = {
                let c = cur.trim().to_ascii_uppercase();
                if c.is_empty() { "EUR".to_string() } else { c }
            };
            PortfolioConfig {
                usd_to_eur: if usd_to_eur.is_finite() && usd_to_eur > 0.0 {
                    usd_to_eur
                } else {
                    PortfolioConfig::default().usd_to_eur
                },
                other_annual_gains_eur: if other_annual_gains_eur.is_finite() {
                    other_annual_gains_eur
                } else {
                    0.0
                },
                display_currency: disp,
                use_auto_fx: use_auto_fx != 0,
                use_historical_fx: use_historical_fx != 0,
            }
        }
        None => PortfolioConfig::default(),
    };

    Ok((lots, config))
}

pub fn insert_portfolio_lot(lot: &NewPortfolioLot) -> Result<PortfolioLot> {
    let conn = open_portfolio()?;
    insert_portfolio_lot_conn(&conn, lot)
}

fn insert_portfolio_lot_conn(conn: &Connection, lot: &NewPortfolioLot) -> Result<PortfolioLot> {
    let symbol = lot.symbol.trim().to_ascii_uppercase();
    let currency = {
        let c = lot.currency.trim().to_ascii_uppercase();
        if c.is_empty() { "USD".to_string() } else { c }
    };
    let date_str = lot.purchase_date.format("%Y-%m-%d").to_string();
    conn.execute(
        "INSERT INTO portfolio_lots
             (symbol, shares, purchase_date, manual_price_usd, fee_usd, currency, kind, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            symbol,
            lot.shares,
            date_str,
            lot.manual_price_usd,
            lot.fee_usd,
            currency,
            lot.kind.key(),
            Utc::now().timestamp(),
        ],
    )?;
    let id = conn.last_insert_rowid();
    Ok(PortfolioLot {
        id,
        kind: lot.kind,
        symbol,
        shares: lot.shares,
        purchase_date: lot.purchase_date,
        currency,
        manual_price_usd: lot.manual_price_usd,
        fee_usd: lot.fee_usd,
    })
}

pub fn update_portfolio_lot(id: i64, lot: &NewPortfolioLot) -> Result<PortfolioLot> {
    let conn = open_portfolio()?;
    update_portfolio_lot_conn(&conn, id, lot)
}

fn update_portfolio_lot_conn(
    conn: &Connection,
    id: i64,
    lot: &NewPortfolioLot,
) -> Result<PortfolioLot> {
    let symbol = lot.symbol.trim().to_ascii_uppercase();
    let currency = {
        let c = lot.currency.trim().to_ascii_uppercase();
        if c.is_empty() { "USD".to_string() } else { c }
    };
    let date_str = lot.purchase_date.format("%Y-%m-%d").to_string();
    conn.execute(
        "UPDATE portfolio_lots
         SET symbol = ?1, shares = ?2, purchase_date = ?3, manual_price_usd = ?4, fee_usd = ?5,
             currency = ?6, kind = ?7
         WHERE id = ?8",
        params![
            symbol,
            lot.shares,
            date_str,
            lot.manual_price_usd,
            lot.fee_usd,
            currency,
            lot.kind.key(),
            id,
        ],
    )?;
    Ok(PortfolioLot {
        id,
        kind: lot.kind,
        symbol,
        shares: lot.shares,
        purchase_date: lot.purchase_date,
        currency,
        manual_price_usd: lot.manual_price_usd,
        fee_usd: lot.fee_usd,
    })
}

pub fn delete_portfolio_lot(id: i64) -> Result<()> {
    let conn = open_portfolio()?;
    delete_portfolio_lot_conn(&conn, id)
}

fn delete_portfolio_lot_conn(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM portfolio_lots WHERE id = ?1", params![id])?;
    Ok(())
}

pub fn save_portfolio_config(config: &PortfolioConfig) -> Result<()> {
    let conn = open_portfolio()?;
    save_portfolio_config_conn(&conn, config)
}

fn save_portfolio_config_conn(conn: &Connection, config: &PortfolioConfig) -> Result<()> {
    let disp = {
        let c = config.display_currency.trim().to_ascii_uppercase();
        if c.is_empty() { "EUR".to_string() } else { c }
    };
    conn.execute(
        "INSERT INTO portfolio_config
             (id, usd_to_eur, other_annual_gains_eur, display_currency, use_auto_fx, use_historical_fx)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(id) DO UPDATE SET
             usd_to_eur = excluded.usd_to_eur,
             other_annual_gains_eur = excluded.other_annual_gains_eur,
             display_currency = excluded.display_currency,
             use_auto_fx = excluded.use_auto_fx,
             use_historical_fx = excluded.use_historical_fx",
        params![
            config.usd_to_eur,
            config.other_annual_gains_eur,
            disp,
            i64::from(config.use_auto_fx),
            i64::from(config.use_historical_fx),
        ],
    )?;
    Ok(())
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

    fn test_candle(ts: &str, close: f64) -> Candle {
        Candle {
            t: ts.parse().unwrap(),
            o: 10.0,
            h: 11.0,
            l: 9.0,
            c: close,
            v: 1000.0,
            n: Some(5),
            vw: Some(10.2),
        }
    }

    #[test]
    fn sqlite_cache_roundtrip_upserts_and_tracks_coverage() {
        // No se usa el directorio real del usuario: se apunta a uno temporal.
        let dir = env::temp_dir().join(format!("markets-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // SAFETY: test con una única variable de entorno propia.
        unsafe { env::set_var("MARKETS_CACHE_DIR", &dir) };

        let range_start: DateTime<Utc> = "2025-01-01T00:00:00Z".parse().unwrap();
        let candle = test_candle("2025-01-02T05:00:00Z", 10.5);
        let fetched: DateTime<Utc> = "2025-01-02T06:00:00Z".parse().unwrap();
        upsert_bars(
            "aapl",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            range_start,
            fetched,
            &[candle.clone()],
        )
        .unwrap();

        let cached = load_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            range_start,
        )
        .unwrap();
        assert_eq!(cached.candles.len(), 1);
        assert_eq!(cached.candles[0].c, 10.5);
        assert_eq!(cached.candles[0].n, Some(5));
        assert_eq!(cached.candles[0].vw, Some(10.2));
        assert_eq!(cached.covered_from, Some(range_start));
        assert_eq!(cached.newest, Some(candle.t));
        assert_eq!(cached.last_fetch_at, Some(fetched));

        // Pedir desde más tarde no devuelve velas, pero sí los metadatos.
        let later = load_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            "2025-01-03T00:00:00Z".parse().unwrap(),
        )
        .unwrap();
        assert!(later.candles.is_empty());
        assert_eq!(later.covered_from, Some(range_start));
        assert_eq!(later.newest, Some(candle.t));

        // Un refresco incremental actualiza la vela en curso y añade una nueva,
        // sin perder el inicio de cobertura más antiguo.
        let mut updated = candle.clone();
        updated.c = 10.9;
        let next = test_candle("2025-01-03T05:00:00Z", 11.2);
        let fetched2: DateTime<Utc> = "2025-01-03T06:00:00Z".parse().unwrap();
        upsert_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            candle.t,
            fetched2,
            &[updated, next.clone()],
        )
        .unwrap();
        let cached = load_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            range_start,
        )
        .unwrap();
        assert_eq!(cached.candles.len(), 2);
        assert_eq!(cached.candles[0].c, 10.9);
        assert_eq!(cached.candles[1].c, 11.2);
        assert_eq!(cached.covered_from, Some(range_start));
        assert_eq!(cached.newest, Some(next.t));
        assert_eq!(cached.last_fetch_at, Some(fetched2));

        // Una respuesta vacía también actualiza la última revalidación.
        let fetched3: DateTime<Utc> = "2025-01-03T07:00:00Z".parse().unwrap();
        upsert_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            next.t,
            fetched3,
            &[],
        )
        .unwrap();
        let cached = load_bars(
            "AAPL",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            range_start,
        )
        .unwrap();
        assert_eq!(cached.candles.len(), 2);
        assert_eq!(cached.last_fetch_at, Some(fetched3));

        // Otra combinación no debe existir.
        let other = load_bars(
            "MSFT",
            Timeframe::Day1,
            Feed::Auto,
            "split",
            range_start,
        )
        .unwrap();
        assert!(other.covered_from.is_none());
        assert!(other.candles.is_empty());
        let other = load_bars(
            "AAPL",
            Timeframe::Hour1,
            Feed::Auto,
            "split",
            range_start,
        )
        .unwrap();
        assert!(other.covered_from.is_none());
        assert!(other.candles.is_empty());

        let assets = vec![AssetInfo {
            symbol: "AAPL".into(),
            name: "Apple Inc.".into(),
        }];
        // `load_assets` mide la antigüedad respecto a ahora, no respecto a `fetched`.
        save_assets(Utc::now(), &assets).unwrap();
        let cached = load_assets(Duration::hours(1)).unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].name, "Apple Inc.");

        // Caché de divisas (FX) en el mismo cache.db.
        let fx_date = NaiveDate::from_ymd_opt(2025, 1, 2).unwrap();
        let mut fx_day = BTreeMap::new();
        fx_day.insert("USD".to_string(), 1.045);
        fx_day.insert("GBP".to_string(), 0.831);
        let mut fx_batch = BTreeMap::new();
        fx_batch.insert(fx_date, fx_day);
        upsert_fx_rates(fx_date, Utc::now(), &fx_batch).unwrap();
        let loaded_fx = load_fx_rates(fx_date).unwrap();
        assert_eq!(loaded_fx.covered_from, Some(fx_date));
        assert_eq!(loaded_fx.newest_date, Some(fx_date));
        assert_eq!(
            loaded_fx.rates_by_date.get(&fx_date).and_then(|m| m.get("USD")),
            Some(&1.045)
        );

        let _ = fs::remove_dir_all(&dir);
        // SAFETY: se limpia la variable usada solo por este test.
        unsafe { env::remove_var("MARKETS_CACHE_DIR") };
    }

    #[test]
    fn portfolio_sqlite_crud_config_and_legacy_migration() {
        let dir = env::temp_dir().join(format!(
            "markets-portfolio-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("portfolio.db");

        // Simular una base de datos antigua (sin columnas `currency`, `kind`, `use_auto_fx`, `use_historical_fx`).
        {
            let legacy = Connection::open(&db_path).unwrap();
            legacy
                .execute_batch(
                    "CREATE TABLE portfolio_lots (
                        id INTEGER PRIMARY KEY AUTOINCREMENT,
                        symbol TEXT NOT NULL,
                        shares REAL NOT NULL,
                        purchase_date TEXT NOT NULL,
                        manual_price_usd REAL,
                        fee_usd REAL NOT NULL DEFAULT 0.0,
                        created_at INTEGER NOT NULL
                    );
                    CREATE TABLE portfolio_config (
                        id INTEGER PRIMARY KEY CHECK (id = 1),
                        usd_to_eur REAL NOT NULL,
                        other_annual_gains_eur REAL NOT NULL,
                        display_currency TEXT NOT NULL
                    );
                    INSERT INTO portfolio_lots (symbol, shares, purchase_date, manual_price_usd, fee_usd, created_at)
                    VALUES ('MSFT', 5.0, '2022-06-15', 250.0, 1.0, 1700000000);
                    INSERT INTO portfolio_config (id, usd_to_eur, other_annual_gains_eur, display_currency)
                    VALUES (1, 0.91, 100.0, 'eur');",
                )
                .unwrap();
        }

        // Al abrir con `open_portfolio_at` debe migrar sin perder el lote ni la configuración.
        let conn = open_portfolio_at(&db_path).unwrap();
        let (legacy_lots, legacy_cfg) = load_portfolio_conn(&conn).unwrap();
        assert_eq!(legacy_lots.len(), 1);
        assert_eq!(legacy_lots[0].symbol, "MSFT");
        assert_eq!(legacy_lots[0].currency, "USD");
        assert_eq!(legacy_lots[0].kind, LotKind::Equity);
        assert_eq!(legacy_cfg.display_currency, "EUR");
        assert!(legacy_cfg.use_auto_fx);
        assert!(legacy_cfg.use_historical_fx);

        delete_portfolio_lot_conn(&conn, legacy_lots[0].id).unwrap();

        let lot1 = insert_portfolio_lot_conn(
            &conn,
            &NewPortfolioLot {
                kind: LotKind::Equity,
                symbol: " nvda ".into(),
                shares: 15.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 5, 10).unwrap(),
                currency: "EUR".into(),
                manual_price_usd: Some(82.0),
                fee_usd: 1.5,
            },
        )
        .unwrap();
        let lot2 = insert_portfolio_lot_conn(
            &conn,
            &NewPortfolioLot {
                kind: LotKind::Currency,
                symbol: "gbp".into(),
                shares: 1_000.0,
                purchase_date: NaiveDate::from_ymd_opt(2023, 11, 2).unwrap(),
                currency: "EUR".into(),
                manual_price_usd: None,
                fee_usd: 0.0,
            },
        )
        .unwrap();

        // Deben volver ordenados por fecha de compra ascendente (FIFO).
        let (lots, _) = load_portfolio_conn(&conn).unwrap();
        assert_eq!(lots.len(), 2);
        assert_eq!(lots[0].id, lot2.id);
        assert_eq!(lots[0].symbol, "GBP");
        assert_eq!(lots[0].kind, LotKind::Currency);
        assert_eq!(lots[1].id, lot1.id);
        assert_eq!(lots[1].symbol, "NVDA");
        assert_eq!(lots[1].currency, "EUR");
        assert_eq!(lots[1].fee_usd, 1.5);

        // Actualización de un lote.
        update_portfolio_lot_conn(
            &conn,
            lot1.id,
            &NewPortfolioLot {
                kind: LotKind::Equity,
                symbol: "NVDA".into(),
                shares: 20.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 5, 12).unwrap(),
                currency: "USD".into(),
                manual_price_usd: Some(90.0),
                fee_usd: 2.0,
            },
        )
        .unwrap();

        let new_cfg = PortfolioConfig {
            usd_to_eur: 0.945,
            other_annual_gains_eur: 2_500.0,
            display_currency: "GBP".to_string(),
            use_auto_fx: false,
            use_historical_fx: true,
        };
        save_portfolio_config_conn(&conn, &new_cfg).unwrap();

        let (lots, loaded_cfg) = load_portfolio_conn(&conn).unwrap();
        assert_eq!(loaded_cfg, new_cfg);
        assert_eq!(lots[1].shares, 20.0);
        assert_eq!(lots[1].currency, "USD");
        assert_eq!(lots[1].manual_price_usd, Some(90.0));

        // Borrado de un lote.
        delete_portfolio_lot_conn(&conn, lot2.id).unwrap();
        let (lots, _) = load_portfolio_conn(&conn).unwrap();
        assert_eq!(lots.len(), 1);
        assert_eq!(lots[0].id, lot1.id);

        drop(conn);
        let _ = fs::remove_dir_all(&dir);
    }
}

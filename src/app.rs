//! Aplicación de escritorio (eframe/egui): barra de controles, gráfica y estado.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveDate, Utc};
use eframe::egui::{self, Align, Layout, RichText, Stroke, Ui};

use crate::alpaca::{AlpacaClient, BarsQuery};
use crate::chart::{self, ChartMeta};
use crate::config::Config;
use crate::export;
use crate::format::{
    self, fmt_datetime_local, fmt_decimal, fmt_pct, fmt_signed, fmt_volume_compact,
};
use crate::fx::{CurrenciesAction, CurrenciesState, FxClient, FxStore};
use crate::guide;
use crate::hours;
use crate::model::{AssetInfo, Candle, Feed, RangePreset, Summary, Timeframe, summarize};
use crate::news::{
    NewsAction, NewsArticle, NewsState, YahooNewsClient, build_yahoo_queries, news_cache_key,
};
use crate::portfolio::{LotKind, PortfolioAction, PortfolioState};
use crate::storage::{self, CachedSeries, Settings, clean_symbol};
use crate::stream::{self, StreamEvent, StreamHandle, StreamStatus};
use crate::theme::{self, Palette};

/// Cada cuánto se vuelven a pedir los datos si "Auto" está activado.
const AUTO_REFRESH: Duration = Duration::from_secs(30);
/// Lo que se reutiliza la lista de activos descargada para el buscador.
const ASSETS_MAX_AGE_HOURS: i64 = 24;
/// Tiempo que se muestra un aviso de éxito (exportaciones, etc.).
const NOTICE_TTL: Duration = Duration::from_secs(12);
/// Identificador que viaja en la petición de captura para reconocer su respuesta.
const PNG_REQUEST_ID: u32 = 0x414c_5041;
/// Máximo de sugerencias visibles en el buscador.
const MAX_SUGGESTIONS: usize = 8;
/// Altura común de todos los controles de la barra de filtros (campos,
/// desplegables, botones y casillas) para que queden alineados entre sí.
const TOOLBAR_CONTROL_HEIGHT: f32 = 28.0;

/// Calcula un factor de escala automático según la resolución lógica (sin zoom)
/// de la ventana/pantalla para que textos, tablas y gráficas se vean proporcionados
/// tanto en portátiles compactos (1280×720 / 1366×768) como en monitores Full HD, QHD o 4K.
pub(crate) fn auto_zoom_for_unzoomed_size(unzoomed: egui::Vec2) -> f32 {
    if !unzoomed.x.is_finite() || !unzoomed.y.is_finite() || unzoomed.x < 300.0 || unzoomed.y < 200.0
    {
        return 1.0;
    }
    let short_side = unzoomed.y.min(unzoomed.x);
    let raw = if short_side < 820.0 {
        // Pantallas compactas o escalado alto del SO (p. ej. 1366×768 o 1080p al 150 % = 720 pt):
        // compacta ligeramente para que quepan tarjetas, barras y tablas sin recortes.
        (short_side / 860.0).clamp(0.86, 0.96)
    } else if short_side <= 1120.0 {
        // Full HD (1920×1080 / 1920×1200): escala nativa 1.0.
        1.0
    } else {
        // Monitores QHD (1440p) y 4K (2160p) con baja escala del SO: amplía suavemente.
        (1.0 + (short_side - 1120.0) / 3200.0).clamp(1.0, 1.34)
    };
    // Redondear a pasos de 0.02 evita oscilaciones al redimensionar.
    (raw * 50.0).round() / 50.0
}

/// Peticiones que hay que hacer a Alpaca para completar una serie en caché.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct FetchPlan {
    /// Hueco anterior por descargar: `(inicio, fin exclusivo opcional)`.
    older: Option<(DateTime<Utc>, Option<DateTime<Utc>>)>,
    /// Refresco de la parte reciente: inicio (inclusive) hasta ahora.
    newer_from: Option<DateTime<Utc>>,
}

impl FetchPlan {
    fn is_empty(&self) -> bool {
        self.older.is_none() && self.newer_from.is_none()
    }

    fn steps(&self) -> Vec<(DateTime<Utc>, Option<DateTime<Utc>>)> {
        let mut steps = Vec::new();
        if let Some((start, end)) = self.older {
            steps.push((start, end));
        }
        if let Some(start) = self.newer_from {
            steps.push((start, None));
        }
        steps
    }
}

/// Tiempo durante el que una serie se considera suficientemente reciente como
/// para no volver a preguntar a Alpaca por velas nuevas.
fn cache_ttl(timeframe: Timeframe) -> ChronoDuration {
    match timeframe {
        Timeframe::Min1 => ChronoDuration::seconds(30),
        Timeframe::Min5 => ChronoDuration::minutes(2),
        Timeframe::Min15 => ChronoDuration::minutes(5),
        Timeframe::Min30 => ChronoDuration::minutes(10),
        Timeframe::Hour1 => ChronoDuration::minutes(15),
        Timeframe::Day1 => ChronoDuration::minutes(30),
        Timeframe::Week1 => ChronoDuration::hours(2),
    }
}

/// Decide qué huecos faltan en la caché para servir `range_start..ahora`.
/// Si la caché ya cubre el rango y está fresca, el plan queda vacío (0 peticiones).
fn plan_cache_fetch(
    range_start: DateTime<Utc>,
    cached: &CachedSeries,
    timeframe: Timeframe,
    force_refresh: bool,
    now: DateTime<Utc>,
) -> FetchPlan {
    let Some(covered_from) = cached.covered_from else {
        // No hay nada en caché para esta serie: primera descarga del rango.
        return FetchPlan {
            older: Some((range_start, None)),
            newer_from: None,
        };
    };

    // Hueco anterior: el rango pedido empieza antes de lo ya descargado.
    let older = (range_start < covered_from).then_some((range_start, Some(covered_from)));

    // Parte reciente: solo se pide si la serie no está fresca (o si se fuerza).
    let fresh = !force_refresh
        && cached
            .last_fetch_at
            .is_some_and(|fetched| now.signed_duration_since(fetched) < cache_ttl(timeframe));
    let newer_from = if fresh {
        None
    } else {
        // Se arranca en la última vela guardada (para actualizar la vela en
        // curso) o, si no hay velas, en la última revalidación menos una vela.
        let boundary = cached
            .last_fetch_at
            .map(|fetched| fetched - timeframe.approx_duration())
            .unwrap_or(covered_from)
            .max(covered_from);
        let start = cached
            .newest
            .map(|newest| newest.max(boundary))
            .unwrap_or(boundary);
        Some(start)
    };

    FetchPlan { older, newer_from }
}

/// Pestañas principales de la aplicación (con «Cartera» en primer lugar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Portfolio,
    Chart,
    Currencies,
    News,
    Hours,
    Guide,
}

#[derive(Debug)]
struct PortfolioFetchUpdate {
    sync_id: u64,
    symbol: String,
    result: Result<Vec<Candle>, String>,
}

#[derive(Debug)]
struct FxFetchOutcome {
    sync_id: u64,
    rates: Result<BTreeMap<NaiveDate, BTreeMap<String, f64>>, String>,
    extra_names: Option<BTreeMap<String, String>>,
}

#[derive(Debug)]
struct NewsFetchOutcome {
    sync_id: u64,
    cache_key: String,
    fetched_at: DateTime<Utc>,
    result: Result<Vec<NewsArticle>, String>,
}

#[derive(Debug)]
struct FetchResult {
    symbol: String,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    candles: Vec<Candle>,
}

#[derive(Debug)]
struct FetchOutcome {
    request_id: u64,
    result: Result<FetchResult, String>,
}

/// Datos que se están mostrando en la gráfica.
struct ChartData {
    symbol: String,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    candles: Vec<Candle>,
    fetched_at: DateTime<Local>,
    /// `true` si lo que se ve viene de la caché y aún no ha llegado la descarga.
    from_cache: bool,
}

pub struct MarketsApp {
    // Configuración y red
    config: Option<Config>,
    setup_error: Option<String>,
    client: Option<Arc<AlpacaClient>>,
    tx: Sender<FetchOutcome>,
    rx: Receiver<FetchOutcome>,

    // Preferencias persistentes
    settings: Settings,

    // Pestaña visible (gráfica o guía de indicadores)
    tab: MainTab,

    // Controles de la barra superior
    symbol_input: String,
    timeframe: Timeframe,
    range: RangePreset,
    feed: Feed,
    auto_refresh: bool,
    live: bool,

    // Estado de la carga y de la gráfica
    loading: bool,
    request_seq: u64,
    active_request: Option<u64>,
    error: Option<String>,
    notice: Option<(String, Instant)>,
    data: Option<ChartData>,
    reset_view: bool,
    last_auto_refresh: Option<Instant>,

    // Buscador de símbolos
    assets: Option<Vec<AssetInfo>>,
    assets_rx: Receiver<Result<Vec<AssetInfo>, String>>,
    assets_loading: bool,
    assets_error: Option<String>,
    symbol_edit_id: Option<egui::Id>,
    suggestions_rect: Option<egui::Rect>,

    // Streaming en vivo
    stream: Option<StreamHandle>,
    stream_tx: Sender<StreamEvent>,
    stream_rx: Receiver<StreamEvent>,
    stream_status: StreamStatus,
    stream_symbol: Option<String>,
    stream_feed: Option<&'static str>,

    // Exportación a PNG (ruta elegida y momento de la petición)
    pending_png: Option<(PathBuf, Instant)>,

    // Cartera de inversiones e impuestos (España)
    portfolio: PortfolioState,
    portfolio_tx: Sender<PortfolioFetchUpdate>,
    portfolio_rx: Receiver<PortfolioFetchUpdate>,
    portfolio_sync_seq: u64,

    // Comparador global de divisas y tipos de cambio (BCE)
    fx_client: Option<Arc<FxClient>>,
    fx_store: FxStore,
    currencies: CurrenciesState,
    fx_tx: Sender<FxFetchOutcome>,
    fx_rx: Receiver<FxFetchOutcome>,
    fx_sync_seq: u64,

    // Noticias financieras de Yahoo Finance con filtro por mercado y compañía
    news_client: Option<Arc<YahooNewsClient>>,
    news: NewsState,
    news_tx: Sender<NewsFetchOutcome>,
    news_rx: Receiver<NewsFetchOutcome>,
    news_sync_seq: u64,

    // Estado de ventana, barra de título arrastrable y adaptación de resolución
    is_fullscreen: bool,
    is_maximized: bool,
    enforced_initial_fullscreen: bool,
    pending_drag_after_restore: bool,
}

impl MarketsApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (assets_tx, assets_rx) = mpsc::channel();
        let (stream_tx, stream_rx) = mpsc::channel();
        let (portfolio_tx, portfolio_rx) = mpsc::channel();
        let (fx_tx, fx_rx) = mpsc::channel();
        let (news_tx, news_rx) = mpsc::channel();
        let fx_client = FxClient::new().ok().map(Arc::new);
        let news_client = YahooNewsClient::new().ok().map(Arc::new);

        let stored: Option<Settings> = cc
            .storage
            .and_then(|s| eframe::get_value(s, storage::SETTINGS_KEY));
        let had_stored = stored.is_some();
        let mut settings = stored.unwrap_or_default();

        let mut config = None;
        let mut setup_error = None;
        let mut client = None;
        let mut env_feed = Feed::Auto;

        match Config::from_env() {
            Ok(cfg) => {
                env_feed = cfg.feed;
                match AlpacaClient::new(
                    cfg.api_key_id.clone(),
                    cfg.api_secret_key.clone(),
                    cfg.base_url.clone(),
                ) {
                    Ok(c) => {
                        client = Some(Arc::new(
                            c.with_trading_base_url(cfg.trading_base_url.clone()),
                        ))
                    }
                    Err(e) => {
                        setup_error = Some(format!(
                            "No se pudo inicializar el cliente HTTP para Alpaca: {e:#}"
                        ));
                    }
                }
                config = Some(cfg);
            }
            Err(message) => setup_error = Some(message),
        }

        // Sin preferencias guardadas se usa el feed indicado en el entorno.
        if !had_stored {
            settings.feed = env_feed;
        }
        settings.normalize();
        theme::install_theme(&cc.egui_ctx, settings.theme);

        // Lista de activos para el buscador: primero caché; si no, en segundo plano.
        let assets = storage::load_assets(ChronoDuration::hours(ASSETS_MAX_AGE_HOURS));
        let mut assets_loading = false;
        if assets.is_none()
            && let Some(c) = &client
        {
            assets_loading = true;
            spawn_assets_fetch(c.clone(), assets_tx, cc.egui_ctx.clone());
        }

        let currencies = CurrenciesState::new(
            settings.fx_base.clone(),
            settings.fx_selected.clone(),
            settings.fx_range,
        );
        let news = NewsState::new(settings.news_market, settings.news_company.clone());

        let mut app = Self {
            config,
            setup_error,
            client,
            tx,
            rx,
            symbol_input: settings.symbol.clone(),
            timeframe: settings.timeframe,
            range: settings.range,
            feed: settings.feed,
            auto_refresh: settings.auto_refresh,
            live: settings.live,
            settings,
            tab: MainTab::Portfolio,
            loading: false,
            request_seq: 0,
            active_request: None,
            error: None,
            notice: None,
            data: None,
            reset_view: false,
            last_auto_refresh: None,
            assets,
            assets_rx,
            assets_loading,
            assets_error: None,
            symbol_edit_id: None,
            suggestions_rect: None,
            stream: None,
            stream_tx,
            stream_rx,
            stream_status: StreamStatus::Idle,
            stream_symbol: None,
            stream_feed: None,
            pending_png: None,
            portfolio: PortfolioState::load_or_default(),
            portfolio_tx,
            portfolio_rx,
            portfolio_sync_seq: 0,
            fx_client,
            fx_store: FxStore::default(),
            currencies,
            fx_tx,
            fx_rx,
            fx_sync_seq: 0,
            news_client,
            news,
            news_tx,
            news_rx,
            news_sync_seq: 0,
            is_fullscreen: true,
            is_maximized: false,
            enforced_initial_fullscreen: false,
            pending_drag_after_restore: false,
        };

        // Sincronización inicial de divisas y noticias en segundo plano.
        app.sync_fx_rates(&cc.egui_ctx, None, false);
        app.sync_news(&cc.egui_ctx, false);

        // Carga inicial: lo último que se estaba viendo (o los valores por defecto)
        // y sincronización en segundo plano de los precios de la cartera.
        if app.client.is_some() {
            app.request_load(
                &cc.egui_ctx,
                app.symbol_input.clone(),
                app.timeframe,
                app.range,
                app.feed,
                false,
            );
            app.sync_portfolio_prices(&cc.egui_ctx, false);
        }
        app
    }

    /// Paleta del tema activo.
    fn palette(&self) -> &'static Palette {
        theme::palette(self.settings.theme)
    }

    fn adjustment(&self) -> String {
        self.config
            .as_ref()
            .map(|c| c.adjustment.clone())
            .unwrap_or_else(|| "split".to_string())
    }

    /// Copia los controles de la interfaz a las preferencias que se persisten.
    fn sync_settings(&mut self) {
        if let Some(symbol) = clean_symbol(&self.symbol_input) {
            self.settings.symbol = symbol;
        }
        self.settings.timeframe = self.timeframe;
        self.settings.range = self.range;
        self.settings.feed = self.feed;
        self.settings.auto_refresh = self.auto_refresh;
        self.settings.live = self.live;
        self.settings.fx_base = self.currencies.base_currency.clone();
        self.settings.fx_selected = self.currencies.selected.clone();
        self.settings.fx_range = self.currencies.range;
        self.settings.news_market = self.news.market;
        self.settings.news_company = self.news.active_company.clone();
    }

    /// Carga las velas de una serie. Pinta al instante lo que ya hay en caché y
    /// solo pide a Alpaca los huecos que faltan (rango más antiguo y/o velas
    /// nuevas). Si la caché cubre el rango y está fresca, no hace ninguna petición.
    /// Con `force_refresh` se comprueban siempre las velas nuevas.
    fn request_load(
        &mut self,
        ctx: &egui::Context,
        symbol: String,
        timeframe: Timeframe,
        range: RangePreset,
        feed: Feed,
        force_refresh: bool,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };

        let Some(symbol) = clean_symbol(&symbol) else {
            self.error = Some(if symbol.trim().is_empty() {
                "Escribe un símbolo para cargar (por ejemplo AAPL, MSFT o TSLA).".to_string()
            } else {
                format!(
                    "Símbolo no válido: «{}». Usa solo letras, números, puntos o guiones (por ejemplo AAPL o BRK.B).",
                    symbol.trim()
                )
            });
            return;
        };

        let adjustment = self.adjustment();
        self.symbol_input = symbol.clone();
        self.request_seq += 1;
        let request_id = self.request_seq;
        self.active_request = Some(request_id);
        self.error = None;
        self.last_auto_refresh = Some(Instant::now());
        self.suggestions_rect = None;

        let now = Utc::now();
        let range_start = now - range.duration();
        let cached = storage::load_bars(&symbol, timeframe, feed, &adjustment, range_start)
            .unwrap_or_default();
        let same_view = self.data.as_ref().is_some_and(|d| {
            d.symbol == symbol && d.timeframe == timeframe && d.range == range
        });
        let plan = plan_cache_fetch(range_start, &cached, timeframe, force_refresh, now);

        // Caché: pintar al instante lo ya descargado para esta serie.
        if !cached.candles.is_empty() || (plan.is_empty() && cached.covered_from.is_some()) {
            self.reset_view = self.reset_view || !same_view;
            self.data = Some(ChartData {
                symbol: symbol.clone(),
                timeframe,
                range,
                feed,
                candles: cached.candles.clone(),
                fetched_at: cached.last_fetch_at.unwrap_or(now).with_timezone(&Local),
                from_cache: true,
            });
        }

        if plan.is_empty() {
            // La caché cubre todo el rango y sigue fresca: 0 peticiones.
            self.active_request = None;
            self.loading = false;
            return;
        }

        self.loading = true;
        let cached_in_range = cached.candles;
        let ctx_bg = ctx.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut fetched: Vec<Candle> = Vec::new();
            let mut first_error: Option<String> = None;

            for (start, end) in plan.steps() {
                let query = BarsQuery {
                    symbol: &symbol,
                    timeframe,
                    start,
                    end,
                    feed,
                    adjustment: &adjustment,
                };
                match client.fetch_bars(&query) {
                    Ok(candles) => {
                        let _ = storage::upsert_bars(
                            &symbol,
                            timeframe,
                            feed,
                            &adjustment,
                            start,
                            Utc::now(),
                            &candles,
                        );
                        fetched.extend(candles);
                    }
                    Err(e) => {
                        if first_error.is_none() {
                            first_error = Some(format!("{e:#}"));
                        }
                    }
                }
            }

            let result = match first_error {
                Some(err) => Err(err),
                None => {
                    let mut candles = merge_candles(&cached_in_range, &fetched);
                    candles.retain(|c| c.t >= range_start);
                    Ok(FetchResult {
                        symbol: symbol.clone(),
                        timeframe,
                        range,
                        feed,
                        candles,
                    })
                }
            };
            let _ = tx.send(FetchOutcome { request_id, result });
            ctx_bg.request_repaint();
        });
    }

    /// Refresco incremental para "Auto": pide solo desde la última vela y
    /// fusiona el resultado con lo que ya se tiene (sin perder el zoom).
    fn request_incremental(&mut self, ctx: &egui::Context) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(d) = &self.data else {
            self.last_auto_refresh = Some(Instant::now());
            return;
        };
        if d.candles.is_empty() {
            self.last_auto_refresh = Some(Instant::now());
            return;
        }
        let (symbol, timeframe, range, feed) = (d.symbol.clone(), d.timeframe, d.range, d.feed);
        let existing = d.candles.clone();
        let adjustment = self.adjustment();

        self.request_seq += 1;
        let request_id = self.request_seq;
        self.active_request = Some(request_id);
        self.loading = true;
        self.last_auto_refresh = Some(Instant::now());

        let ctx_bg = ctx.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let last_t = existing.last().map(|c| c.t).unwrap_or_else(Utc::now);
            let start = last_t - timeframe.approx_duration();
            let query = BarsQuery {
                symbol: &symbol,
                timeframe,
                start,
                end: None,
                feed,
                adjustment: &adjustment,
            };
            let result = client
                .fetch_bars(&query)
                .map(|fresh| {
                    let merged = merge_candles(&existing, &fresh);
                    let _ = storage::upsert_bars(
                        &symbol,
                        timeframe,
                        feed,
                        &adjustment,
                        start,
                        Utc::now(),
                        &merged,
                    );
                    FetchResult {
                        symbol: symbol.clone(),
                        timeframe,
                        range,
                        feed,
                        candles: merged,
                    }
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(FetchOutcome { request_id, result });
            ctx_bg.request_repaint();
        });
    }

    /// Recoge resultados de descargas, lista de activos y streaming.
    fn poll_results(&mut self) {
        while let Ok(outcome) = self.rx.try_recv() {
            if Some(outcome.request_id) != self.active_request {
                continue;
            }
            self.loading = false;
            match outcome.result {
                Ok(res) => {
                    self.error = None;
                    let same_view = self.data.as_ref().is_some_and(|d| {
                        d.symbol == res.symbol
                            && d.timeframe == res.timeframe
                            && d.range == res.range
                    });
                    // Reencuadra si cambió el símbolo, la temporalidad o el rango
                    // (o si había un reencuadre pendiente de una carga anterior).
                    self.reset_view = self.reset_view || !same_view;
                    self.data = Some(ChartData {
                        symbol: res.symbol,
                        timeframe: res.timeframe,
                        range: res.range,
                        feed: res.feed,
                        candles: res.candles,
                        fetched_at: Local::now(),
                        from_cache: false,
                    });
                }
                Err(message) => self.error = Some(message),
            }
        }

        while let Ok(result) = self.assets_rx.try_recv() {
            self.assets_loading = false;
            match result {
                Ok(list) => {
                    self.assets_error = None;
                    self.assets = Some(list);
                }
                Err(message) => self.assets_error = Some(message),
            }
        }

        while let Ok(event) = self.stream_rx.try_recv() {
            match event {
                StreamEvent::Status(status) => self.stream_status = status,
                StreamEvent::Trade(trade) => {
                    if let Some(d) = &mut self.data
                        && d.symbol == trade.symbol
                        && stream::apply_trade(&mut d.candles, d.timeframe, &trade)
                    {
                        // La serie ya incluye una operación en directo: lo que se
                        // ve no es solo lo guardado en caché.
                        d.from_cache = false;
                    }
                }
            }
        }

        while let Ok(update) = self.portfolio_rx.try_recv() {
            if let Some(entry) = self.portfolio.series.get_mut(&update.symbol) {
                match update.result {
                    Ok(candles) => {
                        entry.candles = candles;
                        entry.error = None;
                        if update.sync_id == self.portfolio_sync_seq {
                            entry.loading = false;
                        }
                    }
                    Err(msg) => {
                        if update.sync_id == self.portfolio_sync_seq {
                            entry.loading = false;
                            entry.error = Some(msg);
                        }
                    }
                }
            }
        }

        while let Ok(outcome) = self.fx_rx.try_recv() {
            if let Some(names) = outcome.extra_names {
                self.fx_store.extra_names = names;
            }
            match outcome.rates {
                Ok(batch) => {
                    self.fx_store.merge_rates(batch);
                    self.fx_store.error = None;
                    if outcome.sync_id == self.fx_sync_seq {
                        self.fx_store.loading = false;
                    }
                }
                Err(msg) => {
                    if outcome.sync_id == self.fx_sync_seq {
                        self.fx_store.loading = false;
                        self.fx_store.error = Some(msg);
                    }
                }
            }
        }

        while let Ok(outcome) = self.news_rx.try_recv() {
            if let Ok(articles) = &outcome.result {
                self.news
                    .cache
                    .insert(outcome.cache_key.clone(), (articles.clone(), outcome.fetched_at));
            }
            if outcome.sync_id != self.news_sync_seq {
                continue;
            }
            self.news.loading = false;
            match outcome.result {
                Ok(articles) => {
                    self.news.articles = articles;
                    self.news.last_updated = Some(outcome.fetched_at.with_timezone(&Local));
                    self.news.error = None;
                }
                Err(msg) => {
                    self.news.error = Some(msg);
                }
            }
        }
    }

    /// Lista de símbolos de acciones/ETF en la cartera del usuario (para chips y noticias).
    fn portfolio_equity_symbols(&self) -> Vec<String> {
        let mut syms: Vec<String> = Vec::new();
        for lot in &self.portfolio.lots {
            if lot.kind == LotKind::Equity && !syms.contains(&lot.symbol) {
                syms.push(lot.symbol.clone());
            }
        }
        syms
    }

    /// Consultas de cartera para Yahoo Finance (incluye acciones y pares de divisas en cartera).
    fn portfolio_news_queries(&self) -> Vec<String> {
        let mut syms = self.portfolio_equity_symbols();
        for lot in &self.portfolio.lots {
            if lot.kind == LotKind::Currency {
                let pair = if lot.symbol == "EUR" {
                    "EURUSD=X".to_string()
                } else {
                    format!("EUR{}=X", lot.symbol)
                };
                if !syms.contains(&pair) {
                    syms.push(pair);
                }
            }
        }
        syms
    }

    /// Descarga en segundo plano las noticias de Yahoo Finance para el mercado y
    /// compañía seleccionados, mostrando al instante la caché si existe.
    fn sync_news(&mut self, ctx: &egui::Context, force_refresh: bool) {
        let port_queries = self.portfolio_news_queries();
        let key = news_cache_key(self.news.market, &self.news.active_company, &port_queries);
        let now = Utc::now();

        let cached = self
            .news
            .cache
            .get(&key)
            .cloned()
            .or_else(|| storage::load_news_cache(&key));

        if let Some((articles, fetched_at)) = cached {
            self.news
                .cache
                .insert(key.clone(), (articles.clone(), fetched_at));
            self.news.articles = articles;
            self.news.last_updated = Some(fetched_at.with_timezone(&Local));
            if !force_refresh && now.signed_duration_since(fetched_at) < ChronoDuration::minutes(10)
            {
                self.news.loading = false;
                self.news.error = None;
                return;
            }
        }

        let Some(client) = self.news_client.clone() else {
            self.news.loading = false;
            return;
        };

        let queries = build_yahoo_queries(
            self.news.market,
            &self.news.active_company,
            &port_queries,
            &self.settings.watchlist,
        );

        self.news_sync_seq += 1;
        let sync_id = self.news_sync_seq;
        self.news.loading = true;
        self.news.error = None;

        let tx = self.news_tx.clone();
        let ctx_bg = ctx.clone();
        thread::spawn(move || {
            let fetched_at = Utc::now();
            let result = client
                .fetch_combined_news(&queries)
                .map_err(|e| format!("{e:#}"));
            if let Ok(articles) = &result {
                let _ = storage::save_news_cache(&key, fetched_at, articles);
            }
            let _ = tx.send(NewsFetchOutcome {
                sync_id,
                cache_key: key,
                fetched_at,
                result,
            });
            ctx_bg.request_repaint();
        });
    }

    /// Sincroniza el histórico diario y los últimos tipos de cambio del BCE (Frankfurter)
    /// para cubrir tanto el rango elegido en «Divisas» como la compra más antigua en «Cartera».
    fn sync_fx_rates(
        &mut self,
        ctx: &egui::Context,
        requested_range: Option<RangePreset>,
        force_refresh: bool,
    ) {
        let today = Utc::now().date_naive();
        let tab_range = requested_range.unwrap_or(self.currencies.range);
        let tab_start = today - tab_range.duration() - ChronoDuration::days(7);
        let default_year_start = today - ChronoDuration::days(370);
        let mut required_start = tab_start.min(default_year_start);
        if let Some(min_lot_date) = self.portfolio.earliest_purchase_date() {
            required_start = required_start.min(min_lot_date - ChronoDuration::days(12));
        }
        if let Some(euro_launch) = NaiveDate::from_ymd_opt(1999, 1, 4) {
            required_start = required_start.max(euro_launch);
        }

        if self.fx_store.extra_names.is_empty()
            && let Some(cached_names) = storage::load_fx_currencies(ChronoDuration::hours(48))
        {
            self.fx_store.extra_names = cached_names;
        }

        let cached = storage::load_fx_rates(required_start).unwrap_or_default();
        if !cached.rates_by_date.is_empty() {
            self.fx_store.merge_rates(cached.rates_by_date);
        }

        let mut steps: Vec<(NaiveDate, Option<NaiveDate>)> = Vec::new();
        let mut fetch_latest_too = false;
        match cached.covered_from {
            None => {
                steps.push((required_start, None));
                fetch_latest_too = true;
            }
            Some(covered) => {
                if required_start < covered {
                    steps.push((required_start, Some(covered)));
                }
                let fresh = !force_refresh
                    && cached.last_fetch_at.is_some_and(|fetched| {
                        Utc::now().signed_duration_since(fetched) < ChronoDuration::hours(2)
                    });
                if !fresh {
                    let start = cached.newest_date.unwrap_or(covered).max(covered);
                    steps.push((start, None));
                    fetch_latest_too = true;
                }
            }
        }

        let need_catalog = self.fx_store.extra_names.is_empty();
        let Some(fx_client) = self.fx_client.clone() else {
            self.fx_store.loading = false;
            return;
        };
        if steps.is_empty() && !need_catalog {
            self.fx_store.loading = false;
            return;
        }

        self.fx_sync_seq += 1;
        let sync_id = self.fx_sync_seq;
        self.fx_store.loading = true;
        self.fx_store.error = None;

        let tx = self.fx_tx.clone();
        let ctx_bg = ctx.clone();
        thread::spawn(move || {
            let extra_names = if need_catalog {
                match fx_client.fetch_currencies() {
                    Ok(map) => {
                        let _ = storage::save_fx_currencies(Utc::now(), &map);
                        Some(map)
                    }
                    Err(_) => None,
                }
            } else {
                None
            };

            let mut all_fetched: BTreeMap<NaiveDate, BTreeMap<String, f64>> = BTreeMap::new();
            let mut first_error: Option<String> = None;

            for (start, end) in steps {
                match fx_client.fetch_range(start, end) {
                    Ok(mut batch) => {
                        if end.is_none()
                            && fetch_latest_too
                            && let Ok((latest_d, latest_map)) = fx_client.fetch_latest()
                        {
                            batch.insert(latest_d, latest_map);
                        }
                        let _ = storage::upsert_fx_rates(start, Utc::now(), &batch);
                        for (d, m) in batch {
                            all_fetched.insert(d, m);
                        }
                    }
                    Err(e) => {
                        if first_error.is_none() {
                            first_error = Some(format!("{e:#}"));
                        }
                    }
                }
            }

            let rates = match first_error {
                Some(err) if all_fetched.is_empty() => Err(err),
                _ => Ok(all_fetched),
            };
            let _ = tx.send(FxFetchOutcome {
                sync_id,
                rates,
                extra_names,
            });
            ctx_bg.request_repaint();
        });
    }

    /// Sincroniza las velas diarias de todos los símbolos de la cartera (desde unos
    /// días antes de la primera compra de cada símbolo hasta hoy) reutilizando la
    /// caché SQLite y pidiendo a Alpaca solo los huecos necesarios.
    fn sync_portfolio_prices(&mut self, ctx: &egui::Context, force_refresh: bool) {
        self.sync_fx_rates(ctx, None, force_refresh);
        let earliest = self.portfolio.earliest_date_by_symbol();
        self.portfolio
            .series
            .retain(|sym, _| earliest.contains_key(sym));
        if earliest.is_empty() {
            return;
        }

        self.portfolio_sync_seq += 1;
        let sync_id = self.portfolio_sync_seq;
        let now = Utc::now();
        let feed = self.feed;
        let adjustment = self.adjustment();

        let mut jobs: Vec<(String, DateTime<Utc>, Vec<Candle>, FetchPlan)> = Vec::new();

        for (symbol, min_date) in earliest {
            let padded_date = min_date - ChronoDuration::days(12);
            let range_start = padded_date
                .and_hms_opt(0, 0, 0)
                .map(|dt| dt.and_utc())
                .unwrap_or(now - ChronoDuration::days(365));

            let cached =
                storage::load_bars(&symbol, Timeframe::Day1, feed, &adjustment, range_start)
                    .unwrap_or_default();
            let plan = plan_cache_fetch(range_start, &cached, Timeframe::Day1, force_refresh, now);

            let needs_network = !plan.is_empty() && self.client.is_some();
            let entry = self.portfolio.series.entry(symbol.clone()).or_default();
            if !cached.candles.is_empty() || entry.candles.is_empty() {
                entry.candles = cached.candles.clone();
            }
            entry.loading = needs_network;
            if needs_network {
                entry.error = None;
                jobs.push((symbol, range_start, cached.candles, plan));
            }
        }

        let Some(client) = self.client.clone() else {
            return;
        };
        if jobs.is_empty() {
            return;
        }

        let tx = self.portfolio_tx.clone();
        let ctx_bg = ctx.clone();
        thread::spawn(move || {
            for (symbol, range_start, cached_in_range, plan) in jobs {
                let mut fetched: Vec<Candle> = Vec::new();
                let mut first_error: Option<String> = None;

                for (start, end) in plan.steps() {
                    let query = BarsQuery {
                        symbol: &symbol,
                        timeframe: Timeframe::Day1,
                        start,
                        end,
                        feed,
                        adjustment: &adjustment,
                    };
                    match client.fetch_bars(&query) {
                        Ok(candles) => {
                            let _ = storage::upsert_bars(
                                &symbol,
                                Timeframe::Day1,
                                feed,
                                &adjustment,
                                start,
                                Utc::now(),
                                &candles,
                            );
                            fetched.extend(candles);
                        }
                        Err(e) => {
                            if first_error.is_none() {
                                first_error = Some(format!("{e:#}"));
                            }
                        }
                    }
                }

                let result = match first_error {
                    Some(err) => Err(err),
                    None => {
                        let mut candles = merge_candles(&cached_in_range, &fetched);
                        candles.retain(|c| c.t >= range_start);
                        Ok(candles)
                    }
                };
                let _ = tx.send(PortfolioFetchUpdate {
                    sync_id,
                    symbol,
                    result,
                });
                ctx_bg.request_repaint();
            }
        });
    }

    /// Precios más recientes disponibles en memoria (p. ej. si el usuario tiene
    /// abierto el streaming en vivo de uno de los símbolos de su cartera).
    fn live_prices_map(&self) -> BTreeMap<String, f64> {
        let mut map = BTreeMap::new();
        if let Some(d) = &self.data
            && let Some(last_chart) = d.candles.last()
        {
            let newer_than_daily = self
                .portfolio
                .series
                .get(&d.symbol)
                .and_then(|s| s.candles.last())
                .is_none_or(|last_daily| last_chart.t >= last_daily.t);
            if newer_than_daily {
                map.insert(d.symbol.clone(), last_chart.c);
            }
        }
        map
    }

    /// Si "Auto" está activo, refresca los datos mostrados cada 30 s.
    fn tick_auto_refresh(&mut self, ctx: &egui::Context) {
        if !self.auto_refresh || self.client.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        if self.loading {
            return;
        }
        let due = self
            .last_auto_refresh
            .is_none_or(|t| t.elapsed() >= AUTO_REFRESH);
        if !due {
            return;
        }
        // Se refrescan los parámetros de lo que se está viendo, no los controles
        // que el usuario pueda estar editando en ese momento.
        if self.data.is_some() {
            self.request_incremental(ctx);
        } else {
            self.last_auto_refresh = Some(Instant::now());
        }
    }

    /// Arranca, reinicia o detiene el streaming según el estado de la interfaz.
    fn tick_live(&mut self, ctx: &egui::Context) {
        let desired = if self.live && self.setup_error.is_none() {
            self.data
                .as_ref()
                .filter(|d| !d.candles.is_empty())
                .map(|d| (d.symbol.clone(), d.feed.stream_feed()))
        } else {
            None
        };

        let Some((symbol, feed)) = desired else {
            if self.stream.is_some() || !matches!(self.stream_status, StreamStatus::Idle) {
                self.stream = None;
                self.stream_symbol = None;
                self.stream_feed = None;
                self.stream_status = StreamStatus::Idle;
            }
            return;
        };

        let current = self.stream_symbol.as_deref() == Some(symbol.as_str())
            && self.stream_feed == Some(feed);
        if !current {
            // Al soltar el handle anterior su hilo se detiene solo.
            self.stream = None;
            self.stream_symbol = Some(symbol.clone());
            self.stream_feed = Some(feed);
            if let Some(cfg) = &self.config {
                self.stream_status = StreamStatus::Connecting;
                self.stream = Some(stream::spawn(
                    &cfg.stream_url,
                    feed,
                    cfg.api_key_id.clone(),
                    cfg.api_secret_key.clone(),
                    symbol,
                    self.stream_tx.clone(),
                ));
            }
        }
        // Sin petición de repintado periódica, las operaciones que llegan por el
        // canal no se verían hasta el siguiente evento de ratón o teclado.
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn expire_notice(&mut self) {
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= NOTICE_TTL)
        {
            self.notice = None;
        }
    }

    // --------------------------------------------------------------- acciones ----

    fn export_csv(&mut self) {
        let Some(d) = &self.data else {
            return;
        };
        if d.candles.is_empty() {
            return;
        }
        let suggested = format!("{}_{}_{}.csv", d.symbol, d.timeframe.key(), d.range.key());
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Exportar velas a CSV")
            .add_filter("CSV", &["csv"])
            .set_file_name(&suggested)
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("csv");
        }
        match export::write_csv(&path, &d.candles) {
            Ok(()) => {
                self.error = None;
                self.notice = Some((
                    format!("CSV guardado en {}", path.display()),
                    Instant::now(),
                ));
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn export_png(&mut self, ctx: &egui::Context) {
        let Some(d) = &self.data else {
            return;
        };
        if d.candles.is_empty() || self.pending_png.is_some() {
            return;
        }
        let suggested = format!("{}_{}_{}.png", d.symbol, d.timeframe.key(), d.range.key());
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Guardar captura de la gráfica")
            .add_filter("Imagen PNG", &["png"])
            .set_file_name(&suggested)
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("png");
        }
        self.pending_png = Some((path, Instant::now()));
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
            PNG_REQUEST_ID,
        )));
    }

    /// Cuando llega la captura pedida a `eframe`, la guarda en el PNG elegido.
    fn handle_screenshot_events(&mut self, ctx: &egui::Context) {
        let Some((_, requested_at)) = &self.pending_png else {
            return;
        };
        if requested_at.elapsed() > Duration::from_secs(5) {
            self.pending_png = None;
            self.error = Some(
                "No se pudo capturar la ventana para exportarla como imagen (tiempo agotado)."
                    .to_string(),
            );
            return;
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::Screenshot {
                    user_data, image, ..
                } if user_data
                    .data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<u32>())
                    == Some(&PNG_REQUEST_ID) =>
                {
                    Some(image.clone())
                }
                _ => None,
            })
        });
        if let Some(image) = shot {
            let Some((path, _)) = self.pending_png.take() else {
                return;
            };
            match export::write_png(&path, &image) {
                Ok(()) => {
                    self.error = None;
                    self.notice = Some((
                        format!("Imagen guardada en {}", path.display()),
                        Instant::now(),
                    ));
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    // ------------------------------------------------------------------ UI ----

    fn toolbar_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        let mut load_now: Option<(String, Timeframe, RangePreset, Feed)> = None;
        let mut force_refresh = false;
        let mut export_csv = false;
        let mut export_png = false;

        // Fila 1: símbolo y parámetros de la consulta. `horizontal_wrapped` deja
        // que los controles pasen a otra línea en ventanas estrechas.
        let mut edit_rect = egui::Rect::NOTHING;
        ui.horizontal_wrapped(|ui| {
            // Misma altura mínima para todos los widgets interactivos de la fila.
            ui.spacing_mut().interact_size.y = TOOLBAR_CONTROL_HEIGHT;
            if ui
                .selectable_label(self.tab == MainTab::Portfolio, "Cartera")
                .on_hover_text(
                    "Tus inversiones, efecto divisa y valor neto tras impuestos en España (IRPF)",
                )
                .clicked()
            {
                self.tab = MainTab::Portfolio;
                if !self.portfolio.is_any_loading() {
                    let ctx = ui.ctx().clone();
                    self.sync_portfolio_prices(&ctx, false);
                }
            }
            if ui
                .selectable_label(self.tab == MainTab::Chart, "Mercados")
                .on_hover_text("Cotizaciones de empresas, gráfica de velas japonesas e indicadores")
                .clicked()
            {
                self.tab = MainTab::Chart;
            }
            if ui
                .selectable_label(self.tab == MainTab::Currencies, "Divisas")
                .on_hover_text(
                    "Comparador global de todas las divisas, evolución histórica, conversor y matriz cruzada",
                )
                .clicked()
            {
                self.tab = MainTab::Currencies;
                if !self.fx_store.loading {
                    let ctx = ui.ctx().clone();
                    self.sync_fx_rates(&ctx, None, false);
                }
            }
            if ui
                .selectable_label(self.tab == MainTab::News, "Noticias")
                .on_hover_text(
                    "Noticias en tiempo real de Yahoo Finance filtrables por mercado y compañía",
                )
                .clicked()
            {
                self.tab = MainTab::News;
                if !self.news.loading {
                    let ctx = ui.ctx().clone();
                    self.sync_news(&ctx, false);
                }
            }
            if ui
                .selectable_label(self.tab == MainTab::Hours, "Horarios")
                .on_hover_text(
                    "Horarios de apertura y cierre de todos los mercados mundiales en hora de Madrid",
                )
                .clicked()
            {
                self.tab = MainTab::Hours;
            }
            if ui
                .selectable_label(self.tab == MainTab::Guide, "Indicadores")
                .on_hover_text("Pestaña de ayuda: cómo funciona cada indicador y qué color tiene")
                .clicked()
            {
                self.tab = MainTab::Guide;
            }
            ui.separator();

            ui.label(RichText::new("Símbolo").color(pal.muted));
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut self.symbol_input)
                        .desired_width(88.0)
                        .hint_text("AAPL")
                        .char_limit(15)
                        // Margen vertical simétrico para que la caja mida lo mismo
                        // que los desplegables y botones de al lado.
                        .margin(egui::Margin::symmetric(4, 5)),
                )
                .on_hover_text(
                    "Ticker de la empresa (por ejemplo AAPL, MSFT, TSLA o BRK.B). Escribe para ver sugerencias.",
                );
            edit_rect = edit.rect;
            self.symbol_edit_id = Some(edit.id);
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            ui.label(RichText::new("Temporalidad").color(pal.muted));
            combo_box(ui, "timeframe_combo", self.timeframe.label(), 86.0, |ui| {
                for tf in Timeframe::ALL {
                    ui.selectable_value(&mut self.timeframe, tf, tf.label());
                }
            });

            ui.label(RichText::new("Rango").color(pal.muted));
            combo_box(ui, "range_combo", self.range.label(), 58.0, |ui| {
                for r in RangePreset::ALL {
                    ui.selectable_value(&mut self.range, r, r.label());
                }
            });

            ui.label(RichText::new("Feed").color(pal.muted));
            combo_box(ui, "feed_combo", self.feed.label(), 70.0, |ui| {
                for f in Feed::ALL {
                    ui.selectable_value(&mut self.feed, f, f.label());
                }
            });

            let load_clicked = ui
                .add_enabled(
                    !self.loading,
                    egui::Button::new(RichText::new("Cargar").strong()),
                )
                .on_hover_text(
                    "Consultar Alpaca con estos parámetros (Enter en el símbolo también funciona)",
                )
                .clicked();
            if self.loading {
                ui.spinner();
            }

            let auto = ui
                .checkbox(&mut self.auto_refresh, "Auto (30 s)")
                .on_hover_text("Vuelve a consultar Alpaca cada 30 segundos (solo las velas nuevas)");
            if auto.changed() && self.auto_refresh {
                self.last_auto_refresh = Some(Instant::now());
            }

            let live_resp = ui
                .checkbox(&mut self.live, "En vivo")
                .on_hover_text(
                    "Actualiza la última vela en tiempo real por WebSocket. Con feed «Auto» se usa IEX (plan gratuito).",
                );
            if live_resp.changed() && self.live {
                self.stream_status = StreamStatus::Connecting;
            }
            if self.live {
                let (color, tip) = match &self.stream_status {
                    StreamStatus::Idle => (pal.muted, "Streaming en espera de datos".to_string()),
                    StreamStatus::Connecting => {
                        (pal.warn, "Conectando al streaming de Alpaca…".to_string())
                    }
                    StreamStatus::Connected => (
                        pal.green,
                        "Conectado: la última vela se actualiza con cada operación".to_string(),
                    ),
                    StreamStatus::Disconnected(msg) => (pal.warn, format!("Reconectando: {msg}")),
                    StreamStatus::Failed(msg) => (pal.bear, format!("Sin conexión: {msg}")),
                };
                ui.colored_label(color, "●").on_hover_text(tip);
            }

            if load_clicked || enter {
                self.tab = MainTab::Chart;
                load_now = Some((
                    self.symbol_input.clone(),
                    self.timeframe,
                    self.range,
                    self.feed,
                ));
            }
        });

        // Sugerencias de símbolos (debajo del campo, por encima del resto).
        self.symbol_suggestions_ui(ui, edit_rect, &mut load_now);

        // Fila 2: watchlist, indicadores, exportación y actualización manual.
        let has_data = self.data.as_ref().is_some_and(|d| !d.candles.is_empty());
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.settings.show_watchlist, "Watchlist")
                .on_hover_text("Mostrar u ocultar la lista de símbolos seguidos")
                .clicked()
            {
                self.settings.show_watchlist = !self.settings.show_watchlist;
            }

            ui.menu_button("Indicadores", |ui| {
                let ind = &mut self.settings.indicators;
                ui.label(RichText::new("Medias sobre el precio").color(pal.muted).size(12.0));
                ui.checkbox(&mut ind.sma20, "SMA 20");
                ui.checkbox(&mut ind.sma50, "SMA 50");
                ui.checkbox(&mut ind.sma200, "SMA 200");
                ui.checkbox(&mut ind.ema20, "EMA 20");
                ui.checkbox(&mut ind.ema50, "EMA 50");
                ui.checkbox(&mut ind.bollinger, "Bandas de Bollinger (20, 2)");
                ui.checkbox(&mut ind.vwap, "VWAP");
                ui.separator();
                ui.label(RichText::new("Paneles y volumen").color(pal.muted).size(12.0));
                ui.checkbox(&mut ind.volume_ma, "Volumen medio (20)");
                ui.checkbox(&mut ind.rsi, "RSI (14)");
                ui.checkbox(&mut ind.macd, "MACD (12, 26, 9)");
                ui.checkbox(&mut ind.stochastic, "Estocástico (14, 3, 3)");
                ui.checkbox(&mut ind.atr, "ATR (14)");
                ui.separator();
                ui.checkbox(&mut ind.log_scale, "Escala logarítmica de precios");
            })
            .response
            .on_hover_text("Indicadores técnicos y escala de la gráfica");

            ui.add_enabled_ui(has_data, |ui| {
                ui.menu_button("Exportar", |ui| {
                    if ui
                        .button("Datos CSV…")
                        .on_hover_text("Guardar las velas cargadas (fecha UTC y precios)")
                        .clicked()
                    {
                        export_csv = true;
                        ui.close();
                    }
                    if ui
                        .button("Imagen PNG…")
                        .on_hover_text("Guardar una captura de la ventana")
                        .clicked()
                    {
                        export_png = true;
                        ui.close();
                    }
                })
                .response
                .on_hover_text("Exportar los datos o una imagen de la gráfica");
            });

            ui.separator();
            let refresh_clicked = ui
                .button("Actualizar")
                .on_hover_text("Buscar velas nuevas en Alpaca y actualizar la caché")
                .clicked();
            if refresh_clicked {
                let ctx = ui.ctx().clone();
                if self.tab == MainTab::Portfolio {
                    self.sync_portfolio_prices(&ctx, true);
                } else if self.tab == MainTab::Currencies {
                    self.sync_fx_rates(&ctx, None, true);
                } else if self.tab == MainTab::News {
                    self.sync_news(&ctx, true);
                }
                force_refresh = true;
                load_now = Some(match &self.data {
                    Some(d) => (d.symbol.clone(), d.timeframe, d.range, d.feed),
                    None => (
                        self.symbol_input.clone(),
                        self.timeframe,
                        self.range,
                        self.feed,
                    ),
                });
            }

            let next_theme = self.settings.theme.other();
            if ui
                .button(format!("Tema: {}", self.settings.theme.label()))
                .on_hover_text(format!(
                    "Cambiar al tema {} (se guarda entre sesiones)",
                    next_theme.label().to_ascii_lowercase()
                ))
                .clicked()
            {
                self.settings.theme = next_theme;
                theme::install_theme(ui.ctx(), next_theme);
                // Repinta para aplicar la nueva paleta en el siguiente fotograma.
                ui.ctx().request_repaint();
            }

            // Selector de escala visual (automática según resolución o ajuste fino manual).
            let current_zoom = ui.ctx().zoom_factor();
            let scale_label = match self.settings.ui_scale {
                None => format!("Escala: Auto ({:.0}%)", current_zoom * 100.0),
                Some(s) => format!("Escala: {:.0}%", s * 100.0),
            };
            ui.menu_button(scale_label, |ui| {
                if ui
                    .selectable_label(self.settings.ui_scale.is_none(), "Automática (según pantalla)")
                    .on_hover_text("Ajustar automáticamente el tamaño de la interfaz a la resolución del monitor")
                    .clicked()
                {
                    self.settings.ui_scale = None;
                    ui.close();
                }
                ui.separator();
                for pct in [85, 95, 100, 110, 120, 135] {
                    let val = pct as f32 / 100.0;
                    let active = self
                        .settings
                        .ui_scale
                        .is_some_and(|s| (s - val).abs() < 0.01);
                    if ui.selectable_label(active, format!("{pct} %")).clicked() {
                        self.settings.ui_scale = Some(val);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Adaptación a la resolución de pantalla (también Ctrl + / Ctrl - / Ctrl 0)");

            if self.assets_loading {
                ui.spinner();
                ui.label(
                    RichText::new("Cargando lista de símbolos…")
                        .color(pal.muted)
                        .size(12.0),
                );
            } else if let Some(err) = &self.assets_error {
                ui.label(
                    RichText::new("Sugerencias no disponibles")
                        .color(pal.muted)
                        .size(12.0),
                )
                .on_hover_text(format!(
                    "No se pudo descargar la lista de activos de Alpaca (puedes escribir el símbolo igualmente):\n{err}"
                ));
            }
        });

        if let Some((symbol, timeframe, range, feed)) = load_now {
            let ctx = ui.ctx().clone();
            self.request_load(&ctx, symbol, timeframe, range, feed, force_refresh);
        }
        if export_csv {
            self.export_csv();
        }
        if export_png {
            let ctx = ui.ctx().clone();
            self.export_png(&ctx);
        }
    }

    /// Lista desplegable de sugerencias bajo el campo de símbolo.
    fn symbol_suggestions_ui(
        &mut self,
        ui: &mut Ui,
        edit_rect: egui::Rect,
        load_now: &mut Option<(String, Timeframe, RangePreset, Feed)>,
    ) {
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let over_popup = match (pointer, self.suggestions_rect) {
            (Some(p), Some(r)) => r.contains(p),
            _ => false,
        };
        let edit_focused = self
            .symbol_edit_id
            .is_some_and(|id| ui.memory(|m| m.has_focus(id)));

        // Si el campo no tiene el foco ni el ratón está sobre la lista, se cierra.
        if !(edit_focused || over_popup) {
            self.suggestions_rect = None;
            return;
        }

        let pal = self.palette();
        let query = self.symbol_input.trim().to_ascii_uppercase();
        let matches: Vec<AssetInfo> = self
            .assets
            .as_deref()
            .map(|assets| {
                search_assets(assets, &query, MAX_SUGGESTIONS)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escape && let Some(id) = self.symbol_edit_id {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if escape || query.is_empty() || matches.is_empty() {
            self.suggestions_rect = None;
            return;
        }
        if edit_rect == egui::Rect::NOTHING {
            return;
        }

        let ctx = ui.ctx().clone();
        let pos = edit_rect.left_bottom() + egui::vec2(0.0, 4.0);
        let area = egui::Area::new(egui::Id::new("alpaca_symbol_suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.panel)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_min_width(edit_rect.width().max(320.0));
                        ui.set_max_width(430.0);
                        let mut clicked: Option<String> = None;
                        for asset in &matches {
                            let label = if asset.name.is_empty() {
                                asset.symbol.clone()
                            } else {
                                format!("{}  ·  {}", asset.symbol, short_name(&asset.name, 40))
                            };
                            let resp = ui
                                .add_sized(
                                    [ui.available_width(), 22.0],
                                    egui::Button::new(label).frame(false),
                                )
                                .on_hover_text("Cargar este símbolo");
                            if resp.clicked() {
                                clicked = Some(asset.symbol.clone());
                            }
                        }
                        if let Some(symbol) = clicked {
                            self.symbol_input = symbol.clone();
                            *load_now = Some((symbol, self.timeframe, self.range, self.feed));
                            if let Some(id) = self.symbol_edit_id {
                                ui.memory_mut(|m| m.surrender_focus(id));
                            }
                        }
                        ui.min_rect()
                    })
                    .inner
            });
        // Si se eligió una sugerencia, la lista desaparece en el acto.
        self.suggestions_rect = if load_now.is_some() {
            None
        } else {
            Some(area.inner)
        };
    }

    fn watchlist_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Watchlist")
                    .strong()
                    .size(15.0)
                    .color(pal.heading),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button("×")
                    .on_hover_text("Ocultar la watchlist")
                    .clicked()
                {
                    self.settings.show_watchlist = false;
                }
            });
        });

        // Añadir o quitar el símbolo actual.
        let current = self
            .data
            .as_ref()
            .map(|d| d.symbol.clone())
            .or_else(|| clean_symbol(&self.symbol_input));
        if let Some(sym) = &current {
            let already = self.settings.watchlist.iter().any(|s| s == sym);
            if already {
                if ui
                    .add(egui::Button::new(format!("Quitar {sym}")))
                    .on_hover_text("Quitar el símbolo actual de la watchlist")
                    .clicked()
                {
                    self.settings.watchlist.retain(|s| s != sym);
                }
            } else if ui
                .add(egui::Button::new(format!("+ Añadir {sym}")))
                .on_hover_text("Añadir el símbolo actual a la watchlist")
                .clicked()
            {
                self.settings.watchlist.push(sym.clone());
            }
        }
        ui.separator();

        let mut to_load: Option<String> = None;
        let mut to_remove: Option<usize> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Layout vertical explícito y rejilla de dos columnas: todas las
                // filas comparten el mismo borde izquierdo y el mismo ancho, sin
                // heredar la alineación ni el desplazamiento de la fila anterior.
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    if self.settings.watchlist.is_empty() {
                        ui.label(
                            RichText::new(
                                "No hay símbolos guardados. Carga uno y pulsa «Añadir».",
                            )
                            .color(pal.muted)
                            .size(12.0),
                        );
                    }
                    let btn_w = (ui.available_width() - 30.0).max(96.0);
                    egui::Grid::new("watchlist_rows")
                        .num_columns(2)
                        .spacing([6.0, 5.0])
                        .show(ui, |ui| {
                            for (i, sym) in self.settings.watchlist.iter().enumerate() {
                                let selected =
                                    self.data.as_ref().is_some_and(|d| d.symbol == *sym);
                                let label = RichText::new(sym).strong().color(if selected {
                                    pal.heading
                                } else {
                                    pal.text
                                });
                                let clicked = ui
                                    .add_sized(
                                        [btn_w, 24.0],
                                        egui::Button::selectable(selected, label),
                                    )
                                    .on_hover_text(
                                        "Cargar este símbolo con la temporalidad y el rango actuales",
                                    )
                                    .clicked();
                                if clicked {
                                    to_load = Some(sym.clone());
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Quitar de la watchlist")
                                    .clicked()
                                {
                                    to_remove = Some(i);
                                }
                                ui.end_row();
                            }
                        });
                });
            });

        if let Some(i) = to_remove {
            self.settings.watchlist.remove(i);
        }
        if let Some(symbol) = to_load {
            let ctx = ui.ctx().clone();
            self.symbol_input = symbol.clone();
            self.request_load(&ctx, symbol, self.timeframe, self.range, self.feed, false);
        }
    }

    /// Aviso de error (con botón de reintentar), aviso de éxito y resumen de
    /// las cotizaciones encima de la gráfica.
    fn header_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        let mut retry = false;
        if let Some(err) = self.error.clone() {
            egui::Frame::NONE
                .fill(pal.error_bg)
                .stroke(Stroke::new(1.0, pal.error_border))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Error").strong().color(pal.error_text));
                        ui.label(RichText::new(err).color(pal.error_text));
                        if ui
                            .button("Reintentar")
                            .on_hover_text("Volver a intentar la última consulta")
                            .clicked()
                        {
                            retry = true;
                        }
                    });
                });
            ui.add_space(8.0);
        }
        if retry {
            let ctx = ui.ctx().clone();
            let (symbol, timeframe, range, feed) = match &self.data {
                Some(d) => (d.symbol.clone(), d.timeframe, d.range, d.feed),
                None => (
                    self.symbol_input.clone(),
                    self.timeframe,
                    self.range,
                    self.feed,
                ),
            };
            self.request_load(&ctx, symbol, timeframe, range, feed, true);
        }

        self.notice_banner_ui(ui);

        if let Some(d) = &self.data
            && !d.candles.is_empty()
            && let Some(s) = summarize(&d.candles)
        {
            egui::Frame::NONE
                .fill(pal.panel)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    self.summary_bar(ui, d, &s);
                });
            ui.add_space(10.0);
        }
    }

    fn notice_banner_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        let mut dismiss_notice = false;
        if let Some((msg, _)) = self.notice.clone() {
            egui::Frame::NONE
                .fill(pal.info_bg)
                .stroke(Stroke::new(1.0, pal.info_border))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(msg).color(pal.info_text));
                        if ui.small_button("×").on_hover_text("Cerrar aviso").clicked() {
                            dismiss_notice = true;
                        }
                    });
                });
            ui.add_space(8.0);
        }
        if dismiss_notice {
            self.notice = None;
        }
    }

    fn summary_bar(&self, ui: &mut Ui, d: &ChartData, s: &Summary) {
        let pal = self.palette();
        let change_color = if s.change > 0.0 {
            pal.bull
        } else if s.change < 0.0 {
            pal.bear
        } else {
            pal.muted
        };
        let dec = format::decimals_for_price(s.last);
        let pct = s.change_pct.map(fmt_pct).unwrap_or_else(|| "—".to_string());
        let change_text = format!("{} ({})", fmt_signed(s.change, dec), pct);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(&d.symbol)
                    .strong()
                    .size(18.0)
                    .color(pal.heading),
            );
            ui.label(
                RichText::new(format!("· {} · {}", d.timeframe.label(), d.range.label()))
                    .color(pal.muted)
                    .size(13.0),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("$ {}", fmt_decimal(s.last, dec)))
                    .strong()
                    .size(20.0)
                    .color(pal.heading),
            )
            .on_hover_text("Último precio de cierre");
            ui.label(
                RichText::new(change_text)
                    .strong()
                    .size(15.0)
                    .color(change_color),
            )
            .on_hover_text("Variación del último cierre respecto al cierre de la vela anterior");
            ui.separator();
            stat(
                ui,
                pal,
                "Máx. periodo",
                format!("$ {}", fmt_decimal(s.period_high, dec)),
            );
            stat(
                ui,
                pal,
                "Mín. periodo",
                format!("$ {}", fmt_decimal(s.period_low, dec)),
            );
            stat(ui, pal, "Volumen", fmt_volume_compact(s.total_volume));
            stat(ui, pal, "Velas", s.bars.to_string());
        });
    }

    fn status_ui(&self, ui: &mut Ui) {
        let pal = self.palette();
        ui.horizontal(|ui| {
            if let Some(d) = &self.data {
                let adjustment = self.adjustment();
                let cache_note = if d.from_cache { " (caché)" } else { "" };
                let left = format!(
                    "Alpaca Market Data API v2  ·  Feed: {}  ·  Ajuste: {adjustment}  ·  Actualizado: {}{cache_note}",
                    d.feed.label(),
                    fmt_datetime_local(&d.fetched_at)
                );
                ui.label(RichText::new(left).size(12.0).color(pal.muted));

                if self.live {
                    ui.separator();
                    let (color, text, tip) = match &self.stream_status {
                        StreamStatus::Idle => (
                            pal.muted,
                            "En vivo en espera".to_string(),
                            "No hay datos cargados todavía".to_string(),
                        ),
                        StreamStatus::Connecting => (
                            pal.warn,
                            "Conectando…".to_string(),
                            "Abriendo el WebSocket de Alpaca".to_string(),
                        ),
                        StreamStatus::Connected => (
                            pal.green,
                            format!("En vivo ({})", d.feed.stream_feed().to_ascii_uppercase()),
                            "Recibiendo operaciones en tiempo real".to_string(),
                        ),
                        StreamStatus::Disconnected(msg) => {
                            (pal.warn, "Reconectando…".to_string(), msg.clone())
                        }
                        StreamStatus::Failed(msg) => {
                            (pal.bear, "En vivo sin conexión".to_string(), msg.clone())
                        }
                    };
                    ui.label(RichText::new(format!("● {text}")).size(12.0).color(color))
                        .on_hover_text(tip);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new("Arrastra: mover · Rueda: zoom · Clic derecho: zona · Doble clic: restablecer")
                            .size(12.0)
                            .color(pal.muted),
                    );
                });
            } else {
                ui.label(RichText::new("Listo").size(12.0).color(pal.muted));
            }
        });
    }

    fn central_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        if let Some(message) = self.setup_error.clone() {
            credentials_card(ui, pal, &message);
            return;
        }

        self.header_ui(ui);

        let mut retry = false;
        let has_candles = self.data.as_ref().is_some_and(|d| !d.candles.is_empty());

        if has_candles {
            let reset = self.reset_view;
            // `self.data` y `self.settings` se toman prestados solo durante el dibujado.
            let data = self.data.as_ref().expect("comprobado con has_candles");
            let meta = ChartMeta {
                symbol: &data.symbol,
                timeframe: data.timeframe,
            };
            chart::show(ui, &data.candles, &meta, reset, &self.settings.indicators);
            // El reencuadre ya se ha aplicado en este fotograma.
            self.reset_view = false;
        } else if let Some(d) = &self.data {
            let body = format!(
                "Alpaca no devolvió velas para {} con temporalidad «{}» y rango {}.\nPrueba con otro rango (por ejemplo 5D, 1M o 1A) o cambia la temporalidad.",
                d.symbol,
                d.timeframe.label(),
                d.range.label()
            );
            retry = message_card(
                ui,
                pal,
                "Sin datos para esta consulta",
                &body,
                Some("Probar de nuevo"),
            );
        } else if self.loading {
            ui.add_space((ui.available_height() * 0.3).max(20.0));
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Cargando cotizaciones desde Alpaca…")
                        .color(pal.muted)
                        .size(16.0),
                );
            });
        } else {
            let body = if self.error.is_some() {
                "No se pudieron cargar las cotizaciones. Revisa el mensaje de error y vuelve a intentarlo."
                    .to_string()
            } else {
                "Escribe un símbolo en la barra superior y pulsa «Cargar» para ver su gráfica."
                    .to_string()
            };
            retry = message_card(
                ui,
                pal,
                "Aún no hay datos que mostrar",
                &body,
                Some("Reintentar"),
            );
        }

        if retry {
            let ctx = ui.ctx().clone();
            let (symbol, timeframe, range, feed) = match &self.data {
                Some(d) => (d.symbol.clone(), d.timeframe, d.range, d.feed),
                None => (
                    self.symbol_input.clone(),
                    self.timeframe,
                    self.range,
                    self.feed,
                ),
            };
            self.request_load(&ctx, symbol, timeframe, range, feed, true);
        }
    }
    fn apply_viewport_and_resolution(&mut self, ctx: &egui::Context) {
        if !self.enforced_initial_fullscreen {
            self.enforced_initial_fullscreen = true;
            self.is_fullscreen = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        } else {
            let (fs_opt, max_opt) = ctx.input(|i| {
                let vp = i.viewport();
                (vp.fullscreen, vp.maximized)
            });
            if let Some(fs) = fs_opt {
                self.is_fullscreen = fs;
            }
            if let Some(max) = max_opt {
                self.is_maximized = max;
            }
        }

        // Si en el fotograma anterior se salió de pantalla completa al arrastrar
        // la barra de título y el botón izquierdo sigue pulsado, reenviamos `StartDrag`
        // para que el gestor de ventanas del SO tome el arrastre sin soltar el ratón.
        if self.pending_drag_after_restore {
            self.pending_drag_after_restore = false;
            if ctx.input(|i| i.pointer.primary_down()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        }

        // Atajos globales: F11 para pantalla completa y Ctrl + / Ctrl - / Ctrl 0 para escala.
        let (toggle_fs, zoom_in, zoom_out, zoom_reset) = ctx.input(|i| {
            let fs = i.key_pressed(egui::Key::F11);
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            let zin = cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals));
            let zout = cmd && i.key_pressed(egui::Key::Minus);
            let zrst = cmd && i.key_pressed(egui::Key::Num0);
            (fs, zin, zout, zrst)
        });
        if toggle_fs {
            self.is_fullscreen = !self.is_fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
        }
        if zoom_reset {
            self.settings.ui_scale = None;
        } else if zoom_in {
            let base = self.settings.ui_scale.unwrap_or_else(|| ctx.zoom_factor());
            self.settings.ui_scale = Some((base + 0.05).clamp(0.75, 1.75));
        } else if zoom_out {
            let base = self.settings.ui_scale.unwrap_or_else(|| ctx.zoom_factor());
            self.settings.ui_scale = Some((base - 0.05).clamp(0.75, 1.75));
        }

        // `content_rect * zoom_factor` es el tamaño lógico invariante al zoom actual.
        let unzoomed_size = ctx.content_rect().size() * ctx.zoom_factor();
        let target_zoom = self
            .settings
            .ui_scale
            .unwrap_or_else(|| auto_zoom_for_unzoomed_size(unzoomed_size));
        if (ctx.zoom_factor() - target_zoom).abs() > 0.008 {
            ctx.set_zoom_factor(target_zoom);
        }
    }

    /// Logotipo de Markets para la barra de título: insignia azul redondeada
    /// con tres velas japonesas ascendentes (cian, blanca y dorada).
    fn brand_logo_ui(ui: &mut Ui) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return response;
        }

        let painter = ui.painter();
        let origin = rect.min;
        let at = |x: f32, y: f32| origin + egui::vec2(x, y);

        // Insignia en tonos pastel con un ligero brillo interior.
        painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(0x86, 0xb0, 0xf0));
        painter.rect_stroke(
            rect.shrink(0.5),
            5.5,
            Stroke::new(
                1.0,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 72),
            ),
            egui::StrokeKind::Inside,
        );

        // (centro x, mecha arriba, cuerpo arriba, cuerpo abajo, mecha abajo, color)
        let candles = [
            (
                6.3,
                12.6,
                14.2,
                16.8,
                18.2,
                egui::Color32::from_rgb(0xb9, 0xf3, 0xe4),
            ),
            (11.0, 9.0, 10.8, 14.2, 15.6, egui::Color32::from_rgb(0xff, 0xfb, 0xef)),
            (
                15.7,
                4.2,
                6.2,
                11.0,
                12.4,
                egui::Color32::from_rgb(0xff, 0xdd, 0xa8),
            ),
        ];
        for (cx, wick_top, body_top, body_bottom, wick_bottom, color) in candles {
            painter.line_segment(
                [at(cx, wick_top), at(cx, wick_bottom)],
                Stroke::new(1.4, color),
            );
            let body = egui::Rect::from_min_max(at(cx - 1.7, body_top), at(cx + 1.7, body_bottom));
            painter.rect_filled(body, 1.0, color);
        }

        response
    }

    /// Barra de título personalizada en la parte superior de la ventana: permite
    /// arrastrar y mover la pantalla principal (saliendo automáticamente de
    /// pantalla completa o maximizado bajo el cursor), hacer doble clic para
    /// maximizar/restaurar y usar los botones de minimizar, ventana, pantalla
    /// completa y cerrar.
    fn titlebar_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette();
        let ctx = ui.ctx().clone();
        let bar_rect = ui.max_rect();

        let tab_subtitle = match self.tab {
            MainTab::Portfolio => format!(
                "Cartera · Valoración en {}",
                self.portfolio.config.display_currency
            ),
            MainTab::Chart => {
                let sym = self
                    .data
                    .as_ref()
                    .map(|d| d.symbol.as_str())
                    .unwrap_or(self.symbol_input.trim());
                if sym.is_empty() {
                    "Mercados".to_string()
                } else {
                    format!("Mercados · {}", sym.to_ascii_uppercase())
                }
            }
            MainTab::Currencies => format!(
                "Divisas · Base {}",
                self.currencies.base_currency
            ),
            MainTab::News => self.news.subtitle(),
            MainTab::Hours => "Horarios · Hora de Madrid".to_string(),
            MainTab::Guide => "Guía de indicadores".to_string(),
        };

        let mut buttons_left_x = bar_rect.right();

        ui.horizontal(|ui| {
            ui.set_height(28.0);
            Self::brand_logo_ui(ui);
            ui.add_space(1.0);
            ui.label(
                RichText::new("Markets")
                    .strong()
                    .size(14.5)
                    .color(pal.heading),
            );
            ui.label(
                RichText::new(format!("—  {tab_subtitle}"))
                    .size(12.5)
                    .color(pal.muted),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let btn_size = egui::vec2(30.0, 24.0);

                // Cerrar (✕)
                let close_resp = ui
                    .add_sized(
                        btn_size,
                        egui::Button::new(RichText::new("✕").size(13.0).color(pal.bear)),
                    )
                    .on_hover_text("Cerrar aplicación");
                if close_resp.clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }

                // Pantalla completa (⛶ / F11)
                let fs_tip = if self.is_fullscreen {
                    "Salir de pantalla completa (F11)"
                } else {
                    "Pantalla completa (F11)"
                };
                let fs_resp = ui
                    .add_sized(
                        btn_size,
                        egui::Button::selectable(
                            self.is_fullscreen,
                            RichText::new("⛶").size(13.5),
                        ),
                    )
                    .on_hover_text(fs_tip);
                if fs_resp.clicked() {
                    self.is_fullscreen = !self.is_fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.is_fullscreen));
                }

                // Maximizar / Restaurar ventana flotante (❐ / □)
                let is_full_or_max = self.is_fullscreen || self.is_maximized;
                let max_icon = if is_full_or_max { "❐" } else { "□" };
                let max_tip = if self.is_fullscreen {
                    "Restaurar a ventana móvil"
                } else if self.is_maximized {
                    "Restaurar tamaño de ventana"
                } else {
                    "Maximizar ventana"
                };
                let max_resp = ui
                    .add_sized(btn_size, egui::Button::new(RichText::new(max_icon).size(13.0)))
                    .on_hover_text(max_tip);
                if max_resp.clicked() {
                    if self.is_fullscreen {
                        self.restore_to_floating_window(&ctx, None);
                    } else {
                        self.is_maximized = !self.is_maximized;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.is_maximized));
                    }
                }

                // Minimizar (—)
                let min_resp = ui
                    .add_sized(btn_size, egui::Button::new(RichText::new("—").size(13.0)))
                    .on_hover_text("Minimizar ventana");
                if min_resp.clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }

                buttons_left_x = min_resp.rect.left() - 6.0;
            });
        });

        // Zona arrastrable: toda la barra de título salvo los botones de control de la derecha.
        let drag_rect = egui::Rect::from_min_max(
            bar_rect.min,
            egui::pos2(buttons_left_x.max(bar_rect.left() + 80.0), bar_rect.max.y),
        );
        let drag_resp = ui
            .interact(
                drag_rect,
                egui::Id::new("markets_custom_titlebar_drag"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_text("Arrastra para mover la ventana · Doble clic para maximizar o restaurar");

        if drag_resp.hovered() {
            ctx.set_cursor_icon(if drag_resp.is_pointer_button_down_on() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }

        if drag_resp.double_clicked() {
            if self.is_fullscreen {
                self.restore_to_floating_window(&ctx, None);
            } else {
                self.is_maximized = !self.is_maximized;
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.is_maximized));
            }
        } else if drag_resp.drag_started_by(egui::PointerButton::Primary) {
            let pointer_pos = ctx.input(|i| i.pointer.interact_pos());
            if self.is_fullscreen {
                self.restore_to_floating_window(&ctx, pointer_pos);
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                self.pending_drag_after_restore = true;
                ctx.request_repaint();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        }
    }

    /// Sale de pantalla completa a una ventana flotante proporcionada, anclándola
    /// bajo el puntero del ratón si se inició mediante un arrastre.
    fn restore_to_floating_window(
        &mut self,
        ctx: &egui::Context,
        pointer_in_window: Option<egui::Pos2>,
    ) {
        let content = ctx.content_rect();
        let cur_w = content.width().max(960.0);
        let cur_h = content.height().max(620.0);
        let new_w = (cur_w * 0.80).clamp(960.0, 1600.0);
        let new_h = (cur_h * 0.82).clamp(620.0, 1000.0);

        self.is_fullscreen = false;
        self.is_maximized = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(new_w, new_h)));

        let outer_min = ctx
            .input(|i| i.viewport().outer_rect)
            .map(|r| r.min)
            .unwrap_or(egui::Pos2::ZERO);

        let target_outer = if let Some(ptr) = pointer_in_window {
            let ratio_x = (ptr.x / cur_w).clamp(0.12, 0.88);
            egui::pos2(
                outer_min.x + ptr.x - new_w * ratio_x,
                (outer_min.y + ptr.y - 16.0).max(outer_min.y),
            )
        } else {
            egui::pos2(
                outer_min.x + (cur_w - new_w) * 0.5,
                outer_min.y + (cur_h - new_h) * 0.5,
            )
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(target_outer));
    }

    /// Bordes interactivos de redimensionado cuando la ventana sin marco nativo
    /// está en modo flotante (ni pantalla completa ni maximizada).
    fn resize_borders_ui(&self, ctx: &egui::Context) {
        if self.is_fullscreen || self.is_maximized {
            return;
        }
        let rect = ctx.content_rect();
        let border = 5.0;
        let corner = 12.0;

        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };

        let left = pos.x <= rect.left() + border;
        let right = pos.x >= rect.right() - border;
        let top = pos.y <= rect.top() + border;
        let bottom = pos.y >= rect.bottom() - border;
        if !(left || right || top || bottom) {
            return;
        }

        let near_left_corner = pos.x <= rect.left() + corner;
        let near_right_corner = pos.x >= rect.right() - corner;
        let near_top_corner = pos.y <= rect.top() + corner;
        let near_bottom_corner = pos.y >= rect.bottom() - corner;

        use egui::viewport::ResizeDirection;
        let (dir, icon) = if (top && near_left_corner) || (left && near_top_corner) {
            (ResizeDirection::NorthWest, egui::CursorIcon::ResizeNwSe)
        } else if (top && near_right_corner) || (right && near_top_corner) {
            (ResizeDirection::NorthEast, egui::CursorIcon::ResizeNeSw)
        } else if (bottom && near_left_corner) || (left && near_bottom_corner) {
            (ResizeDirection::SouthWest, egui::CursorIcon::ResizeNeSw)
        } else if (bottom && near_right_corner) || (right && near_bottom_corner) {
            (ResizeDirection::SouthEast, egui::CursorIcon::ResizeNwSe)
        } else if left {
            (ResizeDirection::West, egui::CursorIcon::ResizeHorizontal)
        } else if right {
            (ResizeDirection::East, egui::CursorIcon::ResizeHorizontal)
        } else if top {
            (ResizeDirection::North, egui::CursorIcon::ResizeVertical)
        } else {
            (ResizeDirection::South, egui::CursorIcon::ResizeVertical)
        };

        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

impl eframe::App for MarketsApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_viewport_and_resolution(&ctx);
        let pal = self.palette();
        self.handle_screenshot_events(&ctx);
        self.poll_results();
        self.tick_auto_refresh(&ctx);
        self.tick_live(&ctx);
        self.expire_notice();

        let viewport_size = ctx.content_rect().size();
        let h_pad: i8 = if viewport_size.x < 1220.0 {
            10
        } else if viewport_size.x >= 1850.0 {
            24
        } else {
            16
        };
        let v_pad: i8 = if viewport_size.y < 760.0 { 8 } else { 12 };

        let titlebar_bg = if ui.visuals().dark_mode {
            pal.input_bg
        } else {
            pal.faint_bg
        };
        egui::Panel::top("titlebar")
            .resizable(false)
            .exact_size(34.0)
            .frame(
                egui::Frame::NONE
                    .fill(titlebar_bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .inner_margin(egui::Margin::symmetric(12, 3)),
            )
            .show(ui, |ui| self.titlebar_ui(ui));

        if self.setup_error.is_none() {
            egui::Panel::top("toolbar")
                .default_size(92.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.panel)
                        .inner_margin(egui::Margin::symmetric(h_pad, v_pad.min(10))),
                )
                .show(ui, |ui| self.toolbar_ui(ui));
        }

        if self.data.is_some() && self.tab == MainTab::Chart {
            egui::Panel::bottom("statusbar")
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.panel)
                        .inner_margin(egui::Margin::symmetric(h_pad, 6)),
                )
                .show(ui, |ui| self.status_ui(ui));
        }

        if self.settings.show_watchlist && self.setup_error.is_none() && self.tab == MainTab::Chart
        {
            let default_wl_width = (viewport_size.x * 0.13).clamp(166.0, 244.0);
            egui::Panel::left("watchlist")
                .resizable(true)
                .default_size(default_wl_width)
                .size_range(148.0..=320.0)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.panel)
                        .inner_margin(egui::Margin::symmetric(12, v_pad)),
                )
                .show(ui, |ui| self.watchlist_ui(ui));
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(pal.bg)
                    .inner_margin(egui::Margin::symmetric(h_pad, v_pad)),
            )
            .show(ui, |ui| match self.tab {
                MainTab::Chart => self.central_ui(ui),
                MainTab::Portfolio => {
                    if let Some(message) = self.setup_error.clone() {
                        credentials_card(ui, pal, &message);
                    } else {
                        self.notice_banner_ui(ui);
                        let active_sym = self
                            .data
                            .as_ref()
                            .map(|d| d.symbol.clone())
                            .or_else(|| clean_symbol(&self.symbol_input));
                        let live_prices = self.live_prices_map();
                        let act = self.portfolio.show(
                            ui,
                            pal,
                            self.assets.as_deref(),
                            active_sym.as_deref(),
                            &live_prices,
                            &self.fx_store,
                        );
                        if let Some(act) = act {
                            match act {
                                PortfolioAction::OpenChart(sym) => {
                                    self.tab = MainTab::Chart;
                                    self.symbol_input = sym.clone();
                                    self.request_load(
                                        &ctx,
                                        sym,
                                        self.timeframe,
                                        self.range,
                                        self.feed,
                                        false,
                                    );
                                }
                                PortfolioAction::OpenCurrencies => {
                                    self.tab = MainTab::Currencies;
                                    if !self.fx_store.loading {
                                        self.sync_fx_rates(&ctx, None, false);
                                    }
                                }
                                PortfolioAction::SyncPrices { force_refresh } => {
                                    self.sync_portfolio_prices(&ctx, force_refresh);
                                }
                                PortfolioAction::Notice(msg) => {
                                    self.notice = Some((msg, Instant::now()));
                                }
                            }
                        }
                    }
                }
                MainTab::Currencies => {
                    self.notice_banner_ui(ui);
                    if let Some(act) = self.currencies.show(ui, pal, &self.fx_store) {
                        match act {
                            CurrenciesAction::EnsureRange {
                                range,
                                force_refresh,
                            } => {
                                self.sync_fx_rates(&ctx, Some(range), force_refresh);
                            }
                            CurrenciesAction::AddCurrencyToPortfolio(code) => {
                                self.portfolio.prefill_currency_lot(&code);
                                self.tab = MainTab::Portfolio;
                            }
                            CurrenciesAction::Notice(msg) => {
                                self.notice = Some((msg, Instant::now()));
                            }
                        }
                    }
                }
                MainTab::News => {
                    self.notice_banner_ui(ui);
                    let port_syms = self.portfolio_equity_symbols();
                    let active_sym = self
                        .data
                        .as_ref()
                        .map(|d| d.symbol.clone())
                        .or_else(|| clean_symbol(&self.symbol_input));
                    if let Some(act) = self.news.show(
                        ui,
                        pal,
                        self.assets.as_deref(),
                        &port_syms,
                        &self.settings.watchlist,
                        active_sym.as_deref(),
                    ) {
                        match act {
                            NewsAction::Refresh { force } => {
                                self.sync_news(&ctx, force);
                            }
                            NewsAction::OpenInMarkets(sym) => {
                                self.tab = MainTab::Chart;
                                self.symbol_input = sym.clone();
                                self.request_load(
                                    &ctx,
                                    sym,
                                    self.timeframe,
                                    self.range,
                                    self.feed,
                                    false,
                                );
                            }
                        }
                    }
                }
                MainTab::Hours => {
                    hours::show(ui, pal);
                }
                MainTab::Guide => {
                    if let Some(message) = self.setup_error.clone() {
                        credentials_card(ui, pal, &message);
                    } else {
                        guide::show(ui, pal);
                    }
                }
            });

        // Mantiene el texto nítido y la interfaz viva mientras se está cargando.
        if self.loading
            || self.portfolio.is_any_loading()
            || self.fx_store.loading
            || self.news.loading
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Los avisos de éxito caducan solos: hay que repintar para ocultarlos.
        if let Some((_, at)) = &self.notice {
            let left = NOTICE_TTL.saturating_sub(at.elapsed());
            ctx.request_repaint_after(left.max(Duration::from_millis(200)));
        }
        self.resize_borders_ui(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.sync_settings();
        eframe::set_value(storage, storage::SETTINGS_KEY, &self.settings);
    }
}

// ------------------------------------------------------------- descargas ----

fn spawn_assets_fetch(
    client: Arc<AlpacaClient>,
    tx: Sender<Result<Vec<AssetInfo>, String>>,
    ctx: egui::Context,
) {
    thread::spawn(move || {
        let result = client.fetch_assets().map_err(|e| format!("{e:#}"));
        if let Ok(list) = &result {
            let _ = storage::save_assets(Utc::now(), list);
        }
        let _ = tx.send(result);
        ctx.request_repaint();
    });
}

/// Fusiona las velas existentes con las recién descargadas: si coincide el
/// instante de inicio, la nueva sustituye a la antigua.
fn merge_candles(existing: &[Candle], fresh: &[Candle]) -> Vec<Candle> {
    let mut by_time: BTreeMap<DateTime<Utc>, Candle> =
        existing.iter().map(|c| (c.t, c.clone())).collect();
    for c in fresh {
        by_time.insert(c.t, c.clone());
    }
    by_time.into_values().collect()
}

/// Busca activos por símbolo o nombre y los devuelve ordenados por relevancia.
pub(crate) fn search_assets<'a>(
    assets: &'a [AssetInfo],
    query: &str,
    limit: usize,
) -> Vec<&'a AssetInfo> {
    let q = query.trim().to_ascii_uppercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, usize, &AssetInfo)> = Vec::new();
    for asset in assets {
        let symbol = asset.symbol.to_ascii_uppercase();
        let score = if symbol == q {
            0
        } else if symbol.starts_with(&q) {
            1
        } else if symbol.contains(&q) {
            2
        } else {
            let name = asset.name.to_ascii_uppercase();
            if name.starts_with(&q) || name.split_whitespace().any(|w| w.starts_with(&q)) {
                3
            } else if name.contains(&q) {
                4
            } else {
                continue;
            }
        };
        scored.push((score, symbol.len(), asset));
    }
    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.symbol.cmp(&b.2.symbol))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, asset)| asset)
        .collect()
}

/// Recorta nombres largos de empresas para que quepan en una sugerencia.
pub(crate) fn short_name(name: &str, max_chars: usize) -> String {
    let mut chars = name.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let mut cut: String = collected
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        cut.push('…');
        cut
    } else {
        collected
    }
}

// ------------------------------------------------------------- utilidades UI ----

fn combo_box(ui: &mut Ui, id: &str, selected: &str, width: f32, add: impl FnOnce(&mut Ui)) {
    let _ = egui::ComboBox::from_id_salt(id)
        .selected_text(selected)
        .width(width)
        .show_ui(ui, add);
}

fn stat(ui: &mut Ui, pal: &Palette, label: &str, value: String) {
    ui.label(RichText::new(label).color(pal.muted).size(13.0));
    ui.label(RichText::new(value).color(pal.text).size(13.0).strong());
    ui.add_space(6.0);
}

/// Tarjeta centrada para estados vacíos o sin resultados. Devuelve `true` si se
/// pulsó el botón de reintentar (cuando `retry_label` es `Some`).
fn message_card(
    ui: &mut Ui,
    pal: &Palette,
    title: &str,
    body: &str,
    retry_label: Option<&str>,
) -> bool {
    let mut retry = false;
    ui.add_space((ui.available_height() * 0.24).max(16.0));
    ui.vertical_centered(|ui| {
        egui::Frame::NONE
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(26, 22))
            .show(ui, |ui| {
                ui.set_max_width(580.0);
                ui.label(RichText::new(title).strong().size(18.0).color(pal.text));
                ui.add_space(8.0);
                ui.label(RichText::new(body).color(pal.muted).size(14.0));
                if let Some(label) = retry_label {
                    ui.add_space(14.0);
                    if ui
                        .add(egui::Button::new(RichText::new(label).strong()))
                        .clicked()
                    {
                        retry = true;
                    }
                }
            });
    });
    retry
}

/// Tarjeta de ayuda cuando faltan las credenciales de Alpaca.
fn credentials_card(ui: &mut Ui, pal: &Palette, message: &str) {
    ui.add_space((ui.available_height() * 0.08).max(8.0));
    ui.vertical_centered(|ui| {
        egui::Frame::NONE
            .fill(pal.panel)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(28, 24))
            .show(ui, |ui| {
                ui.set_max_width(780.0);
                ui.label(
                    RichText::new("Configura tus credenciales de Alpaca")
                        .strong()
                        .size(22.0)
                        .color(pal.heading),
                );
                ui.add_space(10.0);
                ui.label(RichText::new(message).color(pal.text).size(14.0));
                ui.add_space(14.0);
                egui::Frame::NONE
                    .fill(pal.input_bg)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "ALPACA_API_KEY_ID=tu_key_id\n\
                                 ALPACA_API_SECRET_KEY=tu_secret_key\n\
                                 # opcionales:\n\
                                 # ALPACA_FEED=auto            # auto | iex | sip\n\
                                 # ALPACA_ADJUSTMENT=split     # raw | split | dividend | all",
                            )
                            .monospace()
                            .size(13.0)
                            .color(pal.text),
                        );
                    });
                ui.add_space(12.0);
                ui.label(
                    RichText::new(
                        "Ejecuta la aplicación desde la carpeta del proyecto (donde están Cargo.toml y .env), por ejemplo con `cargo run --release`.",
                    )
                    .color(pal.muted)
                    .size(13.0),
                );
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn asset(symbol: &str, name: &str) -> AssetInfo {
        AssetInfo {
            symbol: symbol.into(),
            name: name.into(),
        }
    }

    #[test]
    fn search_prioritises_exact_and_prefix_symbol_matches() {
        let assets = vec![
            asset("AAPL", "Apple Inc."),
            asset("APLE", "Apple Hospitality REIT"),
            asset("MSFT", "Microsoft Corporation"),
            asset("AAL", "American Airlines Group"),
            asset("PINE", "Alpine Income Property Trust"),
            asset("BANAN", "Banana Corp"),
        ];
        let res = search_assets(&assets, "aapl", 8);
        assert_eq!(res[0].symbol, "AAPL");

        // Prefijo de símbolo antes que símbolo contenido o nombre.
        let res = search_assets(&assets, "aa", 8);
        let symbols: Vec<&str> = res.iter().map(|a| a.symbol.as_str()).collect();
        assert_eq!(symbols[0], "AAL");
        assert!(symbols.contains(&"AAPL"));
        assert!(!symbols.contains(&"MSFT"));

        // Nombre de empresa: "apple" encuentra AAPL, APLE y PINE (Alpine? no: "apple" en "Alpine" no está).
        let res = search_assets(&assets, "apple", 8);
        let symbols: Vec<&str> = res.iter().map(|a| a.symbol.as_str()).collect();
        assert_eq!(symbols, vec!["AAPL", "APLE"]);

        // Búsqueda por nombre que no empieza por el símbolo.
        let res = search_assets(&assets, "micro", 8);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].symbol, "MSFT");

        // Límite y consultas vacías.
        assert_eq!(search_assets(&assets, "a", 2).len(), 2);
        assert!(search_assets(&assets, "   ", 8).is_empty());
        assert!(search_assets(&assets, "zzzz", 8).is_empty());
    }

    #[test]
    fn short_name_truncates_long_company_names() {
        assert_eq!(short_name("Apple Inc.", 40), "Apple Inc.");
        let long = "The Very Long Company Name With Many Words Incorporated";
        let cut = short_name(long, 20);
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.ends_with('…'));
    }

    fn candle(day: u32, close: f64) -> Candle {
        Candle {
            t: Utc.with_ymd_and_hms(2025, 3, day, 5, 0, 0).unwrap(),
            o: close,
            h: close,
            l: close,
            c: close,
            v: 100.0,
            n: None,
            vw: None,
        }
    }

    #[test]
    fn merge_candles_keeps_order_and_replaces_updated_bars() {
        let existing = vec![candle(3, 10.0), candle(4, 11.0), candle(5, 12.0)];
        // La descarga incremental trae la vela del día 5 actualizada y la del día 6.
        let fresh = vec![candle(5, 12.5), candle(6, 13.0)];
        let merged = merge_candles(&existing, &fresh);
        let closes: Vec<f64> = merged.iter().map(|c| c.c).collect();
        assert_eq!(closes, vec![10.0, 11.0, 12.5, 13.0]);

        // Sin novedades, la serie no cambia.
        let same = merge_candles(&existing, &[]);
        assert_eq!(same.len(), 3);
        assert_eq!(same[2].c, 12.0);
    }

    fn dt(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn fetch_plan_requests_everything_only_when_cache_is_empty() {
        let range_start = dt("2025-01-01T00:00:00Z");
        let now = dt("2025-06-01T00:00:00Z");
        let plan = plan_cache_fetch(
            range_start,
            &CachedSeries::default(),
            Timeframe::Day1,
            false,
            now,
        );
        assert_eq!(
            plan,
            FetchPlan {
                older: Some((range_start, None)),
                newer_from: None,
            }
        );
    }

    #[test]
    fn fetch_plan_makes_no_requests_when_cache_is_fresh_and_covers_range() {
        let range_start = dt("2025-01-01T00:00:00Z");
        let now = dt("2025-06-01T00:00:00Z");
        let cached = CachedSeries {
            covered_from: Some(dt("2024-12-01T00:00:00Z")),
            newest: Some(dt("2025-05-30T04:00:00Z")),
            last_fetch_at: Some(dt("2025-05-31T23:50:00Z")),
            ..CachedSeries::default()
        };
        let plan = plan_cache_fetch(range_start, &cached, Timeframe::Day1, false, now);
        assert!(plan.is_empty());
        assert!(plan.steps().is_empty());
    }

    #[test]
    fn fetch_plan_requests_only_the_older_gap_for_a_wider_range() {
        let old_covered = dt("2024-12-01T00:00:00Z");
        let wider_start = dt("2024-01-01T00:00:00Z");
        let now = dt("2025-06-01T00:00:00Z");
        let cached = CachedSeries {
            covered_from: Some(old_covered),
            newest: Some(dt("2025-05-30T04:00:00Z")),
            last_fetch_at: Some(dt("2025-05-31T23:50:00Z")),
            ..CachedSeries::default()
        };
        let plan = plan_cache_fetch(wider_start, &cached, Timeframe::Day1, false, now);
        assert_eq!(plan.older, Some((wider_start, Some(old_covered))));
        assert_eq!(plan.newer_from, None);
        assert_eq!(plan.steps(), vec![(wider_start, Some(old_covered))]);
    }

    #[test]
    fn fetch_plan_requests_only_new_bars_when_cache_is_stale() {
        let range_start = dt("2025-01-01T00:00:00Z");
        let now = dt("2025-06-01T00:00:00Z");
        let covered = dt("2024-12-01T00:00:00Z");
        let newest = dt("2025-05-30T04:00:00Z");
        let cached = CachedSeries {
            covered_from: Some(covered),
            newest: Some(newest),
            last_fetch_at: Some(dt("2025-05-30T05:00:00Z")),
            ..CachedSeries::default()
        };
        let plan = plan_cache_fetch(range_start, &cached, Timeframe::Day1, false, now);
        assert_eq!(plan.older, None);
        // Se pide desde la última vela guardada, no desde el inicio del rango.
        assert_eq!(plan.newer_from, Some(newest));
        assert_eq!(plan.steps(), vec![(newest, None)]);

        // El botón Actualizar (force) también pide solo desde la última vela.
        let forced = plan_cache_fetch(range_start, &cached, Timeframe::Day1, true, now);
        assert_eq!(forced.older, None);
        assert_eq!(forced.newer_from, Some(newest));
    }

    #[test]
    fn fetch_plan_with_empty_fresh_series_looks_for_bars_after_last_check() {
        let covered = dt("2025-05-31T00:00:00Z");
        let fetched = dt("2025-05-31T23:59:50Z");
        let now = dt("2025-06-01T00:00:00Z");
        let cached = CachedSeries {
            covered_from: Some(covered),
            newest: None,
            last_fetch_at: Some(fetched),
            ..CachedSeries::default()
        };
        // Dentro del TTL (30 s para 1 min) no se pide nada.
        let plan = plan_cache_fetch(covered, &cached, Timeframe::Min1, false, now);
        assert!(plan.is_empty());
        // Pasado el TTL se busca desde un minuto antes de la última comprobación.
        let later = dt("2025-06-01T00:05:00Z");
        let plan = plan_cache_fetch(covered, &cached, Timeframe::Min1, false, later);
        assert_eq!(plan.older, None);
        assert_eq!(plan.newer_from, Some(dt("2025-05-31T23:58:50Z")));
    }

    #[test]
    fn auto_zoom_adapts_smoothly_to_screen_resolutions() {
        // Portátil compacto 1366×768 -> ligeramente menor que 1.0 para que quepa todo sin recortes.
        let compact = auto_zoom_for_unzoomed_size(egui::vec2(1366.0, 768.0));
        assert!((0.86..1.0).contains(&compact));

        // Full HD 1920×1080 -> escala nativa 1.0.
        let fhd = auto_zoom_for_unzoomed_size(egui::vec2(1920.0, 1080.0));
        assert!((fhd - 1.0).abs() < 1e-6);

        // QHD 2560×1440 y 4K 3840×2160 -> amplían progresivamente.
        let qhd = auto_zoom_for_unzoomed_size(egui::vec2(2560.0, 1440.0));
        let uhd = auto_zoom_for_unzoomed_size(egui::vec2(3840.0, 2160.0));
        assert!(qhd > fhd);
        assert!(uhd > qhd);
        assert!(uhd <= 1.35);
    }
}

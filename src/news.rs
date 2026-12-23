//! Pestaña «Noticias»: consulta titulares financieros en tiempo real desde
//! Yahoo Finance (`v1/finance/search`) con filtros combinables por **Mercado**
//! (Wall Street, NASDAQ, IBEX 35, Europa, Asia, Divisas, Materias primas,
//! Cripto, Bonos o Mi Cartera) y por **Compañía / Ticker**.

use std::collections::{BTreeMap, HashSet};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Local, Utc};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui};
use reqwest::StatusCode;
use reqwest::blocking::Client;
use serde::{Deserialize, Deserializer, Serialize};

use crate::app::{search_assets, short_name};
use crate::format::{fmt_date_long, fmt_hm};
use crate::model::AssetInfo;
use crate::storage::clean_symbol;
use crate::theme::Palette;

/// Endpoints públicos de búsqueda y noticias de Yahoo Finance (primario y respaldo).
pub const DEFAULT_YAHOO_SEARCH_URLS: [&str; 2] = [
    "https://query2.finance.yahoo.com/v1/finance/search",
    "https://query1.finance.yahoo.com/v1/finance/search",
];

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const NEWS_PER_QUERY: usize = 20;
const MAX_SUGGESTIONS: usize = 8;
const MAX_ATTEMPTS_PER_HOST: u32 = 2;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(350);

// ------------------------------------------------ mercados filtrables ----

/// Mercado financiero para filtrar las noticias que le afectan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsMarket {
    #[default]
    All,
    MyPortfolio,
    UsWallStreet,
    UsTech,
    SpainIbex,
    Europe,
    AsiaPacific,
    Forex,
    Commodities,
    Crypto,
    BondsRates,
}

impl NewsMarket {
    pub const ALL: [Self; 11] = [
        Self::All,
        Self::MyPortfolio,
        Self::UsWallStreet,
        Self::UsTech,
        Self::SpainIbex,
        Self::Europe,
        Self::AsiaPacific,
        Self::Forex,
        Self::Commodities,
        Self::Crypto,
        Self::BondsRates,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::MyPortfolio => "my_portfolio",
            Self::UsWallStreet => "us_wall_street",
            Self::UsTech => "us_tech",
            Self::SpainIbex => "spain_ibex",
            Self::Europe => "europe",
            Self::AsiaPacific => "asia_pacific",
            Self::Forex => "forex",
            Self::Commodities => "commodities",
            Self::Crypto => "crypto",
            Self::BondsRates => "bonds_rates",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Todos los mercados",
            Self::MyPortfolio => "Mi cartera",
            Self::UsWallStreet => "EE. UU. · Wall Street",
            Self::UsTech => "Tecnología · NASDAQ",
            Self::SpainIbex => "España · IBEX 35",
            Self::Europe => "Europa (Stoxx / DAX / FTSE)",
            Self::AsiaPacific => "Asia-Pacífico",
            Self::Forex => "Divisas · Forex",
            Self::Commodities => "Materias primas y Energía",
            Self::Crypto => "Criptomonedas",
            Self::BondsRates => "Bonos y Tipos de interés",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::All => "Global",
            Self::MyPortfolio => "Mi cartera",
            Self::UsWallStreet => "EE. UU.",
            Self::UsTech => "NASDAQ / Tech",
            Self::SpainIbex => "España · IBEX",
            Self::Europe => "Europa",
            Self::AsiaPacific => "Asia",
            Self::Forex => "Divisas",
            Self::Commodities => "Materias primas",
            Self::Crypto => "Cripto",
            Self::BondsRates => "Bonos / Tipos",
        }
    }

    /// Contexto semántico del mercado cuando se combina con una compañía concreta.
    fn context_keyword(self) -> Option<&'static str> {
        match self {
            Self::All | Self::MyPortfolio => None,
            Self::UsWallStreet => Some("stock market Wall Street"),
            Self::UsTech => Some("NASDAQ tech"),
            Self::SpainIbex => Some("Spain IBEX"),
            Self::Europe => Some("Europe market"),
            Self::AsiaPacific => Some("Asia market"),
            Self::Forex => Some("currency forex"),
            Self::Commodities => Some("commodities energy"),
            Self::Crypto => Some("crypto"),
            Self::BondsRates => Some("interest rates yields"),
        }
    }

    /// Consultas base en Yahoo Finance para obtener las noticias que afectan a este mercado.
    pub fn default_queries(self) -> &'static [&'static str] {
        match self {
            Self::All => &["^GSPC", "^IXIC", "^STOXX50E", "EURUSD=X"],
            Self::MyPortfolio => &[],
            Self::UsWallStreet => &["^GSPC", "^DJI", "SPY"],
            Self::UsTech => &["^IXIC", "QQQ", "NVDA"],
            Self::SpainIbex => &["^IBEX", "IBEX 35 Spain", "SAN.MC"],
            Self::Europe => &["^STOXX50E", "^GDAXI", "^FTSE"],
            Self::AsiaPacific => &["^N225", "^HSI"],
            Self::Forex => &["EURUSD=X", "GBPUSD=X", "JPY=X"],
            Self::Commodities => &["GC=F", "CL=F"],
            Self::Crypto => &["BTC-USD", "ETH-USD"],
            Self::BondsRates => &["^TNX", "Federal Reserve ECB interest rates"],
        }
    }
}

/// Planifica las consultas a enviar a Yahoo Finance según el filtro de mercado,
/// el filtro de compañía y los símbolos de la cartera/watchlist del usuario.
pub fn build_yahoo_queries(
    market: NewsMarket,
    company_filter: &str,
    portfolio_symbols: &[String],
    watchlist_symbols: &[String],
) -> Vec<String> {
    let company = company_filter.trim();
    if !company.is_empty() {
        let mut queries = vec![company.to_string()];
        if let Some(ctx) = market.context_keyword() {
            queries.push(format!("{company} {ctx}"));
        }
        return queries;
    }

    if market == NewsMarket::MyPortfolio {
        let mut syms: Vec<String> = Vec::new();
        for s in portfolio_symbols {
            let clean = s.trim().to_ascii_uppercase();
            if !clean.is_empty() && !syms.contains(&clean) {
                syms.push(clean);
            }
        }
        if syms.is_empty() {
            for s in watchlist_symbols.iter().take(5) {
                let clean = s.trim().to_ascii_uppercase();
                if !clean.is_empty() && !syms.contains(&clean) {
                    syms.push(clean);
                }
            }
        }
        if syms.is_empty() {
            return vec!["^GSPC".to_string(), "^STOXX50E".to_string()];
        }
        // Limitar a 6 consultas por refresco para mantener una respuesta rápida y respetuosa.
        syms.truncate(6);
        return syms;
    }

    market
        .default_queries()
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Clave única de caché para una combinación `(mercado, compañía, símbolos_cartera)`.
pub fn news_cache_key(
    market: NewsMarket,
    company_filter: &str,
    portfolio_symbols: &[String],
) -> String {
    let comp = company_filter.trim().to_ascii_uppercase();
    if market == NewsMarket::MyPortfolio && comp.is_empty() {
        let mut sorted = portfolio_symbols.to_vec();
        sorted.sort();
        sorted.dedup();
        format!("{}::{}::{}", market.key(), comp, sorted.join(","))
    } else {
        format!("{}::{}", market.key(), comp)
    }
}

// ------------------------------------------------ modelo de noticia ----

/// Noticia financiera devuelta por Yahoo Finance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewsArticle {
    #[serde(default)]
    pub uuid: String,
    pub title: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub link: String,
    #[serde(
        default,
        alias = "providerPublishTime",
        deserialize_with = "deserialize_publish_time"
    )]
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default, alias = "relatedTickers")]
    pub related_tickers: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct YahooSearchResponse {
    #[serde(default)]
    news: Vec<NewsArticle>,
}

/// Acepta `providerPublishTime` tanto en segundos/milisegundos Unix como en cadena ISO 8601.
fn deserialize_publish_time<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawTime {
        Int(i64),
        Float(f64),
        Str(String),
    }

    let opt = Option::<RawTime>::deserialize(deserializer)?;
    let parsed = match opt {
        None => None,
        Some(RawTime::Int(ts)) => timestamp_to_utc(ts),
        Some(RawTime::Float(f)) if f.is_finite() => timestamp_to_utc(f as i64),
        Some(RawTime::Float(_)) => None,
        Some(RawTime::Str(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if let Ok(ts) = trimmed.parse::<i64>() {
                timestamp_to_utc(ts)
            } else {
                DateTime::parse_from_rfc3339(trimmed)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc))
            }
        }
    };
    Ok(parsed)
}

fn timestamp_to_utc(ts: i64) -> Option<DateTime<Utc>> {
    if ts <= 0 {
        return None;
    }
    // Si viene en milisegundos (> año 3000 en segundos), convertir a segundos.
    let secs = if ts > 32_503_680_000 { ts / 1_000 } else { ts };
    DateTime::from_timestamp(secs, 0)
}

/// Fusiona resultados de varias consultas a Yahoo Finance, eliminando duplicados
/// (por UUID, enlace o titular) y ordenándolos del más reciente al más antiguo.
pub fn merge_and_dedup_articles(batches: impl IntoIterator<Item = Vec<NewsArticle>>) -> Vec<NewsArticle> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut seen_titles: HashSet<String> = HashSet::new();
    let mut merged: Vec<NewsArticle> = Vec::new();

    for batch in batches {
        for mut item in batch {
            item.title = item.title.trim().to_string();
            item.publisher = item.publisher.trim().to_string();
            item.link = item.link.trim().to_string();
            if item.title.is_empty() {
                continue;
            }

            if !item.uuid.is_empty() && !seen_ids.insert(item.uuid.clone()) {
                continue;
            }
            if !item.link.is_empty() && !seen_links.insert(item.link.clone()) {
                continue;
            }
            let norm_title = item.title.to_lowercase();
            if !seen_titles.insert(norm_title) {
                continue;
            }

            item.related_tickers = item
                .related_tickers
                .into_iter()
                .map(|t| t.trim().to_ascii_uppercase())
                .filter(|t| !t.is_empty())
                .collect();
            merged.push(item);
        }
    }

    merged.sort_by(|a, b| {
        b.published_at
            .cmp(&a.published_at)
            .then_with(|| a.title.cmp(&b.title))
    });
    merged
}

/// Filtra localmente los artículos cargados según un texto libre o ticker de compañía.
pub fn filter_articles<'a>(
    articles: &'a [NewsArticle],
    company_filter: &str,
    text_filter: &str,
) -> Vec<&'a NewsArticle> {
    let comp = company_filter.trim().to_lowercase();
    let txt = text_filter.trim().to_lowercase();

    articles
        .iter()
        .filter(|a| {
            let matches_text = txt.is_empty()
                || a.title.to_lowercase().contains(&txt)
                || a.publisher.to_lowercase().contains(&txt)
                || a.related_tickers
                    .iter()
                    .any(|t| t.to_lowercase().contains(&txt));
            if !matches_text {
                return false;
            }
            if comp.is_empty() {
                return true;
            }
            // Si la consulta ya se hizo a Yahoo Finance para esa compañía, Yahoo puede
            // devolver noticias sectoriales relacionadas; mantenemos las que mencionan
            // el ticker/nombre o, si el ticker está en `related_tickers`, coinciden.
            let title_lc = a.title.to_lowercase();
            title_lc.contains(&comp)
                || a.related_tickers
                    .iter()
                    .any(|t| t.to_lowercase().contains(&comp))
                // Si el artículo vino directamente de la búsqueda de esa compañía y Yahoo no
                // rellenó `related_tickers`, tampoco lo ocultamos innecesariamente.
                || a.related_tickers.is_empty()
        })
        .collect()
}

// ------------------------------------------------ cliente HTTP Yahoo Finance ----

pub struct YahooNewsClient {
    http: Client,
    search_urls: Vec<String>,
    retry_base: Duration,
}

impl YahooNewsClient {
    pub fn new() -> Result<Self> {
        let urls = match std::env::var("YAHOO_FINANCE_SEARCH_URL") {
            Ok(v) if !v.trim().is_empty() => vec![v.trim().to_string()],
            _ => DEFAULT_YAHOO_SEARCH_URLS
                .iter()
                .map(|u| (*u).to_string())
                .collect(),
        };
        Self::with_urls(urls)
    }

    pub fn with_urls(urls: Vec<String>) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .user_agent(BROWSER_USER_AGENT)
            .build()
            .context("no se pudo inicializar el cliente HTTP para Yahoo Finance")?;
        Ok(Self {
            http,
            search_urls: urls,
            retry_base: RETRY_BASE_DELAY,
        })
    }

    #[cfg(test)]
    fn with_retry_base(mut self, delay: Duration) -> Self {
        self.retry_base = delay;
        self
    }

    /// Busca noticias en Yahoo Finance para una consulta `query` (ticker, empresa o mercado).
    pub fn fetch_query_news(&self, query: &str, count: usize) -> Result<Vec<NewsArticle>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let params = [
            ("q", q.to_string()),
            ("newsCount", count.max(1).to_string()),
            ("quotesCount", "0".to_string()),
            ("enableFuzzyQuery", "false".to_string()),
        ];

        let mut last_err: Option<anyhow::Error> = None;
        for base_url in &self.search_urls {
            for attempt in 1..=MAX_ATTEMPTS_PER_HOST {
                let resp = self
                    .http
                    .get(base_url)
                    .header("Accept", "application/json")
                    .header("Accept-Language", "es-ES,es;q=0.9,en-US;q=0.8,en;q=0.7")
                    .query(&params)
                    .send();

                match resp {
                    Ok(r) => {
                        let status = r.status();
                        if status.is_success() {
                            let parsed: YahooSearchResponse = r
                                .json()
                                .context("Yahoo Finance devolvió un JSON con formato inesperado")?;
                            return Ok(parsed.news);
                        }
                        let transient = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                        let body = r.text().unwrap_or_default();
                        last_err = Some(anyhow!(describe_yahoo_error(status, &body)));
                        if transient && attempt < MAX_ATTEMPTS_PER_HOST {
                            thread::sleep(self.retry_base * attempt);
                            continue;
                        }
                        // Si este subdominio (query2) falló o limitó, probamos el siguiente (query1).
                        break;
                    }
                    Err(e) => {
                        last_err = Some(if e.is_timeout() {
                            anyhow!("Yahoo Finance tardó demasiado en responder.")
                        } else if e.is_connect() {
                            anyhow!(
                                "No se pudo conectar con Yahoo Finance ({base_url}). Comprueba tu conexión a internet."
                            )
                        } else {
                            anyhow!("Error de red al consultar Yahoo Finance: {e}")
                        });
                        if attempt < MAX_ATTEMPTS_PER_HOST {
                            thread::sleep(self.retry_base * attempt);
                            continue;
                        }
                        break;
                    }
                }
            }
        }

        bail!(
            "{}",
            last_err.unwrap_or_else(|| anyhow!("No se pudieron obtener noticias de Yahoo Finance."))
        )
    }

    /// Ejecuta varias consultas y devuelve los artículos combinados, únicos y ordenados por fecha.
    pub fn fetch_combined_news(&self, queries: &[String]) -> Result<Vec<NewsArticle>> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let per_query = if queries.len() == 1 {
            25
        } else {
            NEWS_PER_QUERY
        };
        let mut batches = Vec::with_capacity(queries.len());
        let mut first_error: Option<anyhow::Error> = None;

        for q in queries {
            match self.fetch_query_news(q, per_query) {
                Ok(items) => batches.push(items),
                Err(e) => {
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
            }
        }

        let merged = merge_and_dedup_articles(batches);
        if merged.is_empty()
            && let Some(err) = first_error
        {
            return Err(err);
        }
        Ok(merged)
    }
}

fn describe_yahoo_error(status: StatusCode, body: &str) -> String {
    let detail: String = body.trim().chars().take(160).collect();
    match status.as_u16() {
        429 => "Yahoo Finance limitó temporalmente las peticiones (HTTP 429). Espera unos segundos y pulsa «Actualizar».".to_string(),
        403 => "Yahoo Finance rechazó la consulta (HTTP 403). Inténtalo de nuevo en unos segundos.".to_string(),
        code if detail.is_empty() => format!("Error de Yahoo Finance (HTTP {code})."),
        code => format!("Error de Yahoo Finance (HTTP {code}): {detail}"),
    }
}

// ------------------------------------------------ interfaz egui «Noticias» ----

/// Acciones solicitadas por la pestaña «Noticias» hacia `MarketsApp`.
#[derive(Debug, Clone)]
pub enum NewsAction {
    /// Descargar noticias para la combinación activa de mercado y compañía.
    Refresh { force: bool },
    /// Abrir el símbolo indicado en la pestaña «Mercados» (gráfica de velas).
    OpenInMarkets(String),
}

/// Estado interactivo de la pestaña «Noticias».
pub struct NewsState {
    pub market: NewsMarket,
    /// Compañía o ticker actualmente aplicado a la consulta de Yahoo Finance.
    pub active_company: String,
    /// Texto editable del campo de compañía antes de pulsar Buscar / Intro.
    pub company_input: String,
    /// Filtro instantáneo local sobre los titulares ya cargados.
    pub headline_filter: String,
    /// Caché en memoria por clave `news_cache_key` -> `(artículos, instante_utc)`.
    pub cache: BTreeMap<String, (Vec<NewsArticle>, DateTime<Utc>)>,
    pub articles: Vec<NewsArticle>,
    pub last_updated: Option<DateTime<Local>>,
    pub loading: bool,
    pub error: Option<String>,

    company_edit_id: Option<egui::Id>,
    suggestions_rect: Option<egui::Rect>,
}

impl NewsState {
    pub fn new(market: NewsMarket, company: String) -> Self {
        let clean = company.trim().to_string();
        Self {
            market,
            active_company: clean.clone(),
            company_input: clean,
            headline_filter: String::new(),
            cache: BTreeMap::new(),
            articles: Vec::new(),
            last_updated: None,
            loading: false,
            error: None,
            company_edit_id: None,
            suggestions_rect: None,
        }
    }

    pub fn subtitle(&self) -> String {
        if self.active_company.trim().is_empty() {
            format!("Noticias · {}", self.market.short_label())
        } else {
            format!(
                "Noticias · {} · {}",
                self.market.short_label(),
                self.active_company.trim().to_ascii_uppercase()
            )
        }
    }

    pub fn set_company_and_trigger(&mut self, company: String) -> NewsAction {
        let trimmed = company.trim().to_string();
        self.company_input = trimmed.clone();
        self.active_company = trimmed;
        self.suggestions_rect = None;
        NewsAction::Refresh { force: false }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        portfolio_symbols: &[String],
        watchlist_symbols: &[String],
        active_market_symbol: Option<&str>,
    ) -> Option<NewsAction> {
        let mut action: Option<NewsAction> = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);

                // Cabecera
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Noticias · Yahoo Finance")
                            .strong()
                            .size(22.0)
                            .color(pal.heading),
                    );
                    if let Some(updated) = &self.last_updated {
                        ui.label(
                            RichText::new(format!(
                                "· Actualizado: {} {}",
                                fmt_date_long(updated.date_naive()),
                                fmt_hm(updated.time())
                            ))
                            .size(13.0)
                            .color(pal.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.loading,
                                egui::Button::new(RichText::new("Actualizar noticias").strong()),
                            )
                            .on_hover_text("Consultar los titulares más recientes en Yahoo Finance")
                            .clicked()
                        {
                            action = Some(NewsAction::Refresh { force: true });
                        }
                        if self.loading {
                            ui.spinner();
                            ui.label(
                                RichText::new("Consultando Yahoo Finance…")
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Filtra las noticias financieras de Yahoo Finance por mercado (Wall Street, NASDAQ, IBEX 35, Europa, Asia, Divisas, Materias primas, Cripto, Bonos o los valores de tu propia Cartera) y por compañía concreta. Haz clic en cualquier titular para leer la noticia completa o en un ticker para abrirlo en «Mercados».",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(10.0);

                if let Some(err) = &self.error {
                    egui::Frame::NONE
                        .fill(pal.error_bg)
                        .stroke(Stroke::new(1.0, pal.error_border))
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Error").strong().color(pal.error_text));
                                ui.label(RichText::new(err).color(pal.error_text));
                                if ui.button("Reintentar").clicked() {
                                    action = Some(NewsAction::Refresh { force: true });
                                }
                            });
                        });
                    ui.add_space(10.0);
                }

                // Panel de filtros de Mercado y Compañía
                if let Some(act) = self.filters_card_ui(
                    ui,
                    pal,
                    assets,
                    portfolio_symbols,
                    watchlist_symbols,
                    active_market_symbol,
                ) {
                    action = Some(act);
                }
                ui.add_space(12.0);

                // Lista / rejilla adaptativa de noticias
                if let Some(act) = self.articles_list_ui(ui, pal) {
                    action = Some(act);
                }
                ui.add_space(10.0);
            });

        action
    }

    fn filters_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        portfolio_symbols: &[String],
        watchlist_symbols: &[String],
        active_market_symbol: Option<&str>,
    ) -> Option<NewsAction> {
        let mut action: Option<NewsAction> = None;
        let mut edit_rect = egui::Rect::NOTHING;
        let mut apply_company = false;

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            // Fila 1: Botones rápidos de Mercado
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Mercado:")
                        .strong()
                        .size(13.0)
                        .color(pal.heading),
                );
                for m in NewsMarket::ALL {
                    let selected = self.market == m;
                    let tip = format!("Filtrar noticias que afecten a: {}", m.label());
                    if ui
                        .selectable_label(selected, m.short_label())
                        .on_hover_text(tip)
                        .clicked()
                        && self.market != m
                    {
                        self.market = m;
                        action = Some(NewsAction::Refresh { force: false });
                    }
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            // Fila 2: Filtro de Compañía (con autocompletado) + Buscador rápido en titulares
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 28.0;

                ui.label(
                    RichText::new("Compañía / Ticker:")
                        .strong()
                        .size(13.0)
                        .color(pal.heading),
                );
                let comp_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.company_input)
                            .desired_width(190.0)
                            .hint_text("Ej. AAPL, Microsoft, Inditex, SAN.MC…")
                            .margin(egui::Margin::symmetric(6, 5)),
                    )
                    .on_hover_text(
                        "Escribe el nombre o ticker de una compañía y pulsa Buscar (o Intro) para consultar sus noticias en Yahoo Finance",
                    );
                edit_rect = comp_resp.rect;
                self.company_edit_id = Some(comp_resp.id);
                if comp_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply_company = true;
                }

                if ui
                    .add_enabled(
                        !self.loading,
                        egui::Button::new(RichText::new("Buscar compañía").strong()),
                    )
                    .on_hover_text("Filtrar noticias de Yahoo Finance para esta compañía y mercado")
                    .clicked()
                {
                    apply_company = true;
                }

                if (!self.active_company.is_empty() || !self.company_input.is_empty())
                    && ui
                        .button("Todas las compañías")
                        .on_hover_text("Quitar el filtro de compañía y mostrar todas las noticias del mercado seleccionado")
                        .clicked()
                {
                    action = Some(self.set_company_and_trigger(String::new()));
                }

                ui.separator();

                ui.label(RichText::new("Filtrar titulares:").size(13.0).color(pal.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut self.headline_filter)
                        .desired_width(165.0)
                        .hint_text("Palabra clave o medio…")
                        .margin(egui::Margin::symmetric(6, 5)),
                )
                .on_hover_text("Filtra al instante las noticias ya mostradas por texto, fuente o ticker relacionado");
                if !self.headline_filter.is_empty() && ui.small_button("×").clicked() {
                    self.headline_filter.clear();
                }
            });

            // Fila 3: Accesos rápidos a compañías de Cartera, Mercados y Watchlist
            let mut quick_companies: Vec<String> = Vec::new();
            if let Some(active_sym) = active_market_symbol {
                let s = active_sym.trim().to_ascii_uppercase();
                if !s.is_empty() {
                    quick_companies.push(s);
                }
            }
            for s in portfolio_symbols {
                let s = s.trim().to_ascii_uppercase();
                if !s.is_empty() && !quick_companies.contains(&s) {
                    quick_companies.push(s);
                }
            }
            for s in watchlist_symbols {
                let s = s.trim().to_ascii_uppercase();
                if !s.is_empty() && !quick_companies.contains(&s) && quick_companies.len() < 14 {
                    quick_companies.push(s);
                }
            }

            if !quick_companies.is_empty() {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Compañías seguidas:")
                            .size(12.0)
                            .color(pal.muted),
                    );
                    let all_selected = self.active_company.trim().is_empty();
                    if ui
                        .selectable_label(all_selected, "Todas")
                        .on_hover_text("Ver noticias de todo el mercado sin fijar una sola compañía")
                        .clicked()
                        && !all_selected
                    {
                        action = Some(self.set_company_and_trigger(String::new()));
                    }
                    for sym in &quick_companies {
                        let is_sel = self.active_company.eq_ignore_ascii_case(sym);
                        if ui
                            .selectable_label(is_sel, sym)
                            .on_hover_text(format!("Filtrar noticias de {sym}"))
                            .clicked()
                        {
                            if is_sel {
                                action = Some(self.set_company_and_trigger(String::new()));
                            } else {
                                action = Some(self.set_company_and_trigger(sym.clone()));
                            }
                        }
                    }
                });
            }
        });

        if let Some(chosen) = self.company_suggestions_popup(ui, pal, edit_rect, assets) {
            action = Some(self.set_company_and_trigger(chosen));
        } else if apply_company {
            let next = self.company_input.trim().to_string();
            action = Some(self.set_company_and_trigger(next));
        }

        action
    }

    fn company_suggestions_popup(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        edit_rect: egui::Rect,
        assets: Option<&[AssetInfo]>,
    ) -> Option<String> {
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let over_popup = match (pointer, self.suggestions_rect) {
            (Some(p), Some(r)) => r.contains(p),
            _ => false,
        };
        let edit_focused = self
            .company_edit_id
            .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
        if !(edit_focused || over_popup) {
            self.suggestions_rect = None;
            return None;
        }

        let query = self.company_input.trim().to_ascii_uppercase();
        let matches: Vec<AssetInfo> = assets
            .map(|list| {
                search_assets(list, &query, MAX_SUGGESTIONS)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escape && let Some(id) = self.company_edit_id {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if escape || query.is_empty() || matches.is_empty() || edit_rect == egui::Rect::NOTHING {
            self.suggestions_rect = None;
            return None;
        }

        let ctx = ui.ctx().clone();
        let pos = edit_rect.left_bottom() + egui::vec2(0.0, 4.0);
        let mut chosen: Option<String> = None;
        let area = egui::Area::new(egui::Id::new("news_company_suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.panel)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_min_width(edit_rect.width().max(310.0));
                        ui.set_max_width(430.0);
                        for asset in &matches {
                            let label = if asset.name.is_empty() {
                                asset.symbol.clone()
                            } else {
                                format!("{}  ·  {}", asset.symbol, short_name(&asset.name, 38))
                            };
                            if ui
                                .add_sized(
                                    [ui.available_width(), 22.0],
                                    egui::Button::new(label).frame(false),
                                )
                                .clicked()
                            {
                                chosen = Some(asset.symbol.clone());
                                if let Some(id) = self.company_edit_id {
                                    ui.memory_mut(|m| m.surrender_focus(id));
                                }
                            }
                        }
                        ui.min_rect()
                    })
                    .inner
            });
        self.suggestions_rect = if chosen.is_some() {
            None
        } else {
            Some(area.inner)
        };
        chosen
    }

    fn articles_list_ui(&mut self, ui: &mut Ui, pal: &Palette) -> Option<NewsAction> {
        let mut action: Option<NewsAction> = None;
        let mut filter_by_company: Option<String> = None;
        let visible: Vec<NewsArticle> =
            filter_articles(&self.articles, &self.active_company, &self.headline_filter)
                .into_iter()
                .cloned()
                .collect();

        // Resumen del filtro activo
        ui.horizontal_wrapped(|ui| {
            let scope = if self.active_company.trim().is_empty() {
                format!("Mercado: {}", self.market.label())
            } else {
                format!(
                    "Mercado: {}  ·  Compañía: {}",
                    self.market.label(),
                    self.active_company.to_ascii_uppercase()
                )
            };
            ui.label(RichText::new(scope).strong().size(14.0).color(pal.heading));
            ui.label(
                RichText::new(format!("({} noticias)", visible.len()))
                    .size(13.0)
                    .color(pal.muted),
            );
        });
        ui.add_space(8.0);

        if visible.is_empty() {
            card_frame(pal).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    if self.loading {
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Descargando titulares desde Yahoo Finance…")
                                .size(14.5)
                                .color(pal.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                "No se encontraron noticias para los filtros seleccionados. Prueba con otro mercado, borra el filtro de titulares o pulsa «Actualizar noticias».",
                            )
                            .size(14.0)
                            .color(pal.muted),
                        );
                    }
                });
                ui.add_space(14.0);
            });
            return None;
        }

        let two_cols = ui.available_width() >= 1340.0;
        if two_cols {
            for pair in visible.chunks(2) {
                if pair.len() == 2 {
                    ui.columns(2, |cols| {
                        render_article_card(
                            &mut cols[0],
                            pal,
                            &pair[0],
                            &mut action,
                            &mut filter_by_company,
                        );
                        render_article_card(
                            &mut cols[1],
                            pal,
                            &pair[1],
                            &mut action,
                            &mut filter_by_company,
                        );
                    });
                } else {
                    render_article_card(
                        ui,
                        pal,
                        &pair[0],
                        &mut action,
                        &mut filter_by_company,
                    );
                }
                ui.add_space(10.0);
            }
        } else {
            for article in &visible {
                render_article_card(ui, pal, article, &mut action, &mut filter_by_company);
                ui.add_space(10.0);
            }
        }

        if let Some(comp) = filter_by_company {
            action = Some(self.set_company_and_trigger(comp));
        }
        action
    }
}

fn render_article_card(
    ui: &mut Ui,
    pal: &Palette,
    article: &NewsArticle,
    action: &mut Option<NewsAction>,
    filter_by_company: &mut Option<String>,
) {
    card_frame(pal).show(ui, |ui| {
        ui.set_min_width(ui.available_width());

        // Fila superior: fuente / medio + antigüedad + botón abrir enlace
        ui.horizontal_wrapped(|ui| {
            let source = if article.publisher.is_empty() {
                "Yahoo Finance"
            } else {
                article.publisher.as_str()
            };
            egui::Frame::NONE
                .fill(pal.faint_bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(4)
                .inner_margin(egui::Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    ui.label(RichText::new(source).strong().size(11.5).color(pal.bull));
                });

            if let Some(ts) = article.published_at {
                let (rel, full) = format_article_time(ts);
                ui.label(RichText::new(rel).size(12.0).color(pal.muted))
                    .on_hover_text(full);
            }

            if !article.link.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .small_button("Leer en Yahoo ↗")
                        .on_hover_text(&article.link)
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(&article.link));
                    }
                });
            }
        });

        ui.add_space(5.0);

        // Titular clicable
        let title_resp = ui.add(
            egui::Label::new(
                RichText::new(&article.title)
                    .strong()
                    .size(15.5)
                    .color(pal.heading),
            )
            .sense(egui::Sense::click()),
        );
        if !article.link.is_empty() {
            if title_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if title_resp
                .on_hover_text("Clic para abrir el artículo completo en el navegador")
                .clicked()
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(&article.link));
            }
        }

        // Tickers / compañías afectadas
        if !article.related_tickers.is_empty() {
            ui.add_space(7.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Afecta a:").size(11.5).color(pal.muted));
                for ticker in article.related_tickers.iter().take(8) {
                    let is_alpaca_stock = is_chartable_us_ticker(ticker);
                    let tip = if is_alpaca_stock {
                        format!(
                            "Clic izquierdo: filtrar noticias de {ticker}\nClic derecho: abrir gráfica de {ticker} en «Mercados»"
                        )
                    } else {
                        format!("Filtrar noticias relacionadas con {ticker}")
                    };
                    let btn = ui
                        .add(egui::Button::new(
                            RichText::new(ticker)
                                .monospace()
                                .size(11.5)
                                .color(Color32::from_rgb(0x90, 0xca, 0xf9).lerp_to_gamma(pal.heading, 0.35)),
                        ))
                        .on_hover_text(tip);
                    if btn.clicked() {
                        *filter_by_company = Some(ticker.clone());
                    } else if is_alpaca_stock && btn.secondary_clicked() {
                        *action = Some(NewsAction::OpenInMarkets(ticker.clone()));
                    }

                    if is_alpaca_stock
                        && ui
                            .small_button("📈")
                            .on_hover_text(format!("Abrir {ticker} en la pestaña Mercados"))
                            .clicked()
                    {
                        *action = Some(NewsAction::OpenInMarkets(ticker.clone()));
                    }
                }
            });
        }
    });
}

/// Determina si un ticker de Yahoo Finance corresponde a un símbolo bursátil válido en Alpaca
/// (descarta índices `^GSPC`, cruces FX `EURUSD=X`, futuros `GC=F` y mercados con sufijo `.MC` fuera de EE. UU.).
fn is_chartable_us_ticker(ticker: &str) -> bool {
    if ticker.starts_with('^') || ticker.contains('=') || ticker.contains("-USD") {
        return false;
    }
    if let Some((_, suffix)) = ticker.split_once('.')
        && suffix.len() >= 2
    {
        // En EE. UU. las clases de acción tienen 1 letra (`BRK.B`); `.MC`, `.DE`, `.L` son bolsas europeas.
        return false;
    }
    clean_symbol(ticker).is_some()
}

/// Devuelve `(texto_relativo, fecha_completa_local)` en español.
pub fn format_article_time(published_utc: DateTime<Utc>) -> (String, String) {
    let local = published_utc.with_timezone(&Local);
    let full = format!(
        "{} {}",
        fmt_date_long(local.date_naive()),
        fmt_hm(local.time())
    );
    let diff = Utc::now().signed_duration_since(published_utc);
    let mins = diff.num_minutes();
    let rel = if mins < 1 {
        "Ahora mismo".to_string()
    } else if mins < 60 {
        format!("Hace {mins} min")
    } else if mins < 24 * 60 {
        let h = mins / 60;
        format!("Hace {h} h")
    } else if mins < 48 * 60 {
        format!("Ayer {}", fmt_hm(local.time()))
    } else {
        full.clone()
    };
    (rel, full)
}

fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(16, 12))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn parses_yahoo_news_json_with_epoch_and_iso_timestamps() {
        let raw = r#"{
            "news": [
                {
                    "uuid": "id-1",
                    "title": "Apple launches new AI chip",
                    "publisher": "Reuters",
                    "link": "https://finance.yahoo.com/news/apple-chip",
                    "providerPublishTime": 1735000000,
                    "relatedTickers": ["aapl", "nvda"]
                },
                {
                    "uuid": "id-2",
                    "title": "ECB holds rates steady",
                    "publisher": "Bloomberg",
                    "link": "https://finance.yahoo.com/news/ecb-rates",
                    "providerPublishTime": "2026-12-23T12:30:00Z",
                    "relatedTickers": ["EURUSD=X"]
                }
            ]
        }"#;
        let parsed: YahooSearchResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.news.len(), 2);
        assert_eq!(parsed.news[0].title, "Apple launches new AI chip");
        assert!(parsed.news[0].published_at.is_some());
        assert!(parsed.news[1].published_at.is_some());

        let merged = merge_and_dedup_articles([parsed.news.clone(), parsed.news]);
        // Duplicados eliminados y ordenados del más reciente (2026) al más antiguo (2024).
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].uuid, "id-2");
        assert_eq!(merged[1].related_tickers, vec!["AAPL", "NVDA"]);
    }

    #[test]
    fn build_queries_combines_market_and_company_filters() {
        // Solo mercado España
        let ibex = build_yahoo_queries(NewsMarket::SpainIbex, "", &[], &[]);
        assert!(ibex.iter().any(|q| q == "^IBEX"));

        // Mi cartera usa los símbolos de la cartera
        let port = build_yahoo_queries(
            NewsMarket::MyPortfolio,
            "",
            &["MSFT".into(), "NVDA".into()],
            &["AAPL".into()],
        );
        assert_eq!(port, vec!["MSFT".to_string(), "NVDA".to_string()]);

        // Compañía + mercado específico genera consulta directa y consulta contextualizada
        let combo = build_yahoo_queries(NewsMarket::UsTech, "NVDA", &[], &[]);
        assert_eq!(combo.len(), 2);
        assert_eq!(combo[0], "NVDA");
        assert!(combo[1].contains("NVDA") && combo[1].contains("NASDAQ"));
    }

    #[test]
    fn chartable_ticker_detection_filters_indices_fx_and_foreign_exchanges() {
        assert!(is_chartable_us_ticker("AAPL"));
        assert!(is_chartable_us_ticker("BRK.B"));
        assert!(!is_chartable_us_ticker("^GSPC"));
        assert!(!is_chartable_us_ticker("EURUSD=X"));
        assert!(!is_chartable_us_ticker("BTC-USD"));
        assert!(!is_chartable_us_ticker("SAN.MC"));
    }

    #[test]
    fn yahoo_client_falls_back_from_first_host_to_second_host() {
        let listener1 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr1 = listener1.local_addr().unwrap();
        thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut s, _)) = listener1.accept() {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut line = String::new();
                    while r.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                        line.clear();
                    }
                    let _ = s.write_all(
                        b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            }
        });

        let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (mut s, _) = listener2.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut req = String::new();
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                req.push_str(&line);
            }
            let _ = tx.send(req);
            let body = r#"{"news":[{"uuid":"u1","title":"Test Headline","publisher":"Yahoo","link":"https://finance.yahoo.com/1","providerPublishTime":1735000000,"relatedTickers":["AAPL"]}]}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(body.as_bytes());
        });

        let client = YahooNewsClient::with_urls(vec![
            format!("http://{addr1}/v1/finance/search"),
            format!("http://{addr2}/v1/finance/search"),
        ])
        .unwrap()
        .with_retry_base(Duration::from_millis(1));

        let items = client.fetch_query_news("AAPL", 5).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Test Headline");
        let received = rx.recv().unwrap().to_ascii_lowercase();
        assert!(received.contains("q=aapl"));
        assert!(received.contains("newscount=5"));
    }
}

//! Cliente mínimo de la API de datos de mercado de Alpaca (barras históricas).
//!
//! Documentación del endpoint: `GET /v2/stocks/{symbol}/bars`
//! <https://docs.alpaca.markets/reference/stockbarsingle-1>

use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::model::{AssetInfo, Candle, Feed, Timeframe};

/// Máximo de velas por página en la API de barras de acciones.
const PAGE_LIMIT: usize = 1000;
/// Tope de seguridad para no encadenar páginas sin fin.
const MAX_PAGES: usize = 60;
/// Intentos totales ante errores transitorios (429, 5xx o fallos de red).
const MAX_ATTEMPTS: u32 = 3;
/// Espera base entre reintentos; se duplica en cada intento.
const RETRY_BASE_DELAY: Duration = Duration::from_millis(400);
/// Tope de espera cuando el servidor envía `Retry-After`.
const RETRY_AFTER_CAP: Duration = Duration::from_secs(10);

/// URL base de la API de negociación (para la lista de activos).
pub const DEFAULT_TRADING_BASE_URL: &str = "https://paper-api.alpaca.markets";

pub struct AlpacaClient {
    http: Client,
    base_url: String,
    trading_base_url: String,
    key_id: String,
    secret_key: String,
    retry_base: Duration,
}

/// Parámetros de una consulta de velas.
pub struct BarsQuery<'a> {
    pub symbol: &'a str,
    pub timeframe: Timeframe,
    /// Inicio del rango (UTC).
    pub start: DateTime<Utc>,
    /// Final opcional (UTC). Se omite para que Alpaca devuelva hasta el dato
    /// más reciente permitido por la suscripción; se usa para pedir solo un
    /// hueco anterior de la caché.
    pub end: Option<DateTime<Utc>>,
    pub feed: Feed,
    /// `raw`, `split`, `dividend` o `all`.
    pub adjustment: &'a str,
}

#[derive(Debug, Deserialize)]
struct BarsPage {
    #[serde(default)]
    bars: Option<Vec<Candle>>,
    #[serde(default)]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    #[serde(default)]
    message: Option<String>,
}

impl AlpacaClient {
    pub fn new(
        key_id: impl Into<String>,
        secret_key: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("alpaca-chart/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("no se pudo inicializar el cliente HTTP")?;

        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            trading_base_url: DEFAULT_TRADING_BASE_URL.to_string(),
            key_id: key_id.into(),
            secret_key: secret_key.into(),
            retry_base: RETRY_BASE_DELAY,
        })
    }

    /// Cambia la URL base de la API de negociación (lista de activos, etc.).
    pub fn with_trading_base_url(mut self, url: impl Into<String>) -> Self {
        let url = url.into();
        let url = url.trim().trim_end_matches('/');
        if !url.is_empty() {
            self.trading_base_url = url.to_string();
        }
        self
    }

    #[cfg(test)]
    fn with_retry_base(mut self, delay: Duration) -> Self {
        self.retry_base = delay;
        self
    }

    /// Descarga todas las velas del símbolo indicado, siguiendo la paginación.
    pub fn fetch_bars(&self, query: &BarsQuery<'_>) -> Result<Vec<Candle>> {
        let symbol = query.symbol.trim().to_ascii_uppercase();
        validate_symbol(&symbol)?;

        let url = format!("{}/v2/stocks/{symbol}/bars", self.base_url);
        let start = query.start.to_rfc3339_opts(SecondsFormat::Secs, true);

        let mut all: Vec<Candle> = Vec::new();
        let mut page_token: Option<String> = None;
        let mut pages = 0usize;

        loop {
            pages += 1;
            let mut params: Vec<(&str, String)> = vec![
                ("timeframe", query.timeframe.api_value().to_string()),
                ("start", start.clone()),
                ("limit", PAGE_LIMIT.to_string()),
                ("adjustment", query.adjustment.to_string()),
                ("sort", "asc".to_string()),
            ];
            if let Some(end) = query.end {
                params.push(("end", end.to_rfc3339_opts(SecondsFormat::Secs, true)));
            }
            if let Some(feed) = query.feed.api_value() {
                params.push(("feed", feed.to_string()));
            }
            if let Some(token) = &page_token {
                params.push(("page_token", token.clone()));
            }

            let page = self.get_page(&url, &params, &symbol)?;
            let candles = page.bars.unwrap_or_default();
            let received = candles.len();
            all.extend(candles);

            let next = page.next_page_token.filter(|t| !t.is_empty());
            match next {
                Some(token) if received > 0 => {
                    if pages >= MAX_PAGES {
                        bail!(
                            "La consulta devuelve demasiadas velas (más de {}). Reduce el rango o usa una temporalidad mayor.",
                            MAX_PAGES * PAGE_LIMIT
                        );
                    }
                    page_token = Some(token);
                }
                _ => break,
            }
        }

        Ok(all)
    }

    /// Descarga la lista de activos negociables (para el autocompletado del
    /// buscador de símbolos). Se consulta a la API de negociación.
    pub fn fetch_assets(&self) -> Result<Vec<AssetInfo>> {
        let url = format!("{}/v2/assets", self.trading_base_url);
        let params = [
            ("status", "active".to_string()),
            ("asset_class", "us_equity".to_string()),
        ];
        let mut assets: Vec<AssetInfo> = self.get_json(&url, &params, "la lista de activos")?;
        assets.sort_by(|a, b| a.symbol.cmp(&b.symbol));
        assets.dedup_by(|a, b| a.symbol == b.symbol);
        Ok(assets)
    }

    fn get_page(&self, url: &str, params: &[(&str, String)], symbol: &str) -> Result<BarsPage> {
        self.get_json(url, params, symbol)
    }

    /// GET con reintentos: ante 429, 5xx o fallos de red se vuelve a intentar
    /// con espera exponencial (o `Retry-After` si el servidor lo indica).
    fn get_json<T: DeserializeOwned>(
        &self,
        url: &str,
        params: &[(&str, String)],
        subject: &str,
    ) -> Result<T> {
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let response = self
                .http
                .get(url)
                .header("APCA-API-KEY-ID", &self.key_id)
                .header("APCA-API-SECRET-KEY", &self.secret_key)
                .header("Accept", "application/json")
                .query(params)
                .send();

            match response {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return resp
                            .json::<T>()
                            .context("La respuesta de Alpaca no tiene el formato esperado");
                    }
                    let retry_after = retry_after(&resp);
                    let body = resp.text().unwrap_or_default();
                    let transient = is_transient(status);
                    if transient && attempt < MAX_ATTEMPTS {
                        thread::sleep(self.retry_delay(attempt, retry_after));
                        continue;
                    }
                    let mut message = describe_http_error(status, &body, subject);
                    if transient {
                        message.push_str(&format!(
                            " Se reintentó automáticamente {attempt} veces sin éxito."
                        ));
                    }
                    bail!("{message}");
                }
                Err(e) => {
                    let transient = !e.is_builder();
                    if transient && attempt < MAX_ATTEMPTS {
                        thread::sleep(self.retry_delay(attempt, None));
                        continue;
                    }
                    return Err(network_error(&e, &self.base_url));
                }
            }
        }
    }

    fn retry_delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        if let Some(server_wait) = retry_after {
            // Un `Retry-After: 0` no debe provocar un bucle sin pausa.
            return server_wait
                .max(Duration::from_millis(150))
                .min(RETRY_AFTER_CAP);
        }
        let factor = 1u32 << (attempt.saturating_sub(1).min(4));
        (self.retry_base * factor).min(RETRY_AFTER_CAP)
    }
}

fn network_error(e: &reqwest::Error, base_url: &str) -> anyhow::Error {
    if e.is_timeout() {
        anyhow!("Alpaca tardó demasiado en responder. Inténtalo de nuevo en unos segundos.")
    } else if e.is_connect() {
        anyhow!(
            "No se pudo conectar con Alpaca ({base_url}). Comprueba tu conexión a internet.\n\nDetalle: {e}"
        )
    } else {
        anyhow!("Error de red al consultar Alpaca: {e}")
    }
}

/// Errores que merece la pena reintentar (límite de peticiones y fallos del servidor).
fn is_transient(status: StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504)
}

/// Interpreta la cabecera `Retry-After` cuando viene en segundos.
fn retry_after(resp: &Response) -> Option<Duration> {
    let value = resp.headers().get("retry-after")?.to_str().ok()?;
    let secs: f64 = value.trim().parse().ok()?;
    if secs.is_finite() && secs >= 0.0 {
        Some(Duration::from_secs_f64(secs))
    } else {
        None
    }
}

fn validate_symbol(symbol: &str) -> Result<()> {
    let valid = !symbol.is_empty()
        && symbol.len() <= 15
        && symbol
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !valid {
        bail!(
            "Símbolo no válido: «{symbol}». Escribe un ticker de acción como AAPL, MSFT o BRK.B."
        );
    }
    Ok(())
}

/// Convierte una respuesta de error HTTP de Alpaca en un mensaje claro.
pub fn describe_http_error(status: StatusCode, body: &str, symbol: &str) -> String {
    let api_msg = serde_json::from_str::<ApiErrorBody>(body)
        .ok()
        .and_then(|e| e.message)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let detail = api_msg.unwrap_or_else(|| {
        let text = body.trim();
        if text.is_empty() {
            "sin detalles".to_string()
        } else {
            text.chars().take(300).collect()
        }
    });

    match status.as_u16() {
        401 => format!(
            "Alpaca rechazó las credenciales (HTTP 401): {detail}. Revisa ALPACA_API_KEY_ID y ALPACA_API_SECRET_KEY en tu archivo .env."
        ),
        403 => format!(
            "Acceso denegado por Alpaca (HTTP 403): {detail}. Comprueba que tu suscripción de datos incluya el feed seleccionado (prueba con «Auto» o «IEX»)."
        ),
        404 => format!(
            "Alpaca no encontró datos para «{symbol}» (HTTP 404): {detail}. Verifica que el ticker exista."
        ),
        422 => format!("Alpaca rechazó la petición (HTTP 422): {detail}"),
        429 => format!(
            "Se alcanzó el límite de peticiones de Alpaca (HTTP 429): {detail}. Espera unos segundos y pulsa «Actualizar»."
        ),
        code => format!("Error de Alpaca (HTTP {code}): {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, Receiver};
    use std::thread;

    /// Servidor HTTP de juguete: responde en orden con las respuestas indicadas y
    /// envía por el canal cada petición recibida (línea de petición + cabeceras).
    fn mock_server(responses: Vec<(u16, &'static str)>) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        request.push_str(&line);
                        break;
                    }
                    request.push_str(&line);
                }
                let _ = tx.send(request);
                let reason = if status == 200 { "OK" } else { "Error" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), rx)
    }

    fn test_query<'a>(symbol: &'a str, feed: Feed) -> BarsQuery<'a> {
        BarsQuery {
            symbol,
            timeframe: Timeframe::Day1,
            start: "2025-01-01T00:00:00Z".parse().unwrap(),
            end: None,
            feed,
            adjustment: "split",
        }
    }

    #[test]
    fn fetch_bars_paginates_and_sends_expected_params() {
        let page1 = r#"{"bars":[{"t":"2025-01-02T05:00:00Z","o":10.0,"h":11.0,"l":9.5,"c":10.5,"v":1000,"n":10,"vw":10.2}],"symbol":"AAPL","next_page_token":"tok-2"}"#;
        let page2 = r#"{"bars":[{"t":"2025-01-03T05:00:00Z","o":10.5,"h":12.0,"l":10.0,"c":11.5,"v":2000}],"symbol":"AAPL","next_page_token":null}"#;
        let (base_url, requests) = mock_server(vec![(200, page1), (200, page2)]);
        let client = AlpacaClient::new("KEYID", "SECRET", base_url).unwrap();

        let candles = client.fetch_bars(&test_query("aapl", Feed::Auto)).unwrap();
        assert_eq!(candles.len(), 2);
        assert_eq!(candles[0].c, 10.5);
        assert_eq!(candles[0].n, Some(10));
        assert_eq!(candles[1].v, 2000.0);
        assert!(candles[1].vw.is_none());

        let first = requests.recv().unwrap().to_ascii_lowercase();
        let second = requests.recv().unwrap().to_ascii_lowercase();
        assert!(first.starts_with("get /v2/stocks/aapl/bars?"));
        assert!(first.contains("apca-api-key-id: keyid\r\n"));
        assert!(first.contains("apca-api-secret-key: secret\r\n"));
        assert!(first.contains("timeframe=1day"));
        assert!(first.contains("start=2025-01-01t00%3a00%3a00z"));
        assert!(first.contains("limit=1000"));
        assert!(first.contains("adjustment=split"));
        assert!(first.contains("sort=asc"));
        assert!(!first.contains("feed="));
        assert!(!first.contains("page_token="));

        assert!(second.contains("page_token=tok-2"));
        assert!(second.contains("timeframe=1day"));
        assert!(!second.contains("feed="));
    }

    #[test]
    fn fetch_bars_sends_explicit_feed_and_handles_null_bars() {
        let body = r#"{"bars":null,"symbol":"NOPE","next_page_token":null}"#;
        let (base_url, requests) = mock_server(vec![(200, body)]);
        let client = AlpacaClient::new("k", "s", base_url).unwrap();

        let candles = client.fetch_bars(&test_query("NOPE", Feed::Sip)).unwrap();
        assert!(candles.is_empty());
        let request = requests.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("feed=sip"));
    }

    #[test]
    fn fetch_bars_sends_end_when_an_older_gap_is_requested() {
        let body = r#"{"bars":[],"symbol":"AAPL","next_page_token":null}"#;
        let (base_url, requests) = mock_server(vec![(200, body)]);
        let client = AlpacaClient::new("k", "s", base_url).unwrap();
        let mut query = test_query("AAPL", Feed::Auto);
        query.end = Some("2025-01-15T00:00:00Z".parse().unwrap());

        assert!(client.fetch_bars(&query).unwrap().is_empty());
        let request = requests.recv().unwrap().to_ascii_lowercase();
        assert!(request.contains("start=2025-01-01t00%3a00%3a00z"));
        assert!(request.contains("end=2025-01-15t00%3a00%3a00z"));
    }

    #[test]
    fn invalid_symbol_is_rejected_before_any_request() {
        let client = AlpacaClient::new("k", "s", "http://127.0.0.1:1").unwrap();
        let err = client
            .fetch_bars(&test_query("AA PL", Feed::Auto))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Símbolo no válido"));
        let err = client
            .fetch_bars(&test_query("  ", Feed::Auto))
            .unwrap_err()
            .to_string();
        assert!(err.contains("Símbolo no válido"));
    }

    #[test]
    fn api_errors_are_turned_into_friendly_messages() {
        let body = r#"{"code":40110000,"message":"invalid key ID"}"#;
        let (base_url, _requests) = mock_server(vec![(401, body)]);
        let client = AlpacaClient::new("bad", "bad", base_url).unwrap();
        let err = client
            .fetch_bars(&test_query("AAPL", Feed::Auto))
            .unwrap_err()
            .to_string();
        assert!(err.contains("401"));
        assert!(err.contains("invalid key ID"));
        assert!(err.contains("ALPACA_API_KEY_ID"));

        let body = r#"{"message":"subscription does not permit querying recent SIP data"}"#;
        let (base_url, _requests) = mock_server(vec![(403, body)]);
        let client = AlpacaClient::new("k", "s", base_url).unwrap();
        let err = client
            .fetch_bars(&test_query("AAPL", Feed::Sip))
            .unwrap_err()
            .to_string();
        assert!(err.contains("403"));
        assert!(err.contains("subscription does not permit"));
    }

    /// Servidor como `mock_server`, pero con una cabecera extra por respuesta.
    fn mock_server_with_headers(
        responses: Vec<(u16, &'static str, &'static str)>,
    ) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for (status, extra_headers, body) in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        request.push_str(&line);
                        break;
                    }
                    request.push_str(&line);
                }
                let _ = tx.send(request);
                let reason = if status == 200 { "OK" } else { "Error" };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), rx)
    }

    #[test]
    fn retries_after_rate_limit_and_honours_retry_after() {
        let ok = r#"{"bars":[{"t":"2025-01-02T05:00:00Z","o":10.0,"h":11.0,"l":9.0,"c":10.5,"v":1000}],"next_page_token":null}"#;
        let limited = r#"{"message":"rate limit exceeded"}"#;
        let (base_url, requests) =
            mock_server_with_headers(vec![(429, "Retry-After: 0\r\n", limited), (200, "", ok)]);
        let client = AlpacaClient::new("k", "s", base_url)
            .unwrap()
            .with_retry_base(Duration::from_millis(1));

        let started = std::time::Instant::now();
        let candles = client.fetch_bars(&test_query("AAPL", Feed::Auto)).unwrap();
        assert_eq!(candles.len(), 1);
        // Retry-After: 0 se eleva a una espera mínima de 150 ms para no girar en vacío.
        assert!(started.elapsed() >= Duration::from_millis(140));
        let first = requests.recv().unwrap();
        let second = requests.recv().unwrap();
        assert!(first.starts_with("GET /v2/stocks/AAPL/bars?"));
        assert!(second.starts_with("GET /v2/stocks/AAPL/bars?"));
    }

    #[test]
    fn gives_up_after_three_transient_failures() {
        let err_body = r#"{"message":"upstream unavailable"}"#;
        let (base_url, requests) = mock_server_with_headers(vec![
            (503, "", err_body),
            (503, "", err_body),
            (503, "", err_body),
        ]);
        let client = AlpacaClient::new("k", "s", base_url)
            .unwrap()
            .with_retry_base(Duration::from_millis(1));
        let err = client
            .fetch_bars(&test_query("AAPL", Feed::Auto))
            .unwrap_err()
            .to_string();
        assert!(err.contains("503"));
        assert!(err.contains("3 veces"));
        assert_eq!(requests.try_iter().count(), 3);
    }

    #[test]
    fn permanent_errors_are_not_retried() {
        let body = r#"{"message":"invalid key ID"}"#;
        let (base_url, requests) = mock_server_with_headers(vec![(401, "", body)]);
        let client = AlpacaClient::new("bad", "bad", base_url)
            .unwrap()
            .with_retry_base(Duration::from_millis(1));
        let err = client
            .fetch_bars(&test_query("AAPL", Feed::Auto))
            .unwrap_err()
            .to_string();
        assert!(err.contains("401"));
        assert!(!err.contains("reintentó"));
        // El segundo intento bloquearía esperando una respuesta que no llega;
        // basta con comprobar que la primera petición se recibió.
        assert!(requests.try_recv().is_ok());
    }

    #[test]
    fn fetch_assets_uses_trading_api_and_parses_symbols() {
        let body = r#"[
            {"id":"x","class":"us_equity","exchange":"NASDAQ","symbol":"MSFT","name":"Microsoft Corporation","status":"active","tradable":true},
            {"id":"y","class":"us_equity","exchange":"NYSE","symbol":"AAPL","name":"Apple Inc.","status":"active","tradable":true}
        ]"#;
        let (base_url, requests) = mock_server_with_headers(vec![(200, "", body)]);
        let client = AlpacaClient::new("KEYID", "SECRET", "http://127.0.0.1:1")
            .unwrap()
            .with_trading_base_url(format!("{base_url}/"));

        let assets = client.fetch_assets().unwrap();
        assert_eq!(assets.len(), 2);
        // Ordenados por símbolo.
        assert_eq!(assets[0].symbol, "AAPL");
        assert_eq!(assets[0].name, "Apple Inc.");
        assert_eq!(assets[1].symbol, "MSFT");

        let request = requests.recv().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("get /v2/assets?"));
        assert!(request.contains("status=active"));
        assert!(request.contains("asset_class=us_equity"));
        assert!(request.contains("apca-api-key-id: keyid\r\n"));
        assert!(request.contains("apca-api-secret-key: secret\r\n"));
    }
}

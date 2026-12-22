//! Streaming en vivo: WebSocket de Alpaca (`wss://stream.data.alpaca.markets/v2/{feed}`).
//!
//! Se suscribe a las operaciones (`trades`) del símbolo mostrado y las aplica a
//! la última vela: actualiza cierre, máximo, mínimo y volumen, o crea una vela
//! nueva cuando la operación cae en un periodo posterior.

use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::Deserialize;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket, connect};

use crate::model::{Candle, Timeframe};

/// Tiempo máximo de bloqueo en `read` para poder atender la señal de parada.
const READ_TIMEOUT: Duration = Duration::from_millis(300);
/// Espera entre reconexiones cuando se cae la conexión.
const RECONNECT_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamStatus {
    /// Sin streaming activo.
    Idle,
    /// Abriendo la conexión o autenticándose.
    Connecting,
    /// Conectado y suscrito; llegan operaciones.
    Connected,
    /// Se perdió la conexión; el hilo reintenta automáticamente.
    Disconnected(String),
    /// Error del que no se reintenta (por ejemplo credenciales rechazadas).
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Trade {
    pub symbol: String,
    pub price: f64,
    pub size: f64,
    pub t: DateTime<Utc>,
}

#[derive(Debug)]
pub enum StreamEvent {
    Status(StreamStatus),
    Trade(Trade),
}

/// Control para detener el hilo del stream. Al soltarlo, se detiene solo.
pub struct StreamHandle {
    stop: Arc<AtomicBool>,
}

impl StreamHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Arranca el hilo del stream. Los eventos llegan por `tx`.
///
/// `url` es la URL base del WebSocket **sin** el feed (p. ej.
/// `wss://stream.data.alpaca.markets/v2`); se le añade `/{feed}`.
pub fn spawn(
    url: &str,
    feed: &str,
    key: String,
    secret: String,
    symbol: String,
    tx: Sender<StreamEvent>,
) -> StreamHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let endpoint = format!("{}/{}", url.trim_end_matches('/'), feed);
    let symbol = symbol.trim().to_ascii_uppercase();
    thread::spawn(move || run(&endpoint, key, secret, &symbol, &tx, &stop_bg));
    StreamHandle { stop }
}

enum Outcome {
    Stopped,
    Retry(String),
    Fatal(String),
}

fn run(
    endpoint: &str,
    key: String,
    secret: String,
    symbol: &str,
    tx: &Sender<StreamEvent>,
    stop: &AtomicBool,
) {
    while !stop.load(Ordering::Relaxed) {
        let _ = tx.send(StreamEvent::Status(StreamStatus::Connecting));
        match connect_and_stream(endpoint, &key, &secret, symbol, tx, stop) {
            Outcome::Stopped => return,
            Outcome::Fatal(msg) => {
                let _ = tx.send(StreamEvent::Status(StreamStatus::Failed(msg)));
                return;
            }
            Outcome::Retry(msg) => {
                let _ = tx.send(StreamEvent::Status(StreamStatus::Disconnected(msg)));
                sleep_interruptible(RECONNECT_DELAY, stop);
            }
        }
    }
}

fn sleep_interruptible(total: Duration, stop: &AtomicBool) {
    let step = Duration::from_millis(100);
    let mut slept = Duration::ZERO;
    while slept < total && !stop.load(Ordering::Relaxed) {
        thread::sleep(step);
        slept += step;
    }
}

fn connect_and_stream(
    endpoint: &str,
    key: &str,
    secret: &str,
    symbol: &str,
    tx: &Sender<StreamEvent>,
    stop: &AtomicBool,
) -> Outcome {
    let (mut ws, _) = match connect(endpoint) {
        Ok(pair) => pair,
        Err(e) => return Outcome::Retry(format!("no se pudo conectar al streaming ({e})")),
    };
    set_read_timeout(&mut ws, Some(READ_TIMEOUT));

    let auth = serde_json::json!({ "action": "auth", "key": key, "secret": secret });
    if let Err(e) = ws.send(Message::text(auth.to_string())) {
        return Outcome::Retry(format!("no se pudo autenticar el streaming ({e})"));
    }

    let mut subscribed = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = ws.close(None);
            return Outcome::Stopped;
        }
        let message = match ws.read() {
            Ok(m) => m,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => return Outcome::Retry(format!("conexión en vivo interrumpida ({e})")),
        };

        match message {
            Message::Text(text) => {
                for event in parse_messages(text.as_str()) {
                    match event {
                        ParsedEvent::Success(msg) => {
                            if msg == "authenticated" && !subscribed {
                                let sub = serde_json::json!({
                                    "action": "subscribe",
                                    "trades": [symbol],
                                });
                                if let Err(e) = ws.send(Message::text(sub.to_string())) {
                                    return Outcome::Retry(format!(
                                        "no se pudo suscribir al streaming ({e})"
                                    ));
                                }
                                subscribed = true;
                            } else if msg.starts_with("subscribed") {
                                let _ = tx.send(StreamEvent::Status(StreamStatus::Connected));
                            }
                        }
                        ParsedEvent::Error { code, msg } => {
                            let auth_error = !subscribed
                                || matches!(code, Some(401..=403))
                                || msg.to_ascii_lowercase().contains("auth");
                            if auth_error {
                                return Outcome::Fatal(format!(
                                    "Alpaca rechazó el streaming: {msg}. Revisa tus credenciales y el feed."
                                ));
                            }
                            return Outcome::Retry(format!("Alpaca cerró el streaming: {msg}"));
                        }
                        ParsedEvent::Trade(trade) => {
                            let _ = tx.send(StreamEvent::Trade(trade));
                        }
                        ParsedEvent::Ignore => {}
                    }
                }
            }
            Message::Ping(payload) => {
                let _ = ws.send(Message::Pong(payload));
            }
            Message::Close(frame) => {
                let detail = frame
                    .map(|f| format!("código {}: {}", f.code, f.reason))
                    .unwrap_or_else(|| "sin motivo".to_string());
                return Outcome::Retry(format!("Alpaca cerró la conexión ({detail})"));
            }
            _ => {}
        }
    }
}

fn set_read_timeout(ws: &mut WebSocket<MaybeTlsStream<TcpStream>>, timeout: Option<Duration>) {
    match ws.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(timeout);
        }
        MaybeTlsStream::NativeTls(s) => {
            let _ = s.get_mut().set_read_timeout(timeout);
        }
        _ => {}
    }
}

// ------------------------------------------------------------ interpretación ----

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedEvent {
    Success(String),
    Error { code: Option<u32>, msg: String },
    Trade(Trade),
    Ignore,
}

#[derive(Deserialize)]
struct RawMessage {
    #[serde(rename = "T")]
    kind: String,
    #[serde(default)]
    msg: Option<String>,
    #[serde(default)]
    code: Option<u32>,
    /// Símbolo (operaciones).
    #[serde(rename = "S", default)]
    symbol: Option<String>,
    /// Precio de la operación.
    #[serde(default)]
    p: Option<f64>,
    /// Tamaño de la operación.
    #[serde(rename = "s", default)]
    size: Option<f64>,
    /// Instante de la operación.
    #[serde(default)]
    t: Option<String>,
}

/// Interpreta un mensaje de texto del WebSocket de Alpaca (un array JSON).
pub fn parse_messages(raw: &str) -> Vec<ParsedEvent> {
    let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(raw) else {
        return Vec::new();
    };
    values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<RawMessage>(v).ok())
        .map(|m| match m.kind.as_str() {
            "success" => ParsedEvent::Success(m.msg.unwrap_or_default()),
            "error" => ParsedEvent::Error {
                code: m.code,
                msg: m.msg.unwrap_or_else(|| "error desconocido".to_string()),
            },
            "t" => {
                let Some(symbol) = m.symbol else {
                    return ParsedEvent::Ignore;
                };
                let (Some(price), Some(size), Some(t)) = (m.p, m.size, m.t) else {
                    return ParsedEvent::Ignore;
                };
                match DateTime::parse_from_rfc3339(&t) {
                    Ok(ts) if price.is_finite() && price > 0.0 => ParsedEvent::Trade(Trade {
                        symbol,
                        price,
                        size: size.max(0.0),
                        t: ts.with_timezone(&Utc),
                    }),
                    _ => ParsedEvent::Ignore,
                }
            }
            _ => ParsedEvent::Ignore,
        })
        .collect()
}

// ------------------------------------------------------- aplicación a velas ----

/// Inicio del periodo de una operación en índices enteros (`floor`). Para las
/// velas diarias/semanales se cuenta desde `last_t`, que es la fecha de sesión
/// que devuelve Alpaca (p. ej. 05:00Z) y no un día natural UTC.
fn period_bucket(t: DateTime<Utc>, timeframe: Timeframe, last_t: DateTime<Utc>) -> DateTime<Utc> {
    if timeframe.is_intraday() {
        let step = timeframe.approx_secs().max(1);
        let ts = t.timestamp();
        let start = ts - ts.rem_euclid(step);
        DateTime::from_timestamp(start, 0).unwrap_or(t)
    } else if timeframe == Timeframe::Day1 {
        let days = (t - last_t).num_days();
        last_t + ChronoDuration::days(days)
    } else {
        // Semanal: periodos de 7 días contados desde la última vela.
        let days = (t - last_t).num_days();
        last_t + ChronoDuration::days(days.div_euclid(7) * 7)
    }
}

/// Aplica una operación a la serie de velas. Devuelve `true` si la serie cambió.
///
/// - Si la operación cae en el mismo periodo que la última vela, actualiza su
///   cierre, máximo, mínimo, volumen, número de operaciones y VWAP.
/// - Si cae en un periodo posterior, añade una vela nueva.
/// - Si pertenece a un periodo anterior (mensaje atrasado), se ignora.
///
/// Para comparar se usa el periodo de la *última vela* y el de la operación, no
/// la hora exacta de la vela: Alpaca puede devolver velas de 1 h que empiezan a
/// las 14:30 (apertura de sesión) en lugar de a las 14:00.
pub fn apply_trade(candles: &mut Vec<Candle>, timeframe: Timeframe, trade: &Trade) -> bool {
    if !trade.price.is_finite() || trade.price <= 0.0 {
        return false;
    }
    let Some(last) = candles.last_mut() else {
        candles.push(new_candle(trade, trade.t));
        return true;
    };
    let last_t = last.t;
    let trade_bucket = period_bucket(trade.t, timeframe, last_t);
    let last_bucket = period_bucket(last_t, timeframe, last_t);
    if trade_bucket < last_bucket {
        return false;
    }
    if trade_bucket > last_bucket {
        candles.push(new_candle(trade, trade_bucket));
        return true;
    }

    // Mismo periodo: la operación actualiza la última vela.
    let last = candles.last_mut().expect("había una última vela");
    let old_volume = last.v.max(0.0);
    let new_volume = old_volume + trade.size.max(0.0);
    if new_volume > 0.0 {
        let old_vw = last.vw.unwrap_or(last.c);
        last.vw = Some((old_vw * old_volume + trade.price * trade.size.max(0.0)) / new_volume);
    }
    last.v = new_volume;
    last.c = trade.price;
    last.h = last.h.max(trade.price);
    last.l = last.l.min(trade.price);
    last.n = Some(last.n.unwrap_or(0).saturating_add(1));
    true
}

fn new_candle(trade: &Trade, t: DateTime<Utc>) -> Candle {
    Candle {
        t,
        o: trade.price,
        h: trade.price,
        l: trade.price,
        c: trade.price,
        v: trade.size.max(0.0),
        n: Some(1),
        vw: Some(trade.price),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn trade(price: f64, size: f64, t: DateTime<Utc>) -> Trade {
        Trade {
            symbol: "AAPL".into(),
            price,
            size,
            t,
        }
    }

    fn base_candles() -> Vec<Candle> {
        vec![Candle {
            t: Utc.with_ymd_and_hms(2025, 3, 3, 14, 30, 0).unwrap(),
            o: 100.0,
            h: 101.0,
            l: 99.0,
            c: 100.5,
            v: 1000.0,
            n: Some(10),
            vw: Some(100.0),
        }]
    }

    #[test]
    fn parses_auth_and_trade_messages() {
        let raw = r#"[
            {"T":"success","msg":"connected"},
            {"T":"success","msg":"authenticated"},
            {"T":"success","msg":"subscribed to trades: [AAPL]"},
            {"T":"t","S":"AAPL","i":123,"x":"V","p":185.25,"s":100,"c":["@"],"z":"C","t":"2025-03-03T14:31:05.123456789Z"},
            {"T":"subscription","trades":["AAPL"]}
        ]"#;
        let events = parse_messages(raw);
        assert_eq!(events.len(), 5);
        assert_eq!(events[0], ParsedEvent::Success("connected".into()));
        assert_eq!(events[1], ParsedEvent::Success("authenticated".into()));
        assert!(matches!(&events[2], ParsedEvent::Success(m) if m.starts_with("subscribed")));
        match &events[3] {
            ParsedEvent::Trade(t) => {
                assert_eq!(t.symbol, "AAPL");
                assert_eq!(t.price, 185.25);
                assert_eq!(t.size, 100.0);
                assert_eq!(
                    t.t.timestamp(),
                    Utc.with_ymd_and_hms(2025, 3, 3, 14, 31, 5)
                        .unwrap()
                        .timestamp()
                );
            }
            other => panic!("se esperaba una operación, llegó {other:?}"),
        }
        assert_eq!(events[4], ParsedEvent::Ignore);
    }

    #[test]
    fn parses_error_messages_and_ignores_garbage() {
        let events = parse_messages(r#"[{"T":"error","code":402,"msg":"auth failed"}]"#);
        assert_eq!(
            events,
            vec![ParsedEvent::Error {
                code: Some(402),
                msg: "auth failed".into()
            }]
        );
        assert!(parse_messages("no es json").is_empty());
        assert!(parse_messages(r#"[{"T":"t","S":"AAPL"}]"#).contains(&ParsedEvent::Ignore));
        assert!(
            parse_messages(r#"[{"T":"t","S":"AAPL","p":1,"s":1,"t":"ayer"}]"#)
                .contains(&ParsedEvent::Ignore)
        );
    }

    #[test]
    fn trade_in_same_minute_updates_the_last_candle() {
        let mut candles = base_candles();
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 30, 45).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Min1,
            &trade(102.0, 250.0, t)
        ));
        assert_eq!(candles.len(), 1);
        let c = &candles[0];
        assert_eq!(c.c, 102.0);
        assert_eq!(c.h, 102.0);
        assert_eq!(c.l, 99.0);
        assert_eq!(c.v, 1250.0);
        assert_eq!(c.n, Some(11));
        // VWAP ponderado: (100*1000 + 102*250) / 1250 = 100.4
        assert!((c.vw.unwrap() - 100.4).abs() < 1e-9);
    }

    #[test]
    fn trade_in_a_later_minute_starts_a_new_candle() {
        let mut candles = base_candles();
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 31, 2).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Min1,
            &trade(103.0, 50.0, t)
        ));
        assert_eq!(candles.len(), 2);
        let n = &candles[1];
        assert_eq!(n.t, Utc.with_ymd_and_hms(2025, 3, 3, 14, 31, 0).unwrap());
        assert_eq!(
            (n.o, n.h, n.l, n.c, n.v),
            (103.0, 103.0, 103.0, 103.0, 50.0)
        );
    }

    #[test]
    fn five_minute_bars_group_trades_into_the_same_bucket() {
        let mut candles = base_candles();
        let last = candles[0].t;
        // 14:34 pertenece al mismo bloque de 5 minutos que empezó a las 14:30.
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 34, 59).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Min5,
            &trade(101.0, 10.0, t)
        ));
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].t, last);
        assert_eq!(candles[0].v, 1010.0);

        // 14:35 abre una vela nueva.
        let t2 = Utc.with_ymd_and_hms(2025, 3, 3, 14, 35, 0).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Min5,
            &trade(101.5, 5.0, t2)
        ));
        assert_eq!(candles.len(), 2);
        assert_eq!(candles[1].t, t2);
    }

    #[test]
    fn hourly_trade_before_the_last_bar_is_not_rewound() {
        let mut candles = base_candles();
        // La última vela es de las 14:30; una operación a las 14:45 debe seguir
        // actualizando esa vela (el bloque horario natural sería las 14:00).
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 45, 0).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Hour1,
            &trade(100.8, 10.0, t)
        ));
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].c, 100.8);
    }

    #[test]
    fn out_of_order_trades_are_ignored() {
        let mut candles = base_candles();
        let old = Utc.with_ymd_and_hms(2025, 3, 3, 14, 29, 59).unwrap();
        assert!(!apply_trade(
            &mut candles,
            Timeframe::Min5,
            &trade(90.0, 10.0, old)
        ));
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].c, 100.5);
        // Precios no válidos tampoco cambian nada.
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 31, 0).unwrap();
        assert!(!apply_trade(
            &mut candles,
            Timeframe::Min1,
            &trade(f64::NAN, 1.0, t)
        ));
        assert!(!apply_trade(
            &mut candles,
            Timeframe::Min1,
            &trade(0.0, 1.0, t)
        ));
    }

    #[test]
    fn daily_trades_update_today_or_open_a_new_session() {
        let mut candles = vec![Candle {
            t: Utc.with_ymd_and_hms(2025, 3, 3, 5, 0, 0).unwrap(),
            o: 100.0,
            h: 101.0,
            l: 99.0,
            c: 100.5,
            v: 1000.0,
            n: None,
            vw: None,
        }];
        // Mismo día de sesión (3 mar, 16:00Z).
        let same_day = Utc.with_ymd_and_hms(2025, 3, 3, 16, 0, 0).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Day1,
            &trade(101.2, 100.0, same_day)
        ));
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].c, 101.2);

        // Día siguiente: nueva vela con la fecha de sesión (4 mar 05:00Z).
        let next_day = Utc.with_ymd_and_hms(2025, 3, 4, 15, 0, 0).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Day1,
            &trade(102.0, 20.0, next_day)
        ));
        assert_eq!(candles.len(), 2);
        assert_eq!(
            candles[1].t,
            Utc.with_ymd_and_hms(2025, 3, 4, 5, 0, 0).unwrap()
        );
        assert_eq!(candles[1].o, 102.0);
    }

    #[test]
    fn first_trade_on_empty_series_creates_a_candle() {
        let mut candles = Vec::new();
        let t = Utc.with_ymd_and_hms(2025, 3, 3, 14, 31, 5).unwrap();
        assert!(apply_trade(
            &mut candles,
            Timeframe::Min1,
            &trade(50.0, 10.0, t)
        ));
        assert_eq!(candles.len(), 1);
        assert_eq!(candles[0].c, 50.0);
    }

    #[test]
    fn stream_authenticates_subscribes_and_delivers_trades() {
        // Servidor WebSocket local que imita el protocolo de Alpaca.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut ws = tungstenite::accept(stream).expect("handshake");
            let auth = ws.read().expect("auth");
            let Message::Text(auth) = auth else {
                panic!("se esperaba texto de autenticación");
            };
            let auth: serde_json::Value = serde_json::from_str(auth.as_str()).unwrap();
            assert_eq!(auth["action"], "auth");
            assert_eq!(auth["key"], "KEY");
            assert_eq!(auth["secret"], "SECRET");

            ws.send(Message::text(
                r#"[{"T":"success","msg":"connected"},{"T":"success","msg":"authenticated"}]"#,
            ))
            .unwrap();

            let sub = ws.read().expect("subscribe");
            let Message::Text(sub) = sub else {
                panic!("se esperaba texto de suscripción");
            };
            let sub: serde_json::Value = serde_json::from_str(sub.as_str()).unwrap();
            assert_eq!(sub["action"], "subscribe");
            assert_eq!(sub["trades"][0], "AAPL");

            ws.send(Message::text(
                r#"[{"T":"success","msg":"subscribed to trades: [AAPL]"}]"#,
            ))
            .unwrap();
            ws.send(Message::text(
                r#"[{"T":"t","S":"AAPL","p":185.25,"s":10,"t":"2025-03-03T14:31:05Z"}]"#,
            ))
            .unwrap();
            // Mantiene la conexión hasta que el cliente la cierre.
            while ws.read().is_ok() {}
        });

        let (tx, rx) = std::sync::mpsc::channel();
        let handle = spawn(
            &format!("ws://{addr}"),
            "iex",
            "KEY".into(),
            "SECRET".into(),
            "aapl".into(),
            tx,
        );

        let mut connected = false;
        let mut got_trade = false;
        for _ in 0..20 {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(StreamEvent::Status(StreamStatus::Connected)) => connected = true,
                Ok(StreamEvent::Trade(t)) => {
                    assert_eq!(t.symbol, "AAPL");
                    assert_eq!(t.price, 185.25);
                    got_trade = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        handle.stop();
        drop(handle);
        assert!(connected, "no llegó el estado Connected");
        assert!(got_trade, "no llegó ninguna operación");
        let _ = server.join();
    }
}

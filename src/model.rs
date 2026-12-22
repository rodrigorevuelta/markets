//! Tipos de dominio compartidos por el cliente de Alpaca y la interfaz.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Vela (barra) OHLCV devuelta por la API de mercado de Alpaca.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candle {
    /// Inicio de la vela, en UTC.
    pub t: DateTime<Utc>,
    /// Precio de apertura.
    pub o: f64,
    /// Precio máximo.
    pub h: f64,
    /// Precio mínimo.
    pub l: f64,
    /// Precio de cierre.
    pub c: f64,
    /// Volumen negociado.
    pub v: f64,
    /// Número de operaciones (opcional).
    #[serde(default)]
    pub n: Option<u64>,
    /// Precio medio ponderado por volumen (opcional).
    #[serde(default)]
    pub vw: Option<f64>,
}

/// Temporalidad de las velas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timeframe {
    Min1,
    Min5,
    Min15,
    Min30,
    Hour1,
    #[default]
    Day1,
    Week1,
}

impl Timeframe {
    pub const ALL: [Self; 7] = [
        Self::Min1,
        Self::Min5,
        Self::Min15,
        Self::Min30,
        Self::Hour1,
        Self::Day1,
        Self::Week1,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Min1 => "1 min",
            Self::Min5 => "5 min",
            Self::Min15 => "15 min",
            Self::Min30 => "30 min",
            Self::Hour1 => "1 hora",
            Self::Day1 => "1 día",
            Self::Week1 => "1 semana",
        }
    }

    /// Valor que espera el parámetro `timeframe` de Alpaca.
    pub fn api_value(self) -> &'static str {
        match self {
            Self::Min1 => "1Min",
            Self::Min5 => "5Min",
            Self::Min15 => "15Min",
            Self::Min30 => "30Min",
            Self::Hour1 => "1Hour",
            Self::Day1 => "1Day",
            Self::Week1 => "1Week",
        }
    }

    /// `true` para temporalidades en minutos/horas (se muestran en hora local).
    pub fn is_intraday(self) -> bool {
        !matches!(self, Self::Day1 | Self::Week1)
    }

    /// Clave estable para archivos de caché y preferencias.
    pub fn key(self) -> &'static str {
        match self {
            Self::Min1 => "min1",
            Self::Min5 => "min5",
            Self::Min15 => "min15",
            Self::Min30 => "min30",
            Self::Hour1 => "hour1",
            Self::Day1 => "day1",
            Self::Week1 => "week1",
        }
    }

    /// Duración aproximada de una vela (para refrescos incrementales y streaming).
    pub fn approx_duration(self) -> Duration {
        match self {
            Self::Min1 => Duration::minutes(1),
            Self::Min5 => Duration::minutes(5),
            Self::Min15 => Duration::minutes(15),
            Self::Min30 => Duration::minutes(30),
            Self::Hour1 => Duration::hours(1),
            Self::Day1 => Duration::days(1),
            Self::Week1 => Duration::days(7),
        }
    }

    /// Segundos aproximados de una vela.
    pub fn approx_secs(self) -> i64 {
        self.approx_duration().num_seconds()
    }
}

/// Rango temporal de la consulta (cuánto historial pedir).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RangePreset {
    D1,
    D5,
    M1,
    M3,
    #[default]
    M6,
    Y1,
    Y5,
}

impl RangePreset {
    pub const ALL: [Self; 7] = [
        Self::D1,
        Self::D5,
        Self::M1,
        Self::M3,
        Self::M6,
        Self::Y1,
        Self::Y5,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::D1 => "1D",
            Self::D5 => "5D",
            Self::M1 => "1M",
            Self::M3 => "3M",
            Self::M6 => "6M",
            Self::Y1 => "1A",
            Self::Y5 => "5A",
        }
    }

    /// Días de historial hacia atrás desde "ahora".
    pub fn days(self) -> i64 {
        match self {
            Self::D1 => 1,
            Self::D5 => 5,
            Self::M1 => 30,
            Self::M3 => 90,
            Self::M6 => 180,
            Self::Y1 => 365,
            Self::Y5 => 5 * 365,
        }
    }

    pub fn duration(self) -> Duration {
        Duration::days(self.days())
    }

    /// Clave estable para archivos de caché y preferencias.
    pub fn key(self) -> &'static str {
        match self {
            Self::D1 => "1d",
            Self::D5 => "5d",
            Self::M1 => "1m",
            Self::M3 => "3m",
            Self::M6 => "6m",
            Self::Y1 => "1y",
            Self::Y5 => "5y",
        }
    }
}

/// Feed de datos de mercado de Alpaca.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feed {
    /// Deja que Alpaca elija el mejor feed disponible para la suscripción.
    #[default]
    Auto,
    /// Solo la bolsa IEX (disponible en el plan gratuito).
    Iex,
    /// Consolidado de todas las bolsas (requiere suscripción de pago para datos recientes).
    Sip,
}

impl Feed {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Iex, Self::Sip];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Iex => "IEX",
            Self::Sip => "SIP",
        }
    }

    /// Valor del parámetro `feed`. `None` en `Auto` para no enviar el parámetro.
    pub fn api_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Iex => Some("iex"),
            Self::Sip => Some("sip"),
        }
    }

    pub fn from_env(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Ok(Self::Auto),
            "iex" => Ok(Self::Iex),
            "sip" => Ok(Self::Sip),
            other => Err(format!(
                "Valor no válido para ALPACA_FEED: «{other}». Usa auto, iex o sip."
            )),
        }
    }

    /// Clave estable para archivos de caché y preferencias.
    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Iex => "iex",
            Self::Sip => "sip",
        }
    }

    /// Feed que se usa para el streaming en vivo (Auto → IEX, disponible en el plan gratuito).
    pub fn stream_feed(self) -> &'static str {
        match self {
            Self::Auto | Self::Iex => "iex",
            Self::Sip => "sip",
        }
    }
}

/// Activo (símbolo y nombre) para el buscador de símbolos.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetInfo {
    pub symbol: String,
    #[serde(default)]
    pub name: String,
}

/// Resumen de las velas cargadas para la cabecera de la aplicación.
#[derive(Debug, Clone, Copy)]
pub struct Summary {
    /// Último precio de cierre.
    pub last: f64,
    /// Variación absoluta del último cierre respecto al cierre anterior
    /// (o respecto a la apertura si solo hay una vela).
    pub change: f64,
    /// Variación porcentual asociada a `change`.
    pub change_pct: Option<f64>,
    /// Máximo del periodo cargado.
    pub period_high: f64,
    /// Mínimo del periodo cargado.
    pub period_low: f64,
    /// Volumen total del periodo.
    pub total_volume: f64,
    /// Número de velas.
    pub bars: usize,
}

pub fn summarize(candles: &[Candle]) -> Option<Summary> {
    let last = candles.last()?;
    let reference = if candles.len() >= 2 {
        candles[candles.len() - 2].c
    } else {
        last.o
    };
    let change = last.c - reference;
    let change_pct = (reference != 0.0).then(|| change / reference * 100.0);
    let period_high = candles
        .iter()
        .map(|c| c.h)
        .fold(f64::NEG_INFINITY, f64::max);
    let period_low = candles.iter().map(|c| c.l).fold(f64::INFINITY, f64::min);
    let total_volume = candles.iter().map(|c| c.v).sum();

    Some(Summary {
        last: last.c,
        change,
        change_pct,
        period_high,
        period_low,
        total_volume,
        bars: candles.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn candle(day: u32, o: f64, h: f64, l: f64, c: f64, v: f64) -> Candle {
        Candle {
            t: Utc.with_ymd_and_hms(2025, 1, day, 5, 0, 0).unwrap(),
            o,
            h,
            l,
            c,
            v,
            n: None,
            vw: None,
        }
    }

    #[test]
    fn summarize_empty_is_none() {
        assert!(summarize(&[]).is_none());
    }

    #[test]
    fn summarize_single_candle_uses_open_as_reference() {
        let s = summarize(&[candle(2, 100.0, 110.0, 95.0, 105.0, 1_000.0)]).unwrap();
        assert_eq!(s.last, 105.0);
        assert_eq!(s.change, 5.0);
        assert!((s.change_pct.unwrap() - 5.0).abs() < 1e-9);
        assert_eq!(s.period_high, 110.0);
        assert_eq!(s.period_low, 95.0);
        assert_eq!(s.bars, 1);
    }

    #[test]
    fn summarize_multiple_candles_uses_previous_close() {
        let candles = [
            candle(2, 100.0, 110.0, 95.0, 105.0, 1_000.0),
            candle(3, 106.0, 120.0, 104.0, 118.5, 2_000.0),
        ];
        let s = summarize(&candles).unwrap();
        assert_eq!(s.last, 118.5);
        assert!((s.change - 13.5).abs() < 1e-9);
        assert!((s.change_pct.unwrap() - 13.5 / 105.0 * 100.0).abs() < 1e-9);
        assert_eq!(s.period_high, 120.0);
        assert_eq!(s.period_low, 95.0);
        assert_eq!(s.total_volume, 3_000.0);
        assert_eq!(s.bars, 2);
    }

    #[test]
    fn feed_from_env_accepts_known_values() {
        assert_eq!(Feed::from_env("auto").unwrap(), Feed::Auto);
        assert_eq!(Feed::from_env("IEX").unwrap(), Feed::Iex);
        assert_eq!(Feed::from_env(" sip ").unwrap(), Feed::Sip);
        assert!(Feed::from_env("nasdaq").is_err());
    }
}

//! Módulo de divisas (FX): descarga de tipos de cambio oficiales del BCE
//! (vía Frankfurter API, sin necesidad de clave), cálculo de tipos cruzados
//! entre todas las divisas en cualquier fecha y pestaña interactiva «Divisas».

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{Local, NaiveDate};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui};
use egui_plot::{
    GridInput, GridMark, HLine, HPlacement, HoverPosition, Line, LineStyle, Plot,
};
use reqwest::StatusCode;
use reqwest::blocking::Client;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::format::{fmt_date_long, fmt_date_short, fmt_decimal, fmt_pct, fmt_signed};
use crate::model::RangePreset;
use crate::portfolio::parse_flexible_number;
use crate::theme::Palette;

/// URL por defecto de la API abierta de tipos de cambio del BCE (Frankfurter v1).
pub const DEFAULT_FX_BASE_URL: &str = "https://api.frankfurter.dev/v1";

/// Margen máximo en días naturales para resolver un tipo de cambio histórico
/// cuando la fecha cae en fin de semana o festivo bancario.
pub const MAX_FX_HISTORICAL_GAP_DAYS: i64 = 10;

const MAX_ATTEMPTS: u32 = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(350);

// ------------------------------------------------ catálogo de divisas ISO ----

/// Región o grupo para filtros rápidos en el comparador de divisas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrencyRegion {
    Europe,
    Americas,
    AsiaPacific,
    Other,
}

/// Metadatos estáticos en español para una divisa ISO 4217.
#[derive(Debug, Clone, Copy)]
pub struct KnownCurrency {
    pub code: &'static str,
    pub name_es: &'static str,
    pub symbol: &'static str,
    pub region: CurrencyRegion,
    pub is_g10: bool,
    pub zero_decimal_large: bool,
}

pub const KNOWN_CURRENCIES: &[KnownCurrency] = &[
    KnownCurrency {
        code: "EUR",
        name_es: "Euro",
        symbol: "€",
        region: CurrencyRegion::Europe,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "USD",
        name_es: "Dólar estadounidense",
        symbol: "$",
        region: CurrencyRegion::Americas,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "GBP",
        name_es: "Libra esterlina",
        symbol: "£",
        region: CurrencyRegion::Europe,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "JPY",
        name_es: "Yen japonés",
        symbol: "¥",
        region: CurrencyRegion::AsiaPacific,
        is_g10: true,
        zero_decimal_large: true,
    },
    KnownCurrency {
        code: "CHF",
        name_es: "Franco suizo",
        symbol: "CHF",
        region: CurrencyRegion::Europe,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "CAD",
        name_es: "Dólar canadiense",
        symbol: "CA$",
        region: CurrencyRegion::Americas,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "AUD",
        name_es: "Dólar australiano",
        symbol: "A$",
        region: CurrencyRegion::AsiaPacific,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "NZD",
        name_es: "Dólar neozelandés",
        symbol: "NZ$",
        region: CurrencyRegion::AsiaPacific,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "SEK",
        name_es: "Corona sueca",
        symbol: "kr",
        region: CurrencyRegion::Europe,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "NOK",
        name_es: "Corona noruega",
        symbol: "kr",
        region: CurrencyRegion::Europe,
        is_g10: true,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "CNY",
        name_es: "Yuan chino",
        symbol: "CN¥",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "HKD",
        name_es: "Dólar de Hong Kong",
        symbol: "HK$",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "SGD",
        name_es: "Dólar singapurense",
        symbol: "S$",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "DKK",
        name_es: "Corona danesa",
        symbol: "kr",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "PLN",
        name_es: "Esloti polaco",
        symbol: "zł",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "CZK",
        name_es: "Corona checa",
        symbol: "Kč",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "HUF",
        name_es: "Forinto húngaro",
        symbol: "Ft",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: true,
    },
    KnownCurrency {
        code: "RON",
        name_es: "Leu rumano",
        symbol: "lei",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "BGN",
        name_es: "Lev búlgaro",
        symbol: "лв",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "ISK",
        name_es: "Corona islandesa",
        symbol: "kr",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: true,
    },
    KnownCurrency {
        code: "TRY",
        name_es: "Lira turca",
        symbol: "₺",
        region: CurrencyRegion::Europe,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "MXN",
        name_es: "Peso mexicano",
        symbol: "MX$",
        region: CurrencyRegion::Americas,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "BRL",
        name_es: "Real brasileño",
        symbol: "R$",
        region: CurrencyRegion::Americas,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "INR",
        name_es: "Rupia india",
        symbol: "₹",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "KRW",
        name_es: "Won surcoreano",
        symbol: "₩",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: true,
    },
    KnownCurrency {
        code: "IDR",
        name_es: "Rupia indonesia",
        symbol: "Rp",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: true,
    },
    KnownCurrency {
        code: "MYR",
        name_es: "Ringgit malayo",
        symbol: "RM",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "PHP",
        name_es: "Peso filipino",
        symbol: "₱",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "THB",
        name_es: "Baht tailandés",
        symbol: "฿",
        region: CurrencyRegion::AsiaPacific,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "ILS",
        name_es: "Nuevo séquel israelí",
        symbol: "₪",
        region: CurrencyRegion::Other,
        is_g10: false,
        zero_decimal_large: false,
    },
    KnownCurrency {
        code: "ZAR",
        name_es: "Rand sudafricano",
        symbol: "R",
        region: CurrencyRegion::Other,
        is_g10: false,
        zero_decimal_large: false,
    },
];

pub fn known_currency(code: &str) -> Option<&'static KnownCurrency> {
    let upper = code.trim().to_ascii_uppercase();
    KNOWN_CURRENCIES.iter().find(|c| c.code == upper)
}

pub fn currency_symbol(code: &str) -> String {
    let upper = code.trim().to_ascii_uppercase();
    known_currency(&upper)
        .map(|c| c.symbol.to_string())
        .unwrap_or(upper)
}

pub fn currency_name_es<'a>(code: &str, extra_names: &'a BTreeMap<String, String>) -> String {
    let upper = code.trim().to_ascii_uppercase();
    if let Some(k) = known_currency(&upper) {
        return k.name_es.to_string();
    }
    extra_names
        .get(&upper)
        .cloned()
        .unwrap_or_else(|| upper.clone())
}

/// Decimales adecuados para mostrar un tipo de cambio unitario.
pub fn decimals_for_fx_rate(rate: f64) -> usize {
    let abs = rate.abs();
    if !abs.is_finite() {
        4
    } else if abs >= 100.0 {
        2
    } else if abs >= 10.0 {
        3
    } else if abs >= 0.1 {
        4
    } else {
        6
    }
}

pub fn fmt_fx_rate(rate: f64) -> String {
    fmt_decimal(rate, decimals_for_fx_rate(rate))
}

/// Formatea un importe monetario en la divisa indicada (p. ej. `1.234,56 €` o `$ 1.234,56`).
pub fn fmt_currency_amount(value: f64, code: &str) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let upper = code.trim().to_ascii_uppercase();
    let known = known_currency(&upper);
    let decimals = if known.is_some_and(|k| k.zero_decimal_large) && value.abs() >= 100.0 {
        0
    } else if value.abs() > 0.0 && value.abs() < 1.0 && upper != "EUR" {
        4
    } else {
        2
    };

    match upper.as_str() {
        "EUR" => format!("{} €", fmt_decimal(value, 2)),
        "USD" => {
            if value < 0.0 {
                format!("-$ {}", fmt_decimal(value.abs(), decimals))
            } else {
                format!("$ {}", fmt_decimal(value, decimals))
            }
        }
        "GBP" => {
            if value < 0.0 {
                format!("-£ {}", fmt_decimal(value.abs(), decimals))
            } else {
                format!("£ {}", fmt_decimal(value, decimals))
            }
        }
        _ => {
            let sym = known.map(|k| k.symbol).unwrap_or(upper.as_str());
            format!("{} {sym}", fmt_decimal(value, decimals))
        }
    }
}

/// Formatea un importe monetario con signo explícito (`+` / `-`).
pub fn fmt_signed_currency_amount(value: f64, code: &str) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let upper = code.trim().to_ascii_uppercase();
    let known = known_currency(&upper);
    let decimals = if known.is_some_and(|k| k.zero_decimal_large) && value.abs() >= 100.0 {
        0
    } else {
        2
    };

    match upper.as_str() {
        "EUR" => format!("{} €", fmt_signed(value, 2)),
        "USD" => {
            if value > 0.00005 {
                format!("+$ {}", fmt_decimal(value, decimals))
            } else if value < -0.00005 {
                format!("-$ {}", fmt_decimal(value.abs(), decimals))
            } else {
                "$ 0,00".to_string()
            }
        }
        "GBP" => {
            if value > 0.00005 {
                format!("+£ {}", fmt_decimal(value, decimals))
            } else if value < -0.00005 {
                format!("-£ {}", fmt_decimal(value.abs(), decimals))
            } else {
                "£ 0,00".to_string()
            }
        }
        _ => {
            let sym = known.map(|k| k.symbol).unwrap_or(upper.as_str());
            format!("{} {sym}", fmt_signed(value, decimals))
        }
    }
}

// ------------------------------------------------ cliente HTTP de divisas ----

#[derive(Debug, Deserialize)]
struct LatestResponse {
    date: String,
    rates: BTreeMap<String, f64>,
}

#[derive(Debug, Deserialize)]
struct TimeSeriesResponse {
    rates: BTreeMap<String, BTreeMap<String, f64>>,
}

pub struct FxClient {
    http: Client,
    base_url: String,
    retry_base: Duration,
}

impl FxClient {
    pub fn new() -> Result<Self> {
        let base_url = std::env::var("FX_API_BASE_URL")
            .ok()
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_FX_BASE_URL.to_string());
        Self::with_base_url(base_url)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("markets/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("no se pudo inicializar el cliente HTTP de divisas")?;

        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            retry_base: RETRY_BASE_DELAY,
        })
    }

    #[cfg(test)]
    fn with_retry_base(mut self, delay: Duration) -> Self {
        self.retry_base = delay;
        self
    }

    /// Lista de divisas disponibles (`código ISO -> nombre en inglés`).
    pub fn fetch_currencies(&self) -> Result<BTreeMap<String, String>> {
        let url = format!("{}/currencies", self.base_url);
        let raw: BTreeMap<String, String> = self.get_json(&url)?;
        Ok(raw
            .into_iter()
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_string()))
            .collect())
    }

    /// Últimos tipos de cambio publicados (base `EUR`).
    pub fn fetch_latest(&self) -> Result<(NaiveDate, BTreeMap<String, f64>)> {
        let url = format!("{}/latest", self.base_url);
        let resp: LatestResponse = self.get_json(&url)?;
        let date = NaiveDate::parse_from_str(resp.date.trim(), "%Y-%m-%d")
            .with_context(|| format!("fecha de divisas no válida: {}", resp.date))?;
        let mut day_rates: BTreeMap<String, f64> = resp
            .rates
            .into_iter()
            .filter(|(_, v)| v.is_finite() && *v > 0.0)
            .map(|(k, v)| (k.trim().to_ascii_uppercase(), v))
            .collect();
        day_rates.insert("EUR".to_string(), 1.0);
        Ok((date, day_rates))
    }

    /// Serie histórica diaria en base `EUR` para todas las divisas entre `start` y `end` (o hasta hoy).
    pub fn fetch_range(
        &self,
        start: NaiveDate,
        end: Option<NaiveDate>,
    ) -> Result<BTreeMap<NaiveDate, BTreeMap<String, f64>>> {
        let range_segment = match end {
            Some(e) => format!("{}..{}", start.format("%Y-%m-%d"), e.format("%Y-%m-%d")),
            None => format!("{}..", start.format("%Y-%m-%d")),
        };
        let url = format!("{}/{range_segment}", self.base_url);
        let resp: TimeSeriesResponse = self.get_json(&url)?;
        let mut out = BTreeMap::new();
        for (date_str, map) in resp.rates {
            let Ok(d) = NaiveDate::parse_from_str(date_str.trim(), "%Y-%m-%d") else {
                continue;
            };
            let mut clean_map: BTreeMap<String, f64> = map
                .into_iter()
                .filter(|(_, v)| v.is_finite() && *v > 0.0)
                .map(|(k, v)| (k.trim().to_ascii_uppercase(), v))
                .collect();
            clean_map.insert("EUR".to_string(), 1.0);
            out.insert(d, clean_map);
        }
        Ok(out)
    }

    fn get_json<T: DeserializeOwned>(&self, url: &str) -> Result<T> {
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            match self
                .http
                .get(url)
                .header("Accept", "application/json")
                .send()
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return resp
                            .json::<T>()
                            .context("La respuesta del servicio de divisas no tiene el formato esperado");
                    }
                    let transient = matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504);
                    if transient && attempt < MAX_ATTEMPTS {
                        let factor = 1u32 << (attempt.saturating_sub(1).min(3));
                        thread::sleep(self.retry_base * factor);
                        continue;
                    }
                    let body = resp.text().unwrap_or_default();
                    bail!(describe_fx_http_error(status, &body));
                }
                Err(e) => {
                    if !e.is_builder() && attempt < MAX_ATTEMPTS {
                        let factor = 1u32 << (attempt.saturating_sub(1).min(3));
                        thread::sleep(self.retry_base * factor);
                        continue;
                    }
                    if e.is_timeout() {
                        return Err(anyhow!(
                            "El servicio de divisas tardó demasiado en responder. Inténtalo de nuevo."
                        ));
                    } else if e.is_connect() {
                        return Err(anyhow!(
                            "No se pudo conectar con el servicio de divisas ({}). Comprueba tu conexión a internet.",
                            self.base_url
                        ));
                    } else {
                        return Err(anyhow!("Error de red al consultar tipos de cambio: {e}"));
                    }
                }
            }
        }
    }
}

fn describe_fx_http_error(status: StatusCode, body: &str) -> String {
    let preview: String = body.trim().chars().take(180).collect();
    if preview.is_empty() {
        format!("Error del servicio de divisas (HTTP {})", status.as_u16())
    } else {
        format!(
            "Error del servicio de divisas (HTTP {}): {preview}",
            status.as_u16()
        )
    }
}

// ------------------------------------------------ almacén en memoria FX ----

/// Almacén en memoria de tipos de cambio diarios respecto al EUR (`1 EUR = X DIVISA`).
/// Permite calcular al instante tipos cruzados entre cualquier par de divisas
/// tanto actuales como históricos en una fecha dada.
#[derive(Debug, Clone, Default)]
pub struct FxStore {
    /// Mapa `fecha -> (código_divisa -> unidades_por_1_eur)`.
    pub rates_by_date: BTreeMap<NaiveDate, BTreeMap<String, f64>>,
    /// Nombres adicionales devueltos por `/currencies`.
    pub extra_names: BTreeMap<String, String>,
    pub loading: bool,
    pub error: Option<String>,
}

impl FxStore {
    pub fn is_empty(&self) -> bool {
        self.rates_by_date.is_empty()
    }

    pub fn latest_date(&self) -> Option<NaiveDate> {
        self.rates_by_date.keys().next_back().copied()
    }

    /// Incorpora nuevas sesiones de tipos de cambio en memoria.
    pub fn merge_rates(&mut self, incoming: BTreeMap<NaiveDate, BTreeMap<String, f64>>) {
        for (date, mut map) in incoming {
            map.insert("EUR".to_string(), 1.0);
            let slot = self.rates_by_date.entry(date).or_default();
            slot.insert("EUR".to_string(), 1.0);
            for (code, val) in map {
                if val.is_finite() && val > 0.0 {
                    slot.insert(code, val);
                }
            }
        }
    }

    /// Todas las divisas conocidas (priorizando primero el orden habitual de `KNOWN_CURRENCIES`
    /// y añadiendo alfabéticamente cualquier otra divisa presente en los datos).
    pub fn available_codes(&self) -> Vec<String> {
        let mut present: BTreeSet<String> = BTreeSet::new();
        present.insert("EUR".to_string());
        present.insert("USD".to_string());
        for c in KNOWN_CURRENCIES {
            if self.rates_by_date.is_empty()
                || self
                    .rates_by_date
                    .values()
                    .rev()
                    .take(5)
                    .any(|m| m.contains_key(c.code))
            {
                present.insert(c.code.to_string());
            }
        }
        for k in self.extra_names.keys() {
            present.insert(k.clone());
        }
        if let Some((_, latest_map)) = self.rates_by_date.iter().next_back() {
            for k in latest_map.keys() {
                present.insert(k.clone());
            }
        }

        let mut ordered = Vec::with_capacity(present.len());
        for k in KNOWN_CURRENCIES {
            if present.remove(k.code) {
                ordered.push(k.code.to_string());
            }
        }
        for rest in present {
            ordered.push(rest);
        }
        ordered
    }

    /// Tipo cruzado exacto en un mapa diario concreto: `1 from = X to`.
    fn cross_in_map(map: &BTreeMap<String, f64>, from: &str, to: &str) -> Option<f64> {
        if from.eq_ignore_ascii_case(to) {
            return Some(1.0);
        }
        let r_from = if from.eq_ignore_ascii_case("EUR") {
            1.0
        } else {
            *map.get(&from.to_ascii_uppercase())?
        };
        let r_to = if to.eq_ignore_ascii_case("EUR") {
            1.0
        } else {
            *map.get(&to.to_ascii_uppercase())?
        };
        if r_from > 0.0 && r_to > 0.0 && r_from.is_finite() && r_to.is_finite() {
            Some(r_to / r_from)
        } else {
            None
        }
    }

    /// Último tipo de cambio disponible para `1 from = X to`, junto con su fecha de sesión.
    pub fn latest_rate(&self, from: &str, to: &str) -> Option<(f64, NaiveDate)> {
        let from_u = from.trim().to_ascii_uppercase();
        let to_u = to.trim().to_ascii_uppercase();
        if from_u == to_u {
            let d = self
                .latest_date()
                .unwrap_or_else(|| Local::now().date_naive());
            return Some((1.0, d));
        }
        for (&date, map) in self.rates_by_date.iter().rev() {
            if let Some(rate) = Self::cross_in_map(map, &from_u, &to_u) {
                return Some((rate, date));
            }
        }
        None
    }

    /// Resuelve el tipo de cambio histórico para `target_date` (`1 from = X to`).
    /// Si `target_date` cae en fin de semana o festivo, toma la última sesión disponible
    /// en o antes de esa fecha (hasta 10 días), o la primera posterior dentro de 10 días.
    pub fn historical_rate(
        &self,
        from: &str,
        to: &str,
        target_date: NaiveDate,
    ) -> Option<(f64, NaiveDate)> {
        let from_u = from.trim().to_ascii_uppercase();
        let to_u = to.trim().to_ascii_uppercase();
        if from_u == to_u {
            return Some((1.0, target_date));
        }
        if self.rates_by_date.is_empty() {
            return None;
        }

        if let Some(map) = self.rates_by_date.get(&target_date)
            && let Some(rate) = Self::cross_in_map(map, &from_u, &to_u)
        {
            return Some((rate, target_date));
        }

        // Última sesión en o antes de `target_date`.
        if let Some((&d, map)) = self
            .rates_by_date
            .range(..=target_date)
            .rev()
            .find(|(_, m)| Self::cross_in_map(m, &from_u, &to_u).is_some())
        {
            let diff = (target_date - d).num_days();
            if diff <= MAX_FX_HISTORICAL_GAP_DAYS
                && let Some(rate) = Self::cross_in_map(map, &from_u, &to_u)
            {
                return Some((rate, d));
            }
        }

        // Primera sesión posterior dentro del margen.
        if let Some((&d, map)) = self
            .rates_by_date
            .range(target_date..)
            .find(|(_, m)| Self::cross_in_map(m, &from_u, &to_u).is_some())
        {
            let diff = (d - target_date).num_days();
            if diff <= MAX_FX_HISTORICAL_GAP_DAYS
                && let Some(rate) = Self::cross_in_map(map, &from_u, &to_u)
            {
                return Some((rate, d));
            }
        }

        None
    }

    /// Serie temporal diaria `(fecha, tipo_cruzado)` desde `start_date` para `1 base = X quote`.
    pub fn series_for_pair(
        &self,
        base: &str,
        quote: &str,
        start_date: NaiveDate,
    ) -> Vec<(NaiveDate, f64)> {
        let base_u = base.trim().to_ascii_uppercase();
        let quote_u = quote.trim().to_ascii_uppercase();
        self.rates_by_date
            .range(start_date..)
            .filter_map(|(&d, map)| Self::cross_in_map(map, &base_u, &quote_u).map(|r| (d, r)))
            .collect()
    }
}

// ------------------------------------------------ resumen comparativo FX ----

#[derive(Debug, Clone)]
pub struct CurrencyComparisonRow {
    pub code: String,
    pub name: String,
    pub symbol: String,
    pub latest_rate: f64,
    pub inverse_rate: f64,
    pub converted_amount: f64,
    pub change_1d_pct: Option<f64>,
    pub change_period_pct: Option<f64>,
    pub period_low: f64,
    pub period_high: f64,
}

/// Construye las filas comparativas de todas las divisas frente a `base` en el rango desde `start_date`.
pub fn build_comparison_rows(
    store: &FxStore,
    base: &str,
    start_date: NaiveDate,
    amount: f64,
) -> Vec<CurrencyComparisonRow> {
    let base_u = base.trim().to_ascii_uppercase();
    let codes = store.available_codes();
    let mut rows = Vec::with_capacity(codes.len());

    for code in codes {
        if code == base_u {
            continue;
        }
        let series = store.series_for_pair(&base_u, &code, start_date);
        let Some(&(_, latest_rate)) = series.last() else {
            // Si el rango es muy corto (p. ej. fin de semana en 1D), probar con el último dato global.
            let Some((fallback_rate, _)) = store.latest_rate(&base_u, &code) else {
                continue;
            };
            let inv = if fallback_rate > 0.0 {
                1.0 / fallback_rate
            } else {
                0.0
            };
            rows.push(CurrencyComparisonRow {
                name: currency_name_es(&code, &store.extra_names),
                symbol: currency_symbol(&code),
                code,
                latest_rate: fallback_rate,
                inverse_rate: inv,
                converted_amount: amount * fallback_rate,
                change_1d_pct: None,
                change_period_pct: None,
                period_low: fallback_rate,
                period_high: fallback_rate,
            });
            continue;
        };

        let first_rate = series.first().map(|(_, r)| *r).unwrap_or(latest_rate);
        let prev_rate = if series.len() >= 2 {
            Some(series[series.len() - 2].1)
        } else {
            None
        };

        let change_1d_pct = prev_rate
            .filter(|r| *r > 0.0)
            .map(|prev| (latest_rate - prev) / prev * 100.0);
        let change_period_pct = (first_rate > 0.0 && series.len() >= 2)
            .then(|| (latest_rate - first_rate) / first_rate * 100.0);

        let mut period_low = f64::INFINITY;
        let mut period_high = f64::NEG_INFINITY;
        for &(_, r) in &series {
            period_low = period_low.min(r);
            period_high = period_high.max(r);
        }

        rows.push(CurrencyComparisonRow {
            name: currency_name_es(&code, &store.extra_names),
            symbol: currency_symbol(&code),
            code,
            latest_rate,
            inverse_rate: if latest_rate > 0.0 {
                1.0 / latest_rate
            } else {
                0.0
            },
            converted_amount: amount * latest_rate,
            change_1d_pct,
            change_period_pct,
            period_low,
            period_high,
        });
    }
    rows
}

/// Exporta la tabla comparativa de divisas a CSV (UTF-8 con BOM).
pub fn fx_comparison_to_csv(
    base: &str,
    latest_date: Option<NaiveDate>,
    amount: f64,
    range_label: &str,
    rows: &[CurrencyComparisonRow],
) -> String {
    let mut out = String::with_capacity(256 + rows.len() * 120);
    out.push('\u{feff}');
    let date_str = latest_date
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    out.push_str(&format!(
        "fecha_referencia,divisa_base,divisa,nombre,tipo_cambio,inverso,importe_base,importe_convertido,var_1d_pct,var_{range_label}_pct,min_rango,max_rango\n"
    ));
    for r in rows {
        out.push_str(&date_str);
        out.push(',');
        out.push_str(base);
        out.push(',');
        out.push_str(&r.code);
        out.push(',');
        out.push_str(&r.name.replace(',', " "));
        out.push(',');
        out.push_str(&format!("{:.6}", r.latest_rate));
        out.push(',');
        out.push_str(&format!("{:.6}", r.inverse_rate));
        out.push(',');
        out.push_str(&format!("{amount:.2}"));
        out.push(',');
        out.push_str(&format!("{:.2}", r.converted_amount));
        out.push(',');
        if let Some(v) = r.change_1d_pct {
            out.push_str(&format!("{v:.4}"));
        }
        out.push(',');
        if let Some(v) = r.change_period_pct {
            out.push_str(&format!("{v:.4}"));
        }
        out.push(',');
        out.push_str(&format!("{:.6}", r.period_low));
        out.push(',');
        out.push_str(&format!("{:.6}", r.period_high));
        out.push('\n');
    }
    out
}

// ------------------------------------------------ pestaña UI «Divisas» ----

/// Escala de comparación en la gráfica multidivisa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FxChartMode {
    /// Variación porcentual acumulada desde el inicio del periodo (`0 %`).
    #[default]
    PercentChange,
    /// Índice normalizado a `100` al inicio del periodo.
    Base100,
    /// Tipo de cambio nominal directo (`1 BASE = X DIVISA`).
    Nominal,
}

impl FxChartMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PercentChange => "Variación %",
            Self::Base100 => "Base 100",
            Self::Nominal => "Nominal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FxTableTab {
    #[default]
    AllCurrencies,
    CrossMatrix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FxSortBy {
    #[default]
    Catalog,
    CodeAsc,
    PeriodDesc,
    PeriodAsc,
}

impl FxSortBy {
    fn label(self) -> &'static str {
        match self {
            Self::Catalog => "Principales primero",
            Self::CodeAsc => "Código (A-Z)",
            Self::PeriodDesc => "Mayor subida",
            Self::PeriodAsc => "Mayor caída",
        }
    }
}

/// Acciones emitidas por la pestaña «Divisas» hacia `MarketsApp`.
#[derive(Debug, Clone)]
pub enum CurrenciesAction {
    /// Asegurar que se descargan los datos históricos hasta el rango indicado.
    EnsureRange {
        range: RangePreset,
        force_refresh: bool,
    },
    /// Abrir el formulario de «Cartera» precargando una compra en esta divisa.
    AddCurrencyToPortfolio(String),
    /// Mostrar un aviso temporal de éxito (p. ej. al exportar CSV).
    Notice(String),
}

/// Paleta de colores bien diferenciados para graficar múltiples divisas a la vez.
const FX_SERIES_COLORS_DARK: &[Color32] = &[
    Color32::from_rgb(0x42, 0xa5, 0xf5), // azul
    Color32::from_rgb(0xf5, 0xc5, 0x42), // ámbar
    Color32::from_rgb(0x26, 0xa6, 0x9a), // turquesa
    Color32::from_rgb(0xef, 0x53, 0x50), // coral
    Color32::from_rgb(0xb3, 0x88, 0xff), // violeta
    Color32::from_rgb(0xff, 0x98, 0x00), // naranja
    Color32::from_rgb(0x4d, 0xd0, 0xe1), // cian
    Color32::from_rgb(0xec, 0x40, 0x7a), // rosa
    Color32::from_rgb(0x9c, 0xcc, 0x65), // lima
    Color32::from_rgb(0xff, 0x70, 0x43), // salmón
    Color32::from_rgb(0x90, 0xca, 0xf9), // celeste
    Color32::from_rgb(0xce, 0x93, 0xd8), // lavanda
];

const FX_SERIES_COLORS_LIGHT: &[Color32] = &[
    Color32::from_rgb(0x15, 0x65, 0xc0), // azul
    Color32::from_rgb(0xb8, 0x7d, 0x00), // ámbar oscuro
    Color32::from_rgb(0x00, 0x79, 0x6b), // verde azulado
    Color32::from_rgb(0xc6, 0x28, 0x28), // rojo
    Color32::from_rgb(0x6a, 0x1b, 0x9a), // violeta
    Color32::from_rgb(0xd8, 0x43, 0x15), // naranja oscuro
    Color32::from_rgb(0x00, 0x83, 0x8f), // cian oscuro
    Color32::from_rgb(0xad, 0x14, 0x57), // magenta
    Color32::from_rgb(0x55, 0x8b, 0x2f), // verde oliva
    Color32::from_rgb(0x4e, 0x34, 0x2e), // marrón
    Color32::from_rgb(0x28, 0x35, 0x93), // índigo
    Color32::from_rgb(0x02, 0x77, 0xbd), // azul medio
];

fn series_color(dark_mode: bool, idx: usize) -> Color32 {
    let list = if dark_mode {
        FX_SERIES_COLORS_DARK
    } else {
        FX_SERIES_COLORS_LIGHT
    };
    list[idx % list.len()]
}

/// Estado interactivo de la pestaña «Divisas».
pub struct CurrenciesState {
    pub base_currency: String,
    pub selected: Vec<String>,
    pub range: RangePreset,
    pub chart_mode: FxChartMode,
    pub amount_input: String,
    pub amount_value: f64,
    pub filter_query: String,
    sort_by: FxSortBy,
    table_tab: FxTableTab,
    matrix_show_all: bool,
    reset_plot: bool,
}

impl CurrenciesState {
    pub fn new(base_currency: String, selected: Vec<String>, range: RangePreset) -> Self {
        let base = if base_currency.trim().is_empty() {
            "EUR".to_string()
        } else {
            base_currency.trim().to_ascii_uppercase()
        };
        let clean_range = if range == RangePreset::D1 {
            RangePreset::M6
        } else {
            range
        };
        let mut sel: Vec<String> = selected
            .into_iter()
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty() && *s != base)
            .collect();
        sel.dedup();
        if sel.is_empty() {
            sel = default_compared_for(&base);
        }
        Self {
            base_currency: base,
            selected: sel,
            range: clean_range,
            chart_mode: FxChartMode::PercentChange,
            amount_input: "1.000".to_string(),
            amount_value: 1_000.0,
            filter_query: String::new(),
            sort_by: FxSortBy::Catalog,
            table_tab: FxTableTab::AllCurrencies,
            matrix_show_all: false,
            reset_plot: true,
        }
    }

    pub fn set_base(&mut self, new_base: String) {
        let new_base = new_base.trim().to_ascii_uppercase();
        if new_base.is_empty() || new_base == self.base_currency {
            return;
        }
        let old_base = std::mem::replace(&mut self.base_currency, new_base.clone());
        // Si la nueva base estaba entre las seleccionadas, la sustituimos por la antigua base.
        if let Some(pos) = self.selected.iter().position(|c| *c == new_base) {
            if !self.selected.contains(&old_base) {
                self.selected[pos] = old_base;
            } else {
                self.selected.remove(pos);
            }
        }
        if self.selected.is_empty() {
            self.selected = default_compared_for(&self.base_currency);
        }
        self.reset_plot = true;
    }

    fn toggle_selected(&mut self, code: &str) {
        let code = code.trim().to_ascii_uppercase();
        if code == self.base_currency {
            return;
        }
        if let Some(pos) = self.selected.iter().position(|c| *c == code) {
            self.selected.remove(pos);
        } else {
            self.selected.push(code);
        }
        self.reset_plot = true;
    }

    pub fn show(&mut self, ui: &mut Ui, pal: &Palette, store: &FxStore) -> Option<CurrenciesAction> {
        let mut action: Option<CurrenciesAction> = None;
        let dark_mode = ui.visuals().dark_mode;
        let today = store
            .latest_date()
            .unwrap_or_else(|| Local::now().date_naive());
        let start_date = today - self.range.duration();
        let rows = build_comparison_rows(store, &self.base_currency, start_date, self.amount_value);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);

                // Cabecera
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Divisas · Comparador global y tipos cruzados")
                            .strong()
                            .size(22.0)
                            .color(pal.heading),
                    );
                    if let Some(latest_d) = store.latest_date() {
                        ui.label(
                            RichText::new(format!("· Referencia BCE: {}", fmt_date_long(latest_d)))
                                .size(13.0)
                                .color(pal.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!rows.is_empty(), egui::Button::new("Exportar CSV…"))
                            .on_hover_text("Guardar la comparativa de todas las divisas en CSV")
                            .clicked()
                            && let Some(msg) = export_fx_csv_dialog(
                                &self.base_currency,
                                store.latest_date(),
                                self.amount_value,
                                self.range.label(),
                                &rows,
                            )
                        {
                            action = Some(CurrenciesAction::Notice(msg));
                        }

                        if ui
                            .add_enabled(
                                !store.loading,
                                egui::Button::new(RichText::new("Actualizar").strong()),
                            )
                            .on_hover_text("Actualizar tipos de cambio oficiales del BCE")
                            .clicked()
                        {
                            action = Some(CurrenciesAction::EnsureRange {
                                range: self.range,
                                force_refresh: true,
                            });
                        }
                        if store.loading {
                            ui.spinner();
                            ui.label(
                                RichText::new("Actualizando divisas…")
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Compara la evolución de todas las divisas mundiales frente a cualquier moneda base, convierte importes al instante y consulta la matriz completa de tipos cruzados. Estos mismos tipos de cambio históricos y actuales se aplican en la pestaña «Cartera».",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(10.0);

                if let Some(err) = &store.error {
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
                                    action = Some(CurrenciesAction::EnsureRange {
                                        range: self.range,
                                        force_refresh: true,
                                    });
                                }
                            });
                        });
                    ui.add_space(10.0);
                }

                // Barra de controles (divisa base, importe, rango, modo y grupos rápidos)
                if let Some(act) = self.controls_card_ui(ui, pal, store) {
                    action = Some(act);
                }
                ui.add_space(12.0);

                // Gráfica comparativa multidivisa
                self.chart_card_ui(ui, pal, store, start_date, dark_mode);
                ui.add_space(12.0);

                // Tabla completa de todas las divisas + matriz cruzada
                if let Some(act) = self.comparison_card_ui(ui, pal, store, &rows, dark_mode) {
                    action = Some(act);
                }
                ui.add_space(10.0);
            });

        action
    }

    fn controls_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        store: &FxStore,
    ) -> Option<CurrenciesAction> {
        let mut action: Option<CurrenciesAction> = None;
        let all_codes = store.available_codes();

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            // Fila 1: Divisa base, conversor, rango y escala de gráfica
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 28.0;

                ui.label(RichText::new("Divisa base:").size(13.0).color(pal.muted));
                let base_label = format!(
                    "{} · {} ({})",
                    self.base_currency,
                    currency_name_es(&self.base_currency, &store.extra_names),
                    currency_symbol(&self.base_currency)
                );
                let mut chosen_base = self.base_currency.clone();
                egui::ComboBox::from_id_salt("fx_base_currency_combo")
                    .selected_text(base_label)
                    .width(235.0)
                    .show_ui(ui, |ui| {
                        for code in &all_codes {
                            let label = format!(
                                "{code} · {} ({})",
                                currency_name_es(code, &store.extra_names),
                                currency_symbol(code)
                            );
                            ui.selectable_value(&mut chosen_base, code.clone(), label);
                        }
                    });
                if chosen_base != self.base_currency {
                    self.set_base(chosen_base);
                }

                ui.separator();

                ui.label(RichText::new("Importe:").size(13.0).color(pal.muted));
                let amt_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.amount_input)
                            .desired_width(88.0)
                            .hint_text("1.000")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text("Cantidad en la divisa base para convertir a todas las demás divisas en la tabla");
                ui.label(
                    RichText::new(currency_symbol(&self.base_currency))
                        .strong()
                        .color(pal.heading),
                );
                if amt_resp.changed()
                    && let Some(v) = parse_flexible_number(&self.amount_input)
                    && v >= 0.0
                {
                    self.amount_value = v;
                }
                if amt_resp.lost_focus() {
                    self.amount_input = fmt_decimal(self.amount_value, 2)
                        .trim_end_matches('0')
                        .trim_end_matches(',')
                        .to_string();
                }

                ui.separator();

                ui.label(RichText::new("Rango:").size(13.0).color(pal.muted));
                for preset in [
                    RangePreset::D5,
                    RangePreset::M1,
                    RangePreset::M3,
                    RangePreset::M6,
                    RangePreset::Y1,
                    RangePreset::Y5,
                ] {
                    if ui
                        .selectable_label(self.range == preset, preset.label())
                        .clicked()
                        && self.range != preset
                    {
                        self.range = preset;
                        self.reset_plot = true;
                        action = Some(CurrenciesAction::EnsureRange {
                            range: preset,
                            force_refresh: false,
                        });
                    }
                }

                ui.separator();

                ui.label(RichText::new("Escala:").size(13.0).color(pal.muted));
                for (mode, tip) in [
                    (
                        FxChartMode::PercentChange,
                        "Variación porcentual desde el inicio del rango (permite comparar todas las divisas juntas)",
                    ),
                    (
                        FxChartMode::Base100,
                        "Índice normalizado en base 100 al inicio del rango",
                    ),
                    (
                        FxChartMode::Nominal,
                        "Tipo de cambio nominal directo (1 divisa base = X unidades)",
                    ),
                ] {
                    if ui
                        .selectable_label(self.chart_mode == mode, mode.label())
                        .on_hover_text(tip)
                        .clicked()
                        && self.chart_mode != mode
                    {
                        self.chart_mode = mode;
                        self.reset_plot = true;
                    }
                }
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            // Fila 2: Selección rápida de grupos + chips de divisas
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Comparar en gráfica:").size(12.5).color(pal.muted));

                if ui
                    .small_button("Principales (G10)")
                    .on_hover_text("Seleccionar las principales divisas internacionales (G10)")
                    .clicked()
                {
                    self.selected = KNOWN_CURRENCIES
                        .iter()
                        .filter(|c| c.is_g10 && c.code != self.base_currency)
                        .map(|c| c.code.to_string())
                        .collect();
                    self.reset_plot = true;
                }
                if ui
                    .small_button("Todas")
                    .on_hover_text("Comparar todas las divisas disponibles a la vez en la gráfica")
                    .clicked()
                {
                    self.selected = all_codes
                        .iter()
                        .filter(|c| *c != &self.base_currency)
                        .cloned()
                        .collect();
                    if self.chart_mode == FxChartMode::Nominal {
                        // Al comparar todas a la vez, la variación % evita que divisas como JPY o IDR aplasten al resto.
                        self.chart_mode = FxChartMode::PercentChange;
                    }
                    self.reset_plot = true;
                }
                for (label, region) in [
                    ("Europa", CurrencyRegion::Europe),
                    ("América", CurrencyRegion::Americas),
                    ("Asia-Pacífico", CurrencyRegion::AsiaPacific),
                ] {
                    if ui.small_button(label).clicked() {
                        self.selected = KNOWN_CURRENCIES
                            .iter()
                            .filter(|c| c.region == region && c.code != self.base_currency)
                            .map(|c| c.code.to_string())
                            .collect();
                        self.reset_plot = true;
                    }
                }
                if ui
                    .small_button("Limpiar")
                    .on_hover_text("Quitar todas las divisas de la gráfica")
                    .clicked()
                {
                    self.selected.clear();
                    self.reset_plot = true;
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for code in &all_codes {
                    if code == &self.base_currency {
                        continue;
                    }
                    let is_on = self.selected.contains(code);
                    let tip = format!(
                        "{} ({}) — clic para mostrar u ocultar en la gráfica",
                        currency_name_es(code, &store.extra_names),
                        currency_symbol(code)
                    );
                    if ui
                        .selectable_label(is_on, code)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.toggle_selected(code);
                    }
                }
            });
        });

        action
    }

    fn chart_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        store: &FxStore,
        start_date: NaiveDate,
        dark_mode: bool,
    ) {
        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mode_title = match self.chart_mode {
                FxChartMode::PercentChange => format!(
                    "Evolución porcentual frente a {} ({})",
                    self.base_currency,
                    self.range.label()
                ),
                FxChartMode::Base100 => format!(
                    "Índice Base 100 frente a {} ({})",
                    self.base_currency,
                    self.range.label()
                ),
                FxChartMode::Nominal => format!(
                    "Tipo de cambio nominal: 1 {} en divisas seleccionadas ({})",
                    self.base_currency,
                    self.range.label()
                ),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(mode_title).strong().size(16.0).color(pal.heading));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new("Arrastra: mover · Rueda: zoom · Doble clic: restablecer")
                            .size(11.5)
                            .color(pal.muted),
                    );
                });
            });
            ui.add_space(6.0);

            if store.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    if store.loading {
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Descargando histórico de tipos de cambio…")
                                .color(pal.muted),
                        );
                    } else {
                        ui.label(
                            RichText::new("Sin datos de divisas disponibles todavía.")
                                .color(pal.muted),
                        );
                    }
                });
                ui.add_space(24.0);
                return;
            }

            if self.selected.is_empty() {
                ui.add_space(18.0);
                ui.label(
                    RichText::new(
                        "Selecciona arriba una o varias divisas (o pulsa «Principales (G10)» / «Todas») para comparar su evolución.",
                    )
                    .color(pal.muted),
                );
                ui.add_space(18.0);
                return;
            }

            // Eje temporal común del rango seleccionado
            let dates: Vec<NaiveDate> = store
                .rates_by_date
                .range(start_date..)
                .map(|(&d, _)| d)
                .collect();
            if dates.is_empty() {
                ui.label(
                    RichText::new("No hay sesiones en el rango seleccionado; prueba un rango más amplio.")
                        .color(pal.muted),
                );
                return;
            }

            // Construir series alineadas con `dates`
            struct PlottedSeries {
                code: String,
                color: Color32,
                points: Vec<[f64; 2]>,
                values_by_idx: Vec<Option<(f64, f64)>>, // (valor_graficado, tipo_nominal)
                last_nominal: Option<f64>,
                period_pct: Option<f64>,
            }

            let mut plotted: Vec<PlottedSeries> = Vec::new();
            for (s_idx, code) in self.selected.iter().enumerate() {
                if code == &self.base_currency {
                    continue;
                }
                let color = series_color(dark_mode, s_idx);
                let mut raw_rates: Vec<Option<f64>> = Vec::with_capacity(dates.len());
                let mut first_valid: Option<f64> = None;
                let mut last_valid: Option<f64> = None;

                for &d in &dates {
                    let r = store
                        .rates_by_date
                        .get(&d)
                        .and_then(|m| FxStore::cross_in_map(m, &self.base_currency, code));
                    if let Some(v) = r {
                        if first_valid.is_none() {
                            first_valid = Some(v);
                        }
                        last_valid = Some(v);
                    }
                    raw_rates.push(r);
                }

                let Some(first) = first_valid.filter(|v| *v > 0.0) else {
                    continue;
                };
                let period_pct = last_valid.map(|last| (last - first) / first * 100.0);

                let mut points = Vec::with_capacity(dates.len());
                let mut values_by_idx = Vec::with_capacity(dates.len());
                for (i, opt_r) in raw_rates.into_iter().enumerate() {
                    if let Some(nominal) = opt_r {
                        let y = match self.chart_mode {
                            FxChartMode::PercentChange => (nominal - first) / first * 100.0,
                            FxChartMode::Base100 => nominal / first * 100.0,
                            FxChartMode::Nominal => nominal,
                        };
                        if y.is_finite() {
                            points.push([i as f64, y]);
                            values_by_idx.push(Some((y, nominal)));
                            continue;
                        }
                    }
                    values_by_idx.push(None);
                }

                if !points.is_empty() {
                    plotted.push(PlottedSeries {
                        code: code.clone(),
                        color,
                        points,
                        values_by_idx,
                        last_nominal: last_valid,
                        period_pct,
                    });
                }
            }

            // Leyenda compacta con color, tipo actual y variación del periodo
            if plotted.len() <= 16 {
                ui.horizontal_wrapped(|ui| {
                    for s in &plotted {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 10.0), egui::Sense::hover());
                        let y = rect.center().y;
                        ui.painter_at(rect).line_segment(
                            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                            Stroke::new(2.2, s.color),
                        );
                        let summary = match (s.last_nominal, s.period_pct) {
                            (Some(nom), Some(pct)) => {
                                format!("{} {} ({})", s.code, fmt_fx_rate(nom), fmt_pct(pct))
                            }
                            (Some(nom), None) => format!("{} {}", s.code, fmt_fx_rate(nom)),
                            _ => s.code.clone(),
                        };
                        ui.label(RichText::new(summary).size(12.0).color(s.color));
                        ui.add_space(6.0);
                    }
                });
                ui.add_space(4.0);
            } else {
                ui.label(
                    RichText::new(format!(
                        "Mostrando {} divisas simultáneamente (pasa el cursor sobre la gráfica para ver el detalle por fecha).",
                        plotted.len()
                    ))
                    .size(12.0)
                    .color(pal.muted),
                );
                ui.add_space(4.0);
            }

            let prev_extreme = ui.visuals().extreme_bg_color;
            ui.visuals_mut().extreme_bg_color = pal.chart_bg;

            let n = dates.len();
            let dates_for_axis = dates.clone();
            let x_formatter = move |mark: GridMark, _range: &RangeInclusive<f64>| -> String {
                let idx = (mark.value.round() as isize).clamp(0, n as isize - 1) as usize;
                fmt_date_short(dates_for_axis[idx])
            };
            let x_grid = move |input: GridInput| -> Vec<GridMark> {
                if n == 0 {
                    return Vec::new();
                }
                let target = (input.base_step_size * 12.0).max(1.0);
                let steps = [1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0, 250.0, 500.0];
                let step = steps
                    .iter()
                    .copied()
                    .find(|s| *s >= target)
                    .unwrap_or(500.0);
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

            let mode = self.chart_mode;
            let y_formatter = move |mark: GridMark, _range: &RangeInclusive<f64>| -> String {
                match mode {
                    FxChartMode::PercentChange => format!("{} %", fmt_signed(mark.value, 2)),
                    FxChartMode::Base100 => fmt_decimal(mark.value, 1),
                    FxChartMode::Nominal => fmt_fx_rate(mark.value),
                }
            };

            let base_ccy = self.base_currency.clone();
            let dates_for_tip = dates.clone();
            let tip_series: Vec<(String, Vec<Option<(f64, f64)>>)> = plotted
                .iter()
                .map(|s| (s.code.clone(), s.values_by_idx.clone()))
                .collect();

            let tooltip = move |pos: &HoverPosition<'_>| -> Option<String> {
                let position = match pos {
                    HoverPosition::NearDataPoint { position, .. }
                    | HoverPosition::Elsewhere { position } => position,
                };
                if position.x < -0.5 || position.x > dates_for_tip.len() as f64 - 0.5 {
                    return None;
                }
                let idx = (position.x.round() as isize)
                    .clamp(0, dates_for_tip.len() as isize - 1) as usize;
                let date = dates_for_tip[idx];
                let mut entries: Vec<(&str, f64, f64)> = tip_series
                    .iter()
                    .filter_map(|(code, vals)| {
                        vals.get(idx)
                            .copied()
                            .flatten()
                            .map(|(y, nom)| (code.as_str(), y, nom))
                    })
                    .collect();
                entries.sort_by(|a, b| b.1.total_cmp(&a.1));

                let mut text = format!("{} · Base 1 {base_ccy}", fmt_date_long(date));
                for (code, y, nom) in entries.iter().take(14) {
                    match mode {
                        FxChartMode::PercentChange => {
                            text.push_str(&format!(
                                "\n{code}: {} ({})",
                                fmt_pct(*y),
                                fmt_fx_rate(*nom)
                            ));
                        }
                        FxChartMode::Base100 => {
                            text.push_str(&format!(
                                "\n{code}: {} ({})",
                                fmt_decimal(*y, 2),
                                fmt_fx_rate(*nom)
                            ));
                        }
                        FxChartMode::Nominal => {
                            text.push_str(&format!("\n{code}: {}", fmt_fx_rate(*nom)));
                        }
                    }
                }
                if entries.len() > 14 {
                    text.push_str(&format!("\n… y {} divisas más", entries.len() - 14));
                }
                Some(text)
            };

            let width = ui.available_width().max(240.0);
            let viewport_h = ui.ctx().content_rect().height();
            let plot_h = (viewport_h * 0.38).clamp(230.0, 560.0);
            let mut plot = Plot::new("fx_multi_comparison_plot")
                .height(plot_h)
                .width(width)
                .show_x(true)
                .show_y(true)
                .show_axes([true, true])
                .allow_zoom([true, true])
                .allow_drag([true, true])
                .allow_scroll([true, true])
                .allow_boxed_zoom(true)
                .allow_double_click_reset(true)
                .y_axis_position(HPlacement::Right)
                .y_axis_min_width(84.0)
                .grid_color(pal.grid)
                .cursor_color(pal.cursor)
                .x_grid_spacer(x_grid)
                .x_axis_formatter(x_formatter)
                .y_axis_formatter(y_formatter)
                .label_formatter(tooltip);

            if self.reset_plot {
                plot = plot.reset();
                self.reset_plot = false;
            }
            match self.chart_mode {
                FxChartMode::PercentChange => {
                    plot = plot.include_y(0.0);
                }
                FxChartMode::Base100 => {
                    plot = plot.include_y(100.0);
                }
                FxChartMode::Nominal => {}
            }

            plot.show(ui, |plot_ui| {
                match self.chart_mode {
                    FxChartMode::PercentChange => {
                        plot_ui.hline(
                            HLine::new("0 %", 0.0)
                                .color(pal.guide)
                                .style(LineStyle::dashed_dense())
                                .width(1.0),
                        );
                    }
                    FxChartMode::Base100 => {
                        plot_ui.hline(
                            HLine::new("100", 100.0)
                                .color(pal.guide)
                                .style(LineStyle::dashed_dense())
                                .width(1.0),
                        );
                    }
                    FxChartMode::Nominal => {}
                }

                for s in plotted {
                    plot_ui.line(
                        Line::new(s.code, s.points)
                            .color(s.color)
                            .width(1.8)
                            .allow_hover(false),
                    );
                }
            });

            ui.visuals_mut().extreme_bg_color = prev_extreme;
        });
    }

    fn comparison_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        store: &FxStore,
        rows: &[CurrencyComparisonRow],
        dark_mode: bool,
    ) -> Option<CurrenciesAction> {
        let mut action: Option<CurrenciesAction> = None;
        let mut new_base_to_set: Option<String> = None;
        let mut toggle_in_chart: Option<String> = None;

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Todas las divisas ({})",
                        rows.len()
                    ))
                    .strong()
                    .size(16.0)
                    .color(pal.heading),
                );
                ui.add_space(8.0);
                if ui
                    .selectable_label(
                        self.table_tab == FxTableTab::AllCurrencies,
                        "Tabla comparativa",
                    )
                    .on_hover_text("Comparar tipos de cambio, importes convertidos y variaciones de todas las divisas")
                    .clicked()
                {
                    self.table_tab = FxTableTab::AllCurrencies;
                }
                if ui
                    .selectable_label(
                        self.table_tab == FxTableTab::CrossMatrix,
                        "Matriz cruzada (todas contra todas)",
                    )
                    .on_hover_text("Tabla cruzada 1 FILA = X COLUMNA para comparar múltiples divisas entre sí de un vistazo")
                    .clicked()
                {
                    self.table_tab = FxTableTab::CrossMatrix;
                }

                if self.table_tab == FxTableTab::AllCurrencies {
                    ui.separator();
                    ui.label(RichText::new("Buscar:").size(12.5).color(pal.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter_query)
                            .desired_width(140.0)
                            .hint_text("USD, yen, franco…"),
                    );
                    if !self.filter_query.is_empty() && ui.small_button("×").clicked() {
                        self.filter_query.clear();
                    }

                    ui.label(RichText::new("Orden:").size(12.5).color(pal.muted));
                    egui::ComboBox::from_id_salt("fx_table_sort_combo")
                        .selected_text(self.sort_by.label())
                        .width(148.0)
                        .show_ui(ui, |ui| {
                            for s in [
                                FxSortBy::Catalog,
                                FxSortBy::CodeAsc,
                                FxSortBy::PeriodDesc,
                                FxSortBy::PeriodAsc,
                            ] {
                                ui.selectable_value(&mut self.sort_by, s, s.label());
                            }
                        });
                } else {
                    ui.separator();
                    ui.checkbox(
                        &mut self.matrix_show_all,
                        "Mostrar las ~31 divisas en la matriz",
                    )
                    .on_hover_text(
                        "Desmarcado: muestra la divisa base y las divisas activas en la gráfica. Marcado: matriz completa de todas las divisas.",
                    );
                }
            });

            ui.add_space(8.0);

            match self.table_tab {
                FxTableTab::AllCurrencies => {
                    let q = self.filter_query.trim().to_lowercase();
                    let mut filtered: Vec<&CurrencyComparisonRow> = rows
                        .iter()
                        .filter(|r| {
                            q.is_empty()
                                || r.code.to_lowercase().contains(&q)
                                || r.name.to_lowercase().contains(&q)
                                || r.symbol.to_lowercase().contains(&q)
                        })
                        .collect();

                    match self.sort_by {
                        FxSortBy::Catalog => {}
                        FxSortBy::CodeAsc => filtered.sort_by(|a, b| a.code.cmp(&b.code)),
                        FxSortBy::PeriodDesc => filtered.sort_by(|a, b| {
                            b.change_period_pct
                                .unwrap_or(f64::NEG_INFINITY)
                                .total_cmp(&a.change_period_pct.unwrap_or(f64::NEG_INFINITY))
                        }),
                        FxSortBy::PeriodAsc => filtered.sort_by(|a, b| {
                            a.change_period_pct
                                .unwrap_or(f64::INFINITY)
                                .total_cmp(&b.change_period_pct.unwrap_or(f64::INFINITY))
                        }),
                    }

                    let base = &self.base_currency;
                    let amount_header = format!(
                        "{}",
                        fmt_currency_amount(self.amount_value, base)
                    );

                    let col_gap = ((ui.available_width() - 880.0) / 8.0).clamp(14.0, 42.0);
                    egui::ScrollArea::horizontal()
                        .id_salt("fx_all_table_scroll")
                        .show(ui, |ui| {
                            egui::Grid::new("fx_all_currencies_grid")
                                .num_columns(9)
                                .striped(true)
                                .spacing([col_gap, 7.0])
                                .show(ui, |ui| {
                                    header_cell(ui, pal, "Gráfica");
                                    header_cell(ui, pal, "Divisa");
                                    header_cell(ui, pal, &format!("1 {base} ="));
                                    header_cell(ui, pal, &format!("Inverso (en {base})"));
                                    header_cell(ui, pal, &format!("Equiv. de {amount_header}"));
                                    header_cell(ui, pal, "Var. 1D");
                                    header_cell(ui, pal, &format!("Var. {}", self.range.label()));
                                    header_cell(ui, pal, "Mín. / Máx. rango");
                                    header_cell(ui, pal, "Acciones");
                                    ui.end_row();

                                    for r in filtered {
                                        let sel_idx =
                                            self.selected.iter().position(|c| *c == r.code);
                                        let mut checked = sel_idx.is_some();
                                        ui.horizontal(|ui| {
                                            if ui
                                                .checkbox(&mut checked, "")
                                                .on_hover_text("Incluir o quitar de la gráfica comparativa")
                                                .changed()
                                            {
                                                toggle_in_chart = Some(r.code.clone());
                                            }
                                            if let Some(idx) = sel_idx {
                                                let col = series_color(dark_mode, idx);
                                                ui.colored_label(col, "●");
                                            }
                                        });

                                        // Divisa + nombre
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&r.code)
                                                    .strong()
                                                    .monospace()
                                                    .color(pal.heading),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} ({})",
                                                    r.name, r.symbol
                                                ))
                                                .color(pal.text),
                                            );
                                        });

                                        // Tipo directo
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                fmt_fx_rate(r.latest_rate),
                                                r.code
                                            ))
                                            .monospace()
                                            .strong()
                                            .color(pal.heading),
                                        );

                                        // Tipo inverso
                                        ui.label(
                                            RichText::new(format!(
                                                "1 {} = {} {base}",
                                                r.code,
                                                fmt_fx_rate(r.inverse_rate)
                                            ))
                                            .monospace()
                                            .color(pal.muted),
                                        );

                                        // Importe convertido
                                        ui.label(
                                            RichText::new(fmt_currency_amount(
                                                r.converted_amount,
                                                &r.code,
                                            ))
                                            .monospace()
                                            .strong()
                                            .color(pal.text),
                                        );

                                        // Variación 1 sesión
                                        pct_cell(ui, pal, r.change_1d_pct);

                                        // Variación en el rango
                                        pct_cell(ui, pal, r.change_period_pct);

                                        // Rango mín / máx
                                        ui.label(
                                            RichText::new(format!(
                                                "{} – {}",
                                                fmt_fx_rate(r.period_low),
                                                fmt_fx_rate(r.period_high)
                                            ))
                                            .monospace()
                                            .size(12.0)
                                            .color(pal.muted),
                                        );

                                        // Acciones rápidas
                                        ui.horizontal(|ui| {
                                            if ui
                                                .small_button("Usar base")
                                                .on_hover_text(format!(
                                                    "Establecer {} como divisa base de comparación",
                                                    r.code
                                                ))
                                                .clicked()
                                            {
                                                new_base_to_set = Some(r.code.clone());
                                            }
                                            if ui
                                                .small_button("+ Cartera")
                                                .on_hover_text(format!(
                                                    "Registrar una posición en {} dentro de la pestaña Cartera",
                                                    r.code
                                                ))
                                                .clicked()
                                            {
                                                action = Some(
                                                    CurrenciesAction::AddCurrencyToPortfolio(
                                                        r.code.clone(),
                                                    ),
                                                );
                                            }
                                        });

                                        ui.end_row();
                                    }
                                });
                        });
                }
                FxTableTab::CrossMatrix => {
                    let mut matrix_codes: Vec<String> = Vec::new();
                    matrix_codes.push(self.base_currency.clone());
                    if self.matrix_show_all {
                        for c in store.available_codes() {
                            if !matrix_codes.contains(&c) {
                                matrix_codes.push(c);
                            }
                        }
                    } else {
                        for c in &self.selected {
                            if !matrix_codes.contains(c) {
                                matrix_codes.push(c.clone());
                            }
                        }
                        if matrix_codes.len() < 2 {
                            for c in default_compared_for(&self.base_currency) {
                                if !matrix_codes.contains(&c) {
                                    matrix_codes.push(c);
                                }
                            }
                        }
                    }

                    ui.label(
                        RichText::new(
                            "Lectura: cada celda muestra cuántas unidades de la COLUMNA equivalen a 1 unidad de la FILA (1 FILA = X COLUMNA). Haz clic en cualquier cabecera para fijarla como divisa base.",
                        )
                        .size(12.0)
                        .color(pal.muted),
                    );
                    ui.add_space(6.0);

                    let matrix_h = (ui.ctx().content_rect().height() * 0.50).clamp(300.0, 760.0);
                    egui::ScrollArea::both()
                        .id_salt("fx_cross_matrix_scroll")
                        .max_height(matrix_h)
                        .show(ui, |ui| {
                            egui::Grid::new("fx_cross_matrix_grid")
                                .num_columns(matrix_codes.len() + 1)
                                .striped(true)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    header_cell(ui, pal, "1 FILA ↓ =");
                                    for col_code in &matrix_codes {
                                        let is_base = col_code == &self.base_currency;
                                        if ui
                                            .selectable_label(
                                                is_base,
                                                RichText::new(col_code).strong().monospace(),
                                            )
                                            .on_hover_text(format!(
                                                "{} — clic para usar como divisa base",
                                                currency_name_es(col_code, &store.extra_names)
                                            ))
                                            .clicked()
                                        {
                                            new_base_to_set = Some(col_code.clone());
                                        }
                                    }
                                    ui.end_row();

                                    for row_code in &matrix_codes {
                                        let is_base = row_code == &self.base_currency;
                                        if ui
                                            .selectable_label(
                                                is_base,
                                                RichText::new(format!("1 {row_code}"))
                                                    .strong()
                                                    .monospace(),
                                            )
                                            .on_hover_text(currency_name_es(
                                                row_code,
                                                &store.extra_names,
                                            ))
                                            .clicked()
                                        {
                                            new_base_to_set = Some(row_code.clone());
                                        }

                                        for col_code in &matrix_codes {
                                            if row_code == col_code {
                                                ui.label(
                                                    RichText::new("1").monospace().color(pal.subtle),
                                                );
                                            } else if let Some((rate, d)) =
                                                store.latest_rate(row_code, col_code)
                                            {
                                                let inv = if rate > 0.0 { 1.0 / rate } else { 0.0 };
                                                let tip = format!(
                                                    "1 {row_code} = {} {col_code}\n1 {col_code} = {} {row_code}\nSesión: {}",
                                                    fmt_fx_rate(rate),
                                                    fmt_fx_rate(inv),
                                                    fmt_date_long(d)
                                                );
                                                ui.label(
                                                    RichText::new(fmt_fx_rate(rate))
                                                        .monospace()
                                                        .color(pal.text),
                                                )
                                                .on_hover_text(tip);
                                            } else {
                                                ui.label(RichText::new("—").color(pal.muted));
                                            }
                                        }
                                        ui.end_row();
                                    }
                                });
                        });
                }
            }
        });

        if let Some(code) = toggle_in_chart {
            self.toggle_selected(&code);
        }
        if let Some(base) = new_base_to_set {
            self.set_base(base);
        }
        action
    }
}

fn default_compared_for(base: &str) -> Vec<String> {
    ["EUR", "USD", "GBP", "JPY", "CHF", "CAD", "AUD"]
        .into_iter()
        .filter(|c| !c.eq_ignore_ascii_case(base))
        .take(6)
        .map(str::to_string)
        .collect()
}

fn export_fx_csv_dialog(
    base: &str,
    latest_date: Option<NaiveDate>,
    amount: f64,
    range_label: &str,
    rows: &[CurrencyComparisonRow],
) -> Option<String> {
    let today = Local::now().date_naive().format("%Y%m%d");
    let suggested = format!("divisas_{}_{today}.csv", base.to_ascii_lowercase());
    let mut path = rfd::FileDialog::new()
        .set_title("Exportar comparativa de divisas a CSV")
        .add_filter("CSV", &["csv"])
        .set_file_name(&suggested)
        .save_file()?;
    if path.extension().is_none() {
        path.set_extension("csv");
    }
    let content = fx_comparison_to_csv(base, latest_date, amount, range_label, rows);
    std::fs::write(&path, content.as_bytes()).ok()?;
    Some(format!("Comparativa de divisas exportada en {}", path.display()))
}

fn card_frame(pal: &Palette) -> egui::Frame {
    egui::Frame::NONE
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(16, 12))
}

fn header_cell(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.label(RichText::new(text).strong().size(12.5).color(pal.muted));
}

fn pct_cell(ui: &mut Ui, pal: &Palette, pct: Option<f64>) {
    match pct {
        Some(v) => {
            let color = if v > 0.0001 {
                pal.bull
            } else if v < -0.0001 {
                pal.bear
            } else {
                pal.muted
            };
            ui.label(RichText::new(fmt_pct(v)).monospace().strong().color(color));
        }
        None => {
            ui.label(RichText::new("—").monospace().color(pal.muted));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, Receiver};

    fn mock_fx_server(responses: Vec<(u16, &'static str)>) -> (String, Receiver<String>) {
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

    fn sample_store() -> FxStore {
        let mut store = FxStore::default();
        let mut incoming = BTreeMap::new();

        let mut d1 = BTreeMap::new();
        d1.insert("USD".into(), 1.10);
        d1.insert("GBP".into(), 0.85);
        d1.insert("JPY".into(), 160.0);
        incoming.insert(NaiveDate::from_ymd_opt(2025, 3, 14).unwrap(), d1); // viernes

        let mut d2 = BTreeMap::new();
        d2.insert("USD".into(), 1.05);
        d2.insert("GBP".into(), 0.84);
        d2.insert("JPY".into(), 165.0);
        incoming.insert(NaiveDate::from_ymd_opt(2025, 3, 17).unwrap(), d2); // lunes

        store.merge_rates(incoming);
        store
    }

    #[test]
    fn cross_rates_and_weekend_historical_lookup_are_accurate() {
        let store = sample_store();

        // Última sesión (17 mar 2025): 1 EUR = 1.05 USD -> 1 USD = 1 / 1.05 EUR
        let (usd_eur, date) = store.latest_rate("USD", "EUR").unwrap();
        assert_eq!(date, NaiveDate::from_ymd_opt(2025, 3, 17).unwrap());
        assert!((usd_eur - 1.0 / 1.05).abs() < 1e-9);

        // Tipo cruzado 1 USD -> JPY en la última sesión: 165.0 / 1.05
        let (usd_jpy, _) = store.latest_rate("USD", "JPY").unwrap();
        assert!((usd_jpy - 165.0 / 1.05).abs() < 1e-9);

        // Misma divisa -> 1.0
        assert_eq!(store.latest_rate("GBP", "GBP").unwrap().0, 1.0);

        // Fecha en sábado (15 mar 2025) -> resuelve cierre del viernes 14 mar (1 EUR = 1.10 USD)
        let (hist_rate, sess) = store
            .historical_rate("USD", "EUR", NaiveDate::from_ymd_opt(2025, 3, 15).unwrap())
            .unwrap();
        assert_eq!(sess, NaiveDate::from_ymd_opt(2025, 3, 14).unwrap());
        assert!((hist_rate - 1.0 / 1.10).abs() < 1e-9);

        // Fecha muy antigua fuera del margen de 10 días -> None
        assert!(
            store
                .historical_rate("USD", "EUR", NaiveDate::from_ymd_opt(2020, 1, 1).unwrap())
                .is_none()
        );
    }

    #[test]
    fn comparison_rows_compute_conversions_and_period_changes() {
        let store = sample_store();
        let start = NaiveDate::from_ymd_opt(2025, 3, 1).unwrap();
        let rows = build_comparison_rows(&store, "EUR", start, 1_000.0);

        let usd = rows.iter().find(|r| r.code == "USD").unwrap();
        assert!((usd.latest_rate - 1.05).abs() < 1e-9);
        assert!((usd.converted_amount - 1_050.0).abs() < 1e-9);
        // De 1.10 a 1.05 -> (1.05 - 1.10) / 1.10 * 100
        let expected_pct = (1.05 - 1.10) / 1.10 * 100.0;
        assert!((usd.change_period_pct.unwrap() - expected_pct).abs() < 1e-9);
        assert!((usd.period_low - 1.05).abs() < 1e-9);
        assert!((usd.period_high - 1.10).abs() < 1e-9);
    }

    #[test]
    fn fx_client_fetches_range_and_retries_transient_error() {
        let body = r#"{
            "amount": 1.0,
            "base": "EUR",
            "start_date": "2025-03-14",
            "end_date": "2025-03-17",
            "rates": {
                "2025-03-14": {"USD": 1.088, "GBP": 0.841},
                "2025-03-17": {"USD": 1.092, "GBP": 0.839}
            }
        }"#;
        let (url, reqs) = mock_fx_server(vec![(503, "unavailable"), (200, body)]);
        let client = FxClient::with_base_url(url)
            .unwrap()
            .with_retry_base(Duration::from_millis(1));

        let rates = client
            .fetch_range(
                NaiveDate::from_ymd_opt(2025, 3, 14).unwrap(),
                Some(NaiveDate::from_ymd_opt(2025, 3, 17).unwrap()),
            )
            .unwrap();
        assert_eq!(rates.len(), 2);
        let day = rates
            .get(&NaiveDate::from_ymd_opt(2025, 3, 17).unwrap())
            .unwrap();
        assert_eq!(day.get("USD"), Some(&1.092));
        assert_eq!(day.get("EUR"), Some(&1.0));

        let r1 = reqs.recv().unwrap();
        let r2 = reqs.recv().unwrap();
        assert!(r1.starts_with("GET /2025-03-14..2025-03-17 "));
        assert!(r2.starts_with("GET /2025-03-14..2025-03-17 "));
    }
}

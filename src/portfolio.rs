//! Pestaña «Cartera»: gestión de inversiones por lotes de compra (acciones/ETF y
//! divisas), resolución automática del precio histórico y del tipo de cambio en
//! la fecha de adquisición, cálculo del efecto divisa, visualización en cualquier
//! moneda y valoración neta descontando los impuestos del ahorro en España (IRPF).

use std::collections::BTreeMap;

use chrono::{Local, NaiveDate};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui};
use serde::{Deserialize, Serialize};

use crate::app::{search_assets, short_name};
use crate::format::{decimals_for_price, fmt_date_long, fmt_decimal, fmt_pct, fmt_signed};
use crate::fx::{
    FxStore, currency_name_es, currency_symbol, fmt_currency_amount, fmt_fx_rate,
    fmt_signed_currency_amount,
};
use crate::model::{AssetInfo, Candle};
use crate::storage::{self, clean_symbol};
use crate::theme::Palette;

const MAX_SUGGESTIONS: usize = 8;
/// Margen máximo en días naturales para buscar la sesión bursátil más cercana
/// a la fecha de compra (cubre fines de semana y festivos).
const MAX_HISTORICAL_GAP_DAYS: i64 = 10;

pub fn fmt_eur(value: f64) -> String {
    format!("{} €", fmt_decimal(value, 2))
}

pub fn fmt_usd(value: f64) -> String {
    let dec = decimals_for_price(value);
    if value < 0.0 {
        format!("-$ {}", fmt_decimal(value.abs(), dec))
    } else {
        format!("$ {}", fmt_decimal(value, dec))
    }
}

/// Tipo de inversión registrada en un lote de la cartera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LotKind {
    /// Acción o ETF cotizado en Alpaca (precio de mercado en USD).
    #[default]
    Equity,
    /// Posición directa en una divisa extranjera o efectivo multidivisa.
    Currency,
}

impl LotKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Equity => "equity",
            Self::Currency => "currency",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "currency" | "fx" | "divisa" => Self::Currency,
            _ => Self::Equity,
        }
    }
}

/// Preferencias fiscales y de divisas de la cartera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioConfig {
    /// Tipo de cambio manual de respaldo (1 USD = `usd_to_eur` EUR) cuando `use_auto_fx` está desactivado.
    pub usd_to_eur: f64,
    /// Otras ganancias (+) o pérdidas (−) de la base del ahorro ya realizadas en el año (en EUR).
    pub other_annual_gains_eur: f64,
    /// Código ISO de la divisa principal mostrada en las tarjetas y tablas (`EUR`, `USD`, `GBP`, `CHF`…).
    pub display_currency: String,
    /// Si es `true`, usa automáticamente los tipos de cambio oficiales (BCE) descargados en «Divisas».
    #[serde(default = "default_true")]
    pub use_auto_fx: bool,
    /// Si es `true`, convierte el coste de cada compra con el tipo de cambio histórico de su fecha de adquisición.
    #[serde(default = "default_true")]
    pub use_historical_fx: bool,
}

fn default_true() -> bool {
    true
}

impl Default for PortfolioConfig {
    fn default() -> Self {
        Self {
            usd_to_eur: 0.92,
            other_annual_gains_eur: 0.0,
            display_currency: "EUR".to_string(),
            use_auto_fx: true,
            use_historical_fx: true,
        }
    }
}

/// Datos necesarios para crear o editar un lote de compra.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPortfolioLot {
    pub kind: LotKind,
    pub symbol: String,
    pub shares: f64,
    pub purchase_date: NaiveDate,
    /// Divisa en la que están expresados `manual_price_usd` y `fee_usd` (por defecto `USD` en acciones, `EUR` en divisas).
    pub currency: String,
    pub manual_price_usd: Option<f64>,
    pub fee_usd: f64,
}

/// Lote de compra persistido en la cartera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioLot {
    pub id: i64,
    #[serde(default)]
    pub kind: LotKind,
    pub symbol: String,
    pub shares: f64,
    pub purchase_date: NaiveDate,
    #[serde(default = "default_usd")]
    pub currency: String,
    pub manual_price_usd: Option<f64>,
    pub fee_usd: f64,
}

fn default_usd() -> String {
    "USD".to_string()
}

/// Serie diaria descargada para un símbolo de la cartera.
#[derive(Debug, Clone, Default)]
pub struct SymbolSeries {
    pub candles: Vec<Candle>,
    pub loading: bool,
    pub error: Option<String>,
}

// ------------------------------------------------ fiscalidad España (IRPF) ----

/// Tramos estatales de la Base Imponible del Ahorro en España (IRPF vigente
/// 2025/2026 tras la Ley 7/2024): `(desde_eur, hasta_eur_opcional, tipo, etiqueta)`.
pub const SPANISH_SAVINGS_TAX_BRACKETS: &[(f64, Option<f64>, f64, &str)] = &[
    (0.0, Some(6_000.0), 0.19, "Hasta 6.000 €"),
    (6_000.0, Some(50_000.0), 0.21, "6.000,01 € – 50.000 €"),
    (50_000.0, Some(200_000.0), 0.23, "50.000,01 € – 200.000 €"),
    (200_000.0, Some(300_000.0), 0.27, "200.000,01 € – 300.000 €"),
    (300_000.0, None, 0.30, "Más de 300.000 €"),
];

/// Desglose de un tramo del IRPF del ahorro aplicado a la plusvalía de la cartera.
#[derive(Debug, Clone, PartialEq)]
pub struct IrpfBracketBreakdown {
    pub label: &'static str,
    pub rate_pct: f64,
    pub taxable_eur: f64,
    pub tax_eur: f64,
}

/// Resumen fiscal completo de la simulación de liquidación en España.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanishTaxSummary {
    pub gross_gains_eur: f64,
    pub gross_losses_eur: f64,
    pub net_portfolio_gain_eur: f64,
    pub other_annual_gains_eur: f64,
    pub taxable_portfolio_gain_eur: f64,
    pub estimated_tax_eur: f64,
    pub effective_rate_pct: Option<f64>,
    pub compensable_loss_eur: f64,
    pub brackets: Vec<IrpfBracketBreakdown>,
}

/// Calcula la cuota íntegra del IRPF del ahorro en España para una base liquidable `base_eur >= 0`.
#[cfg(test)]
pub fn calc_spanish_savings_tax_raw(base_eur: f64) -> f64 {
    if !base_eur.is_finite() || base_eur <= 0.0 {
        return 0.0;
    }
    let mut total = 0.0;
    for &(lo, hi_opt, rate, _) in SPANISH_SAVINGS_TAX_BRACKETS {
        if base_eur <= lo {
            break;
        }
        let upper = hi_opt.map_or(base_eur, |hi| base_eur.min(hi));
        let slice = (upper - lo).max(0.0);
        total += slice * rate;
    }
    total
}

/// Calcula el impacto fiscal en España (IRPF base del ahorro) de liquidar la
/// cartera, compensando ganancias y pérdidas entre posiciones y teniendo en
/// cuenta otras ganancias o pérdidas del ahorro ya realizadas en el año.
pub fn compute_spanish_tax(
    gross_gains_eur: f64,
    gross_losses_eur: f64,
    other_annual_gains_eur: f64,
) -> SpanishTaxSummary {
    let gains = if gross_gains_eur.is_finite() {
        gross_gains_eur.max(0.0)
    } else {
        0.0
    };
    let losses = if gross_losses_eur.is_finite() {
        gross_losses_eur.min(0.0)
    } else {
        0.0
    };
    let other = if other_annual_gains_eur.is_finite() {
        other_annual_gains_eur
    } else {
        0.0
    };

    let net_portfolio_gain_eur = gains + losses;
    let prior_positive = other.max(0.0);
    let prior_negative = other.min(0.0);
    let taxable_portfolio_gain_eur = if net_portfolio_gain_eur > 0.0 {
        (net_portfolio_gain_eur + prior_negative).max(0.0)
    } else {
        0.0
    };

    let band_start = prior_positive;
    let band_end = prior_positive + taxable_portfolio_gain_eur;

    let mut brackets = Vec::with_capacity(SPANISH_SAVINGS_TAX_BRACKETS.len());
    let mut estimated_tax_eur = 0.0;

    for &(lo, hi_opt, rate, label) in SPANISH_SAVINGS_TAX_BRACKETS {
        let from = band_start.max(lo);
        let to = match hi_opt {
            Some(hi) => band_end.min(hi),
            None => band_end,
        };
        let taxable_eur = (to - from).max(0.0);
        let tax_eur = taxable_eur * rate;
        estimated_tax_eur += tax_eur;
        brackets.push(IrpfBracketBreakdown {
            label,
            rate_pct: rate * 100.0,
            taxable_eur,
            tax_eur,
        });
    }

    let effective_rate_pct = (net_portfolio_gain_eur > 0.0)
        .then(|| estimated_tax_eur / net_portfolio_gain_eur * 100.0);

    let combined_balance = net_portfolio_gain_eur + other;
    let compensable_loss_eur = if combined_balance < 0.0 {
        combined_balance.abs()
    } else {
        0.0
    };

    SpanishTaxSummary {
        gross_gains_eur: gains,
        gross_losses_eur: losses,
        net_portfolio_gain_eur,
        other_annual_gains_eur: other,
        taxable_portfolio_gain_eur,
        estimated_tax_eur,
        effective_rate_pct,
        compensable_loss_eur,
        brackets,
    }
}

// ----------------------------------------- resolución de precios y divisas ----

/// Origen del precio de compra aplicado a un lote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuyPriceSource {
    /// Precio introducido manualmente por el usuario en `lot.currency`.
    Manual,
    /// Precio de cierre histórico obtenido de Alpaca en la sesión indicada (USD).
    HistoricalClose(NaiveDate),
    /// Tipo de cambio histórico oficial (BCE) para una posición en divisa.
    HistoricalFx(NaiveDate),
    /// Aún no se dispone del precio (descargando o fuera de cobertura histórica).
    Missing,
}

/// Origen del tipo de cambio aplicado para convertir una divisa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxRateSource {
    /// Misma divisa (`1.0`).
    Identity,
    /// Tipo histórico del BCE en la sesión indicada.
    Historical(NaiveDate),
    /// Último tipo disponible del BCE.
    Latest(NaiveDate),
    /// Tipo manual configurado por el usuario (o respaldo sin conexión).
    ManualFallback,
}

impl FxRateSource {
    pub fn label(self) -> String {
        match self {
            Self::Identity => "misma divisa".to_string(),
            Self::Historical(d) => format!("BCE {}", fmt_date_long(d)),
            Self::Latest(d) => format!("BCE actual {}", fmt_date_long(d)),
            Self::ManualFallback => "cambio manual".to_string(),
        }
    }
}

/// Resuelve el factor de conversión `1 from = X to`.
/// Si `purchase_date` es `Some(d)` y `config.use_historical_fx` está activo (en modo automático),
/// busca el tipo de cambio histórico de esa fecha; en caso contrario usa el tipo actual.
pub fn resolve_fx_rate(
    from: &str,
    to: &str,
    purchase_date: Option<NaiveDate>,
    fx: &FxStore,
    config: &PortfolioConfig,
) -> (f64, FxRateSource) {
    let from_u = from.trim().to_ascii_uppercase();
    let to_u = to.trim().to_ascii_uppercase();
    if from_u == to_u {
        return (1.0, FxRateSource::Identity);
    }

    if config.use_auto_fx {
        if config.use_historical_fx
            && let Some(target_d) = purchase_date
            && let Some((rate, sess)) = fx.historical_rate(&from_u, &to_u, target_d)
        {
            return (rate, FxRateSource::Historical(sess));
        }
        if let Some((rate, sess)) = fx.latest_rate(&from_u, &to_u) {
            return (rate, FxRateSource::Latest(sess));
        }
    }

    // Modo manual o respaldo sin conexión: encadena vía EUR usando `config.usd_to_eur` para USD.
    let manual_usd_to_eur = if config.usd_to_eur.is_finite() && config.usd_to_eur > 0.0 {
        config.usd_to_eur
    } else {
        0.92
    };

    let to_eur = |ccy: &str| -> Option<f64> {
        match ccy {
            "EUR" => Some(1.0),
            "USD" => Some(manual_usd_to_eur),
            other => {
                if let (Some(d), true) = (purchase_date, config.use_historical_fx)
                    && let Some((r, _)) = fx.historical_rate(other, "EUR", d)
                {
                    return Some(r);
                }
                fx.latest_rate(other, "EUR").map(|(r, _)| r)
            }
        }
    };

    if let (Some(from_in_eur), Some(to_in_eur)) = (to_eur(&from_u), to_eur(&to_u))
        && to_in_eur > 0.0
    {
        return (from_in_eur / to_in_eur, FxRateSource::ManualFallback);
    }

    (1.0, FxRateSource::ManualFallback)
}

/// Busca el precio de cierre histórico para `purchase_date` en una serie de velas diarias.
pub fn resolve_historical_price(
    candles: &[Candle],
    purchase_date: NaiveDate,
) -> Option<(f64, NaiveDate)> {
    if candles.is_empty() {
        return None;
    }

    let mut best_on_or_before: Option<(f64, NaiveDate, i64)> = None;
    let mut best_after: Option<(f64, NaiveDate, i64)> = None;

    for c in candles {
        let d = c.t.date_naive();
        if d == purchase_date {
            return Some((c.c, d));
        }
        let diff = (purchase_date - d).num_days();
        if diff > 0 && diff <= MAX_HISTORICAL_GAP_DAYS {
            if best_on_or_before.is_none_or(|(_, _, prev_diff)| diff < prev_diff) {
                best_on_or_before = Some((c.c, d, diff));
            }
        } else if diff < 0 && (-diff) <= MAX_HISTORICAL_GAP_DAYS {
            let after_diff = -diff;
            if best_after.is_none_or(|(_, _, prev_diff)| after_diff < prev_diff) {
                best_after = Some((c.c, d, after_diff));
            }
        }
    }

    best_on_or_before
        .map(|(p, d, _)| (p, d))
        .or_else(|| best_after.map(|(p, d, _)| (p, d)))
}

/// Último precio y variación porcentual de la última sesión.
pub fn resolve_current_price(
    candles: &[Candle],
    live_override: Option<f64>,
) -> Option<(f64, Option<f64>)> {
    match (live_override, candles.last()) {
        (Some(live), Some(last)) => {
            let reference = if candles.len() >= 2 {
                candles[candles.len() - 2].c
            } else {
                last.o
            };
            let pct = (reference != 0.0).then(|| (live - reference) / reference * 100.0);
            Some((live, pct))
        }
        (Some(live), None) => Some((live, None)),
        (None, Some(last)) => {
            let reference = if candles.len() >= 2 {
                candles[candles.len() - 2].c
            } else {
                last.o
            };
            let pct = (reference != 0.0).then(|| (last.c - reference) / reference * 100.0);
            Some((last.c, pct))
        }
        (None, None) => None,
    }
}

/// Valoración calculada para un lote concreto teniendo en cuenta las divisas.
#[derive(Debug, Clone)]
pub struct EvaluatedLot {
    pub lot: PortfolioLot,
    /// Divisa nativa de cotización del activo (`USD` para acciones Alpaca, `lot.symbol` para divisas).
    pub asset_currency: String,
    /// Divisa en la que se muestra el precio unitario de compra (`lot.currency` si es manual, `USD` si viene de Alpaca, `EUR` si es divisa auto).
    pub buy_price_currency: String,
    pub buy_price_unit: Option<f64>,
    pub buy_source: BuyPriceSource,
    /// Precio unitario actual (en `USD` para acciones, o en `display_currency` para posiciones de divisa).
    pub current_price_unit: Option<f64>,
    pub current_price_currency: String,
    pub daily_change_pct: Option<f64>,
    /// Tipo de cambio aplicado a la compra (`1 asset_currency = X EUR`) y su fuente.
    pub fx_buy_to_eur: f64,
    pub fx_buy_source: FxRateSource,
    /// Tipo de cambio actual (`1 asset_currency = X EUR`) y su fuente.
    pub fx_now_to_eur: f64,
    pub fx_now_source: FxRateSource,
    pub cost_usd: Option<f64>,
    pub cost_eur: Option<f64>,
    pub cost_display: Option<f64>,
    pub market_value_usd: Option<f64>,
    pub market_value_eur: Option<f64>,
    pub market_value_display: Option<f64>,
    pub gain_usd: Option<f64>,
    pub gain_eur: Option<f64>,
    pub gain_display: Option<f64>,
    /// Parte de la plusvalía/minusvalía en `EUR` atribuible exclusivamente a la variación de la divisa desde la compra.
    pub fx_effect_eur: Option<f64>,
    /// Parte de la plusvalía/minusvalía en `display_currency` atribuible a la variación de la divisa.
    pub fx_effect_display: Option<f64>,
    pub gain_pct: Option<f64>,
    pub weight_pct: Option<f64>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Resumen agrupado de todos los lotes de un mismo símbolo/activo.
#[derive(Debug, Clone)]
pub struct AggregatedPosition {
    pub kind: LotKind,
    pub symbol: String,
    pub asset_currency: String,
    pub lots_count: usize,
    pub first_purchase: NaiveDate,
    pub total_shares: f64,
    pub avg_buy_price_display: Option<f64>,
    pub current_price_unit: Option<f64>,
    pub current_price_currency: String,
    pub daily_change_pct: Option<f64>,
    pub cost_usd: f64,
    pub cost_eur: f64,
    pub cost_display: f64,
    pub market_value_usd: f64,
    pub market_value_eur: f64,
    pub market_value_display: f64,
    pub gain_usd: f64,
    pub gain_eur: f64,
    pub gain_display: f64,
    pub fx_effect_eur: f64,
    pub fx_effect_display: f64,
    pub gain_pct: Option<f64>,
    pub weight_pct: Option<f64>,
    pub complete: bool,
}

/// Valoración global de la cartera antes y después de impuestos en España.
#[derive(Debug, Clone)]
pub struct PortfolioEvaluation {
    pub display_currency: String,
    pub lots: Vec<EvaluatedLot>,
    pub grouped: Vec<AggregatedPosition>,
    pub valued_lots: usize,
    pub pending_lots: usize,
    pub total_cost_usd: f64,
    pub total_cost_eur: f64,
    pub total_cost_display: f64,
    pub gross_value_usd: f64,
    pub gross_value_eur: f64,
    pub gross_value_display: f64,
    pub net_gain_usd: f64,
    pub net_gain_eur: f64,
    pub net_gain_display: f64,
    pub total_fx_effect_eur: f64,
    pub total_fx_effect_display: f64,
    pub net_gain_pct: Option<f64>,
    pub tax: SpanishTaxSummary,
    pub estimated_tax_usd: f64,
    pub estimated_tax_display: f64,
    pub net_value_after_tax_eur: f64,
    pub net_value_after_tax_usd: f64,
    pub net_value_after_tax_display: f64,
    pub net_profit_after_tax_eur: f64,
    pub net_profit_after_tax_usd: f64,
    pub net_profit_after_tax_display: f64,
    pub net_profit_after_tax_pct: Option<f64>,
}

pub fn evaluate_portfolio(
    lots: &[PortfolioLot],
    series_by_symbol: &BTreeMap<String, SymbolSeries>,
    live_prices: &BTreeMap<String, f64>,
    fx: &FxStore,
    config: &PortfolioConfig,
) -> PortfolioEvaluation {
    let disp = {
        let c = config.display_currency.trim().to_ascii_uppercase();
        if c.is_empty() { "EUR".to_string() } else { c }
    };

    let mut evaluated = Vec::with_capacity(lots.len());
    let mut valued_lots = 0usize;
    let mut pending_lots = 0usize;
    let mut total_cost_usd = 0.0;
    let mut total_cost_eur = 0.0;
    let mut total_cost_display = 0.0;
    let mut gross_value_usd = 0.0;
    let mut gross_value_eur = 0.0;
    let mut gross_value_display = 0.0;
    let mut total_fx_effect_eur = 0.0;
    let mut total_fx_effect_display = 0.0;
    let mut gross_gains_eur = 0.0;
    let mut gross_losses_eur = 0.0;

    for lot in lots {
        let lot_ccy = {
            let c = lot.currency.trim().to_ascii_uppercase();
            if c.is_empty() { "USD".to_string() } else { c }
        };

        match lot.kind {
            LotKind::Equity => {
                let series = series_by_symbol.get(&lot.symbol);
                let candles = series.map_or(&[][..], |s| s.candles.as_slice());
                let loading = series.is_some_and(|s| s.loading);
                let error = series.and_then(|s| s.error.clone());

                let (fx_usd_eur_buy, fx_buy_src) =
                    resolve_fx_rate("USD", "EUR", Some(lot.purchase_date), fx, config);
                let (fx_usd_eur_now, fx_now_src) =
                    resolve_fx_rate("USD", "EUR", None, fx, config);
                let (fx_usd_disp_buy, _) =
                    resolve_fx_rate("USD", &disp, Some(lot.purchase_date), fx, config);
                let (fx_usd_disp_now, _) = resolve_fx_rate("USD", &disp, None, fx, config);

                // Coste de adquisición teniendo en cuenta la divisa del precio/comisión en la fecha de compra.
                let (buy_price_unit, buy_price_currency, buy_source, cost_triple) =
                    match lot.manual_price_usd {
                        Some(p) if p.is_finite() && p >= 0.0 => {
                            let total_in_lot_ccy = lot.shares * p + lot.fee_usd;
                            let (r_eur, _) = resolve_fx_rate(
                                &lot_ccy,
                                "EUR",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (r_usd, _) = resolve_fx_rate(
                                &lot_ccy,
                                "USD",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (r_disp, _) = resolve_fx_rate(
                                &lot_ccy,
                                &disp,
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            (
                                Some(p),
                                lot_ccy.clone(),
                                BuyPriceSource::Manual,
                                Some((
                                    total_in_lot_ccy * r_usd,
                                    total_in_lot_ccy * r_eur,
                                    total_in_lot_ccy * r_disp,
                                )),
                            )
                        }
                        _ => match resolve_historical_price(candles, lot.purchase_date) {
                            Some((bp_usd, sess_date)) => {
                                let (fee_r_eur, _) = resolve_fx_rate(
                                    &lot_ccy,
                                    "EUR",
                                    Some(lot.purchase_date),
                                    fx,
                                    config,
                                );
                                let (fee_r_usd, _) = resolve_fx_rate(
                                    &lot_ccy,
                                    "USD",
                                    Some(lot.purchase_date),
                                    fx,
                                    config,
                                );
                                let (fee_r_disp, _) = resolve_fx_rate(
                                    &lot_ccy,
                                    &disp,
                                    Some(lot.purchase_date),
                                    fx,
                                    config,
                                );
                                let c_usd = lot.shares * bp_usd + lot.fee_usd * fee_r_usd;
                                let c_eur = lot.shares * bp_usd * fx_usd_eur_buy
                                    + lot.fee_usd * fee_r_eur;
                                let c_disp = lot.shares * bp_usd * fx_usd_disp_buy
                                    + lot.fee_usd * fee_r_disp;
                                (
                                    Some(bp_usd),
                                    "USD".to_string(),
                                    BuyPriceSource::HistoricalClose(sess_date),
                                    Some((c_usd, c_eur, c_disp)),
                                )
                            }
                            None => (None, "USD".to_string(), BuyPriceSource::Missing, None),
                        },
                    };

                let live = live_prices.get(&lot.symbol).copied();
                let current_info = resolve_current_price(candles, live);
                let current_price_usd = current_info.map(|(p, _)| p);
                let daily_change_pct = current_info.and_then(|(_, pct)| pct);

                let market_triple = current_price_usd.map(|cp| {
                    let v_usd = lot.shares * cp;
                    (v_usd, v_usd * fx_usd_eur_now, v_usd * fx_usd_disp_now)
                });

                let (
                    cost_usd,
                    cost_eur,
                    cost_display,
                    market_value_usd,
                    market_value_eur,
                    market_value_display,
                    gain_usd,
                    gain_eur,
                    gain_display,
                    fx_effect_eur,
                    fx_effect_display,
                    gain_pct,
                    eff_fx_buy_eur,
                ) = match (cost_triple, market_triple) {
                    (Some((c_usd, c_eur, c_disp)), Some((v_usd, v_eur, v_disp))) => {
                        valued_lots += 1;
                        total_cost_usd += c_usd;
                        total_cost_eur += c_eur;
                        total_cost_display += c_disp;
                        gross_value_usd += v_usd;
                        gross_value_eur += v_eur;
                        gross_value_display += v_disp;

                        let g_usd = v_usd - c_usd;
                        let g_eur = v_eur - c_eur;
                        let g_disp = v_disp - c_disp;
                        if g_eur >= 0.0 {
                            gross_gains_eur += g_eur;
                        } else {
                            gross_losses_eur += g_eur;
                        }

                        // Efecto divisa exacto: diferencia entre el valor actual al tipo de hoy
                        // y el valor actual si el tipo de cambio hubiera permanecido igual que en la compra.
                        let implied_buy_eur = if c_usd > 0.0 {
                            c_eur / c_usd
                        } else {
                            fx_usd_eur_buy
                        };
                        let implied_buy_disp = if c_usd > 0.0 {
                            c_disp / c_usd
                        } else {
                            fx_usd_disp_buy
                        };
                        let fx_eff_eur = v_usd * (fx_usd_eur_now - implied_buy_eur);
                        let fx_eff_disp = v_usd * (fx_usd_disp_now - implied_buy_disp);
                        total_fx_effect_eur += fx_eff_eur;
                        total_fx_effect_display += fx_eff_disp;

                        let pct = (c_disp > 0.0).then(|| g_disp / c_disp * 100.0);
                        (
                            Some(c_usd),
                            Some(c_eur),
                            Some(c_disp),
                            Some(v_usd),
                            Some(v_eur),
                            Some(v_disp),
                            Some(g_usd),
                            Some(g_eur),
                            Some(g_disp),
                            Some(fx_eff_eur),
                            Some(fx_eff_disp),
                            pct,
                            implied_buy_eur,
                        )
                    }
                    (c_opt, m_opt) => {
                        pending_lots += 1;
                        (
                            c_opt.map(|t| t.0),
                            c_opt.map(|t| t.1),
                            c_opt.map(|t| t.2),
                            m_opt.map(|t| t.0),
                            m_opt.map(|t| t.1),
                            m_opt.map(|t| t.2),
                            None,
                            None,
                            None,
                            None,
                            None,
                            None,
                            fx_usd_eur_buy,
                        )
                    }
                };

                evaluated.push(EvaluatedLot {
                    lot: lot.clone(),
                    asset_currency: "USD".to_string(),
                    buy_price_currency,
                    buy_price_unit,
                    buy_source,
                    current_price_unit: current_price_usd,
                    current_price_currency: "USD".to_string(),
                    daily_change_pct,
                    fx_buy_to_eur: eff_fx_buy_eur,
                    fx_buy_source: fx_buy_src,
                    fx_now_to_eur: fx_usd_eur_now,
                    fx_now_source: fx_now_src,
                    cost_usd,
                    cost_eur,
                    cost_display,
                    market_value_usd,
                    market_value_eur,
                    market_value_display,
                    gain_usd,
                    gain_eur,
                    gain_display,
                    fx_effect_eur,
                    fx_effect_display,
                    gain_pct,
                    weight_pct: None,
                    loading,
                    error,
                });
            }
            LotKind::Currency => {
                let held_ccy = lot.symbol.trim().to_ascii_uppercase();
                // Comprobar si la divisa ya se puede valorar (EUR y USD siempre tienen respaldo).
                let can_value = matches!(held_ccy.as_str(), "EUR" | "USD")
                    || fx.latest_rate(&held_ccy, "EUR").is_some();

                let (fx_held_eur_buy, fx_buy_src) =
                    resolve_fx_rate(&held_ccy, "EUR", Some(lot.purchase_date), fx, config);
                let (fx_held_eur_now, fx_now_src) =
                    resolve_fx_rate(&held_ccy, "EUR", None, fx, config);
                let (fx_held_usd_buy, _) =
                    resolve_fx_rate(&held_ccy, "USD", Some(lot.purchase_date), fx, config);
                let (fx_held_usd_now, _) =
                    resolve_fx_rate(&held_ccy, "USD", None, fx, config);
                let (fx_held_disp_buy, _) =
                    resolve_fx_rate(&held_ccy, &disp, Some(lot.purchase_date), fx, config);
                let (fx_held_disp_now, _) =
                    resolve_fx_rate(&held_ccy, &disp, None, fx, config);

                if !can_value {
                    pending_lots += 1;
                    evaluated.push(EvaluatedLot {
                        lot: lot.clone(),
                        asset_currency: held_ccy.clone(),
                        buy_price_currency: lot_ccy,
                        buy_price_unit: lot.manual_price_usd,
                        buy_source: BuyPriceSource::Missing,
                        current_price_unit: None,
                        current_price_currency: disp.clone(),
                        daily_change_pct: None,
                        fx_buy_to_eur: 1.0,
                        fx_buy_source: fx_buy_src,
                        fx_now_to_eur: 1.0,
                        fx_now_source: fx_now_src,
                        cost_usd: None,
                        cost_eur: None,
                        cost_display: None,
                        market_value_usd: None,
                        market_value_eur: None,
                        market_value_display: None,
                        gain_usd: None,
                        gain_eur: None,
                        gain_display: None,
                        fx_effect_eur: None,
                        fx_effect_display: None,
                        gain_pct: None,
                        weight_pct: None,
                        loading: fx.loading,
                        error: fx.error.clone(),
                    });
                    continue;
                }

                let (buy_price_unit, buy_price_ccy, buy_src, (c_usd, c_eur, c_disp)) =
                    match lot.manual_price_usd {
                        Some(p) if p.is_finite() && p >= 0.0 => {
                            let total_in_pay = lot.shares * p + lot.fee_usd;
                            let (r_eur, _) = resolve_fx_rate(
                                &lot_ccy,
                                "EUR",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (r_usd, _) = resolve_fx_rate(
                                &lot_ccy,
                                "USD",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (r_disp, _) = resolve_fx_rate(
                                &lot_ccy,
                                &disp,
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            (
                                Some(p),
                                lot_ccy.clone(),
                                BuyPriceSource::Manual,
                                (
                                    total_in_pay * r_usd,
                                    total_in_pay * r_eur,
                                    total_in_pay * r_disp,
                                ),
                            )
                        }
                        _ => {
                            let sess = match fx_buy_src {
                                FxRateSource::Historical(d) | FxRateSource::Latest(d) => d,
                                _ => lot.purchase_date,
                            };
                            let (fee_r_eur, _) = resolve_fx_rate(
                                &lot_ccy,
                                "EUR",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (fee_r_usd, _) = resolve_fx_rate(
                                &lot_ccy,
                                "USD",
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            let (fee_r_disp, _) = resolve_fx_rate(
                                &lot_ccy,
                                &disp,
                                Some(lot.purchase_date),
                                fx,
                                config,
                            );
                            (
                                Some(fx_held_disp_buy),
                                disp.clone(),
                                BuyPriceSource::HistoricalFx(sess),
                                (
                                    lot.shares * fx_held_usd_buy + lot.fee_usd * fee_r_usd,
                                    lot.shares * fx_held_eur_buy + lot.fee_usd * fee_r_eur,
                                    lot.shares * fx_held_disp_buy + lot.fee_usd * fee_r_disp,
                                ),
                            )
                        }
                    };

                let v_usd = lot.shares * fx_held_usd_now;
                let v_eur = lot.shares * fx_held_eur_now;
                let v_disp = lot.shares * fx_held_disp_now;

                valued_lots += 1;
                total_cost_usd += c_usd;
                total_cost_eur += c_eur;
                total_cost_display += c_disp;
                gross_value_usd += v_usd;
                gross_value_eur += v_eur;
                gross_value_display += v_disp;

                let g_usd = v_usd - c_usd;
                let g_eur = v_eur - c_eur;
                let g_disp = v_disp - c_disp;
                if g_eur >= 0.0 {
                    gross_gains_eur += g_eur;
                } else {
                    gross_losses_eur += g_eur;
                }

                // En una tenencia pura de divisa, toda la variación de valor es efecto divisa.
                total_fx_effect_eur += g_eur;
                total_fx_effect_display += g_disp;
                let pct = (c_disp > 0.0).then(|| g_disp / c_disp * 100.0);
                let implied_buy_eur = if lot.shares > 0.0 {
                    c_eur / lot.shares
                } else {
                    fx_held_eur_buy
                };

                evaluated.push(EvaluatedLot {
                    lot: lot.clone(),
                    asset_currency: held_ccy,
                    buy_price_currency: buy_price_ccy,
                    buy_price_unit,
                    buy_source: buy_src,
                    current_price_unit: Some(fx_held_disp_now),
                    current_price_currency: disp.clone(),
                    daily_change_pct: None,
                    fx_buy_to_eur: implied_buy_eur,
                    fx_buy_source: fx_buy_src,
                    fx_now_to_eur: fx_held_eur_now,
                    fx_now_source: fx_now_src,
                    cost_usd: Some(c_usd),
                    cost_eur: Some(c_eur),
                    cost_display: Some(c_disp),
                    market_value_usd: Some(v_usd),
                    market_value_eur: Some(v_eur),
                    market_value_display: Some(v_disp),
                    gain_usd: Some(g_usd),
                    gain_eur: Some(g_eur),
                    gain_display: Some(g_disp),
                    fx_effect_eur: Some(g_eur),
                    fx_effect_display: Some(g_disp),
                    gain_pct: pct,
                    weight_pct: None,
                    loading: false,
                    error: None,
                });
            }
        }
    }

    if gross_value_eur > 0.0 {
        for item in &mut evaluated {
            if let Some(v_eur) = item.market_value_eur {
                item.weight_pct = Some(v_eur / gross_value_eur * 100.0);
            }
        }
    }

    // Agrupación por (tipo, símbolo) para la vista consolidada.
    let mut by_key: BTreeMap<(u8, String), AggregatedPosition> = BTreeMap::new();
    for item in &evaluated {
        let kind_rank = match item.lot.kind {
            LotKind::Equity => 0,
            LotKind::Currency => 1,
        };
        let entry = by_key
            .entry((kind_rank, item.lot.symbol.clone()))
            .or_insert_with(|| AggregatedPosition {
                kind: item.lot.kind,
                symbol: item.lot.symbol.clone(),
                asset_currency: item.asset_currency.clone(),
                lots_count: 0,
                first_purchase: item.lot.purchase_date,
                total_shares: 0.0,
                avg_buy_price_display: None,
                current_price_unit: item.current_price_unit,
                current_price_currency: item.current_price_currency.clone(),
                daily_change_pct: item.daily_change_pct,
                cost_usd: 0.0,
                cost_eur: 0.0,
                cost_display: 0.0,
                market_value_usd: 0.0,
                market_value_eur: 0.0,
                market_value_display: 0.0,
                gain_usd: 0.0,
                gain_eur: 0.0,
                gain_display: 0.0,
                fx_effect_eur: 0.0,
                fx_effect_display: 0.0,
                gain_pct: None,
                weight_pct: None,
                complete: true,
            });
        entry.lots_count += 1;
        if item.lot.purchase_date < entry.first_purchase {
            entry.first_purchase = item.lot.purchase_date;
        }
        entry.total_shares += item.lot.shares;
        if entry.current_price_unit.is_none() {
            entry.current_price_unit = item.current_price_unit;
            entry.daily_change_pct = item.daily_change_pct;
        }
        match (
            item.cost_usd,
            item.cost_eur,
            item.cost_display,
            item.market_value_usd,
            item.market_value_eur,
            item.market_value_display,
        ) {
            (
                Some(c_usd),
                Some(c_eur),
                Some(c_disp),
                Some(v_usd),
                Some(v_eur),
                Some(v_disp),
            ) => {
                entry.cost_usd += c_usd;
                entry.cost_eur += c_eur;
                entry.cost_display += c_disp;
                entry.market_value_usd += v_usd;
                entry.market_value_eur += v_eur;
                entry.market_value_display += v_disp;
                entry.fx_effect_eur += item.fx_effect_eur.unwrap_or(0.0);
                entry.fx_effect_display += item.fx_effect_display.unwrap_or(0.0);
            }
            _ => {
                entry.complete = false;
            }
        }
    }

    let mut grouped: Vec<AggregatedPosition> = by_key
        .into_values()
        .map(|mut pos| {
            if pos.total_shares > 0.0 && pos.cost_display > 0.0 {
                pos.avg_buy_price_display = Some(pos.cost_display / pos.total_shares);
            }
            pos.gain_usd = pos.market_value_usd - pos.cost_usd;
            pos.gain_eur = pos.market_value_eur - pos.cost_eur;
            pos.gain_display = pos.market_value_display - pos.cost_display;
            pos.gain_pct =
                (pos.cost_display > 0.0).then(|| pos.gain_display / pos.cost_display * 100.0);
            if gross_value_eur > 0.0 && pos.market_value_eur > 0.0 {
                pos.weight_pct = Some(pos.market_value_eur / gross_value_eur * 100.0);
            }
            pos
        })
        .collect();
    grouped.sort_by(|a, b| {
        b.market_value_eur
            .total_cmp(&a.market_value_eur)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });

    let net_gain_usd = gross_value_usd - total_cost_usd;
    let net_gain_eur = gross_value_eur - total_cost_eur;
    let net_gain_display = gross_value_display - total_cost_display;
    let net_gain_pct =
        (total_cost_display > 0.0).then(|| net_gain_display / total_cost_display * 100.0);

    // El IRPF español siempre se liquida en euros (AEAT) y su cuota equivalente se convierte al tipo actual.
    let tax = compute_spanish_tax(
        gross_gains_eur,
        gross_losses_eur,
        config.other_annual_gains_eur,
    );
    let (eur_to_usd_now, _) = resolve_fx_rate("EUR", "USD", None, fx, config);
    let (eur_to_disp_now, _) = resolve_fx_rate("EUR", &disp, None, fx, config);

    let estimated_tax_usd = tax.estimated_tax_eur * eur_to_usd_now;
    let estimated_tax_display = tax.estimated_tax_eur * eur_to_disp_now;

    let net_value_after_tax_eur = gross_value_eur - tax.estimated_tax_eur;
    let net_value_after_tax_usd = gross_value_usd - estimated_tax_usd;
    let net_value_after_tax_display = gross_value_display - estimated_tax_display;

    let net_profit_after_tax_eur = net_gain_eur - tax.estimated_tax_eur;
    let net_profit_after_tax_usd = net_gain_usd - estimated_tax_usd;
    let net_profit_after_tax_display = net_gain_display - estimated_tax_display;
    let net_profit_after_tax_pct = (total_cost_display > 0.0)
        .then(|| net_profit_after_tax_display / total_cost_display * 100.0);

    PortfolioEvaluation {
        display_currency: disp,
        lots: evaluated,
        grouped,
        valued_lots,
        pending_lots,
        total_cost_usd,
        total_cost_eur,
        total_cost_display,
        gross_value_usd,
        gross_value_eur,
        gross_value_display,
        net_gain_usd,
        net_gain_eur,
        net_gain_display,
        total_fx_effect_eur,
        total_fx_effect_display,
        net_gain_pct,
        tax,
        estimated_tax_usd,
        estimated_tax_display,
        net_value_after_tax_eur,
        net_value_after_tax_usd,
        net_value_after_tax_display,
        net_profit_after_tax_eur,
        net_profit_after_tax_usd,
        net_profit_after_tax_display,
        net_profit_after_tax_pct,
    }
}

// ----------------------------------------- análisis de fechas, números y CSV ----

/// Interpreta un número escrito tanto con coma decimal española (`1.234,56` o `12,5`)
/// como con punto anglosajón (`1234.56` o `12.5`).
pub fn parse_flexible_number(input: &str) -> Option<f64> {
    let s = input.trim().replace(' ', "");
    if s.is_empty() {
        return None;
    }
    let normalized = match (s.rfind(','), s.rfind('.')) {
        (Some(c_pos), Some(d_pos)) => {
            if c_pos > d_pos {
                s.replace('.', "").replace(',', ".")
            } else {
                s.replace(',', "")
            }
        }
        (Some(_), None) => {
            if s.matches(',').count() > 1 {
                return None;
            }
            s.replace(',', ".")
        }
        (None, Some(_)) => {
            if s.matches('.').count() > 1 {
                s.replace('.', "")
            } else {
                s
            }
        }
        (None, None) => s,
    };
    let val: f64 = normalized.parse().ok()?;
    val.is_finite().then_some(val)
}

/// Acepta fechas en formato español `DD/MM/AAAA` (o `DD-MM-AAAA`) e ISO `AAAA-MM-DD`.
pub fn parse_flexible_date(input: &str) -> Result<NaiveDate, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Indica la fecha en la que compraste los títulos.".to_string());
    }
    let parts: Vec<&str> = trimmed.split(['/', '-', '.']).collect();
    if parts.len() != 3 {
        return Err(
            "Fecha no válida. Usa el formato DD/MM/AAAA (por ejemplo 15/03/2024) o AAAA-MM-DD."
                .to_string(),
        );
    }
    let p0: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| "El día o año de la fecha no es un número válido.".to_string())?;
    let p1: u32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| "El mes de la fecha no es válido (1 a 12).".to_string())?;
    let p2: i32 = parts[2]
        .trim()
        .parse()
        .map_err(|_| "El año o día de la fecha no es un número válido.".to_string())?;

    let (year, month, day) = if parts[0].trim().len() == 4 || p0 > 31 {
        (p0, p1, u32::try_from(p2).unwrap_or(0))
    } else {
        (p2, p1, u32::try_from(p0).unwrap_or(0))
    };

    if !(1970..=2100).contains(&year) {
        return Err(format!(
            "El año «{year}» está fuera de rango. Escribe el año con 4 cifras (por ejemplo 2024)."
        ));
    }

    NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| {
        format!("La fecha «{trimmed}» no existe en el calendario. Revisa el día y el mes.")
    })
}

/// Exporta la valoración multidivisa de la cartera y el resumen fiscal a CSV (con BOM UTF-8).
pub fn portfolio_to_csv(eval: &PortfolioEvaluation, config: &PortfolioConfig) -> String {
    let disp = &eval.display_currency;
    let mut out = String::with_capacity(640 + eval.lots.len() * 180);
    out.push('\u{feff}');
    out.push_str(&format!(
        "tipo,simbolo,divisa_activo,fecha_compra,cantidad,origen_precio_compra,precio_compra,divisa_compra,comision,tc_compra_a_eur,tc_actual_a_eur,coste_eur,valor_bruto_eur,plusvalia_eur,efecto_divisa_eur,valor_bruto_{disp},rentabilidad_pct\n"
    ));
    for item in &eval.lots {
        let kind_str = item.lot.kind.key();
        let src = match item.buy_source {
            BuyPriceSource::Manual => "manual".to_string(),
            BuyPriceSource::HistoricalClose(d) => format!("alpaca_{d}"),
            BuyPriceSource::HistoricalFx(d) => format!("bce_{d}"),
            BuyPriceSource::Missing => "pendiente".to_string(),
        };
        out.push_str(kind_str);
        out.push(',');
        out.push_str(&item.lot.symbol);
        out.push(',');
        out.push_str(&item.asset_currency);
        out.push(',');
        out.push_str(&item.lot.purchase_date.format("%Y-%m-%d").to_string());
        out.push(',');
        out.push_str(&format!("{}", item.lot.shares));
        out.push(',');
        out.push_str(&src);
        out.push(',');
        if let Some(v) = item.buy_price_unit {
            out.push_str(&format!("{v:.4}"));
        }
        out.push(',');
        out.push_str(&item.buy_price_currency);
        out.push(',');
        out.push_str(&format!("{:.2}", item.lot.fee_usd));
        out.push(',');
        out.push_str(&format!("{:.6}", item.fx_buy_to_eur));
        out.push(',');
        out.push_str(&format!("{:.6}", item.fx_now_to_eur));
        out.push(',');
        if let Some(v) = item.cost_eur {
            out.push_str(&format!("{v:.2}"));
        }
        out.push(',');
        if let Some(v) = item.market_value_eur {
            out.push_str(&format!("{v:.2}"));
        }
        out.push(',');
        if let Some(v) = item.gain_eur {
            out.push_str(&format!("{v:.2}"));
        }
        out.push(',');
        if let Some(v) = item.fx_effect_eur {
            out.push_str(&format!("{v:.2}"));
        }
        out.push(',');
        if let Some(v) = item.market_value_display {
            out.push_str(&format!("{v:.2}"));
        }
        out.push(',');
        if let Some(v) = item.gain_pct {
            out.push_str(&format!("{v:.2}"));
        }
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&format!(
        "resumen_fiscal_espana,modo_divisa,{}\n",
        if config.use_auto_fx {
            "bce_automatico"
        } else {
            "manual"
        }
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,cambio_historico_compra,{}\n",
        config.use_historical_fx
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,capital_invertido_eur,{:.2}\n",
        eval.total_cost_eur
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,valor_bruto_eur,{:.2}\n",
        eval.gross_value_eur
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,plusvalia_neta_cartera_eur,{:.2}\n",
        eval.net_gain_eur
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,efecto_divisa_total_eur,{:.2}\n",
        eval.total_fx_effect_eur
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,irpf_estimado_eur,{:.2}\n",
        eval.tax.estimated_tax_eur
    ));
    out.push_str(&format!(
        "resumen_fiscal_espana,valor_neto_tras_impuestos_eur,{:.2}\n",
        eval.net_value_after_tax_eur
    ));
    out
}

// --------------------------------------------------------- interfaz egui ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TableMode {
    #[default]
    ByLot,
    GroupedBySymbol,
}

/// Acción solicitada desde la pestaña de cartera hacia la aplicación principal.
#[derive(Debug, Clone)]
pub enum PortfolioAction {
    /// Abrir la gráfica de velas de este símbolo.
    OpenChart(String),
    /// Abrir la pestaña «Divisas» para comparar tipos de cambio.
    OpenCurrencies,
    /// Sincronizar las velas históricas/actuales y los tipos de cambio.
    SyncPrices { force_refresh: bool },
    /// Mostrar un aviso temporal de éxito en la aplicación.
    Notice(String),
}

/// Estado interactivo de la pestaña «Cartera».
pub struct PortfolioState {
    pub lots: Vec<PortfolioLot>,
    pub config: PortfolioConfig,
    pub series: BTreeMap<String, SymbolSeries>,

    // Formulario de alta / edición
    editing_id: Option<i64>,
    kind_input: LotKind,
    symbol_input: String,
    currency_lot_code: String,
    lot_pay_currency: String,
    shares_input: String,
    date_input: String,
    price_input: String,
    fee_input: String,
    form_error: Option<String>,
    symbol_edit_id: Option<egui::Id>,
    suggestions_rect: Option<egui::Rect>,

    // Campos de configuración fiscal
    fx_input: String,
    other_gains_input: String,

    // Modo de tabla
    table_mode: TableMode,
}

impl PortfolioState {
    pub fn load_or_default() -> Self {
        let (lots, config) = storage::load_portfolio().unwrap_or_default();
        let today = Local::now().date_naive();
        let fx_input = fmt_decimal(config.usd_to_eur, 4);
        let other_gains_input = fmt_decimal(config.other_annual_gains_eur, 2);
        Self {
            lots,
            config,
            series: BTreeMap::new(),
            editing_id: None,
            kind_input: LotKind::Equity,
            symbol_input: String::new(),
            currency_lot_code: "USD".to_string(),
            lot_pay_currency: "USD".to_string(),
            shares_input: String::new(),
            date_input: today.format("%d/%m/%Y").to_string(),
            price_input: String::new(),
            fee_input: String::new(),
            form_error: None,
            symbol_edit_id: None,
            suggestions_rect: None,
            fx_input,
            other_gains_input,
            table_mode: TableMode::ByLot,
        }
    }

    /// Para cada acción/ETF en cartera (`LotKind::Equity`), devuelve su primera fecha de compra.
    pub fn earliest_date_by_symbol(&self) -> BTreeMap<String, NaiveDate> {
        let mut map: BTreeMap<String, NaiveDate> = BTreeMap::new();
        for lot in &self.lots {
            if lot.kind != LotKind::Equity {
                continue;
            }
            map.entry(lot.symbol.clone())
                .and_modify(|d| {
                    if lot.purchase_date < *d {
                        *d = lot.purchase_date;
                    }
                })
                .or_insert(lot.purchase_date);
        }
        map
    }

    /// Fecha de compra más antigua de toda la cartera (acciones + divisas), para cubrir el histórico FX.
    pub fn earliest_purchase_date(&self) -> Option<NaiveDate> {
        self.lots.iter().map(|l| l.purchase_date).min()
    }

    pub fn is_any_loading(&self) -> bool {
        self.series.values().any(|s| s.loading)
    }

    /// Precarga el formulario para registrar una posición directa en la divisa indicada.
    pub fn prefill_currency_lot(&mut self, code: &str) {
        self.reset_form();
        self.kind_input = LotKind::Currency;
        self.currency_lot_code = code.trim().to_ascii_uppercase();
        self.lot_pay_currency = "EUR".to_string();
    }

    fn reset_form(&mut self) {
        self.editing_id = None;
        self.kind_input = LotKind::Equity;
        self.symbol_input.clear();
        self.currency_lot_code = "USD".to_string();
        self.lot_pay_currency = "USD".to_string();
        self.shares_input.clear();
        self.date_input = Local::now().date_naive().format("%d/%m/%Y").to_string();
        self.price_input.clear();
        self.fee_input.clear();
        self.form_error = None;
    }

    fn start_editing(&mut self, lot: &PortfolioLot) {
        self.editing_id = Some(lot.id);
        self.kind_input = lot.kind;
        match lot.kind {
            LotKind::Equity => {
                self.symbol_input = lot.symbol.clone();
            }
            LotKind::Currency => {
                self.currency_lot_code = lot.symbol.clone();
            }
        }
        self.lot_pay_currency = lot.currency.clone();
        self.shares_input = trim_trailing_zeros(&fmt_decimal(lot.shares, 6));
        self.date_input = lot.purchase_date.format("%d/%m/%Y").to_string();
        self.price_input = lot
            .manual_price_usd
            .map(|p| fmt_decimal(p, decimals_for_price(p)))
            .unwrap_or_default();
        self.fee_input = if lot.fee_usd > 0.0 {
            fmt_decimal(lot.fee_usd, 2)
        } else {
            String::new()
        };
        self.form_error = None;
    }

    fn submit_form(&mut self) -> Option<PortfolioAction> {
        let symbol = match self.kind_input {
            LotKind::Equity => {
                let Some(sym) = clean_symbol(&self.symbol_input) else {
                    self.form_error = Some(if self.symbol_input.trim().is_empty() {
                        "Escribe el ticker del valor (por ejemplo AAPL, MSFT o NVDA).".to_string()
                    } else {
                        format!(
                            "Símbolo no válido: «{}». Usa letras, números, puntos o guiones.",
                            self.symbol_input.trim()
                        )
                    });
                    return None;
                };
                sym
            }
            LotKind::Currency => {
                let c = self.currency_lot_code.trim().to_ascii_uppercase();
                if c.is_empty() {
                    self.form_error = Some("Selecciona una divisa.".to_string());
                    return None;
                }
                c
            }
        };

        let Some(shares) = parse_flexible_number(&self.shares_input) else {
            self.form_error = Some(match self.kind_input {
                LotKind::Equity => {
                    "Indica cuántos títulos compraste (por ejemplo 10 o 2,5).".to_string()
                }
                LotKind::Currency => {
                    "Indica el importe adquirido en esa divisa (por ejemplo 1.500).".to_string()
                }
            });
            return None;
        };
        if shares <= 0.0 {
            self.form_error = Some("La cantidad debe ser mayor que cero.".to_string());
            return None;
        }

        let purchase_date = match parse_flexible_date(&self.date_input) {
            Ok(d) => d,
            Err(msg) => {
                self.form_error = Some(msg);
                return None;
            }
        };
        let today = Local::now().date_naive();
        if purchase_date > today {
            self.form_error = Some(format!(
                "La fecha de compra ({}) no puede estar en el futuro.",
                fmt_date_long(purchase_date)
            ));
            return None;
        }

        let manual_price_usd = if self.price_input.trim().is_empty() {
            None
        } else {
            match parse_flexible_number(&self.price_input) {
                Some(p) if p >= 0.0 => Some(p),
                _ => {
                    self.form_error = Some(format!(
                        "El precio de compra no es válido. Déjalo vacío para usar el valor histórico automático o escribe un importe en {}.",
                        self.lot_pay_currency
                    ));
                    return None;
                }
            }
        };

        let fee_usd = if self.fee_input.trim().is_empty() {
            0.0
        } else {
            match parse_flexible_number(&self.fee_input) {
                Some(f) if f >= 0.0 => f,
                _ => {
                    self.form_error =
                        Some("La comisión debe ser cero o un importe positivo.".to_string());
                    return None;
                }
            }
        };

        let new_lot = NewPortfolioLot {
            kind: self.kind_input,
            symbol,
            shares,
            purchase_date,
            currency: self.lot_pay_currency.clone(),
            manual_price_usd,
            fee_usd,
        };

        let res = if let Some(id) = self.editing_id {
            storage::update_portfolio_lot(id, &new_lot).map(|updated| {
                if let Some(slot) = self.lots.iter_mut().find(|l| l.id == id) {
                    *slot = updated;
                }
            })
        } else {
            storage::insert_portfolio_lot(&new_lot).map(|created| {
                self.lots.push(created);
            })
        };

        match res {
            Ok(()) => {
                self.lots
                    .sort_by(|a, b| a.purchase_date.cmp(&b.purchase_date).then(a.id.cmp(&b.id)));
                self.reset_form();
                Some(PortfolioAction::SyncPrices {
                    force_refresh: false,
                })
            }
            Err(e) => {
                self.form_error = Some(format!("No se pudo guardar la inversión: {e:#}"));
                None
            }
        }
    }

    /// Dibuja la pestaña «Cartera» completa teniendo en cuenta las divisas.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        active_chart_symbol: Option<&str>,
        live_prices: &BTreeMap<String, f64>,
        fx: &FxStore,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let eval = evaluate_portfolio(&self.lots, &self.series, live_prices, fx, &self.config);
        let any_loading = self.is_any_loading() || fx.loading;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);

                // Cabecera + botones de refresco y exportación CSV.
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Mi cartera · Valoración multidivisa e IRPF (España)")
                            .strong()
                            .size(22.0)
                            .color(pal.heading),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.lots.is_empty(),
                                egui::Button::new("Exportar CSV…"),
                            )
                            .on_hover_text(
                                "Guardar las posiciones, tipos de cambio aplicados, efecto divisa y cálculo de IRPF en CSV",
                            )
                            .clicked()
                            && let Some(msg) = export_portfolio_csv_dialog(&eval, &self.config)
                        {
                            action = Some(PortfolioAction::Notice(msg));
                        }

                        if ui
                            .add_enabled(
                                !any_loading && !self.lots.is_empty(),
                                egui::Button::new(RichText::new("Actualizar precios y divisas").strong()),
                            )
                            .on_hover_text(
                                "Consultar las cotizaciones históricas/actuales en Alpaca y los tipos de cambio del BCE",
                            )
                            .clicked()
                        {
                            action = Some(PortfolioAction::SyncPrices {
                                force_refresh: true,
                            });
                        }
                        if any_loading {
                            ui.spinner();
                            ui.label(
                                RichText::new("Actualizando cotizaciones y divisas…")
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Calcula el valor real de tus acciones y posiciones en divisas teniendo en cuenta tanto la cotización del activo como la evolución del tipo de cambio entre la fecha de compra y hoy (efecto divisa), descontando el IRPF del ahorro en España (19 % – 30 %).",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(10.0);

                // Barra de configuración de divisas y parámetros fiscales.
                if let Some(act) = self.fiscal_bar_ui(ui, pal, fx) {
                    action = Some(act);
                }
                ui.add_space(10.0);

                // Tarjetas de resumen con efecto divisa y valor neto tras IRPF.
                summary_cards_ui(ui, pal, &eval);
                ui.add_space(12.0);

                // Formulario para añadir o editar compras (acciones/ETF o divisas).
                if let Some(act) = self.form_card_ui(ui, pal, assets, active_chart_symbol, fx) {
                    action = Some(act);
                }
                ui.add_space(12.0);

                // Tabla de posiciones.
                if let Some(act) = self.positions_card_ui(ui, pal, &eval) {
                    action = Some(act);
                }
                ui.add_space(12.0);

                // Desglose por tramos del IRPF del ahorro en España.
                tax_breakdown_card_ui(ui, pal, &eval);
                ui.add_space(10.0);
            });

        action
    }

    fn fiscal_bar_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        fx: &FxStore,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let mut config_changed = false;
        let all_codes = fx.available_codes();

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Divisas y fiscalidad")
                        .strong()
                        .size(14.0)
                        .color(pal.heading),
                );
                ui.separator();

                // Modo de tipo de cambio: Automático (BCE) vs Manual
                ui.label(RichText::new("Tipos de cambio:").size(13.0).color(pal.muted));
                if ui
                    .selectable_label(self.config.use_auto_fx, "Automático (BCE)")
                    .on_hover_text(
                        "Utiliza automáticamente los tipos de cambio oficiales del BCE (actuales e históricos) de la pestaña Divisas",
                    )
                    .clicked()
                    && !self.config.use_auto_fx
                {
                    self.config.use_auto_fx = true;
                    config_changed = true;
                }
                if ui
                    .selectable_label(!self.config.use_auto_fx, "Manual")
                    .on_hover_text("Fijar manualmente un tipo de cambio USD → EUR para simulaciones")
                    .clicked()
                    && self.config.use_auto_fx
                {
                    self.config.use_auto_fx = false;
                    config_changed = true;
                }

                if self.config.use_auto_fx {
                    if let Some((usd_eur, date)) = fx.latest_rate("USD", "EUR") {
                        ui.label(
                            RichText::new(format!("1 $ = {} €", fmt_fx_rate(usd_eur)))
                                .monospace()
                                .strong()
                                .size(13.0)
                                .color(pal.heading),
                        )
                        .on_hover_text(format!(
                            "Referencia BCE del {} · Inverso: 1 € = {} $",
                            fmt_date_long(date),
                            fmt_fx_rate(1.0 / usd_eur)
                        ));
                    } else if fx.loading {
                        ui.spinner();
                    }

                    if ui
                        .checkbox(
                            &mut self.config.use_historical_fx,
                            "Cambio histórico en compra",
                        )
                        .on_hover_text(
                            "Convierte el coste de adquisición con el tipo de cambio vigente el día de la compra y el valor actual con el tipo de cambio de hoy (calculando el efecto divisa real y la ganancia patrimonial según criterio AEAT).",
                        )
                        .changed()
                    {
                        config_changed = true;
                    }

                    if ui
                        .small_button("Comparar divisas →")
                        .on_hover_text("Abrir la pestaña Divisas")
                        .clicked()
                    {
                        action = Some(PortfolioAction::OpenCurrencies);
                    }
                } else {
                    ui.label(RichText::new("1 $ =").size(13.0).color(pal.muted));
                    let fx_resp = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.fx_input)
                                .desired_width(68.0)
                                .hint_text("0,9200"),
                        )
                        .on_hover_text("Tipo de cambio manual 1 USD a EUR");
                    ui.label(RichText::new("€").size(13.0).color(pal.text));
                    if fx_resp.changed()
                        && let Some(v) = parse_flexible_number(&self.fx_input)
                        && (0.0001..=1000.0).contains(&v)
                    {
                        self.config.usd_to_eur = v;
                        config_changed = true;
                    }
                    if fx_resp.lost_focus() {
                        self.fx_input = fmt_decimal(self.config.usd_to_eur, 4);
                    }
                }

                ui.separator();
                ui.label(
                    RichText::new("Otras rentas ahorro año:")
                        .size(13.0)
                        .color(pal.muted),
                );
                let other_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.other_gains_input)
                            .desired_width(82.0)
                            .hint_text("0,00"),
                    )
                    .on_hover_text(
                        "Opcional: otras plusvalías (+), dividendos (+) o pérdidas (−) de la base del ahorro ya realizados este año en euros.",
                    );
                ui.label(RichText::new("€").size(13.0).color(pal.text));
                if other_resp.changed() {
                    if self.other_gains_input.trim().is_empty()
                        || self.other_gains_input.trim() == "-"
                    {
                        self.config.other_annual_gains_eur = 0.0;
                        config_changed = true;
                    } else if let Some(v) = parse_flexible_number(&self.other_gains_input) {
                        self.config.other_annual_gains_eur = v;
                        config_changed = true;
                    }
                }
                if other_resp.lost_focus() {
                    self.other_gains_input = fmt_decimal(self.config.other_annual_gains_eur, 2);
                }

                ui.separator();
                ui.label(RichText::new("Mostrar en:").size(13.0).color(pal.muted));
                for quick in ["EUR", "USD"] {
                    let active = self.config.display_currency.eq_ignore_ascii_case(quick);
                    let lbl = format!("{quick} ({})", currency_symbol(quick));
                    if ui
                        .selectable_label(active, lbl)
                        .on_hover_text("Cambiar la divisa de valoración mostrada en tarjetas y tablas (el IRPF español se calcula siempre sobre euros)")
                        .clicked()
                        && !active
                    {
                        self.config.display_currency = quick.to_string();
                        config_changed = true;
                    }
                }

                let mut chosen_disp = self.config.display_currency.clone();
                let combo_label = format!(
                    "{} ({})",
                    chosen_disp,
                    currency_symbol(&chosen_disp)
                );
                egui::ComboBox::from_id_salt("portfolio_display_currency_combo")
                    .selected_text(combo_label)
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        for code in &all_codes {
                            let label = format!(
                                "{code} · {} ({})",
                                currency_name_es(code, &fx.extra_names),
                                currency_symbol(code)
                            );
                            ui.selectable_value(&mut chosen_disp, code.clone(), label);
                        }
                    });
                if chosen_disp != self.config.display_currency {
                    self.config.display_currency = chosen_disp;
                    config_changed = true;
                }
            });
        });

        if config_changed {
            let _ = storage::save_portfolio_config(&self.config);
        }
        action
    }

    fn form_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        active_chart_symbol: Option<&str>,
        fx: &FxStore,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let mut edit_rect = egui::Rect::NOTHING;
        let mut submit = false;
        let is_editing = self.editing_id.is_some();
        let all_codes = fx.available_codes();

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let title = if is_editing {
                    "Editar compra"
                } else {
                    "Añadir inversión"
                };
                ui.label(RichText::new(title).strong().size(16.0).color(pal.heading));
                ui.add_space(8.0);

                if ui
                    .selectable_label(self.kind_input == LotKind::Equity, "Acción / ETF")
                    .on_hover_text("Valor cotizado en bolsa (cotizaciones históricas y actuales vía Alpaca)")
                    .clicked()
                    && self.kind_input != LotKind::Equity
                {
                    self.kind_input = LotKind::Equity;
                    self.lot_pay_currency = "USD".to_string();
                }
                if ui
                    .selectable_label(self.kind_input == LotKind::Currency, "Divisa / Efectivo")
                    .on_hover_text("Posición en moneda extranjera o liquidez multidivisa valorada con los tipos de cambio del BCE")
                    .clicked()
                    && self.kind_input != LotKind::Currency
                {
                    self.kind_input = LotKind::Currency;
                    self.lot_pay_currency = "EUR".to_string();
                }

                if self.kind_input == LotKind::Equity
                    && let Some(sym) = active_chart_symbol
                    && self.symbol_input.trim() != sym
                {
                    ui.add_space(6.0);
                    if ui
                        .small_button(format!("Usar {sym}"))
                        .on_hover_text("Rellenar con el símbolo abierto actualmente en la gráfica")
                        .clicked()
                    {
                        self.symbol_input = sym.to_string();
                    }
                }
            });
            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 28.0;

                match self.kind_input {
                    LotKind::Equity => {
                        ui.label(RichText::new("Símbolo").size(13.0).color(pal.muted));
                        let sym_resp = ui
                            .add(
                                egui::TextEdit::singleline(&mut self.symbol_input)
                                    .desired_width(84.0)
                                    .hint_text("AAPL")
                                    .char_limit(15)
                                    .margin(egui::Margin::symmetric(5, 5)),
                            )
                            .on_hover_text(
                                "Ticker de la acción o ETF en Alpaca (p. ej. AAPL, MSFT, SPY)",
                            );
                        edit_rect = sym_resp.rect;
                        self.symbol_edit_id = Some(sym_resp.id);
                        if sym_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submit = true;
                        }

                        ui.label(RichText::new("Títulos").size(13.0).color(pal.muted));
                    }
                    LotKind::Currency => {
                        ui.label(RichText::new("Divisa").size(13.0).color(pal.muted));
                        let selected_lbl = format!(
                            "{} · {}",
                            self.currency_lot_code,
                            currency_name_es(&self.currency_lot_code, &fx.extra_names)
                        );
                        egui::ComboBox::from_id_salt("portfolio_lot_held_currency_combo")
                            .selected_text(selected_lbl)
                            .width(175.0)
                            .show_ui(ui, |ui| {
                                for code in &all_codes {
                                    let lbl = format!(
                                        "{code} · {} ({})",
                                        currency_name_es(code, &fx.extra_names),
                                        currency_symbol(code)
                                    );
                                    ui.selectable_value(
                                        &mut self.currency_lot_code,
                                        code.clone(),
                                        lbl,
                                    );
                                }
                            });

                        ui.label(RichText::new("Cantidad").size(13.0).color(pal.muted));
                    }
                }

                let shares_hint = match self.kind_input {
                    LotKind::Equity => "10",
                    LotKind::Currency => "1.000",
                };
                let shares_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.shares_input)
                            .desired_width(76.0)
                            .hint_text(shares_hint)
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text("Número de títulos o unidades de divisa (admite decimales)");
                if shares_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("Fecha compra").size(13.0).color(pal.muted));
                let date_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.date_input)
                            .desired_width(100.0)
                            .hint_text("DD/MM/AAAA")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Fecha de compra (DD/MM/AAAA o AAAA-MM-DD). Se usa tanto para obtener la cotización histórica del activo como el tipo de cambio de ese día.",
                    );
                if date_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("Moneda pago").size(13.0).color(pal.muted));
                egui::ComboBox::from_id_salt("portfolio_lot_pay_currency_combo")
                    .selected_text(&self.lot_pay_currency)
                    .width(72.0)
                    .show_ui(ui, |ui| {
                        for code in &all_codes {
                            let lbl = format!(
                                "{code} · {}",
                                currency_name_es(code, &fx.extra_names)
                            );
                            ui.selectable_value(&mut self.lot_pay_currency, code.clone(), lbl);
                        }
                    })
                    .response
                    .on_hover_text(
                        "Divisa en la que introduces el precio de compra manual y la comisión del bróker (por ejemplo EUR si tu bróker te cobró en euros, o USD si compraste en dólares).",
                    );

                let pay_sym = currency_symbol(&self.lot_pay_currency);
                ui.label(
                    RichText::new(format!("P. compra ({pay_sym})"))
                        .size(13.0)
                        .color(pal.muted),
                );
                let price_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.price_input)
                            .desired_width(110.0)
                            .hint_text("Auto (según fecha)")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Opcional: precio unitario pagado en la moneda de pago seleccionada. Si lo dejas vacío, se resuelve automáticamente con el cierre histórico de esa fecha.",
                    );
                if price_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(
                    RichText::new(format!("Comisión ({pay_sym})"))
                        .size(13.0)
                        .color(pal.muted),
                );
                let fee_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.fee_input)
                            .desired_width(64.0)
                            .hint_text("0,00")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Opcional: comisión de compra en la moneda de pago seleccionada (se suma al coste de adquisición a efectos de IRPF).",
                    );
                if fee_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                let btn_label = if is_editing {
                    "Guardar cambios"
                } else {
                    "+ Añadir compra"
                };
                if ui
                    .add(egui::Button::new(RichText::new(btn_label).strong()))
                    .clicked()
                {
                    submit = true;
                }

                if is_editing
                    && ui
                        .button("Cancelar")
                        .on_hover_text("Descartar edición")
                        .clicked()
                {
                    self.reset_form();
                }
            });

            if let Some(err) = &self.form_error {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(pal.error_bg)
                    .stroke(Stroke::new(1.0, pal.error_border))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(RichText::new(err).size(13.0).color(pal.error_text));
                    });
            }
        });

        if self.kind_input == LotKind::Equity {
            self.symbol_suggestions_popup(ui, pal, edit_rect, assets);
        } else {
            self.suggestions_rect = None;
        }

        if submit {
            action = self.submit_form();
        }
        action
    }

    fn symbol_suggestions_popup(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        edit_rect: egui::Rect,
        assets: Option<&[AssetInfo]>,
    ) {
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let over_popup = match (pointer, self.suggestions_rect) {
            (Some(p), Some(r)) => r.contains(p),
            _ => false,
        };
        let edit_focused = self
            .symbol_edit_id
            .is_some_and(|id| ui.memory(|m| m.has_focus(id)));
        if !(edit_focused || over_popup) {
            self.suggestions_rect = None;
            return;
        }

        let query = self.symbol_input.trim().to_ascii_uppercase();
        let matches: Vec<AssetInfo> = assets
            .map(|list| {
                search_assets(list, &query, MAX_SUGGESTIONS)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escape && let Some(id) = self.symbol_edit_id {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if escape || query.is_empty() || matches.is_empty() || edit_rect == egui::Rect::NOTHING {
            self.suggestions_rect = None;
            return;
        }

        let ctx = ui.ctx().clone();
        let pos = edit_rect.left_bottom() + egui::vec2(0.0, 4.0);
        let mut selected = false;
        let area = egui::Area::new(egui::Id::new("portfolio_symbol_suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(&ctx, |ui| {
                egui::Frame::NONE
                    .fill(pal.panel)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_min_width(edit_rect.width().max(300.0));
                        ui.set_max_width(420.0);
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
                                self.symbol_input = asset.symbol.clone();
                                selected = true;
                                if let Some(id) = self.symbol_edit_id {
                                    ui.memory_mut(|m| m.surrender_focus(id));
                                }
                            }
                        }
                        ui.min_rect()
                    })
                    .inner
            });
        self.suggestions_rect = if selected { None } else { Some(area.inner) };
    }

    fn positions_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        eval: &PortfolioEvaluation,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let mut edit_lot: Option<PortfolioLot> = None;
        let mut delete_id: Option<i64> = None;
        let disp = &eval.display_currency;
        let disp_sym = currency_symbol(disp);

        card_frame(pal).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Inversiones ({})", self.lots.len()))
                        .strong()
                        .size(16.0)
                        .color(pal.heading),
                );
                ui.add_space(8.0);
                if ui
                    .selectable_label(self.table_mode == TableMode::ByLot, "Por compras (FIFO)")
                    .on_hover_text("Ver cada lote individual con su fecha y tipo de cambio aplicado")
                    .clicked()
                {
                    self.table_mode = TableMode::ByLot;
                }
                if ui
                    .selectable_label(
                        self.table_mode == TableMode::GroupedBySymbol,
                        "Agrupado por activo",
                    )
                    .on_hover_text("Consolidar varios lotes del mismo activo con precio medio y efecto divisa acumulado")
                    .clicked()
                {
                    self.table_mode = TableMode::GroupedBySymbol;
                }
            });
            ui.add_space(8.0);

            if self.lots.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Todavía no has añadido ninguna inversión. Introduce arriba una acción/ETF o una divisa y su fecha de compra para valorar tu cartera teniendo en cuenta los tipos de cambio e impuestos.",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(8.0);
                return;
            }

            let avail_table_w = ui.available_width();
            let lot_gap = ((avail_table_w - 940.0) / 10.0).clamp(13.0, 38.0);
            let grp_gap = ((avail_table_w - 860.0) / 9.0).clamp(14.0, 42.0);

            egui::ScrollArea::horizontal()
                .id_salt("portfolio_table_scroll")
                .show(ui, |ui| match self.table_mode {
                    TableMode::ByLot => {
                        egui::Grid::new("portfolio_lots_grid")
                            .num_columns(11)
                            .striped(true)
                            .spacing([lot_gap, 7.0])
                            .show(ui, |ui| {
                                header_cell(ui, pal, "Activo");
                                header_cell(ui, pal, "Fecha compra");
                                header_cell(ui, pal, "Cantidad");
                                header_cell(ui, pal, "P. compra");
                                header_cell(ui, pal, "P. actual");
                                header_cell(ui, pal, &format!("Coste ({disp_sym})"));
                                header_cell(ui, pal, &format!("Valor bruto ({disp_sym})"));
                                header_cell(ui, pal, &format!("Plusvalía ({disp_sym})"));
                                header_cell(ui, pal, &format!("Efecto divisa ({disp_sym})"));
                                header_cell(ui, pal, "Peso");
                                header_cell(ui, pal, "Acciones");
                                ui.end_row();

                                let today = Local::now().date_naive();
                                for item in &eval.lots {
                                    // Activo clicable
                                    match item.lot.kind {
                                        LotKind::Equity => {
                                            if ui
                                                .add(egui::Button::new(
                                                    RichText::new(&item.lot.symbol)
                                                        .strong()
                                                        .color(pal.heading),
                                                ))
                                                .on_hover_text("Ver gráfica de velas de este símbolo")
                                                .clicked()
                                            {
                                                action = Some(PortfolioAction::OpenChart(
                                                    item.lot.symbol.clone(),
                                                ));
                                            }
                                        }
                                        LotKind::Currency => {
                                            if ui
                                                .add(egui::Button::new(
                                                    RichText::new(format!(
                                                        "FX · {}",
                                                        item.lot.symbol
                                                    ))
                                                    .strong()
                                                    .color(pal.heading),
                                                ))
                                                .on_hover_text("Posición en divisa — clic para abrir el comparador de divisas")
                                                .clicked()
                                            {
                                                action = Some(PortfolioAction::OpenCurrencies);
                                            }
                                        }
                                    }

                                    // Fecha compra + tipo de cambio en tooltip
                                    let held_days =
                                        (today - item.lot.purchase_date).num_days().max(0);
                                    let fx_tip = format!(
                                        "Antigüedad: {held_days} días\nCambio compra: 1 {} = {} € ({})\nCambio actual: 1 {} = {} € ({})",
                                        item.asset_currency,
                                        fmt_fx_rate(item.fx_buy_to_eur),
                                        item.fx_buy_source.label(),
                                        item.asset_currency,
                                        fmt_fx_rate(item.fx_now_to_eur),
                                        item.fx_now_source.label()
                                    );
                                    ui.label(
                                        RichText::new(fmt_date_long(item.lot.purchase_date))
                                            .color(pal.text),
                                    )
                                    .on_hover_text(fx_tip);

                                    // Cantidad
                                    ui.label(
                                        RichText::new(trim_trailing_zeros(&fmt_decimal(
                                            item.lot.shares,
                                            4,
                                        )))
                                        .monospace()
                                        .color(pal.text),
                                    );

                                    // Precio compra
                                    match (item.buy_price_unit, item.buy_source) {
                                        (Some(bp), BuyPriceSource::Manual) => {
                                            ui.label(
                                                RichText::new(fmt_currency_amount(
                                                    bp,
                                                    &item.buy_price_currency,
                                                ))
                                                .monospace()
                                                .color(pal.text),
                                            )
                                            .on_hover_text(format!(
                                                "Precio manual en {}",
                                                item.buy_price_currency
                                            ));
                                        }
                                        (Some(bp), BuyPriceSource::HistoricalClose(sess)) => {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · auto",
                                                    fmt_currency_amount(
                                                        bp,
                                                        &item.buy_price_currency
                                                    )
                                                ))
                                                .monospace()
                                                .color(pal.text),
                                            )
                                            .on_hover_text(format!(
                                                "Cierre histórico Alpaca ({})\nCambio aplicado: 1 {} = {} €",
                                                fmt_date_long(sess),
                                                item.asset_currency,
                                                fmt_fx_rate(item.fx_buy_to_eur)
                                            ));
                                        }
                                        (Some(bp), BuyPriceSource::HistoricalFx(sess)) => {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} {} · auto",
                                                    fmt_fx_rate(bp),
                                                    item.buy_price_currency
                                                ))
                                                .monospace()
                                                .color(pal.text),
                                            )
                                            .on_hover_text(format!(
                                                "Tipo de cambio histórico BCE ({})",
                                                fmt_date_long(sess)
                                            ));
                                        }
                                        _ => {
                                            if item.loading {
                                                ui.label(
                                                    RichText::new("Cargando…")
                                                        .size(12.5)
                                                        .color(pal.muted),
                                                );
                                            } else {
                                                let tip = item.error.as_deref().unwrap_or(
                                                    "No se encontró cotización histórica para esa fecha. Edita la compra e indica el precio manualmente.",
                                                );
                                                ui.label(
                                                    RichText::new("Sin dato (editar)")
                                                        .size(12.5)
                                                        .color(pal.warn),
                                                )
                                                .on_hover_text(tip);
                                            }
                                        }
                                    }

                                    // Precio actual
                                    match item.current_price_unit {
                                        Some(cp) => {
                                            let txt = match item.lot.kind {
                                                LotKind::Equity => fmt_currency_amount(
                                                    cp,
                                                    &item.current_price_currency,
                                                ),
                                                LotKind::Currency => format!(
                                                    "{} {}",
                                                    fmt_fx_rate(cp),
                                                    item.current_price_currency
                                                ),
                                            };
                                            let tip = match item.daily_change_pct {
                                                Some(pct) => {
                                                    format!("Variación última sesión: {}", fmt_pct(pct))
                                                }
                                                None => format!(
                                                    "1 {} = {} € hoy",
                                                    item.asset_currency,
                                                    fmt_fx_rate(item.fx_now_to_eur)
                                                ),
                                            };
                                            ui.label(
                                                RichText::new(txt).monospace().color(pal.heading),
                                            )
                                            .on_hover_text(tip);
                                        }
                                        None => {
                                            if item.loading {
                                                ui.spinner();
                                            } else {
                                                let tip = item
                                                    .error
                                                    .as_deref()
                                                    .unwrap_or("Cotización no disponible");
                                                ui.label(RichText::new("—").color(pal.warn))
                                                    .on_hover_text(tip);
                                            }
                                        }
                                    }

                                    // Coste
                                    match (item.cost_display, item.cost_eur, item.cost_usd) {
                                        (Some(c_disp), Some(c_eur), Some(c_usd)) => {
                                            let tip = format!(
                                                "{} · {}",
                                                fmt_eur(c_eur),
                                                fmt_usd(c_usd)
                                            );
                                            ui.label(
                                                RichText::new(fmt_currency_amount(c_disp, disp))
                                                    .monospace()
                                                    .color(pal.text),
                                            )
                                            .on_hover_text(tip);
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Valor bruto
                                    match (
                                        item.market_value_display,
                                        item.market_value_eur,
                                        item.market_value_usd,
                                    ) {
                                        (Some(v_disp), Some(v_eur), Some(v_usd)) => {
                                            ui.label(
                                                RichText::new(fmt_currency_amount(v_disp, disp))
                                                    .monospace()
                                                    .strong()
                                                    .color(pal.heading),
                                            )
                                            .on_hover_text(format!(
                                                "{} · {}",
                                                fmt_eur(v_eur),
                                                fmt_usd(v_usd)
                                            ));
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Plusvalía / Minusvalía
                                    match (item.gain_display, item.gain_eur, item.gain_usd) {
                                        (Some(g_disp), Some(g_eur), Some(g_usd)) => {
                                            let color = gain_color(pal, g_disp);
                                            let pct_str = item
                                                .gain_pct
                                                .map(|p| format!(" ({})", fmt_pct(p)))
                                                .unwrap_or_default();
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}{pct_str}",
                                                    fmt_signed_currency_amount(g_disp, disp)
                                                ))
                                                .monospace()
                                                .strong()
                                                .color(color),
                                            )
                                            .on_hover_text(format!(
                                                "{} · {}",
                                                fmt_signed_currency_amount(g_eur, "EUR"),
                                                fmt_signed_currency_amount(g_usd, "USD")
                                            ));
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Efecto divisa
                                    match (item.fx_effect_display, item.fx_effect_eur) {
                                        (Some(fx_disp), Some(fx_eur)) => {
                                            let col = gain_color(pal, fx_disp);
                                            ui.label(
                                                RichText::new(fmt_signed_currency_amount(
                                                    fx_disp, disp,
                                                ))
                                                .monospace()
                                                .color(col),
                                            )
                                            .on_hover_text(format!(
                                                "Impacto de la variación de {} frente a {} desde la fecha de compra (en EUR: {} €)",
                                                item.asset_currency,
                                                disp,
                                                fmt_signed(fx_eur, 2)
                                            ));
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Peso %
                                    let weight_text = item
                                        .weight_pct
                                        .map(|w| format!("{} %", fmt_decimal(w, 1)))
                                        .unwrap_or_else(|| "—".to_string());
                                    ui.label(RichText::new(weight_text).monospace().color(pal.muted));

                                    // Acciones (Editar / Eliminar)
                                    ui.horizontal(|ui| {
                                        let is_this_editing = self.editing_id == Some(item.lot.id);
                                        if ui
                                            .selectable_label(is_this_editing, "Editar")
                                            .on_hover_text("Modificar esta compra")
                                            .clicked()
                                        {
                                            edit_lot = Some(item.lot.clone());
                                        }
                                        if ui
                                            .small_button("×")
                                            .on_hover_text("Eliminar esta compra de la cartera")
                                            .clicked()
                                        {
                                            delete_id = Some(item.lot.id);
                                        }
                                    });

                                    ui.end_row();
                                }
                            });
                    }
                    TableMode::GroupedBySymbol => {
                        egui::Grid::new("portfolio_grouped_grid")
                            .num_columns(10)
                            .striped(true)
                            .spacing([grp_gap, 7.0])
                            .show(ui, |ui| {
                                header_cell(ui, pal, "Activo");
                                header_cell(ui, pal, "Compras");
                                header_cell(ui, pal, "Cantidad tot.");
                                header_cell(ui, pal, &format!("Coste medio ({disp_sym})"));
                                header_cell(ui, pal, "P. actual");
                                header_cell(ui, pal, &format!("Coste ({disp_sym})"));
                                header_cell(ui, pal, &format!("Valor bruto ({disp_sym})"));
                                header_cell(ui, pal, &format!("Plusvalía ({disp_sym})"));
                                header_cell(ui, pal, &format!("Efecto divisa ({disp_sym})"));
                                header_cell(ui, pal, "Peso");
                                ui.end_row();

                                for pos in &eval.grouped {
                                    match pos.kind {
                                        LotKind::Equity => {
                                            if ui
                                                .add(egui::Button::new(
                                                    RichText::new(&pos.symbol)
                                                        .strong()
                                                        .color(pal.heading),
                                                ))
                                                .on_hover_text("Ver gráfica de velas de este símbolo")
                                                .clicked()
                                            {
                                                action = Some(PortfolioAction::OpenChart(
                                                    pos.symbol.clone(),
                                                ));
                                            }
                                        }
                                        LotKind::Currency => {
                                            if ui
                                                .add(egui::Button::new(
                                                    RichText::new(format!("FX · {}", pos.symbol))
                                                        .strong()
                                                        .color(pal.heading),
                                                ))
                                                .on_hover_text("Abrir comparador de divisas")
                                                .clicked()
                                            {
                                                action = Some(PortfolioAction::OpenCurrencies);
                                            }
                                        }
                                    }

                                    ui.label(
                                        RichText::new(format!(
                                            "{} (desde {})",
                                            pos.lots_count,
                                            fmt_date_long(pos.first_purchase)
                                        ))
                                        .color(pal.muted),
                                    );

                                    ui.label(
                                        RichText::new(trim_trailing_zeros(&fmt_decimal(
                                            pos.total_shares,
                                            4,
                                        )))
                                        .monospace()
                                        .color(pal.text),
                                    );

                                    ui.label(
                                        RichText::new(
                                            pos.avg_buy_price_display
                                                .map(|v| match pos.kind {
                                                    LotKind::Equity => fmt_currency_amount(v, disp),
                                                    LotKind::Currency => {
                                                        format!("{} {disp}", fmt_fx_rate(v))
                                                    }
                                                })
                                                .unwrap_or_else(|| "—".to_string()),
                                        )
                                        .monospace()
                                        .color(pal.text),
                                    );

                                    ui.label(
                                        RichText::new(
                                            pos.current_price_unit
                                                .map(|cp| match pos.kind {
                                                    LotKind::Equity => fmt_currency_amount(
                                                        cp,
                                                        &pos.current_price_currency,
                                                    ),
                                                    LotKind::Currency => format!(
                                                        "{} {}",
                                                        fmt_fx_rate(cp),
                                                        pos.current_price_currency
                                                    ),
                                                })
                                                .unwrap_or_else(|| "—".to_string()),
                                        )
                                        .monospace()
                                        .color(pal.heading),
                                    );

                                    ui.label(
                                        RichText::new(fmt_currency_amount(pos.cost_display, disp))
                                            .monospace()
                                            .color(pal.text),
                                    );

                                    ui.label(
                                        RichText::new(fmt_currency_amount(
                                            pos.market_value_display,
                                            disp,
                                        ))
                                        .monospace()
                                        .strong()
                                        .color(pal.heading),
                                    );

                                    let color = gain_color(pal, pos.gain_display);
                                    let pct_str = pos
                                        .gain_pct
                                        .map(|p| format!(" ({})", fmt_pct(p)))
                                        .unwrap_or_default();
                                    ui.label(
                                        RichText::new(format!(
                                            "{}{pct_str}",
                                            fmt_signed_currency_amount(pos.gain_display, disp)
                                        ))
                                        .monospace()
                                        .strong()
                                        .color(color),
                                    );

                                    let fx_col = gain_color(pal, pos.fx_effect_display);
                                    ui.label(
                                        RichText::new(fmt_signed_currency_amount(
                                            pos.fx_effect_display,
                                            disp,
                                        ))
                                        .monospace()
                                        .color(fx_col),
                                    )
                                    .on_hover_text(format!(
                                        "Divisa del activo: {} · Efecto en EUR: {}",
                                        pos.asset_currency,
                                        fmt_signed_currency_amount(pos.fx_effect_eur, "EUR")
                                    ));

                                    let weight_text = pos
                                        .weight_pct
                                        .map(|w| format!("{} %", fmt_decimal(w, 1)))
                                        .unwrap_or_else(|| "—".to_string());
                                    ui.label(RichText::new(weight_text).monospace().color(pal.muted));

                                    ui.end_row();
                                }
                            });
                    }
                });
        });

        if let Some(lot) = edit_lot {
            self.start_editing(&lot);
        }
        if let Some(id) = delete_id
            && storage::delete_portfolio_lot(id).is_ok()
        {
            self.lots.retain(|l| l.id != id);
            if self.editing_id == Some(id) {
                self.reset_form();
            }
        }
        action
    }
}

// ------------------------------------------------ tarjetas y tablas UI ----

fn summary_cards_ui(ui: &mut Ui, pal: &Palette, eval: &PortfolioEvaluation) {
    let disp = &eval.display_currency;

    let c0_val = fmt_currency_amount(eval.total_cost_display, disp);
    let c0_sub = secondary_currency_line(disp, eval.total_cost_eur, eval.total_cost_usd);

    let c1_val = fmt_currency_amount(eval.gross_value_display, disp);
    let c1_sub = secondary_currency_line(disp, eval.gross_value_eur, eval.gross_value_usd);

    let gain_col = gain_color(pal, eval.net_gain_display);
    let c2_val = fmt_signed_currency_amount(eval.net_gain_display, disp);
    let c2_sub = match eval.net_gain_pct {
        Some(pct) => format!(
            "{} · Divisa: {} ({})",
            fmt_pct(pct),
            fmt_signed_currency_amount(eval.total_fx_effect_display, disp),
            secondary_currency_line(disp, eval.net_gain_eur, eval.net_gain_usd)
        ),
        None => "Sin compras valoradas".to_string(),
    };

    let tax_col = if eval.tax.estimated_tax_eur > 0.0 {
        pal.warn
    } else {
        pal.muted
    };
    let c3_val = fmt_eur(eval.tax.estimated_tax_eur);
    let c3_sub = match eval.tax.effective_rate_pct {
        Some(eff) => {
            if disp == "EUR" {
                format!(
                    "{} % ef. · {}",
                    fmt_decimal(eff, 2),
                    fmt_usd(eval.estimated_tax_usd)
                )
            } else {
                format!(
                    "{} · {} % ef.",
                    fmt_currency_amount(eval.estimated_tax_display, disp),
                    fmt_decimal(eff, 2)
                )
            }
        }
        None if eval.tax.compensable_loss_eur > 0.0 => {
            format!(
                "Saldo a compensar: {}",
                fmt_eur(eval.tax.compensable_loss_eur)
            )
        }
        None => "0,00 € a pagar".to_string(),
    };

    let c4_val = fmt_currency_amount(eval.net_value_after_tax_display, disp);
    let net_profit_str = fmt_signed_currency_amount(eval.net_profit_after_tax_display, disp);
    let c4_sub = match eval.net_profit_after_tax_pct {
        Some(pct) => format!(
            "Beneficio neto: {net_profit_str} ({}) · {}",
            fmt_pct(pct),
            secondary_currency_line(
                disp,
                eval.net_profit_after_tax_eur,
                eval.net_profit_after_tax_usd
            )
        ),
        None => secondary_currency_line(
            disp,
            eval.net_value_after_tax_eur,
            eval.net_value_after_tax_usd,
        ),
    };

    let specs: [(bool, &str, &str, Color32, &str); 5] = [
        (false, "Capital invertido", &c0_val, pal.heading, &c0_sub),
        (false, "Valor bruto actual", &c1_val, pal.heading, &c1_sub),
        (false, "Plusvalía latente", &c2_val, gain_col, &c2_sub),
        (false, "IRPF estimado (España)", &c3_val, tax_col, &c3_sub),
        (true, "Valor neto (tras IRPF)", &c4_val, pal.bull, &c4_sub),
    ];

    let avail_w = ui.available_width();
    if avail_w >= 1100.0 {
        ui.columns(5, |cols| {
            for (i, &(hi, title, val, col, sub)) in specs.iter().enumerate() {
                kpi_card(&mut cols[i], pal, hi, title, val, col, sub);
            }
        });
    } else if avail_w >= 680.0 {
        ui.columns(3, |cols| {
            for i in 0..3 {
                let (hi, title, val, col, sub) = specs[i];
                kpi_card(&mut cols[i], pal, hi, title, val, col, sub);
            }
        });
        ui.add_space(8.0);
        ui.columns(2, |cols| {
            for i in 0..2 {
                let (hi, title, val, col, sub) = specs[3 + i];
                kpi_card(&mut cols[i], pal, hi, title, val, col, sub);
            }
        });
    } else {
        ui.columns(2, |cols| {
            for i in 0..2 {
                let (hi, title, val, col, sub) = specs[i];
                kpi_card(&mut cols[i], pal, hi, title, val, col, sub);
            }
        });
        ui.add_space(8.0);
        ui.columns(2, |cols| {
            for i in 0..2 {
                let (hi, title, val, col, sub) = specs[2 + i];
                kpi_card(&mut cols[i], pal, hi, title, val, col, sub);
            }
        });
        ui.add_space(8.0);
        let (hi, title, val, col, sub) = specs[4];
        kpi_card(ui, pal, hi, title, val, col, sub);
    }

    if eval.pending_lots > 0 {
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "Nota: {} compra(s) valorada(s) y {} pendiente(s) de cotización histórica o tipo de cambio (aún no incluidas en los totales).",
                eval.valued_lots, eval.pending_lots
            ))
            .size(12.5)
            .color(pal.warn),
        );
    }
}

fn kpi_card(
    ui: &mut Ui,
    pal: &Palette,
    highlighted: bool,
    title: &str,
    main_value: &str,
    value_color: Color32,
    subtitle: &str,
) {
    let col_w = ui.available_width();
    let val_size = (col_w * 0.072).clamp(17.0, 22.0);
    let border_color = if highlighted { pal.bull } else { pal.border };
    let border_width = if highlighted { 1.5 } else { 1.0 };
    egui::Frame::NONE
        .fill(pal.panel)
        .stroke(Stroke::new(border_width, border_color))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(12.5).color(pal.muted));
            ui.add_space(3.0);
            ui.label(
                RichText::new(main_value)
                    .strong()
                    .size(val_size)
                    .color(value_color),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(subtitle).size(11.5).color(pal.muted));
        });
}

fn tax_breakdown_card_ui(ui: &mut Ui, pal: &Palette, eval: &PortfolioEvaluation) {
    let t = &eval.tax;
    card_frame(pal).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(
            RichText::new("Desglose IRPF · Base Imponible del Ahorro (España)")
                .strong()
                .size(16.0)
                .color(pal.heading),
        );
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Plusvalías latentes:").size(13.0).color(pal.muted));
            ui.label(
                RichText::new(fmt_eur(t.gross_gains_eur))
                    .strong()
                    .size(13.0)
                    .color(pal.bull),
            );
            ui.separator();
            ui.label(RichText::new("Minusvalías compensadas:").size(13.0).color(pal.muted));
            ui.label(
                RichText::new(fmt_eur(t.gross_losses_eur))
                    .strong()
                    .size(13.0)
                    .color(if t.gross_losses_eur < 0.0 {
                        pal.bear
                    } else {
                        pal.muted
                    }),
            );
            ui.separator();
            ui.label(RichText::new("Del cual efecto divisa:").size(13.0).color(pal.muted));
            ui.label(
                RichText::new(format!("{} €", fmt_signed(eval.total_fx_effect_eur, 2)))
                    .strong()
                    .size(13.0)
                    .color(gain_color(pal, eval.total_fx_effect_eur)),
            );
            ui.separator();
            ui.label(RichText::new("Saldo neto cartera:").size(13.0).color(pal.muted));
            ui.label(
                RichText::new(format!("{} €", fmt_signed(t.net_portfolio_gain_eur, 2)))
                    .strong()
                    .size(13.0)
                    .color(gain_color(pal, t.net_portfolio_gain_eur)),
            );
            if t.other_annual_gains_eur != 0.0 {
                ui.separator();
                ui.label(RichText::new("Otras rentas ahorro año:").size(13.0).color(pal.muted));
                ui.label(
                    RichText::new(format!("{} €", fmt_signed(t.other_annual_gains_eur, 2)))
                        .strong()
                        .size(13.0)
                        .color(pal.text),
                );
            }
        });

        ui.add_space(8.0);

        egui::Grid::new("spanish_irpf_brackets_grid")
            .num_columns(4)
            .striped(true)
            .spacing([24.0, 6.0])
            .show(ui, |ui| {
                header_cell(ui, pal, "Tramo base del ahorro (AEAT)");
                header_cell(ui, pal, "Tipo");
                header_cell(ui, pal, "Ganancia de tu cartera en el tramo");
                header_cell(ui, pal, "Cuota IRPF");
                ui.end_row();

                for b in &t.brackets {
                    let active = b.taxable_eur > 0.0;
                    let col = if active { pal.text } else { pal.muted };
                    ui.label(RichText::new(b.label).color(col));
                    ui.label(
                        RichText::new(format!("{} %", fmt_decimal(b.rate_pct, 0)))
                            .monospace()
                            .color(col),
                    );
                    ui.label(
                        RichText::new(fmt_eur(b.taxable_eur))
                            .monospace()
                            .color(col),
                    );
                    ui.label(
                        RichText::new(fmt_eur(b.tax_eur))
                            .monospace()
                            .strong()
                            .color(if active { pal.warn } else { pal.muted }),
                    );
                    ui.end_row();
                }

                // Fila total
                ui.label(RichText::new("Total IRPF estimado").strong().color(pal.heading));
                ui.label(
                    RichText::new(
                        t.effective_rate_pct
                            .map(|r| format!("{} % ef.", fmt_decimal(r, 2)))
                            .unwrap_or_else(|| "0 %".to_string()),
                    )
                    .monospace()
                    .color(pal.muted),
                );
                ui.label(
                    RichText::new(fmt_eur(t.taxable_portfolio_gain_eur))
                        .monospace()
                        .strong()
                        .color(pal.heading),
                );
                ui.label(
                    RichText::new(fmt_eur(t.estimated_tax_eur))
                        .monospace()
                        .strong()
                        .color(if t.estimated_tax_eur > 0.0 {
                            pal.warn
                        } else {
                            pal.heading
                        }),
                );
                ui.end_row();
            });

        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Cómo se calcula: en activos denominados en moneda extranjera, la ganancia patrimonial en el IRPF español se determina por la diferencia entre el valor de transmisión convertido a euros al tipo de cambio actual y el valor de adquisición convertido a euros al tipo de cambio de la fecha de compra (incluyendo así el efecto divisa). Escala estatal del ahorro vigente (Ley 7/2024: 19 % hasta 6.000 €, 21 % de 6.000 a 50.000 €, 23 % de 50.000 a 200.000 €, 27 % de 200.000 a 300.000 € y 30 % a partir de 300.000 €). Cálculo orientativo en territorio común; no constituye asesoramiento fiscal.",
            )
            .size(12.0)
            .color(pal.muted),
        );
    });
}

fn export_portfolio_csv_dialog(
    eval: &PortfolioEvaluation,
    config: &PortfolioConfig,
) -> Option<String> {
    let today = Local::now().date_naive().format("%Y%m%d");
    let suggested = format!("cartera_irpf_{today}.csv");
    let mut path = rfd::FileDialog::new()
        .set_title("Exportar cartera e IRPF a CSV")
        .add_filter("CSV", &["csv"])
        .set_file_name(&suggested)
        .save_file()?;
    if path.extension().is_none() {
        path.set_extension("csv");
    }
    let content = portfolio_to_csv(eval, config);
    std::fs::write(&path, content.as_bytes()).ok()?;
    Some(format!("Cartera exportada en {}", path.display()))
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

fn gain_color(pal: &Palette, value: f64) -> Color32 {
    if value > 0.0001 {
        pal.bull
    } else if value < -0.0001 {
        pal.bear
    } else {
        pal.muted
    }
}

fn secondary_currency_line(disp: &str, eur: f64, usd: f64) -> String {
    match disp {
        "EUR" => fmt_usd(usd),
        "USD" => fmt_eur(eur),
        _ => format!("{} · {}", fmt_eur(eur), fmt_usd(usd)),
    }
}

fn trim_trailing_zeros(s: &str) -> String {
    if s.contains(',') {
        s.trim_end_matches('0').trim_end_matches(',').to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn candle_on(y: i32, m: u32, d: u32, close: f64) -> Candle {
        Candle {
            t: Utc.with_ymd_and_hms(y, m, d, 5, 0, 0).unwrap(),
            o: close,
            h: close,
            l: close,
            c: close,
            v: 1_000.0,
            n: None,
            vw: None,
        }
    }

    #[test]
    fn spanish_irpf_progressive_brackets_are_exact() {
        assert_eq!(calc_spanish_savings_tax_raw(0.0), 0.0);
        assert_eq!(calc_spanish_savings_tax_raw(-500.0), 0.0);
        assert!((calc_spanish_savings_tax_raw(5_000.0) - 950.0).abs() < 1e-9);
        assert!((calc_spanish_savings_tax_raw(10_000.0) - 1_980.0).abs() < 1e-9);
        assert!((calc_spanish_savings_tax_raw(60_000.0) - 12_680.0).abs() < 1e-9);
        assert!((calc_spanish_savings_tax_raw(250_000.0) - 58_380.0).abs() < 1e-9);
        assert!((calc_spanish_savings_tax_raw(350_000.0) - 86_880.0).abs() < 1e-9);
    }

    #[test]
    fn spanish_tax_compensates_losses_and_respects_other_annual_gains() {
        let t = compute_spanish_tax(12_000.0, -2_000.0, 0.0);
        assert!((t.net_portfolio_gain_eur - 10_000.0).abs() < 1e-9);
        assert!((t.estimated_tax_eur - 1_980.0).abs() < 1e-9);

        let t_marginal = compute_spanish_tax(4_000.0, 0.0, 5_000.0);
        assert!((t_marginal.estimated_tax_eur - 820.0).abs() < 1e-9);

        let t_offset = compute_spanish_tax(10_000.0, 0.0, -3_000.0);
        assert!((t_offset.taxable_portfolio_gain_eur - 7_000.0).abs() < 1e-9);
        assert!((t_offset.estimated_tax_eur - 1_350.0).abs() < 1e-9);

        let t_loss = compute_spanish_tax(500.0, -2_000.0, 0.0);
        assert_eq!(t_loss.estimated_tax_eur, 0.0);
        assert!(t_loss.effective_rate_pct.is_none());
        assert!((t_loss.compensable_loss_eur - 1_500.0).abs() < 1e-9);
    }

    #[test]
    fn historical_price_resolves_exact_session_and_weekend_fallback() {
        let candles = vec![
            candle_on(2024, 3, 15, 172.50),
            candle_on(2024, 3, 18, 174.00),
        ];
        let exact =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap());
        assert_eq!(
            exact,
            Some((172.50, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()))
        );

        let weekend =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2024, 3, 16).unwrap());
        assert_eq!(
            weekend,
            Some((172.50, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()))
        );

        let too_old =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2020, 1, 1).unwrap());
        assert!(too_old.is_none());
    }

    #[test]
    fn evaluate_portfolio_manual_fx_computes_net_after_tax_value() {
        let lots = vec![
            PortfolioLot {
                id: 1,
                kind: LotKind::Equity,
                symbol: "AAPL".into(),
                shares: 100.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 1, 10).unwrap(),
                currency: "USD".into(),
                manual_price_usd: None,
                fee_usd: 0.0,
            },
            PortfolioLot {
                id: 2,
                kind: LotKind::Equity,
                symbol: "INTC".into(),
                shares: 50.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 2, 5).unwrap(),
                currency: "USD".into(),
                manual_price_usd: Some(40.0),
                fee_usd: 0.0,
            },
        ];

        let mut series = BTreeMap::new();
        series.insert(
            "AAPL".into(),
            SymbolSeries {
                candles: vec![
                    candle_on(2024, 1, 10, 100.0),
                    candle_on(2025, 3, 1, 200.0),
                ],
                loading: false,
                error: None,
            },
        );
        series.insert(
            "INTC".into(),
            SymbolSeries {
                candles: vec![candle_on(2025, 3, 1, 20.0)],
                loading: false,
                error: None,
            },
        );

        let cfg = PortfolioConfig {
            usd_to_eur: 1.0,
            other_annual_gains_eur: 0.0,
            display_currency: "EUR".into(),
            use_auto_fx: false,
            use_historical_fx: false,
        };
        let eval = evaluate_portfolio(&lots, &series, &BTreeMap::new(), &FxStore::default(), &cfg);

        assert_eq!(eval.valued_lots, 2);
        assert_eq!(eval.pending_lots, 0);
        assert!((eval.total_cost_eur - 12_000.0).abs() < 1e-9);
        assert!((eval.gross_value_eur - 21_000.0).abs() < 1e-9);
        assert!((eval.net_gain_eur - 9_000.0).abs() < 1e-9);
        assert!((eval.tax.estimated_tax_eur - 1_770.0).abs() < 1e-9);
        assert!((eval.net_value_after_tax_eur - 19_230.0).abs() < 1e-9);
        assert!((eval.net_profit_after_tax_eur - 7_230.0).abs() < 1e-9);
    }

    #[test]
    fn evaluate_portfolio_accounts_for_historical_fx_currency_lots_and_display_currency() {
        // En la compra (10 ene 2024): 1 EUR = 1.25 USD -> 1 USD = 0.80 EUR; 1 EUR = 0.80 GBP -> 1 GBP = 1.25 EUR
        // Hoy (1 mar 2025):          1 EUR = 1.00 USD -> 1 USD = 1.00 EUR; 1 EUR = 0.80 GBP -> 1 GBP = 1.25 EUR
        let mut fx = FxStore::default();
        let mut batch = BTreeMap::new();
        let mut d_buy = BTreeMap::new();
        d_buy.insert("USD".into(), 1.25);
        d_buy.insert("GBP".into(), 0.80);
        batch.insert(NaiveDate::from_ymd_opt(2024, 1, 10).unwrap(), d_buy);

        let mut d_now = BTreeMap::new();
        d_now.insert("USD".into(), 1.00);
        d_now.insert("GBP".into(), 0.80);
        batch.insert(NaiveDate::from_ymd_opt(2025, 3, 1).unwrap(), d_now);
        fx.merge_rates(batch);

        // Lote 1: acción AAPL que NO cambia de precio en USD (compra a 100 $, hoy a 100 $),
        // pero el USD sube de 0,80 € a 1,00 € -> coste 800 €, valor hoy 1.000 €, efecto divisa +200 €!
        // Lote 2: posición directa en divisa de 1.000 USD comprados el mismo día -> coste 800 €, valor hoy 1.000 € (+200 €)!
        let lots = vec![
            PortfolioLot {
                id: 1,
                kind: LotKind::Equity,
                symbol: "AAPL".into(),
                shares: 10.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 1, 10).unwrap(),
                currency: "USD".into(),
                manual_price_usd: None,
                fee_usd: 0.0,
            },
            PortfolioLot {
                id: 2,
                kind: LotKind::Currency,
                symbol: "USD".into(),
                shares: 1_000.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 1, 10).unwrap(),
                currency: "EUR".into(),
                manual_price_usd: None,
                fee_usd: 0.0,
            },
        ];

        let mut series = BTreeMap::new();
        series.insert(
            "AAPL".into(),
            SymbolSeries {
                candles: vec![
                    candle_on(2024, 1, 10, 100.0),
                    candle_on(2025, 3, 1, 100.0),
                ],
                loading: false,
                error: None,
            },
        );

        let mut cfg = PortfolioConfig {
            usd_to_eur: 0.92,
            other_annual_gains_eur: 0.0,
            display_currency: "EUR".into(),
            use_auto_fx: true,
            use_historical_fx: true,
        };
        let eval_eur = evaluate_portfolio(&lots, &series, &BTreeMap::new(), &fx, &cfg);
        assert!((eval_eur.total_cost_eur - 1_600.0).abs() < 1e-9);
        assert!((eval_eur.gross_value_eur - 2_000.0).abs() < 1e-9);
        assert!((eval_eur.net_gain_eur - 400.0).abs() < 1e-9);
        assert!((eval_eur.total_fx_effect_eur - 400.0).abs() < 1e-9);
        // IRPF sobre 400 € al 19 % = 76 €
        assert!((eval_eur.tax.estimated_tax_eur - 76.0).abs() < 1e-9);
        assert!((eval_eur.net_value_after_tax_eur - 1_924.0).abs() < 1e-9);

        // Si mostramos la cartera en GBP (1 EUR = 0.80 GBP):
        // Valor bruto = 2.000 * 0.80 = 1.600 GBP; IRPF = 76 * 0.80 = 60,80 GBP -> Neto = 1.539,20 GBP
        cfg.display_currency = "GBP".into();
        let eval_gbp = evaluate_portfolio(&lots, &series, &BTreeMap::new(), &fx, &cfg);
        assert!((eval_gbp.gross_value_display - 1_600.0).abs() < 1e-9);
        assert!((eval_gbp.estimated_tax_display - 60.8).abs() < 1e-9);
        assert!((eval_gbp.net_value_after_tax_display - 1_539.2).abs() < 1e-9);
    }

    #[test]
    fn flexible_date_and_number_parsers_accept_spanish_and_iso_formats() {
        assert_eq!(
            parse_flexible_date("15/03/2024").unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()
        );
        assert_eq!(
            parse_flexible_date("2024-03-15").unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()
        );
        assert!(parse_flexible_date("31/02/2024").is_err());
        assert_eq!(parse_flexible_number("1.234,56"), Some(1234.56));
        assert_eq!(parse_flexible_number("1234.56"), Some(1234.56));
        assert_eq!(parse_flexible_number(""), None);
    }
}

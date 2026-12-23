//! Pestaña «Cartera»: gestión de inversiones por lotes de compra, resolución
//! automática del precio histórico en la fecha de adquisición mediante Alpaca y
//! valoración neta descontando los impuestos del ahorro en España (IRPF).

use std::collections::BTreeMap;

use chrono::{Local, NaiveDate};
use eframe::egui::{self, Align, Color32, Layout, RichText, Stroke, Ui};
use serde::{Deserialize, Serialize};

use crate::app::{search_assets, short_name};
use crate::format::{
    decimals_for_price, fmt_date_long, fmt_decimal, fmt_pct, fmt_signed,
};
use crate::model::{AssetInfo, Candle};
use crate::storage::{self, clean_symbol};
use crate::theme::Palette;

const MAX_SUGGESTIONS: usize = 8;
/// Margen máximo en días naturales para buscar la sesión bursátil más cercana
/// a la fecha de compra (cubre fines de semana y festivos).
const MAX_HISTORICAL_GAP_DAYS: i64 = 10;

/// Moneda principal de visualización en la pestaña de cartera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayCurrency {
    #[default]
    Eur,
    Usd,
}

impl DisplayCurrency {
    pub fn key(self) -> &'static str {
        match self {
            Self::Eur => "eur",
            Self::Usd => "usd",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "usd" => Self::Usd,
            _ => Self::Eur,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Eur => "€",
            Self::Usd => "$",
        }
    }

    pub fn fmt_amount(self, eur: f64, usd: f64) -> String {
        match self {
            Self::Eur => fmt_eur(eur),
            Self::Usd => fmt_usd(usd),
        }
    }

    pub fn fmt_signed_amount(self, eur: f64, usd: f64) -> String {
        match self {
            Self::Eur => format!("{} €", fmt_signed(eur, 2)),
            Self::Usd => {
                if usd > 0.0 {
                    format!("+$ {}", fmt_decimal(usd, 2))
                } else if usd < 0.0 {
                    format!("-$ {}", fmt_decimal(usd.abs(), 2))
                } else {
                    "$ 0,00".to_string()
                }
            }
        }
    }
}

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

/// Preferencias fiscales y de visualización de la cartera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioConfig {
    /// Cuántos euros vale 1 dólar estadounidense (1 USD = `usd_to_eur` EUR).
    pub usd_to_eur: f64,
    /// Otras ganancias (+) o pérdidas (−) de la base del ahorro ya realizadas en el año (en EUR).
    pub other_annual_gains_eur: f64,
    /// Moneda principal mostrada en las tarjetas y tablas.
    pub display_currency: DisplayCurrency,
}

impl Default for PortfolioConfig {
    fn default() -> Self {
        Self {
            usd_to_eur: 0.92,
            other_annual_gains_eur: 0.0,
            display_currency: DisplayCurrency::Eur,
        }
    }
}

/// Datos necesarios para crear o editar un lote de compra.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPortfolioLot {
    pub symbol: String,
    pub shares: f64,
    pub purchase_date: NaiveDate,
    pub manual_price_usd: Option<f64>,
    pub fee_usd: f64,
}

/// Lote de compra persistido en la cartera.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioLot {
    pub id: i64,
    pub symbol: String,
    pub shares: f64,
    pub purchase_date: NaiveDate,
    pub manual_price_usd: Option<f64>,
    pub fee_usd: f64,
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
    /// Parte de la ganancia neta de la cartera que tributa en este tramo (EUR).
    pub taxable_eur: f64,
    /// Cuota resultante en este tramo (EUR).
    pub tax_eur: f64,
}

/// Resumen fiscal completo de la simulación de liquidación en España.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanishTaxSummary {
    /// Suma de plusvalías latentes de los lotes en ganancia (EUR, >= 0).
    pub gross_gains_eur: f64,
    /// Suma de minusvalías latentes de los lotes en pérdida (EUR, <= 0).
    pub gross_losses_eur: f64,
    /// Ganancia o pérdida patrimonial neta de la cartera tras compensar lotes (EUR).
    pub net_portfolio_gain_eur: f64,
    /// Otras ganancias (+) o pérdidas (−) del ahorro del ejercicio indicadas por el usuario (EUR).
    pub other_annual_gains_eur: f64,
    /// Ganancia neta de la cartera efectivamente sujeta a gravamen tras compensar pérdidas previas (EUR).
    pub taxable_portfolio_gain_eur: f64,
    /// Cuota total de IRPF estimada imputable a la liquidación de la cartera (EUR).
    pub estimated_tax_eur: f64,
    /// Tipo medio efectivo sobre la ganancia neta de la cartera (`estimated_tax_eur / net_portfolio_gain_eur`).
    pub effective_rate_pct: Option<f64>,
    /// Saldo negativo pendiente que quedaría para compensar en los 4 ejercicios siguientes (EUR).
    pub compensable_loss_eur: f64,
    /// Desglose tramo a tramo de la escala del ahorro.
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
    // Si el usuario tenía pérdidas realizadas previas en el año (`other < 0`),
    // compensan la plusvalía de la cartera. Si tenía ganancias previas (`other > 0`),
    // ocupan los primeros tramos de la escala progresiva.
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

// ----------------------------------------- resolución de precios y valoración ----

/// Origen del precio de compra aplicado a un lote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuyPriceSource {
    /// Precio introducido manualmente por el usuario.
    Manual,
    /// Precio de cierre histórico obtenido de Alpaca en la sesión indicada.
    HistoricalClose(NaiveDate),
    /// Aún no se dispone del precio (descargando o fuera de cobertura histórica).
    Missing,
}

/// Busca el precio de cierre histórico para `purchase_date` en una serie de velas diarias.
/// Si `purchase_date` cae en fin de semana o festivo, utiliza el último cierre disponible
/// en o antes de esa fecha (hasta 10 días), o en su defecto la primera sesión posterior
/// dentro de ese mismo margen de 10 días.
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

/// Valoración calculada para un lote concreto.
#[derive(Debug, Clone)]
pub struct EvaluatedLot {
    pub lot: PortfolioLot,
    pub buy_price_usd: Option<f64>,
    pub buy_source: BuyPriceSource,
    pub current_price_usd: Option<f64>,
    pub daily_change_pct: Option<f64>,
    pub cost_usd: Option<f64>,
    pub cost_eur: Option<f64>,
    pub market_value_usd: Option<f64>,
    pub market_value_eur: Option<f64>,
    pub gain_usd: Option<f64>,
    pub gain_eur: Option<f64>,
    pub gain_pct: Option<f64>,
    pub weight_pct: Option<f64>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Resumen agrupado de todos los lotes de una misma empresa.
#[derive(Debug, Clone)]
pub struct AggregatedPosition {
    pub symbol: String,
    pub lots_count: usize,
    pub first_purchase: NaiveDate,
    pub total_shares: f64,
    pub avg_buy_price_usd: Option<f64>,
    pub current_price_usd: Option<f64>,
    pub daily_change_pct: Option<f64>,
    pub cost_usd: f64,
    pub cost_eur: f64,
    pub market_value_usd: f64,
    pub market_value_eur: f64,
    pub gain_usd: f64,
    pub gain_eur: f64,
    pub gain_pct: Option<f64>,
    pub weight_pct: Option<f64>,
    pub complete: bool,
}

/// Valoración global de la cartera antes y después de impuestos en España.
#[derive(Debug, Clone)]
pub struct PortfolioEvaluation {
    pub lots: Vec<EvaluatedLot>,
    pub grouped: Vec<AggregatedPosition>,
    pub valued_lots: usize,
    pub pending_lots: usize,
    pub total_cost_usd: f64,
    pub total_cost_eur: f64,
    pub gross_value_usd: f64,
    pub gross_value_eur: f64,
    pub net_gain_usd: f64,
    pub net_gain_eur: f64,
    pub net_gain_pct: Option<f64>,
    pub tax: SpanishTaxSummary,
    pub estimated_tax_usd: f64,
    pub net_value_after_tax_eur: f64,
    pub net_value_after_tax_usd: f64,
    pub net_profit_after_tax_eur: f64,
    pub net_profit_after_tax_usd: f64,
    pub net_profit_after_tax_pct: Option<f64>,
}

pub fn evaluate_portfolio(
    lots: &[PortfolioLot],
    series_by_symbol: &BTreeMap<String, SymbolSeries>,
    live_prices: &BTreeMap<String, f64>,
    config: &PortfolioConfig,
) -> PortfolioEvaluation {
    let fx = if config.usd_to_eur.is_finite() && config.usd_to_eur > 0.0 {
        config.usd_to_eur
    } else {
        0.92
    };

    let mut evaluated = Vec::with_capacity(lots.len());
    let mut valued_lots = 0usize;
    let mut pending_lots = 0usize;
    let mut total_cost_usd = 0.0;
    let mut gross_value_usd = 0.0;
    let mut gross_gains_eur = 0.0;
    let mut gross_losses_eur = 0.0;

    for lot in lots {
        let series = series_by_symbol.get(&lot.symbol);
        let candles = series.map_or(&[][..], |s| s.candles.as_slice());
        let loading = series.is_some_and(|s| s.loading);
        let error = series.and_then(|s| s.error.clone());

        let (buy_price_usd, buy_source) = match lot.manual_price_usd {
            Some(p) if p.is_finite() && p >= 0.0 => (Some(p), BuyPriceSource::Manual),
            _ => match resolve_historical_price(candles, lot.purchase_date) {
                Some((p, session_date)) => (Some(p), BuyPriceSource::HistoricalClose(session_date)),
                None => (None, BuyPriceSource::Missing),
            },
        };

        let live = live_prices.get(&lot.symbol).copied();
        let current_info = resolve_current_price(candles, live);
        let current_price_usd = current_info.map(|(p, _)| p);
        let daily_change_pct = current_info.and_then(|(_, pct)| pct);

        let cost_usd = buy_price_usd.map(|bp| lot.shares * bp + lot.fee_usd);
        let cost_eur = cost_usd.map(|c| c * fx);
        let market_value_usd = current_price_usd.map(|cp| lot.shares * cp);
        let market_value_eur = market_value_usd.map(|v| v * fx);

        let (gain_usd, gain_eur, gain_pct) = match (cost_usd, market_value_usd) {
            (Some(c_usd), Some(v_usd)) => {
                valued_lots += 1;
                total_cost_usd += c_usd;
                gross_value_usd += v_usd;
                let g_usd = v_usd - c_usd;
                let g_eur = g_usd * fx;
                if g_eur >= 0.0 {
                    gross_gains_eur += g_eur;
                } else {
                    gross_losses_eur += g_eur;
                }
                let pct = (c_usd > 0.0).then(|| g_usd / c_usd * 100.0);
                (Some(g_usd), Some(g_eur), pct)
            }
            _ => {
                pending_lots += 1;
                (None, None, None)
            }
        };

        evaluated.push(EvaluatedLot {
            lot: lot.clone(),
            buy_price_usd,
            buy_source,
            current_price_usd,
            daily_change_pct,
            cost_usd,
            cost_eur,
            market_value_usd,
            market_value_eur,
            gain_usd,
            gain_eur,
            gain_pct,
            weight_pct: None,
            loading,
            error,
        });
    }

    if gross_value_usd > 0.0 {
        for item in &mut evaluated {
            if let Some(v_usd) = item.market_value_usd {
                item.weight_pct = Some(v_usd / gross_value_usd * 100.0);
            }
        }
    }

    // Agrupación por símbolo para la vista consolidada.
    let mut by_sym: BTreeMap<String, AggregatedPosition> = BTreeMap::new();
    for item in &evaluated {
        let entry = by_sym
            .entry(item.lot.symbol.clone())
            .or_insert_with(|| AggregatedPosition {
                symbol: item.lot.symbol.clone(),
                lots_count: 0,
                first_purchase: item.lot.purchase_date,
                total_shares: 0.0,
                avg_buy_price_usd: None,
                current_price_usd: item.current_price_usd,
                daily_change_pct: item.daily_change_pct,
                cost_usd: 0.0,
                cost_eur: 0.0,
                market_value_usd: 0.0,
                market_value_eur: 0.0,
                gain_usd: 0.0,
                gain_eur: 0.0,
                gain_pct: None,
                weight_pct: None,
                complete: true,
            });
        entry.lots_count += 1;
        if item.lot.purchase_date < entry.first_purchase {
            entry.first_purchase = item.lot.purchase_date;
        }
        entry.total_shares += item.lot.shares;
        if entry.current_price_usd.is_none() {
            entry.current_price_usd = item.current_price_usd;
            entry.daily_change_pct = item.daily_change_pct;
        }
        match (item.cost_usd, item.market_value_usd) {
            (Some(c_usd), Some(v_usd)) => {
                entry.cost_usd += c_usd;
                entry.cost_eur += c_usd * fx;
                entry.market_value_usd += v_usd;
                entry.market_value_eur += v_usd * fx;
            }
            _ => {
                entry.complete = false;
            }
        }
    }

    let mut grouped: Vec<AggregatedPosition> = by_sym
        .into_values()
        .map(|mut pos| {
            if pos.total_shares > 0.0 && pos.cost_usd > 0.0 {
                pos.avg_buy_price_usd = Some(pos.cost_usd / pos.total_shares);
            }
            pos.gain_usd = pos.market_value_usd - pos.cost_usd;
            pos.gain_eur = pos.market_value_eur - pos.cost_eur;
            pos.gain_pct = (pos.cost_usd > 0.0).then(|| pos.gain_usd / pos.cost_usd * 100.0);
            if gross_value_usd > 0.0 && pos.market_value_usd > 0.0 {
                pos.weight_pct = Some(pos.market_value_usd / gross_value_usd * 100.0);
            }
            pos
        })
        .collect();
    // Ordenar la vista agrupada de mayor a menor valor de mercado.
    grouped.sort_by(|a, b| {
        b.market_value_usd
            .total_cmp(&a.market_value_usd)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });

    let total_cost_eur = total_cost_usd * fx;
    let gross_value_eur = gross_value_usd * fx;
    let net_gain_usd = gross_value_usd - total_cost_usd;
    let net_gain_eur = gross_value_eur - total_cost_eur;
    let net_gain_pct = (total_cost_usd > 0.0).then(|| net_gain_usd / total_cost_usd * 100.0);

    let tax = compute_spanish_tax(
        gross_gains_eur,
        gross_losses_eur,
        config.other_annual_gains_eur,
    );
    let estimated_tax_usd = tax.estimated_tax_eur / fx;
    let net_value_after_tax_eur = gross_value_eur - tax.estimated_tax_eur;
    let net_value_after_tax_usd = gross_value_usd - estimated_tax_usd;
    let net_profit_after_tax_eur = net_gain_eur - tax.estimated_tax_eur;
    let net_profit_after_tax_usd = net_gain_usd - estimated_tax_usd;
    let net_profit_after_tax_pct =
        (total_cost_eur > 0.0).then(|| net_profit_after_tax_eur / total_cost_eur * 100.0);

    PortfolioEvaluation {
        lots: evaluated,
        grouped,
        valued_lots,
        pending_lots,
        total_cost_usd,
        total_cost_eur,
        gross_value_usd,
        gross_value_eur,
        net_gain_usd,
        net_gain_eur,
        net_gain_pct,
        tax,
        estimated_tax_usd,
        net_value_after_tax_eur,
        net_value_after_tax_usd,
        net_profit_after_tax_eur,
        net_profit_after_tax_usd,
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
                // Formato español: "1.234,56"
                s.replace('.', "").replace(',', ".")
            } else {
                // Formato anglosajón: "1,234.56"
                s.replace(',', "")
            }
        }
        (Some(_), None) => {
            // Solo comas: si hay más de una coma es inválido, si hay una es separador decimal.
            if s.matches(',').count() > 1 {
                return None;
            }
            s.replace(',', ".")
        }
        (None, Some(_)) => {
            // Si tiene varios puntos ("1.234.567") son separadores de miles; si tiene uno, decimal.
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

/// Exporta la valoración de la cartera y el resumen fiscal a CSV (con BOM UTF-8).
pub fn portfolio_to_csv(eval: &PortfolioEvaluation, config: &PortfolioConfig) -> String {
    let mut out = String::with_capacity(512 + eval.lots.len() * 140);
    out.push('\u{feff}');
    out.push_str("simbolo,fecha_compra,titulos,origen_precio_compra,precio_compra_usd,comision_usd,precio_actual_usd,coste_eur,valor_bruto_eur,plusvalia_eur,rentabilidad_pct\n");
    for item in &eval.lots {
        let src = match item.buy_source {
            BuyPriceSource::Manual => "manual".to_string(),
            BuyPriceSource::HistoricalClose(d) => format!("alpaca_{d}"),
            BuyPriceSource::Missing => "pendiente".to_string(),
        };
        out.push_str(&item.lot.symbol);
        out.push(',');
        out.push_str(&item.lot.purchase_date.format("%Y-%m-%d").to_string());
        out.push(',');
        out.push_str(&format!("{}", item.lot.shares));
        out.push(',');
        out.push_str(&src);
        out.push(',');
        if let Some(v) = item.buy_price_usd {
            out.push_str(&format!("{v:.4}"));
        }
        out.push(',');
        out.push_str(&format!("{:.2}", item.lot.fee_usd));
        out.push(',');
        if let Some(v) = item.current_price_usd {
            out.push_str(&format!("{v:.4}"));
        }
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
        if let Some(v) = item.gain_pct {
            out.push_str(&format!("{v:.2}"));
        }
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&format!(
        "resumen_fiscal_espana,usd_a_eur,{:.4}\n",
        config.usd_to_eur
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
    /// Sincronizar las velas históricas/actuales de los símbolos en cartera.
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
    symbol_input: String,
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
            symbol_input: String::new(),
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

    /// Para cada símbolo en cartera, devuelve la fecha de compra más antigua.
    pub fn earliest_date_by_symbol(&self) -> BTreeMap<String, NaiveDate> {
        let mut map: BTreeMap<String, NaiveDate> = BTreeMap::new();
        for lot in &self.lots {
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

    pub fn is_any_loading(&self) -> bool {
        self.series.values().any(|s| s.loading)
    }

    fn reset_form(&mut self) {
        self.editing_id = None;
        self.symbol_input.clear();
        self.shares_input.clear();
        self.date_input = Local::now().date_naive().format("%d/%m/%Y").to_string();
        self.price_input.clear();
        self.fee_input.clear();
        self.form_error = None;
    }

    fn start_editing(&mut self, lot: &PortfolioLot) {
        self.editing_id = Some(lot.id);
        self.symbol_input = lot.symbol.clone();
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
        let Some(symbol) = clean_symbol(&self.symbol_input) else {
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

        let Some(shares) = parse_flexible_number(&self.shares_input) else {
            self.form_error =
                Some("Indica cuántos títulos compraste (por ejemplo 10 o 2,5).".to_string());
            return None;
        };
        if shares <= 0.0 {
            self.form_error = Some("El número de títulos debe ser mayor que cero.".to_string());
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
                    self.form_error = Some(
                        "El precio de compra no es válido. Déjalo vacío para usar la cotización histórica de esa fecha o escribe un importe en USD."
                            .to_string(),
                    );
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
            symbol,
            shares,
            purchase_date,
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

    /// Dibuja la pestaña «Cartera» completa y devuelve una acción opcional.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        active_chart_symbol: Option<&str>,
        live_prices: &BTreeMap<String, f64>,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let eval = evaluate_portfolio(&self.lots, &self.series, live_prices, &self.config);
        let any_loading = self.is_any_loading();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);

                // Cabecera + botones de refresco y exportación CSV.
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Mi cartera · Valoración neta e IRPF (España)")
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
                                "Guardar las posiciones y el cálculo de impuestos en un archivo CSV",
                            )
                            .clicked()
                            && let Some(msg) = export_portfolio_csv_dialog(&eval, &self.config)
                        {
                            action = Some(PortfolioAction::Notice(msg));
                        }

                        if ui
                            .add_enabled(
                                !any_loading && !self.lots.is_empty(),
                                egui::Button::new(RichText::new("Actualizar precios").strong()),
                            )
                            .on_hover_text(
                                "Consultar en Alpaca las cotizaciones históricas de compra y el precio actual",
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
                                RichText::new("Actualizando cotizaciones…")
                                    .size(12.0)
                                    .color(pal.muted),
                            );
                        }
                    });
                });

                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Registra tus compras indicando la fecha de adquisición. Si dejas el precio de compra vacío, se toma automáticamente el cierre histórico de Alpaca en esa fecha. La valoración neta descuenta el IRPF de la Base del Ahorro vigente en España (19 % – 30 %, compensando ganancias y pérdidas).",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(10.0);

                // Barra de configuración fiscal y divisa.
                self.fiscal_bar_ui(ui, pal);
                ui.add_space(10.0);

                // Tarjetas de resumen con el valor neto descontando impuestos en España.
                summary_cards_ui(ui, pal, &eval, &self.config);
                ui.add_space(12.0);

                // Formulario para añadir o editar lotes de compra.
                if let Some(act) = self.form_card_ui(ui, pal, assets, active_chart_symbol) {
                    action = Some(act);
                }
                ui.add_space(12.0);

                // Tabla de posiciones (por lote o agrupada por acción).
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

    fn fiscal_bar_ui(&mut self, ui: &mut Ui, pal: &Palette) {
        let mut config_changed = false;
        card_frame(pal).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Parámetros fiscales (España)")
                        .strong()
                        .size(14.0)
                        .color(pal.heading),
                );
                ui.separator();

                ui.label(RichText::new("Cambio 1 $ =").size(13.0).color(pal.muted));
                let fx_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.fx_input)
                            .desired_width(68.0)
                            .hint_text("0,9200"),
                    )
                    .on_hover_text(
                        "Alpaca cotiza las acciones estadounidenses en USD ($). Este tipo de cambio convierte importes y plusvalías a euros (€) para aplicar los tramos del IRPF en España.",
                    );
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

                ui.separator();
                ui.label(
                    RichText::new("Otras ganancias/pérdidas del año:")
                        .size(13.0)
                        .color(pal.muted),
                );
                let other_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.other_gains_input)
                            .desired_width(86.0)
                            .hint_text("0,00"),
                    )
                    .on_hover_text(
                        "Opcional: suma aquí otras plusvalías (+), dividendos (+), intereses (+) o pérdidas (−) de la base del ahorro ya realizados este año en euros para situar tu cartera en el tramo marginal exacto del IRPF.",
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
                for (cur, label) in [
                    (DisplayCurrency::Eur, "EUR (€)"),
                    (DisplayCurrency::Usd, "USD ($)"),
                ] {
                    if ui
                        .selectable_label(self.config.display_currency == cur, label)
                        .on_hover_text("Cambiar la divisa principal de las tablas (los tramos del IRPF se calculan siempre en euros)")
                        .clicked()
                        && self.config.display_currency != cur
                    {
                        self.config.display_currency = cur;
                        config_changed = true;
                    }
                }
            });
        });

        if config_changed {
            let _ = storage::save_portfolio_config(&self.config);
        }
    }

    fn form_card_ui(
        &mut self,
        ui: &mut Ui,
        pal: &Palette,
        assets: Option<&[AssetInfo]>,
        active_chart_symbol: Option<&str>,
    ) -> Option<PortfolioAction> {
        let mut action: Option<PortfolioAction> = None;
        let mut edit_rect = egui::Rect::NOTHING;
        let mut submit = false;
        let is_editing = self.editing_id.is_some();

        card_frame(pal).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let title = if is_editing {
                    "Editar compra"
                } else {
                    "Añadir inversión"
                };
                ui.label(RichText::new(title).strong().size(16.0).color(pal.heading));

                if let Some(sym) = active_chart_symbol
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

                ui.label(RichText::new("Símbolo").size(13.0).color(pal.muted));
                let sym_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.symbol_input)
                            .desired_width(86.0)
                            .hint_text("AAPL")
                            .char_limit(15)
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text("Ticker de la acción o ETF en Alpaca (p. ej. AAPL, MSFT, SPY)");
                edit_rect = sym_resp.rect;
                self.symbol_edit_id = Some(sym_resp.id);
                if sym_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("Títulos").size(13.0).color(pal.muted));
                let shares_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.shares_input)
                            .desired_width(74.0)
                            .hint_text("10")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text("Número de acciones compradas (admite decimales, p. ej. 2,5)");
                if shares_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("Fecha compra").size(13.0).color(pal.muted));
                let date_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.date_input)
                            .desired_width(102.0)
                            .hint_text("DD/MM/AAAA")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Fecha en la que compraste los títulos (DD/MM/AAAA o AAAA-MM-DD). Se usará para obtener automáticamente la cotización de ese día si no indicas precio.",
                    );
                if date_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("P. compra ($)").size(13.0).color(pal.muted));
                let price_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.price_input)
                            .desired_width(114.0)
                            .hint_text("Auto (según fecha)")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Opcional: precio unitario en USD ($). Si lo dejas en blanco, se calcula con el precio de cierre histórico de Alpaca en la fecha de compra.",
                    );
                if price_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label(RichText::new("Comisión ($)").size(13.0).color(pal.muted));
                let fee_resp = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.fee_input)
                            .desired_width(68.0)
                            .hint_text("0,00")
                            .margin(egui::Margin::symmetric(5, 5)),
                    )
                    .on_hover_text(
                        "Opcional: comisión del bróker en la compra (en USD). En España los gastos de adquisición se suman al valor de compra y reducen la plusvalía.",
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

        self.symbol_suggestions_popup(ui, pal, edit_rect, assets);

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
        let cur = self.config.display_currency;
        let fx = self.config.usd_to_eur;

        card_frame(pal).show(ui, |ui| {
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
                    .on_hover_text("Ver cada lote individual con su fecha de compra")
                    .clicked()
                {
                    self.table_mode = TableMode::ByLot;
                }
                if ui
                    .selectable_label(
                        self.table_mode == TableMode::GroupedBySymbol,
                        "Agrupado por empresa",
                    )
                    .on_hover_text("Consolidar varios lotes del mismo valor con precio medio ponderado")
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
                        "Todavía no has añadido ninguna inversión. Introduce arriba el símbolo, cuántos títulos compraste y la fecha de compra para calcular automáticamente el valor de tu cartera antes y después de impuestos.",
                    )
                    .size(13.5)
                    .color(pal.muted),
                );
                ui.add_space(8.0);
                return;
            }

            egui::ScrollArea::horizontal()
                .id_salt("portfolio_table_scroll")
                .show(ui, |ui| match self.table_mode {
                    TableMode::ByLot => {
                        egui::Grid::new("portfolio_lots_grid")
                            .num_columns(10)
                            .striped(true)
                            .spacing([14.0, 7.0])
                            .show(ui, |ui| {
                                header_cell(ui, pal, "Símbolo");
                                header_cell(ui, pal, "Fecha compra");
                                header_cell(ui, pal, "Títulos");
                                header_cell(ui, pal, "P. compra ($)");
                                header_cell(ui, pal, "P. actual ($)");
                                header_cell(ui, pal, &format!("Coste ({})", cur.symbol()));
                                header_cell(ui, pal, &format!("Valor bruto ({})", cur.symbol()));
                                header_cell(ui, pal, &format!("Plusvalía ({})", cur.symbol()));
                                header_cell(ui, pal, "Peso");
                                header_cell(ui, pal, "Acciones");
                                ui.end_row();

                                let today = Local::now().date_naive();
                                for item in &eval.lots {
                                    // Símbolo clicable → abre gráfica
                                    if ui
                                        .add(egui::Button::new(
                                            RichText::new(&item.lot.symbol)
                                                .strong()
                                                .color(pal.heading),
                                        ))
                                        .on_hover_text("Ver gráfica de velas de este símbolo")
                                        .clicked()
                                    {
                                        action =
                                            Some(PortfolioAction::OpenChart(item.lot.symbol.clone()));
                                    }

                                    // Fecha compra + antigüedad en tooltip
                                    let held_days =
                                        (today - item.lot.purchase_date).num_days().max(0);
                                    ui.label(
                                        RichText::new(fmt_date_long(item.lot.purchase_date))
                                            .color(pal.text),
                                    )
                                    .on_hover_text(format!("Antigüedad: {held_days} días"));

                                    // Títulos
                                    ui.label(
                                        RichText::new(trim_trailing_zeros(&fmt_decimal(
                                            item.lot.shares,
                                            4,
                                        )))
                                        .monospace()
                                        .color(pal.text),
                                    );

                                    // Precio compra
                                    match (item.buy_price_usd, item.buy_source) {
                                        (Some(bp), BuyPriceSource::Manual) => {
                                            let tip = format!(
                                                "Precio manual · Equivalente: {}",
                                                fmt_eur(bp * fx)
                                            );
                                            ui.label(
                                                RichText::new(fmt_usd(bp))
                                                    .monospace()
                                                    .color(pal.text),
                                            )
                                            .on_hover_text(tip);
                                        }
                                        (Some(bp), BuyPriceSource::HistoricalClose(sess)) => {
                                            let note = if sess == item.lot.purchase_date {
                                                format!(
                                                    "Cierre histórico de Alpaca el {} · Equivalente: {}",
                                                    fmt_date_long(sess),
                                                    fmt_eur(bp * fx)
                                                )
                                            } else {
                                                format!(
                                                    "Cierre histórico de Alpaca en la sesión hábil más cercana ({}) · Equivalente: {}",
                                                    fmt_date_long(sess),
                                                    fmt_eur(bp * fx)
                                                )
                                            };
                                            ui.label(
                                                RichText::new(format!("{} · auto", fmt_usd(bp)))
                                                    .monospace()
                                                    .color(pal.text),
                                            )
                                            .on_hover_text(note);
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
                                                    "No se encontró cotización histórica en Alpaca para esa fecha. Edita la compra e indica el precio manualmente.",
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

                                    // Precio actual + variación diaria
                                    match item.current_price_usd {
                                        Some(cp) => {
                                            let tip = match item.daily_change_pct {
                                                Some(pct) => format!(
                                                    "Variación última sesión: {} · Equivalente: {}",
                                                    fmt_pct(pct),
                                                    fmt_eur(cp * fx)
                                                ),
                                                None => format!("Equivalente: {}", fmt_eur(cp * fx)),
                                            };
                                            ui.label(
                                                RichText::new(fmt_usd(cp))
                                                    .monospace()
                                                    .color(pal.heading),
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
                                    match (item.cost_eur, item.cost_usd) {
                                        (Some(c_eur), Some(c_usd)) => {
                                            let fee_tip = if item.lot.fee_usd > 0.0 {
                                                format!(
                                                    "Incluye comisión de {} · {} / {}",
                                                    fmt_usd(item.lot.fee_usd),
                                                    fmt_eur(c_eur),
                                                    fmt_usd(c_usd)
                                                )
                                            } else {
                                                format!("{} / {}", fmt_eur(c_eur), fmt_usd(c_usd))
                                            };
                                            ui.label(
                                                RichText::new(cur.fmt_amount(c_eur, c_usd))
                                                    .monospace()
                                                    .color(pal.text),
                                            )
                                            .on_hover_text(fee_tip);
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Valor bruto
                                    match (item.market_value_eur, item.market_value_usd) {
                                        (Some(v_eur), Some(v_usd)) => {
                                            ui.label(
                                                RichText::new(cur.fmt_amount(v_eur, v_usd))
                                                    .monospace()
                                                    .strong()
                                                    .color(pal.heading),
                                            )
                                            .on_hover_text(format!(
                                                "{} / {}",
                                                fmt_eur(v_eur),
                                                fmt_usd(v_usd)
                                            ));
                                        }
                                        _ => {
                                            ui.label(RichText::new("—").color(pal.muted));
                                        }
                                    }

                                    // Plusvalía / Minusvalía
                                    match (item.gain_eur, item.gain_usd) {
                                        (Some(g_eur), Some(g_usd)) => {
                                            let color = gain_color(pal, g_eur);
                                            let pct_str = item
                                                .gain_pct
                                                .map(|p| format!(" ({})", fmt_pct(p)))
                                                .unwrap_or_default();
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}{pct_str}",
                                                    cur.fmt_signed_amount(g_eur, g_usd)
                                                ))
                                                .monospace()
                                                .strong()
                                                .color(color),
                                            );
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
                            .num_columns(9)
                            .striped(true)
                            .spacing([14.0, 7.0])
                            .show(ui, |ui| {
                                header_cell(ui, pal, "Símbolo");
                                header_cell(ui, pal, "Compras");
                                header_cell(ui, pal, "Títulos tot.");
                                header_cell(ui, pal, "P. medio ($)");
                                header_cell(ui, pal, "P. actual ($)");
                                header_cell(ui, pal, &format!("Coste ({})", cur.symbol()));
                                header_cell(ui, pal, &format!("Valor bruto ({})", cur.symbol()));
                                header_cell(ui, pal, &format!("Plusvalía ({})", cur.symbol()));
                                header_cell(ui, pal, "Peso");
                                ui.end_row();

                                for pos in &eval.grouped {
                                    if ui
                                        .add(egui::Button::new(
                                            RichText::new(&pos.symbol).strong().color(pal.heading),
                                        ))
                                        .on_hover_text("Ver gráfica de velas de este símbolo")
                                        .clicked()
                                    {
                                        action = Some(PortfolioAction::OpenChart(pos.symbol.clone()));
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
                                            pos.avg_buy_price_usd
                                                .map(fmt_usd)
                                                .unwrap_or_else(|| "—".to_string()),
                                        )
                                        .monospace()
                                        .color(pal.text),
                                    );

                                    ui.label(
                                        RichText::new(
                                            pos.current_price_usd
                                                .map(fmt_usd)
                                                .unwrap_or_else(|| "—".to_string()),
                                        )
                                        .monospace()
                                        .color(pal.heading),
                                    );

                                    ui.label(
                                        RichText::new(cur.fmt_amount(pos.cost_eur, pos.cost_usd))
                                            .monospace()
                                            .color(pal.text),
                                    );

                                    ui.label(
                                        RichText::new(
                                            cur.fmt_amount(pos.market_value_eur, pos.market_value_usd),
                                        )
                                        .monospace()
                                        .strong()
                                        .color(pal.heading),
                                    );

                                    let color = gain_color(pal, pos.gain_eur);
                                    let pct_str = pos
                                        .gain_pct
                                        .map(|p| format!(" ({})", fmt_pct(p)))
                                        .unwrap_or_default();
                                    ui.label(
                                        RichText::new(format!(
                                            "{}{pct_str}",
                                            cur.fmt_signed_amount(pos.gain_eur, pos.gain_usd)
                                        ))
                                        .monospace()
                                        .strong()
                                        .color(color),
                                    );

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
        if let Some(id) = delete_id {
            if storage::delete_portfolio_lot(id).is_ok() {
                self.lots.retain(|l| l.id != id);
                if self.editing_id == Some(id) {
                    self.reset_form();
                }
            }
        }
        action
    }
}

// ------------------------------------------------ tarjetas y tablas UI ----

fn summary_cards_ui(
    ui: &mut Ui,
    pal: &Palette,
    eval: &PortfolioEvaluation,
    config: &PortfolioConfig,
) {
    let cur = config.display_currency;

    ui.columns(5, |cols| {
        // 1. Capital invertido
        kpi_card(
            &mut cols[0],
            pal,
            false,
            "Capital invertido",
            &cur.fmt_amount(eval.total_cost_eur, eval.total_cost_usd),
            pal.heading,
            &secondary_currency_line(cur, eval.total_cost_eur, eval.total_cost_usd),
        );

        // 2. Valor bruto actual
        kpi_card(
            &mut cols[1],
            pal,
            false,
            "Valor bruto actual",
            &cur.fmt_amount(eval.gross_value_eur, eval.gross_value_usd),
            pal.heading,
            &secondary_currency_line(cur, eval.gross_value_eur, eval.gross_value_usd),
        );

        // 3. Plusvalía / Minusvalía bruta
        let gain_col = gain_color(pal, eval.net_gain_eur);
        let gain_sub = match eval.net_gain_pct {
            Some(pct) => format!(
                "{} · {}",
                fmt_pct(pct),
                secondary_currency_line(cur, eval.net_gain_eur, eval.net_gain_usd)
            ),
            None => "Sin compras valoradas".to_string(),
        };
        kpi_card(
            &mut cols[2],
            pal,
            false,
            "Plusvalía latente",
            &cur.fmt_signed_amount(eval.net_gain_eur, eval.net_gain_usd),
            gain_col,
            &gain_sub,
        );

        // 4. Impuestos estimados en España (IRPF)
        let tax_col = if eval.tax.estimated_tax_eur > 0.0 {
            pal.warn
        } else {
            pal.muted
        };
        let tax_sub = match eval.tax.effective_rate_pct {
            Some(eff) => match cur {
                DisplayCurrency::Eur => format!("Tipo medio efectivo: {} %", fmt_decimal(eff, 2)),
                DisplayCurrency::Usd => format!(
                    "{} · {} % ef.",
                    fmt_usd(eval.estimated_tax_usd),
                    fmt_decimal(eff, 2)
                ),
            },
            None if eval.tax.compensable_loss_eur > 0.0 => {
                format!(
                    "Saldo a compensar: {}",
                    fmt_eur(eval.tax.compensable_loss_eur)
                )
            }
            None => "0,00 € a pagar".to_string(),
        };
        kpi_card(
            &mut cols[3],
            pal,
            false,
            "IRPF estimado (España)",
            &fmt_eur(eval.tax.estimated_tax_eur),
            tax_col,
            &tax_sub,
        );

        // 5. VALOR NETO TRAS IMPUESTOS (destacado)
        let net_profit_str = cur.fmt_signed_amount(
            eval.net_profit_after_tax_eur,
            eval.net_profit_after_tax_usd,
        );
        let net_sub = match eval.net_profit_after_tax_pct {
            Some(pct) => format!("Beneficio neto: {net_profit_str} ({})", fmt_pct(pct)),
            None => format!(
                "{}",
                secondary_currency_line(
                    cur,
                    eval.net_value_after_tax_eur,
                    eval.net_value_after_tax_usd
                )
            ),
        };
        kpi_card(
            &mut cols[4],
            pal,
            true,
            "Valor neto (tras IRPF)",
            &cur.fmt_amount(eval.net_value_after_tax_eur, eval.net_value_after_tax_usd),
            pal.bull,
            &net_sub,
        );
    });

    if eval.pending_lots > 0 {
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "Nota: {} compra(s) valorada(s) y {} pendiente(s) de cotización histórica o actual (aún no incluidas en los totales).",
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
                    .size(19.0)
                    .color(value_color),
            );
            ui.add_space(2.0);
            ui.label(RichText::new(subtitle).size(11.5).color(pal.muted));
        });
}

fn tax_breakdown_card_ui(ui: &mut Ui, pal: &Palette, eval: &PortfolioEvaluation) {
    let t = &eval.tax;
    card_frame(pal).show(ui, |ui| {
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
                "Cómo se calcula: simulación de reembolso total a precios actuales según la escala estatal de la Base Imponible del Ahorro del IRPF vigente en España (Ley 7/2024: 19 % hasta 6.000 €, 21 % de 6.000 a 50.000 €, 23 % de 50.000 a 200.000 €, 27 % de 200.000 a 300.000 € y 30 % a partir de 300.000 €). Las minusvalías se compensan con las plusvalías; si el saldo global es negativo la cuota es 0 € y la pérdida puede compensarse en los 4 ejercicios siguientes. En ventas parciales Hacienda aplica la regla FIFO (las primeras acciones compradas son las primeras que se venden). Cálculo orientativo en territorio común; no constituye asesoramiento fiscal.",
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

fn secondary_currency_line(cur: DisplayCurrency, eur: f64, usd: f64) -> String {
    match cur {
        DisplayCurrency::Eur => fmt_usd(usd),
        DisplayCurrency::Usd => fmt_eur(eur),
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
        // 0 € o pérdida -> 0 €
        assert_eq!(calc_spanish_savings_tax_raw(0.0), 0.0);
        assert_eq!(calc_spanish_savings_tax_raw(-500.0), 0.0);

        // 5.000 € -> todo al 19 % = 950 €
        assert!((calc_spanish_savings_tax_raw(5_000.0) - 950.0).abs() < 1e-9);

        // 10.000 € -> 6.000 * 0,19 (1.140) + 4.000 * 0,21 (840) = 1.980 €
        assert!((calc_spanish_savings_tax_raw(10_000.0) - 1_980.0).abs() < 1e-9);

        // 60.000 € -> 1.140 + 44.000 * 0,21 (9.240) + 10.000 * 0,23 (2.300) = 12.680 €
        assert!((calc_spanish_savings_tax_raw(60_000.0) - 12_680.0).abs() < 1e-9);

        // 250.000 € -> 1.140 + 9.240 + 150.000 * 0,23 (34.500) + 50.000 * 0,27 (13.500) = 58.380 €
        assert!((calc_spanish_savings_tax_raw(250_000.0) - 58_380.0).abs() < 1e-9);

        // 350.000 € -> 1.140 + 9.240 + 34.500 + 100.000 * 0,27 (27.000) + 50.000 * 0,30 (15.000) = 86.880 €
        assert!((calc_spanish_savings_tax_raw(350_000.0) - 86_880.0).abs() < 1e-9);
    }

    #[test]
    fn spanish_tax_compensates_losses_and_respects_other_annual_gains() {
        // Ganancia +12.000 € y pérdida -2.000 € -> neto +10.000 € -> IRPF 1.980 €
        let t = compute_spanish_tax(12_000.0, -2_000.0, 0.0);
        assert!((t.net_portfolio_gain_eur - 10_000.0).abs() < 1e-9);
        assert!((t.estimated_tax_eur - 1_980.0).abs() < 1e-9);
        assert!((t.brackets[0].taxable_eur - 6_000.0).abs() < 1e-9);
        assert!((t.brackets[1].taxable_eur - 4_000.0).abs() < 1e-9);

        // Con +5.000 € ya realizados en el año, una ganancia de +4.000 € ocupa
        // los últimos 1.000 € al 19 % (190 €) y 3.000 € al 21 % (630 €) = 820 €.
        let t_marginal = compute_spanish_tax(4_000.0, 0.0, 5_000.0);
        assert!((t_marginal.estimated_tax_eur - 820.0).abs() < 1e-9);
        assert!((t_marginal.brackets[0].taxable_eur - 1_000.0).abs() < 1e-9);
        assert!((t_marginal.brackets[1].taxable_eur - 3_000.0).abs() < 1e-9);

        // Con -3.000 € de pérdidas previas en el año, una ganancia de +10.000 €
        // tributa solo por 7.000 € -> 6.000 * 0,19 + 1.000 * 0,21 = 1.350 €.
        let t_offset = compute_spanish_tax(10_000.0, 0.0, -3_000.0);
        assert!((t_offset.taxable_portfolio_gain_eur - 7_000.0).abs() < 1e-9);
        assert!((t_offset.estimated_tax_eur - 1_350.0).abs() < 1e-9);

        // Cartera global en pérdidas: 0 € de impuesto y saldo compensable positivo.
        let t_loss = compute_spanish_tax(500.0, -2_000.0, 0.0);
        assert_eq!(t_loss.estimated_tax_eur, 0.0);
        assert!(t_loss.effective_rate_pct.is_none());
        assert!((t_loss.compensable_loss_eur - 1_500.0).abs() < 1e-9);
    }

    #[test]
    fn historical_price_resolves_exact_session_and_weekend_fallback() {
        let candles = vec![
            candle_on(2024, 3, 15, 172.50), // viernes
            candle_on(2024, 3, 18, 174.00), // lunes
        ];
        // Viernes exacto
        let exact =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap());
        assert_eq!(
            exact,
            Some((172.50, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()))
        );

        // Sábado 16 -> toma el cierre del viernes 15
        let weekend =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2024, 3, 16).unwrap());
        assert_eq!(
            weekend,
            Some((172.50, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()))
        );

        // Jueves 14 (justo antes de la primera vela disponible) -> lunes/viernes cercano
        let before =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2024, 3, 14).unwrap());
        assert_eq!(
            before,
            Some((172.50, NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()))
        );

        // Fecha muy alejada (> 10 días) -> None para no inventar un precio falso
        let too_old =
            resolve_historical_price(&candles, NaiveDate::from_ymd_opt(2020, 1, 1).unwrap());
        assert!(too_old.is_none());
    }

    #[test]
    fn evaluate_portfolio_computes_net_after_tax_value() {
        let lots = vec![
            PortfolioLot {
                id: 1,
                symbol: "AAPL".into(),
                shares: 100.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 1, 10).unwrap(),
                manual_price_usd: None, // se toma de las velas: 100 $
                fee_usd: 0.0,
            },
            PortfolioLot {
                id: 2,
                symbol: "INTC".into(),
                shares: 50.0,
                purchase_date: NaiveDate::from_ymd_opt(2024, 2, 5).unwrap(),
                manual_price_usd: Some(40.0), // coste 2.000 $
                fee_usd: 0.0,
            },
        ];

        let mut series = BTreeMap::new();
        series.insert(
            "AAPL".into(),
            SymbolSeries {
                candles: vec![
                    candle_on(2024, 1, 10, 100.0),
                    candle_on(2025, 3, 1, 200.0), // valor 20.000 $ (+10.000 $)
                ],
                loading: false,
                error: None,
            },
        );
        series.insert(
            "INTC".into(),
            SymbolSeries {
                candles: vec![candle_on(2025, 3, 1, 20.0)], // valor 1.000 $ (-1.000 $)
                loading: false,
                error: None,
            },
        );

        // Tipo de cambio 1 $ = 1 € para verificar números redondos:
        // Coste total = 10.000 + 2.000 = 12.000 €
        // Valor bruto = 20.000 + 1.000 = 21.000 €
        // Plusvalía neta = +10.000 - 1.000 = +9.000 €
        // IRPF España sobre 9.000 € = 6.000 * 0,19 (1.140) + 3.000 * 0,21 (630) = 1.770 €
        // Valor neto tras IRPF = 21.000 - 1.770 = 19.230 €
        let cfg = PortfolioConfig {
            usd_to_eur: 1.0,
            other_annual_gains_eur: 0.0,
            display_currency: DisplayCurrency::Eur,
        };
        let eval = evaluate_portfolio(&lots, &series, &BTreeMap::new(), &cfg);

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
    fn flexible_date_and_number_parsers_accept_spanish_and_iso_formats() {
        assert_eq!(
            parse_flexible_date("15/03/2024").unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()
        );
        assert_eq!(
            parse_flexible_date("2024-03-15").unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 15).unwrap()
        );
        assert_eq!(
            parse_flexible_date("5-3-2024").unwrap(),
            NaiveDate::from_ymd_opt(2024, 3, 5).unwrap()
        );
        assert!(parse_flexible_date("31/02/2024").is_err());
        assert!(parse_flexible_date("15/03/24").is_err());

        assert_eq!(parse_flexible_number("1.234,56"), Some(1234.56));
        assert_eq!(parse_flexible_number("1234.56"), Some(1234.56));
        assert_eq!(parse_flexible_number("2,5"), Some(2.5));
        assert_eq!(parse_flexible_number("-300,25"), Some(-300.25));
        assert_eq!(parse_flexible_number(""), None);
    }
}

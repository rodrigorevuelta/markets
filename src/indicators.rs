//! Indicadores técnicos calculados sobre la serie de cierres.
//!
//! Todas las funciones devuelven un vector alineado con las velas de entrada:
//! `None` en las posiciones donde el indicador aún no tiene suficientes datos.

use crate::model::Candle;

/// Media móvil simple.
pub fn sma(values: &[f64], period: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; values.len()];
    if period == 0 || values.len() < period {
        return out;
    }
    let mut sum = 0.0_f64;
    for (i, v) in values.iter().enumerate() {
        sum += *v;
        if i >= period {
            sum -= values[i - period];
        }
        if i + 1 >= period {
            out[i] = Some(sum / period as f64);
        }
    }
    out
}

/// Media móvil exponencial. La primera `period` observaciones se usan como
/// semilla (su media aritmética); antes de eso el resultado es `None`.
pub fn ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    ema_opt(&values.iter().map(|v| Some(*v)).collect::<Vec<_>>(), period)
}

fn ema_opt(values: &[Option<f64>], period: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; values.len()];
    if period == 0 {
        return out;
    }
    let k = 2.0 / (period as f64 + 1.0);
    let mut seen = 0usize;
    let mut seed_sum = 0.0_f64;
    let mut prev: Option<f64> = None;
    for (i, v) in values.iter().enumerate() {
        let Some(v) = *v else {
            // Un hueco reinicia la semilla: el EMA solo empieza cuando hay
            // `period` observaciones consecutivas.
            seen = 0;
            seed_sum = 0.0;
            prev = None;
            continue;
        };
        if let Some(p) = prev {
            let e = (v - p) * k + p;
            out[i] = Some(e);
            prev = Some(e);
        } else {
            seen += 1;
            seed_sum += v;
            if seen == period {
                let e = seed_sum / period as f64;
                out[i] = Some(e);
                prev = Some(e);
            }
        }
    }
    out
}

/// Media móvil simple que ignora huecos: exige `period` valores consecutivos
/// con dato para empezar (se usa para suavizar series como el %K).
fn sma_opt(values: &[Option<f64>], period: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; values.len()];
    if period == 0 {
        return out;
    }
    let mut window: std::collections::VecDeque<f64> = std::collections::VecDeque::new();
    let mut sum = 0.0_f64;
    for (i, v) in values.iter().enumerate() {
        let Some(v) = *v else {
            window.clear();
            sum = 0.0;
            continue;
        };
        window.push_back(v);
        sum += v;
        if window.len() > period {
            sum -= window.pop_front().unwrap_or(0.0);
        }
        if window.len() == period {
            out[i] = Some(sum / period as f64);
        }
    }
    out
}

/// Resultado de las tres series de las Bandas de Bollinger.
#[derive(Debug, Clone, Default)]
pub struct BollingerSeries {
    pub middle: Vec<Option<f64>>,
    pub upper: Vec<Option<f64>>,
    pub lower: Vec<Option<f64>>,
}

/// Bandas de Bollinger: SMA de `period` y ± `mult` desviaciones típicas
/// (poblacionales) de los cierres en esa ventana.
pub fn bollinger(closes: &[f64], period: usize, mult: f64) -> BollingerSeries {
    let n = closes.len();
    let empty = || vec![None; n];
    let mut middle = empty();
    let mut upper = empty();
    let mut lower = empty();
    if period == 0 || n < period || !mult.is_finite() {
        return BollingerSeries {
            middle,
            upper,
            lower,
        };
    }
    let mut sum = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for (i, v) in closes.iter().enumerate() {
        sum += *v;
        sum_sq += *v * *v;
        if i >= period {
            let old = closes[i - period];
            sum -= old;
            sum_sq -= old * old;
        }
        if i + 1 >= period {
            let mean = sum / period as f64;
            // Varianza poblacional; se evita un valor negativo por redondeo.
            let variance = (sum_sq / period as f64 - mean * mean).max(0.0);
            let sd = variance.sqrt();
            middle[i] = Some(mean);
            upper[i] = Some(mean + mult * sd);
            lower[i] = Some(mean - mult * sd);
        }
    }
    BollingerSeries {
        middle,
        upper,
        lower,
    }
}

/// VWAP acumulado: precio típico `(máximo + mínimo + cierre) / 3` ponderado por
/// el volumen desde la primera vela cargada.
pub fn vwap(candles: &[Candle]) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(candles.len());
    let mut cum_pv = 0.0_f64;
    let mut cum_v = 0.0_f64;
    for c in candles {
        let typical = (c.h + c.l + c.c) / 3.0;
        let v = c.v.max(0.0);
        cum_pv += typical * v;
        cum_v += v;
        if cum_v > 0.0 {
            out.push(Some(cum_pv / cum_v));
        } else {
            out.push(None);
        }
    }
    out
}

/// Resultado del oscilador estocástico lento (%K suavizado y %D).
#[derive(Debug, Clone, Default)]
pub struct StochasticSeries {
    pub k: Vec<Option<f64>>,
    pub d: Vec<Option<f64>>,
}

/// Oscilador estocástico lento. El %K bruto compara el cierre con el mínimo y
/// el máximo de las últimas `k_period` velas; después se suaviza con una SMA de
/// `k_smooth` (normalmente 3) y el %D es una SMA de `d_period` (normalmente 3)
/// del %K suavizado.
pub fn stochastic(
    candles: &[Candle],
    k_period: usize,
    k_smooth: usize,
    d_period: usize,
) -> StochasticSeries {
    let n = candles.len();
    let mut raw = vec![None; n];
    if k_period > 0 {
        for i in 0..n {
            if i + 1 < k_period {
                continue;
            }
            let start = i + 1 - k_period;
            let mut hi = f64::NEG_INFINITY;
            let mut lo = f64::INFINITY;
            for c in &candles[start..=i] {
                hi = hi.max(c.h);
                lo = lo.min(c.l);
            }
            let range = hi - lo;
            raw[i] = Some(if range <= 0.0 {
                50.0
            } else {
                100.0 * (candles[i].c - lo) / range
            });
        }
    }
    let k = if k_smooth > 0 {
        sma_opt(&raw, k_smooth)
    } else {
        raw
    };
    let d = if d_period > 0 {
        sma_opt(&k, d_period)
    } else {
        vec![None; n]
    };
    StochasticSeries { k, d }
}

/// ATR (Average True Range) de Wilder con periodo `period` (normalmente 14).
///
/// El rango verdadero de cada vela es el mayor de: máximo − mínimo,
/// |máximo − cierre anterior| y |mínimo − cierre anterior|. La primera vela usa
/// simplemente máximo − mínimo. El ATR es la media de los primeros `period`
/// rangos verdaderos y después un suavizado de Wilder.
pub fn atr(candles: &[Candle], period: usize) -> Vec<Option<f64>> {
    let n = candles.len();
    let mut out = vec![None; n];
    if period == 0 || n < period {
        return out;
    }
    let mut tr = Vec::with_capacity(n);
    for (i, c) in candles.iter().enumerate() {
        let range = c.h - c.l;
        let value = if i == 0 {
            range
        } else {
            let prev = candles[i - 1].c;
            range.max((c.h - prev).abs()).max((c.l - prev).abs())
        };
        tr.push(value);
    }
    let mut avg = tr[..period].iter().sum::<f64>() / period as f64;
    out[period - 1] = Some(avg);
    for i in period..n {
        avg = (avg * (period as f64 - 1.0) + tr[i]) / period as f64;
        out[i] = Some(avg);
    }
    out
}

/// Índice de fuerza relativa (RSI de Wilder) con periodo `period` (normalmente 14).
pub fn rsi(closes: &[f64], period: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; closes.len()];
    if period == 0 || closes.len() <= period {
        return out;
    }
    let rsi_from = |avg_gain: f64, avg_loss: f64| -> f64 {
        if avg_loss == 0.0 {
            if avg_gain == 0.0 { 50.0 } else { 100.0 }
        } else {
            100.0 - 100.0 / (1.0 + avg_gain / avg_loss)
        }
    };

    let (mut gain_sum, mut loss_sum) = (0.0_f64, 0.0_f64);
    for i in 1..=period {
        let change = closes[i] - closes[i - 1];
        if change >= 0.0 {
            gain_sum += change;
        } else {
            loss_sum -= change;
        }
    }
    let mut avg_gain = gain_sum / period as f64;
    let mut avg_loss = loss_sum / period as f64;
    out[period] = Some(rsi_from(avg_gain, avg_loss));

    for i in (period + 1)..closes.len() {
        let change = closes[i] - closes[i - 1];
        let gain = if change > 0.0 { change } else { 0.0 };
        let loss = if change < 0.0 { -change } else { 0.0 };
        avg_gain = (avg_gain * (period as f64 - 1.0) + gain) / period as f64;
        avg_loss = (avg_loss * (period as f64 - 1.0) + loss) / period as f64;
        out[i] = Some(rsi_from(avg_gain, avg_loss));
    }
    out
}

/// Resultado de las tres series del MACD.
#[derive(Debug, Clone, Default)]
pub struct MacdSeries {
    pub macd: Vec<Option<f64>>,
    pub signal: Vec<Option<f64>>,
    pub histogram: Vec<Option<f64>>,
}

/// MACD: EMA rápida − EMA lenta, su señal (EMA del MACD) y el histograma.
pub fn macd(closes: &[f64], fast: usize, slow: usize, signal_period: usize) -> MacdSeries {
    let n = closes.len();
    if fast == 0 || slow == 0 || fast >= slow || n == 0 {
        return MacdSeries::default();
    }
    let fast_ema = ema(closes, fast);
    let slow_ema = ema(closes, slow);
    let macd_line: Vec<Option<f64>> = (0..n)
        .map(|i| match (fast_ema[i], slow_ema[i]) {
            (Some(f), Some(s)) => Some(f - s),
            _ => None,
        })
        .collect();
    let signal_line = ema_opt(&macd_line, signal_period);
    let histogram: Vec<Option<f64>> = (0..n)
        .map(|i| match (macd_line[i], signal_line[i]) {
            (Some(m), Some(s)) => Some(m - s),
            _ => None,
        })
        .collect();
    MacdSeries {
        macd: macd_line,
        signal: signal_line,
        histogram,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|v| (v - b).abs() < 1e-9)
    }

    #[test]
    fn sma_has_no_values_until_enough_data() {
        let out = sma(&[1.0, 2.0, 3.0, 4.0, 5.0], 3);
        assert_eq!(out[0], None);
        assert_eq!(out[1], None);
        assert!(approx(out[2], 2.0));
        assert!(approx(out[3], 3.0));
        assert!(approx(out[4], 4.0));
        assert!(sma(&[1.0, 2.0], 3).iter().all(|v| v.is_none()));
        assert!(sma(&[], 3).is_empty());
        assert!(sma(&[1.0], 0).iter().all(|v| v.is_none()));
    }

    #[test]
    fn ema_seeds_with_sma_and_then_smooths() {
        let out = ema(&[1.0, 2.0, 3.0, 4.0, 5.0], 3);
        assert_eq!(out[0], None);
        assert_eq!(out[1], None);
        assert!(approx(out[2], 2.0));
        // k = 2/4 = 0.5 → 2 + (4-2)*0.5 = 3.0 ; 3.0 + (5-3.0)*0.5 = 4.0
        assert!(approx(out[3], 3.0));
        assert!(approx(out[4], 4.0));
    }

    #[test]
    fn rsi_is_100_when_everything_rises_and_0_when_everything_falls() {
        let up: Vec<f64> = (0..30).map(|i| 100.0 + i as f64).collect();
        let down: Vec<f64> = (0..30).map(|i| 100.0 - i as f64).collect();
        let r_up = rsi(&up, 14);
        let r_down = rsi(&down, 14);
        assert!(r_up[..14].iter().all(|v| v.is_none()));
        assert!(approx(r_up[14], 100.0));
        assert!(approx(*r_up.last().unwrap(), 100.0));
        assert!(approx(r_down[14], 0.0));
        // Serie plana: sin ganancias ni pérdidas → 50.
        let flat = vec![50.0; 20];
        assert!(approx(rsi(&flat, 14)[14], 50.0));
        // Muy pocos datos: todo None.
        assert!(rsi(&[1.0, 2.0, 3.0], 14).iter().all(|v| v.is_none()));
    }

    #[test]
    fn rsi_of_alternating_changes_stays_near_fifty() {
        // +1, -1, +1, -1... las medias de Wilder convergen a 50.
        let prices: Vec<f64> = (0..200)
            .map(|i| if i % 2 == 0 { 100.0 } else { 101.0 })
            .collect();
        let r = rsi(&prices, 14);
        let last = r.last().unwrap().unwrap();
        assert!((last - 50.0).abs() < 2.0, "RSI inesperado: {last}");
    }

    #[test]
    fn macd_of_constant_series_is_zero_after_warmup() {
        let closes = vec![42.0; 80];
        let m = macd(&closes, 12, 26, 9);
        assert_eq!(m.macd.len(), 80);
        // La EMA lenta existe desde la posición 25.
        assert!(m.macd[24].is_none());
        assert!(approx(m.macd[25], 0.0));
        // La señal necesita 9 valores de MACD → desde la posición 33.
        assert!(m.signal[32].is_none());
        assert!(approx(m.signal[33], 0.0));
        assert!(approx(m.histogram[33], 0.0));
    }

    #[test]
    fn macd_is_positive_in_an_uptrend() {
        // Subida cada vez más pronunciada: el MACD crece y supera a su señal.
        let closes: Vec<f64> = (0..120).map(|i| 50.0 + 0.01 * (i as f64).powi(2)).collect();
        let m = macd(&closes, 12, 26, 9);
        let last_macd = m.macd.last().unwrap().unwrap();
        let last_hist = m.histogram.last().unwrap().unwrap();
        assert!(last_macd > 0.0);
        assert!(last_hist > 0.0);

        // En una subida lineal el MACD se estabiliza en un valor positivo y el
        // histograma tiende a cero.
        let linear: Vec<f64> = (0..120).map(|i| 50.0 + i as f64).collect();
        let m = macd(&linear, 12, 26, 9);
        assert!(m.macd.last().unwrap().unwrap() > 0.0);
        assert!(m.histogram.last().unwrap().unwrap().abs() < 1e-9);
    }

    #[test]
    fn macd_rejects_invalid_periods() {
        let m = macd(&[1.0, 2.0, 3.0], 26, 12, 9);
        assert!(m.macd.is_empty());
        assert!(m.signal.is_empty());
    }

    fn bar(day: u32, o: f64, h: f64, l: f64, c: f64, v: f64) -> Candle {
        Candle {
            t: format!("2025-01-{day:02}T00:00:00Z").parse().unwrap(),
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
    fn bollinger_bands_bracket_the_middle_sma() {
        let closes = vec![10.0, 12.0, 14.0, 16.0, 18.0];
        let b = bollinger(&closes, 3, 2.0);
        assert!(b.middle[0].is_none());
        assert!(b.middle[1].is_none());
        assert!(approx(b.middle[2], 12.0));
        // Desviación poblacional de [10, 12, 14] = sqrt(8/3) ≈ 1.63299.
        let sd = (8.0_f64 / 3.0).sqrt();
        assert!(approx(b.upper[2], 12.0 + 2.0 * sd));
        assert!(approx(b.lower[2], 12.0 - 2.0 * sd));
        // Serie constante: las bandas se pegan a la media.
        let flat = bollinger(&[7.0; 30], 20, 2.0);
        assert!(approx(flat.middle[25], 7.0));
        assert!(approx(flat.upper[25], 7.0));
        assert!(approx(flat.lower[25], 7.0));
        // Parámetros inválidos: todo None con la misma longitud.
        assert!(bollinger(&closes, 0, 2.0).middle.iter().all(|v| v.is_none()));
        assert!(bollinger(&closes, 10, 2.0).upper.iter().all(|v| v.is_none()));
    }

    #[test]
    fn vwap_weights_typical_price_by_volume() {
        let candles = [
            bar(1, 10.0, 12.0, 8.0, 10.0, 100.0), // típico 10
            bar(2, 20.0, 22.0, 18.0, 20.0, 300.0), // típico (22+18+20)/3 = 20
        ];
        let v = vwap(&candles);
        assert!(approx(v[0], 10.0));
        // (10*100 + 20*300) / 400 = 17.5
        assert!(approx(v[1], 17.5));
        // Sin volumen no hay VWAP definido.
        let no_vol = [bar(1, 10.0, 12.0, 8.0, 10.0, 0.0)];
        assert!(vwap(&no_vol)[0].is_none());
    }

    #[test]
    fn stochastic_reaches_extremes_and_crosses_at_midpoint() {
        let mut candles = Vec::new();
        for i in 0..10 {
            let p = 100.0 + i as f64;
            candles.push(bar(i + 1, p, p + 1.0, p - 1.0, p, 1000.0));
        }
        let s = stochastic(&candles, 5, 3, 3);
        // El %K bruto empieza en la vela 5 (índice 4) y necesita 3 valores
        // consecutivos para suavizarse: el %K lento aparece en el índice 6.
        assert!(s.k[5].is_none());
        assert!(s.k[6].is_some());
        // En una subida monótona el cierre queda cerca del máximo de la ventana:
        // mínimo = p-5, máximo = p+1, cierre = p → 100 * 5 / 6.
        assert!(approx(s.k[9], 100.0 * 5.0 / 6.0));
        assert!(approx(s.d[9], 100.0 * 5.0 / 6.0));

        let mut falling = Vec::new();
        for i in 0..10 {
            let p = 100.0 - i as f64;
            falling.push(bar(i + 1, p, p + 1.0, p - 1.0, p, 1000.0));
        }
        let s = stochastic(&falling, 5, 3, 3);
        // Simétrico al caso alcista: cierre 1 por encima del mínimo de la ventana.
        assert!(approx(s.k[9], 100.0 / 6.0));

        // Serie plana: rango cero → %K = 50.
        let flat: Vec<Candle> = (0..10)
            .map(|i| bar(i + 1, 50.0, 50.0, 50.0, 50.0, 0.0))
            .collect();
        let s = stochastic(&flat, 5, 3, 3);
        assert!(approx(s.k[9], 50.0));
    }

    #[test]
    fn atr_uses_true_range_and_wilder_smoothing() {
        // Diez velas con rango 2 y sin huecos: ATR = 2.
        let calm: Vec<Candle> = (0..10)
            .map(|i| {
                let p = 100.0 + i as f64;
                bar(i + 1, p, p + 1.0, p - 1.0, p, 1000.0)
            })
            .collect();
        let a = atr(&calm, 5);
        assert!(a[3].is_none());
        assert!(approx(a[4], 2.0));
        assert!(approx(a[9], 2.0));

        // Un hueco al alza amplía el rango verdadero: |máximo - cierre anterior|.
        let mut gap = calm.clone();
        gap.push(bar(11, 120.0, 121.0, 119.0, 120.0, 1000.0));
        let a = atr(&gap, 5);
        let tr = 121.0 - 109.0_f64; // máximo 121 - cierre anterior (109) = 12
        let expected = (2.0 * 4.0 + tr) / 5.0;
        assert!(approx(a[10], expected));

        // Datos insuficientes o periodo 0.
        assert!(atr(&calm[..3], 5).iter().all(|v| v.is_none()));
        assert!(atr(&calm, 0).iter().all(|v| v.is_none()));
    }
}

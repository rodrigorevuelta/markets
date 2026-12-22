//! Indicadores técnicos calculados sobre la serie de cierres.
//!
//! Todas las funciones devuelven un vector alineado con las velas de entrada:
//! `None` en las posiciones donde el indicador aún no tiene suficientes datos.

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
}

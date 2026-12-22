//! Utilidades para formatear números y fechas en español.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, Timelike};

/// Número de decimales razonable para un precio (4 para acciones de centavos).
pub fn decimals_for_price(price: f64) -> usize {
    if price.is_finite() && price.abs() < 1.0 {
        4
    } else {
        2
    }
}

/// Formatea con separador de miles "." y decimal "," (convención en español).
pub fn fmt_decimal(value: f64, decimals: usize) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let rounded = format!("{:.*}", decimals, value.abs());
    let (int_part, frac_part) = match rounded.split_once('.') {
        Some((i, f)) => (i, f),
        None => (rounded.as_str(), ""),
    };

    let mut grouped = String::with_capacity(int_part.len() + int_part.len() / 3);
    for (i, ch) in int_part.chars().enumerate() {
        if i > 0 && (int_part.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(ch);
    }

    // Evita mostrar "-0,00" cuando el valor redondeado es cero.
    let is_zero = !rounded.bytes().any(|b| (b'1'..=b'9').contains(&b));
    let mut out = String::new();
    if value < 0.0 && !is_zero {
        out.push('-');
    }
    out.push_str(&grouped);
    if !frac_part.is_empty() {
        out.push(',');
        out.push_str(frac_part);
    }
    out
}

/// Número con signo explícito cuando es positivo (p. ej. "+1,23").
pub fn fmt_signed(value: f64, decimals: usize) -> String {
    if value > 0.0 {
        format!("+{}", fmt_decimal(value, decimals))
    } else {
        fmt_decimal(value, decimals)
    }
}

/// Variación porcentual con signo, p. ej. "+1,23 %".
pub fn fmt_pct(value: f64) -> String {
    format!("{} %", fmt_signed(value, 2))
}

/// Volumen completo con separador de miles, p. ej. "82.469.465".
pub fn fmt_int(value: f64) -> String {
    fmt_decimal(value, 0)
}

fn trim_decimal_zeros(s: &str) -> String {
    if s.contains(',') {
        s.trim_end_matches('0').trim_end_matches(',').to_string()
    } else {
        s.to_string()
    }
}

/// Volumen compacto para ejes: "850 K", "12,5 M", "1.500 M".
pub fn fmt_volume_compact(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let abs = value.abs();
    let (scaled, decimals, suffix) = if abs >= 1e12 {
        (value / 1e12, 2, " B")
    } else if abs >= 1e9 {
        (value / 1e6, 1, " M")
    } else if abs >= 1e6 {
        (value / 1e6, 2, " M")
    } else if abs >= 1e3 {
        (value / 1e3, 1, " K")
    } else {
        (value, 0, "")
    };
    format!(
        "{}{}",
        trim_decimal_zeros(&fmt_decimal(scaled, decimals)),
        suffix
    )
}

const MONTHS_ES: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
];

pub fn month_abbr(month: u32) -> &'static str {
    MONTHS_ES[(month.clamp(1, 12) - 1) as usize]
}

/// "2 mar 25"
pub fn fmt_date_short(date: NaiveDate) -> String {
    format!(
        "{} {} {:02}",
        date.day(),
        month_abbr(date.month()),
        date.year() % 100
    )
}

/// "2 mar 2025"
pub fn fmt_date_long(date: NaiveDate) -> String {
    format!(
        "{} {} {}",
        date.day(),
        month_abbr(date.month()),
        date.year()
    )
}

/// "14:30"
pub fn fmt_hm(time: NaiveTime) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}

/// "2 mar 2025 14:30:05" (hora local del sistema).
pub fn fmt_datetime_local(dt: &DateTime<Local>) -> String {
    format!(
        "{} {:02}:{:02}:{:02}",
        fmt_date_long(dt.date_naive()),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_uses_spanish_separators() {
        assert_eq!(fmt_decimal(1234.5, 2), "1.234,50");
        assert_eq!(fmt_decimal(999.999, 2), "1.000,00");
        assert_eq!(fmt_decimal(0.5, 2), "0,50");
        assert_eq!(fmt_decimal(1234567.0, 0), "1.234.567");
    }

    #[test]
    fn decimal_handles_negative_and_negative_zero() {
        assert_eq!(fmt_decimal(-1234.5, 2), "-1.234,50");
        assert_eq!(fmt_decimal(-0.001, 2), "0,00");
        assert_eq!(fmt_decimal(-0.006, 2), "-0,01");
        assert_eq!(fmt_decimal(f64::NAN, 2), "—");
    }

    #[test]
    fn price_uses_four_decimals_below_one() {
        let fmt_price = |v: f64| fmt_decimal(v, decimals_for_price(v));
        assert_eq!(fmt_price(185.643), "185,64");
        assert_eq!(fmt_price(0.12345), "0,1235");
        assert_eq!(fmt_price(1.0), "1,00");
    }

    #[test]
    fn signed_and_percent() {
        assert_eq!(fmt_signed(1.234, 2), "+1,23");
        assert_eq!(fmt_signed(-1.234, 2), "-1,23");
        assert_eq!(fmt_signed(0.0, 2), "0,00");
        assert_eq!(fmt_pct(1.5), "+1,50 %");
        assert_eq!(fmt_pct(-0.5), "-0,50 %");
    }

    #[test]
    fn volume_compact() {
        assert_eq!(fmt_volume_compact(850.0), "850");
        assert_eq!(fmt_volume_compact(12_500.0), "12,5 K");
        assert_eq!(fmt_volume_compact(1_234_567.0), "1,23 M");
        assert_eq!(fmt_volume_compact(20_000_000.0), "20 M");
        assert_eq!(fmt_volume_compact(1_500_000_000.0), "1.500 M");
        assert_eq!(fmt_volume_compact(0.0), "0");
    }

    #[test]
    fn dates_in_spanish() {
        let d = NaiveDate::from_ymd_opt(2025, 3, 2).unwrap();
        assert_eq!(fmt_date_short(d), "2 mar 25");
        assert_eq!(fmt_date_long(d), "2 mar 2025");
        let t = NaiveTime::from_hms_opt(9, 5, 0).unwrap();
        assert_eq!(fmt_hm(t), "09:05");
    }
}

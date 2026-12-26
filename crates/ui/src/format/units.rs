//! Unit-aware number formatting with explicit symbols (°C, W, binary byte
//! prefixes, %, MHz, ms, J, counts). A valid zero is printed as zero; absence
//! is never formatted here (callers render the state text instead).

use dgxtop_core::metric::{Scalar, Unit};
use dgxtop_core::num::ToF64Lossy as _;

/// Text for a value nobody told (never `0`, never blank).
pub const NOT_AVAILABLE: &str = "n/a";

const BINARY_PREFIXES: [&str; 7] = ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei"];
const SI_PREFIXES: [&str; 7] = ["", "k", "M", "G", "T", "P", "E"];

/// Formats a scalar in its canonical unit. Exact `u64` counts stay exact.
#[must_use]
pub fn format_scalar(value: Scalar, unit: Unit) -> String {
    match value.whole() {
        Some(exact) if unit == Unit::Count => exact.to_string(),
        _ => format_value(value.to_f64_lossy(), unit),
    }
}

/// Formats a finite value with the unit symbol.
#[must_use]
pub fn format_value(value: f64, unit: Unit) -> String {
    if !value.is_finite() {
        return NOT_AVAILABLE.to_owned();
    }
    match unit {
        Unit::DegC => format!("{}°C", fixed(value, 0)),
        Unit::Watts => format!("{} W", magnitude_fixed(value)),
        Unit::Bytes => binary_scaled(value, "B"),
        Unit::BytesPerSecond => binary_scaled(value, "B/s"),
        Unit::Percent => format_percent(value),
        Unit::MHz => format!("{} MHz", fixed(value, 0)),
        Unit::Count => format_count(value),
        Unit::CountPerSecond => format!("{}/s", format_count(value)),
        Unit::Milliseconds => format!("{} ms", magnitude_fixed(value)),
        Unit::Joules => si_scaled(value, "J"),
        Unit::Rpm => format!("{} rpm", fixed(value, 0)),
        Unit::Volts => format!("{} V", fixed(value, 2)),
    }
}

/// Percent with one decimal below 100 (`45.3%`), none at or above (`100%`).
#[must_use]
pub fn format_percent(value: f64) -> String {
    if !value.is_finite() {
        return NOT_AVAILABLE.to_owned();
    }
    if value.abs() >= 99.95 {
        format!("{}%", fixed(value, 0))
    } else {
        format!("{}%", fixed(value, 1))
    }
}

/// A value which may not be known.
pub fn format_optional(value: Option<f64>, unit: Unit) -> String {
    value.map_or_else(
        || NOT_AVAILABLE.to_owned(),
        |value| format_value(value, unit),
    )
}

/// Exact byte count with binary prefixes (`1.5 GiB`).
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    format_scalar(Scalar::Whole(bytes), Unit::Bytes)
}

/// A process's bytes, which may not be known.
pub fn format_optional_bytes(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| NOT_AVAILABLE.to_owned(), format_bytes)
}

/// The top of a scale in the few columns beside its chart: `100%`, `2.4%`
/// (its tenth below 10 %), `80G`, `2.8M/s`, `100°C`, `250W`.
#[must_use]
pub fn format_scale_top(value: f64, unit: Unit) -> String {
    let bytes = |suffix: &str| {
        let (number, prefix) = prefixed(value, 1024.0, &BINARY_PREFIXES);
        let decimals = usize::from(number < 10.0 && !prefix.is_empty());
        let prefix = prefix.trim_end_matches('i');
        format!("{}{prefix}{suffix}", fixed(number, decimals))
    };
    match unit {
        Unit::Percent => {
            let decimals = usize::from(value < 10.0 && value.fract() != 0.0);
            format!("{}%", fixed(value, decimals))
        }
        Unit::Watts => format!("{}W", fixed(value, 0)),
        Unit::Bytes => bytes(""),
        Unit::BytesPerSecond => bytes("/s"),
        _ => format_value(value, unit),
    }
}

/// Joules in the units of an electricity bill: watt-hours below 1 kWh
/// (`0.05 Wh`, `80.0 Wh`, `990 Wh`), then kilowatt-hours (`9.25 kWh`).
#[must_use]
pub fn format_energy(joules: f64) -> String {
    const JOULES_PER_WH: f64 = 3_600.0;
    if !joules.is_finite() {
        return NOT_AVAILABLE.to_owned();
    }
    let wh = joules / JOULES_PER_WH;
    if wh.abs() < 1000.0 {
        let decimals = match wh.abs() {
            magnitude if magnitude < 10.0 => 2,
            magnitude if magnitude < 100.0 => 1,
            _ => 0,
        };
        return format!("{} Wh", fixed(wh, decimals));
    }
    let kwh = wh / 1000.0;
    let decimals = if kwh.abs() < 100.0 { 2 } else { 1 };
    format!("{} kWh", fixed(kwh, decimals))
}

/// Bytes per second in decimal units (`960 GB/s`, `63.0 GB/s`), the way
/// GPU and `PCIe` data sheets state peak bandwidths.
#[must_use]
pub fn format_si_rate(bytes_per_second: f64) -> String {
    if !bytes_per_second.is_finite() {
        return NOT_AVAILABLE.to_owned();
    }
    si_scaled(bytes_per_second, "B/s")
}

/// A duration in the largest unit that reads well: `219 ms`, `12.3 s`,
/// then minutes, hours and days (`3m 39s`, `1h 35m`).
#[must_use]
pub fn format_duration_ms(milliseconds: f64) -> String {
    if !milliseconds.is_finite() || milliseconds < 0.0 {
        return NOT_AVAILABLE.to_owned();
    }
    if milliseconds < 1000.0 {
        return format!("{} ms", fixed(milliseconds, 0));
    }
    if milliseconds < 60_000.0 {
        return format!("{} s", fixed(milliseconds / 1000.0, 1));
    }
    let whole_seconds = fixed(milliseconds / 1000.0, 0)
        .parse::<u64>()
        .unwrap_or(u64::MAX);
    super::age::format_span_seconds(whole_seconds)
}

/// A count in a few columns: exact below 1000, then SI prefixes without a
/// space (`412`, `12.3k`, `654k`, `1.2M`), for totals beside each other.
#[must_use]
pub fn format_compact_count(value: f64) -> String {
    if !value.is_finite() {
        return NOT_AVAILABLE.to_owned();
    }
    if value.abs() < 1000.0 {
        return fixed(value, 0);
    }
    scaled(value, 1000.0, &SI_PREFIXES, "").replace(' ', "")
}

/// Fixed decimals without a `-0` artifact for values that round to zero.
#[must_use]
pub fn fixed(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    match text.strip_prefix('-') {
        Some(unsigned) if unsigned.chars().all(|c| c == '0' || c == '.') => unsigned.to_owned(),
        _ => text,
    }
}

/// One decimal below 100, none above (`7.5 W`, `245 W`).
fn magnitude_fixed(value: f64) -> String {
    if value.abs() < 100.0 {
        fixed(value, 1)
    } else {
        fixed(value, 0)
    }
}

fn format_count(value: f64) -> String {
    let magnitude = value.abs();
    if value.fract() == 0.0 && magnitude < 1e15 {
        fixed(value, 0)
    } else if magnitude < 10.0 {
        fixed(value, 2)
    } else if magnitude < 1000.0 {
        fixed(value, 1)
    } else {
        fixed(value, 0)
    }
}

fn binary_scaled(value: f64, suffix: &str) -> String {
    scaled(value, 1024.0, &BINARY_PREFIXES, suffix)
}

fn si_scaled(value: f64, suffix: &str) -> String {
    scaled(value, 1000.0, &SI_PREFIXES, suffix)
}

fn scaled(value: f64, base: f64, prefixes: &[&str], suffix: &str) -> String {
    let (number, prefix) = prefixed(value, base, prefixes);
    let number = if prefix.is_empty() && suffix.starts_with('B') {
        fixed(number, 0)
    } else {
        magnitude_fixed(number)
    };
    format!("{number} {prefix}{suffix}")
}

/// `value` in the largest of `prefixes` that leaves it at least 1.
fn prefixed<'a>(mut value: f64, base: f64, prefixes: &[&'a str]) -> (f64, &'a str) {
    let mut left = prefixes.iter().copied();
    let mut prefix = left.next().unwrap_or_default();
    while value.abs() >= base
        && let Some(larger) = left.next()
    {
        value /= base;
        prefix = larger;
    }
    (value, prefix)
}

/// `1 Gb/s`, `2.5 Gb/s`, `100 Mb/s`: the speed of a link in Mb/s, as it
/// stands on a cable.
#[must_use]
pub fn format_link_speed(megabits: u64) -> String {
    if megabits < 1_000 {
        return format!("{megabits} Mb/s");
    }
    format!("{} Gb/s", megabits.to_f64_lossy() / 1_000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(number: f64, unit: Unit) -> String {
        format_value(number, unit)
    }

    #[test]
    fn temperatures_power_and_clocks() {
        assert_eq!(value(68.4, Unit::DegC), "68°C");
        assert_eq!(value(-0.2, Unit::DegC), "0°C");
        assert_eq!(value(7.46, Unit::Watts), "7.5 W");
        assert_eq!(value(245.4, Unit::Watts), "245 W");
        assert_eq!(value(1980.0, Unit::MHz), "1980 MHz");
        assert_eq!(value(4.25, Unit::Milliseconds), "4.2 ms");
    }

    #[test]
    fn bytes_use_binary_prefixes() {
        assert_eq!(value(0.0, Unit::Bytes), "0 B");
        assert_eq!(value(512.0, Unit::Bytes), "512 B");
        assert_eq!(value(1536.0, Unit::Bytes), "1.5 KiB");
        assert_eq!(
            value(12.3 * 1024.0 * 1024.0 * 1024.0, Unit::Bytes),
            "12.3 GiB"
        );
        assert_eq!(value(2.0 * 1024f64.powi(4), Unit::Bytes), "2.0 TiB");
        assert_eq!(
            value(1.25 * 1024.0 * 1024.0, Unit::BytesPerSecond),
            "1.2 MiB/s"
        );
        assert_eq!(value(0.0, Unit::BytesPerSecond), "0 B/s");
        assert_eq!(format_bytes(u64::MAX), "16.0 EiB");
    }

    #[test]
    fn percent_and_counts() {
        assert_eq!(value(45.26, Unit::Percent), "45.3%");
        assert_eq!(value(0.0, Unit::Percent), "0.0%");
        assert_eq!(value(100.0, Unit::Percent), "100%");
        assert_eq!(value(250.0, Unit::Percent), "250%");
        assert_eq!(value(0.52, Unit::Count), "0.52");
        assert_eq!(value(412.0, Unit::Count), "412");
        assert_eq!(value(4.5, Unit::CountPerSecond), "4.50/s");
        assert_eq!(
            format_scalar(Scalar::Whole(u64::MAX), Unit::Count),
            "18446744073709551615"
        );
    }

    #[test]
    fn compact_counts_fit_a_few_columns() {
        assert_eq!(format_compact_count(0.0), "0");
        assert_eq!(format_compact_count(999.0), "999");
        assert_eq!(format_compact_count(1000.0), "1.0k");
        assert_eq!(format_compact_count(12_345.0), "12.3k");
        assert_eq!(format_compact_count(654_321.0), "654k");
        assert_eq!(format_compact_count(1.25e9), "1.2G");
        assert_eq!(format_compact_count(f64::NAN), NOT_AVAILABLE);
    }

    #[test]
    fn energy_uses_si_prefixes() {
        assert_eq!(value(1_187.0, Unit::Rpm), "1187 rpm");
        assert_eq!(value(12.096, Unit::Volts), "12.10 V");
        assert_eq!(value(123.4, Unit::Joules), "123 J");
        assert_eq!(value(12.34, Unit::Joules), "12.3 J");
        assert_eq!(value(4_560_000.0, Unit::Joules), "4.6 MJ");
    }

    #[test]
    fn non_finite_and_missing_values_are_not_zero() {
        assert_eq!(value(f64::NAN, Unit::Watts), NOT_AVAILABLE);
        assert_eq!(format_percent(f64::INFINITY), NOT_AVAILABLE);
        assert_eq!(format_optional(None, Unit::Percent), NOT_AVAILABLE);
        assert_eq!(format_optional_bytes(None), NOT_AVAILABLE);
        assert_eq!(format_optional_bytes(Some(0)), "0 B");
    }

    #[test]
    fn negative_values_keep_their_sign() {
        assert_eq!(value(-5.0, Unit::DegC), "-5°C");
        assert_eq!(value(-2048.0, Unit::Bytes), "-2.0 KiB");
        assert_eq!(fixed(-0.04, 1), "0.0");
    }

    #[test]
    fn a_link_reads_as_on_the_cable() {
        let speeds = [100, 1_000, 2_500, 200_000].map(format_link_speed);
        assert_eq!(speeds, ["100 Mb/s", "1 Gb/s", "2.5 Gb/s", "200 Gb/s"]);
    }
}

//! Numbers for people: every count, size, cost, share, rate and time the text output shows goes
//! through here. JSON outputs serialize raw values instead.
//!
//! `numfmt` supplies the scales and separators; the rounding is Laboro's, because `numfmt` 1.2
//! truncates at the precision (1,399 with one decimal gives `1.3 K`) and switches to scientific
//! notation below 0.001. Each value is rounded at the precision of the scale it will be shown in,
//! then formatted, so 1,399 gives `1.4K` and 999,960 gives `1M`.

use std::sync::LazyLock;
use std::time::Duration;

use numfmt::{Formatter, Precision, Scales};

/// Short-scale suffixes for counts, without a space: `1.3K`.
static COUNT_SCALE: LazyLock<Scales> = LazyLock::new(|| scale(1000, vec!["", "K", "M", "B", "T"]));
/// IEC units for byte sizes, with a space: `19.5 MiB` (numfmt's own binary scale writes `kiB`).
static BYTE_SCALE: LazyLock<Scales> = LazyLock::new(|| scale(1024, vec![" B", " KiB", " MiB", " GiB", " TiB", " PiB"]));

/// A numfmt scale; the units are constants within numfmt's length limit, so it cannot fail.
fn scale(base: u16, units: Vec<&'static str>) -> Scales {
    Scales::new(base, units).unwrap_or_else(|_| Scales::none())
}

/// `value` rounded half away from zero to `decimals` places.
fn round_to(value: f64, decimals: i32) -> f64 {
    let factor = 10f64.powi(decimals);
    (value * factor).round() / factor
}

/// `value` in the unit `scales` shows it in, rounded to the precision `decimals` gives for the
/// scaled value. A value that rounds up to the next unit moves to it, so 999,960 shows as `1M`,
/// not `1000K`.
fn scaled(value: f64, scales: &Scales, decimals: impl Fn(f64) -> i32) -> (f64, &'static str) {
    let (shown, unit) = scales.scale(value);
    let rounded = round_to(shown, decimals(shown));
    if rounded.abs() >= f64::from(scales.base()) && shown != 0.0 {
        let (shown, unit) = scales.scale(rounded * (value / shown));
        return (round_to(shown, decimals(shown)), unit);
    }
    (rounded, unit)
}

/// Formats an already rounded `value` with `decimals` places and the thousands separator, then
/// appends `unit`; trailing `.0` is dropped.
fn plain(value: f64, decimals: i32, unit: &str) -> String {
    let precision = Precision::Decimals(u8::try_from(decimals.max(0)).unwrap_or(0));
    let mut formatter = Formatter::new().precision(precision).scales(Scales::none());
    if let Ok(with_separator) = formatter.clone().separator(',') {
        formatter = with_separator;
    }
    let text = formatter.fmt_string(value);
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text}{unit}")
}

/// One decimal below 100 of the unit, none from 100 on.
fn count_decimals(scaled: f64) -> i32 {
    if scaled.abs() < 100.0 {
        1
    } else {
        0
    }
}

/// A count: exact below 1,000, then short scale rounded to one decimal below 100 of the unit and
/// to whole units above: `999`, `1.3K`, `13.5K`, `101K`, `2.4M`.
pub(crate) fn count(value: u64) -> String {
    if value < 1000 {
        return value.to_string();
    }
    let (rounded, unit) = scaled(value as f64, &COUNT_SCALE, count_decimals);
    plain(rounded, count_decimals(rounded), unit)
}

/// A count with its noun, plural unless exactly one: `1 token`, `1.3K tokens`.
pub(crate) fn counted(value: u64, noun: &str) -> String {
    let plural = if value == 1 {
        ""
    } else {
        "s"
    };
    format!("{} {noun}{plural}", count(value))
}

/// A per-unit rate (tokens per page): one decimal below 100, then as [`count`]: `8.5`, `210`, `1.1K`.
pub(crate) fn rate(value: f64) -> String {
    if !value.is_finite() {
        return "unknown".to_owned();
    }
    if value.abs() < 1000.0 {
        let decimals = count_decimals(value);
        let rounded = round_to(value, decimals);
        if rounded.abs() < 1000.0 {
            return plain(rounded, decimals, "");
        }
    }
    let (rounded, unit) = scaled(value, &COUNT_SCALE, count_decimals);
    plain(rounded, count_decimals(rounded), unit)
}

/// A byte size in IEC units with one decimal: `512 B`, `90.3 KiB`, `19.5 MiB`.
pub(crate) fn bytes(value: u64) -> String {
    let (rounded, unit) = scaled(value as f64, &BYTE_SCALE, |_| 1);
    let decimals = if unit == " B" {
        0
    } else {
        1
    };
    plain(rounded, decimals, unit)
}

/// A cost in US dollars, the unit every provider bills in: two decimals from $1 with thousands
/// separators, two significant digits below and never scientific notation: `$1,234.50`, `$0.013`,
/// `$0.000013`; zero is `$0`; `unknown` without a cost.
pub(crate) fn usd(cost: Option<f64>) -> String {
    let Some(cost) = cost.filter(|cost| cost.is_finite()) else {
        return "unknown".to_owned();
    };
    if cost == 0.0 {
        return "$0".to_owned();
    }
    let sign = if cost < 0.0 {
        "-"
    } else {
        ""
    };
    let cost = cost.abs();
    let rounded = round_to(cost, 2);
    if rounded >= 1.0 {
        let mut text = plain(rounded, 2, "");
        // `plain` drops a trailing `.0`; dollars always show cents.
        if !text.contains('.') {
            text.push_str(".00");
        } else if text.rsplit('.').next().is_some_and(|cents| cents.len() == 1) {
            text.push('0');
        }
        return format!("{sign}${text}");
    }
    // Two significant digits: the first one sits at decimal -floor(log10(cost)).
    let decimals = (1 - cost.log10().floor() as i32).clamp(2, 12);
    let rounded = round_to(cost, decimals);
    let decimals = usize::try_from(decimals).unwrap_or(2);
    let text = format!("{rounded:.decimals$}");
    let text = text.trim_end_matches('0');
    // Keep at least two decimals ($0.50, not $0.5).
    let text = match text.split_once('.') {
        Some((_, fraction)) if fraction.len() < 2 => format!("{text}{}", "0".repeat(2 - fraction.len())),
        _ => text.to_owned(),
    };
    format!("{sign}${text}")
}

/// A share of a whole (0.0–1.0) as a percentage with one decimal, none at the ends: `0%`,
/// `80.4%`, `100%`.
pub(crate) fn percent(share: f64) -> String {
    let value = round_to(share * 100.0, 1);
    if value == 0.0 || value == 100.0 {
        format!("{value:.0}%")
    } else {
        format!("{}%", plain(value, 1, ""))
    }
}

/// A latency in milliseconds: whole milliseconds below a second, then seconds with one decimal:
/// `119ms`, `7.7s`, the same form as [`duration`].
pub(crate) fn millis(value: f64) -> String {
    if !value.is_finite() {
        return "unknown".to_owned();
    }
    let whole = value.round();
    if whole < 1000.0 {
        format!("{whole:.0}ms")
    } else {
        duration(Duration::from_secs_f64(value / 1000.0))
    }
}

/// An elapsed time: `12.3s`, `4m 05s` or `2h 03m`.
pub(crate) fn duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..60 => format!("{:.1}s", elapsed.as_secs_f32()),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_round_to_the_shown_precision() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1000, "1K"),
            (1346, "1.3K"),
            (1399, "1.4K"),
            (13_456, "13.5K"),
            (99_960, "100K"),
            (101_209, "101K"),
            (999_499, "999K"),
            (999_960, "1M"),
            (2_400_000, "2.4M"),
            (1_234_567_890, "1.2B"),
        ];
        for (value, expected) in cases {
            assert_eq!(count(value), expected, "{value}");
        }
        assert_eq!(counted(1, "token"), "1 token");
        assert_eq!(counted(1399, "token"), "1.4K tokens");
    }

    #[test]
    fn rates_keep_a_decimal_when_small() {
        assert_eq!(rate(8.46), "8.5");
        assert_eq!(rate(210.3), "210");
        assert_eq!(rate(999.96), "1K");
        assert_eq!(rate(1055.5), "1.1K");
        assert_eq!(rate(0.0), "0");
        assert_eq!(rate(f64::NAN), "unknown");
    }

    #[test]
    fn bytes_use_iec_units() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(92_437), "90.3 KiB");
        assert_eq!(bytes(20_457_000), "19.5 MiB");
        assert_eq!(bytes(1_048_575), "1 MiB");
        assert_eq!(bytes(5 * 1024 * 1024 * 1024), "5 GiB");
    }

    #[test]
    fn dollars_never_use_scientific_notation() {
        let cases = [
            (Some(0.0), "$0"),
            (Some(0.000_012_6), "$0.000013"),
            (Some(0.000_633), "$0.00063"),
            (Some(0.0016), "$0.0016"),
            (Some(0.013), "$0.013"),
            (Some(0.5), "$0.50"),
            (Some(0.996), "$1.00"),
            (Some(1.236), "$1.24"),
            (Some(1234.5), "$1,234.50"),
            (Some(-0.0016), "-$0.0016"),
            (None, "unknown"),
            (Some(f64::NAN), "unknown"),
        ];
        for (cost, expected) in cases {
            assert_eq!(usd(cost), expected, "{cost:?}");
        }
    }

    #[test]
    fn percentages_and_latencies() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.8), "80%");
        assert_eq!(percent(0.8044), "80.4%");
        assert_eq!(percent(0.99996), "100%");
        assert_eq!(millis(118.6), "119ms");
        assert_eq!(millis(999.6), "1.0s");
        assert_eq!(millis(7712.0), "7.7s");
        assert_eq!(millis(65_000.0), "1m 05s");
    }

    #[test]
    fn durations_are_compact() {
        assert_eq!(duration(Duration::from_millis(12_340)), "12.3s");
        assert_eq!(duration(Duration::from_secs(245)), "4m 05s");
        assert_eq!(duration(Duration::from_secs(7380)), "2h 03m");
    }
}

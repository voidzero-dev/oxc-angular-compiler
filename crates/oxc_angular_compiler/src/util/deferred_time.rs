//! Deferred time parsing utilities.
//!
//! This module provides utilities for parsing time expressions from
//! deferred block parameters.
//!
//! Ported from Angular's `render3/r3_deferred_triggers.ts`.

/// Parses a time value like `500ms` or `1.5s` to milliseconds, which are not rounded.
/// Returns `None` if it cannot be parsed.
///
/// # Examples
/// ```
/// use oxc_angular_compiler::util::parse_deferred_time;
/// assert_eq!(parse_deferred_time("500ms"), Some(500.0));
/// assert_eq!(parse_deferred_time("1.5s"), Some(1500.0));
/// assert_eq!(parse_deferred_time("1.5"), Some(1.5)); // default to ms
/// assert_eq!(parse_deferred_time(".5s"), None);
/// ```
///
/// As Angular's `TIME_PATTERN` (`/^\d+\.?\d*(ms|s)?$/`), whitespace around the
/// value does not match: `@placeholder (minimum 1s )` is an error.
pub fn parse_deferred_time(value: &str) -> Option<f64> {
    let (number, multiplier) = if let Some(number) = value.strip_suffix("ms") {
        (number, 1.0)
    } else if let Some(number) = value.strip_suffix('s') {
        (number, 1000.0)
    } else {
        (value, 1.0)
    };
    let (integer, fraction) = number.split_once('.').unwrap_or((number, ""));
    if integer.is_empty() || !integer.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(number.parse::<f64>().ok()? * multiplier)
}

/// Gets the start position of trigger parameters (after the keyword).
/// This strips the keyword (like "minimum" or "after") and returns the rest.
pub fn get_trigger_parameters_start(expression: &str) -> usize {
    // Find the first whitespace after the keyword
    for (i, c) in expression.char_indices() {
        if c.is_whitespace() {
            // Skip all whitespace
            for (j, c2) in expression[i..].char_indices() {
                if !c2.is_whitespace() {
                    return i + j;
                }
            }
            return expression.len();
        }
    }
    expression.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_deferred_time_milliseconds() {
        assert_eq!(parse_deferred_time("500ms"), Some(500.0));
        assert_eq!(parse_deferred_time("100ms"), Some(100.0));
        assert_eq!(parse_deferred_time("0ms"), Some(0.0));
    }

    #[test]
    fn test_parse_deferred_time_seconds() {
        assert_eq!(parse_deferred_time("1s"), Some(1000.0));
        assert_eq!(parse_deferred_time("2s"), Some(2000.0));
        assert_eq!(parse_deferred_time("1.5s"), Some(1500.0));
        assert_eq!(parse_deferred_time("0.5s"), Some(500.0));
        assert_eq!(parse_deferred_time("1.s"), Some(1000.0));
        assert_eq!(parse_deferred_time("5000000000ms"), Some(5_000_000_000.0));
    }

    #[test]
    fn test_parse_deferred_time_no_unit() {
        assert_eq!(parse_deferred_time("100"), Some(100.0));
        assert_eq!(parse_deferred_time("500"), Some(500.0));
    }

    #[test]
    fn test_parse_deferred_time_invalid() {
        assert_eq!(parse_deferred_time("invalid"), None);
        assert_eq!(parse_deferred_time("abc123"), None);
        assert_eq!(parse_deferred_time(".5s"), None);
        assert_eq!(parse_deferred_time("1.5.5s"), None);
        assert_eq!(parse_deferred_time("s"), None);
        assert_eq!(parse_deferred_time(""), None);
    }

    #[test]
    fn test_parse_deferred_time_with_whitespace() {
        // Angular's `TIME_PATTERN` is anchored at both ends.
        assert_eq!(parse_deferred_time("  500ms  "), None);
        assert_eq!(parse_deferred_time("1s "), None);
    }
}

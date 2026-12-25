//! `u64` as decimal text.
//!
//! The JSON documents dgxtop reads and writes carry a `u64` as a string
//! (`^(0|[1-9][0-9]{0,19})$`), so that a counter never passes through a
//! reader's `f64`.

use thiserror::Error;

/// Rejection reasons for decimal `u64` text.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecimalError {
    #[error("decimal value is empty")]
    Empty,
    #[error("decimal value has a leading zero")]
    LeadingZero,
    #[error("decimal value contains a non-digit character")]
    NonDigit,
    #[error("decimal value exceeds u64::MAX")]
    Overflow,
}

/// Parses canonical decimal text: no sign, no leading zero, value <= `u64::MAX`.
///
/// # Errors
///
/// Returns a `DecimalError` when the text is not a canonical decimal `u64`:
/// empty, with a leading zero or a non-digit, or too large.
pub fn parse_decimal_u64(text: &str) -> Result<u64, DecimalError> {
    if text.is_empty() {
        return Err(DecimalError::Empty);
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DecimalError::NonDigit);
    }
    if text.len() > 1 && text.starts_with('0') {
        return Err(DecimalError::LeadingZero);
    }
    text.parse::<u64>().map_err(|_cause| DecimalError::Overflow)
}

/// Canonical decimal text of `value` in `buffer`.
pub fn format_decimal_u64(value: u64, buffer: &mut [u8; 20]) -> &str {
    let mut start = buffer.len();
    let mut rest = value;
    loop {
        start -= 1;
        // `rest % 10` is a single digit.
        buffer[start] = b'0' + u8::try_from(rest % 10).unwrap_or(0);
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    // Only ASCII digits were written.
    std::str::from_utf8(&buffer[start..]).unwrap_or("0")
}

/// Serde adapter: `u64` <-> canonical decimal string.
pub mod u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    /// # Errors
    ///
    /// Returns the serializer's error when the value cannot be written.
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "the signature serde's `with` calls: it hands the field by reference"
    )]
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        let mut buffer = [0u8; 20];
        serializer.serialize_str(super::format_decimal_u64(*value, &mut buffer))
    }

    /// # Errors
    ///
    /// Returns the deserializer's error when the input is not of the expected
    /// form.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(deserializer)?;
        super::parse_decimal_u64(&text).map_err(D::Error::custom)
    }
}

/// Serde adapter: `Option<u64>` <-> canonical decimal string or `null`.
pub mod opt_u64_decimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    /// # Errors
    ///
    /// Returns the serializer's error when the value cannot be written.
    #[expect(
        clippy::ref_option,
        reason = "serde hands a field's serializer a reference to the field"
    )]
    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        let mut buffer = [0u8; 20];
        match value {
            Some(inner) => serializer.serialize_str(super::format_decimal_u64(*inner, &mut buffer)),
            None => serializer.serialize_none(),
        }
    }

    /// # Errors
    ///
    /// Returns the deserializer's error when the input is not of the expected
    /// form.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let text = Option::<std::borrow::Cow<'_, str>>::deserialize(deserializer)?;
        text.map(|inner| super::parse_decimal_u64(&inner).map_err(D::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn decimal_formatting_matches_to_string_at_the_edges() {
        let mut buffer = [0u8; 20];
        for value in [0, 7, 10, 42, 1_000_000_007, u64::MAX - 1, u64::MAX] {
            assert_eq!(format_decimal_u64(value, &mut buffer), value.to_string());
        }
    }

    #[test]
    fn max_u64_round_trips_exactly() {
        let text = u64::MAX.to_string();
        assert_eq!(text, "18446744073709551615");
        assert_eq!(parse_decimal_u64(&text), Ok(u64::MAX));
    }

    #[test]
    fn rejects_overflow_sign_and_leading_zero() {
        assert_eq!(
            parse_decimal_u64("18446744073709551616"),
            Err(DecimalError::Overflow)
        );
        assert_eq!(parse_decimal_u64("-1"), Err(DecimalError::NonDigit));
        assert_eq!(parse_decimal_u64("+1"), Err(DecimalError::NonDigit));
        assert_eq!(parse_decimal_u64("01"), Err(DecimalError::LeadingZero));
        assert_eq!(parse_decimal_u64(""), Err(DecimalError::Empty));
        assert_eq!(parse_decimal_u64("1.0"), Err(DecimalError::NonDigit));
        assert_eq!(parse_decimal_u64("0"), Ok(0));
    }

    proptest! {
        #[test]
        fn decimal_round_trip(value in any::<u64>()) {
            prop_assert_eq!(parse_decimal_u64(&value.to_string()), Ok(value));
        }
    }
}

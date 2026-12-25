//! Which row comes first. One without a value comes last: a device that
//! cannot be read is neither idle nor busy.

use std::cmp::Ordering;

/// The larger of two values first.
pub(crate) fn larger(left: Option<f64>, right: Option<f64>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => right.total_cmp(&left),
        _ => right.is_some().cmp(&left.is_some()),
    }
}

/// The busier of two rates first, by orders of magnitude, so that two alike
/// keep the order of their names.
pub(crate) fn busier(left: Option<f64>, right: Option<f64>) -> Ordering {
    let magnitude = |rate: f64| rate.max(1.0).log10().floor();
    larger(left.map(magnitude), right.map(magnitude))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_larger_comes_first_and_the_unknown_last() {
        let mut values = vec![None, Some(1.0), Some(5.0), None, Some(0.0)];
        values.sort_by(|left, right| larger(*left, *right));
        assert_eq!(values, vec![Some(5.0), Some(1.0), Some(0.0), None, None]);
    }

    #[test]
    fn alike_rates_are_no_reason_to_change_places() {
        assert_eq!(busier(Some(542.0), Some(456.0)), Ordering::Equal);
        assert_eq!(busier(Some(0.0), Some(0.4)), Ordering::Equal);
        assert_eq!(busier(Some(12_000.0), Some(456.0)), Ordering::Less);
        assert_eq!(busier(None, Some(0.0)), Ordering::Greater);
    }
}

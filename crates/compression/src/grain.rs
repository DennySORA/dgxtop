//! How exactly a series is kept: finer than a chart draws it or its legend
//! tells it, so that what stays takes little room.

use dgxtop_core::metric::Unit;
use dgxtop_core::num::ToF64Lossy;

/// The steps between two values that are told apart. A value is counted in
/// the grain's units; of a large count only the leading binary digits stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    /// Percent, °C and watts: tenths, and never off by more than 0.08 %.
    Tenths,
    /// Memory in pages of 4 KiB, as exactly.
    Pages,
    /// Bytes per second in 64, to 0.6 %: they never stand still.
    Rate,
    Count,
}

impl Grain {
    const ALL: [Self; 4] = [Self::Tenths, Self::Pages, Self::Rate, Self::Count];

    #[must_use]
    pub const fn of(unit: Unit) -> Self {
        match unit {
            Unit::Bytes => Self::Pages,
            Unit::BytesPerSecond => Self::Rate,
            Unit::Count | Unit::MHz | Unit::Rpm => Self::Count,
            Unit::DegC
            | Unit::Watts
            | Unit::Percent
            | Unit::CountPerSecond
            | Unit::Milliseconds
            | Unit::Volts
            | Unit::Joules => Self::Tenths,
        }
    }

    pub(crate) const fn code(self) -> u8 {
        self as u8
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// Its unit, and how many binary digits of a count stay.
    const fn measure(self) -> (f64, u32) {
        match self {
            Self::Tenths => (0.1, 11),
            Self::Pages => (4_096.0, 11),
            Self::Rate => (64.0, 8),
            Self::Count => (1.0, 11),
        }
    }

    /// The number that stands for `value`: neighbours differ by one, up to
    /// the largest values.
    pub(crate) fn number_of(self, value: f64) -> i64 {
        let (unit, digits) = self.measure();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a count of units, and far below 2^64"
        )]
        let count = (value.abs() / unit).round().min(1e18) as u64;
        let dropped = count.bit_width().saturating_sub(digits);
        let half = 1 << dropped >> 1;
        let number = (u64::from(dropped) << (digits - 1)) + ((count + half) >> dropped);
        let number = number.cast_signed();
        if value < 0.0 { -number } else { number }
    }

    pub(crate) fn value_of(self, number: i64) -> f64 {
        let (unit, digits) = self.measure();
        let (size, half) = (number.unsigned_abs(), 1_u64 << (digits - 1));
        let count = if size < 2 * half {
            size
        } else {
            // A damaged number may ask for more digits than there are.
            let dropped = size / half - 1;
            let places = u32::try_from(dropped).unwrap_or(u32::MAX);
            (size - dropped * half).checked_shl(places).unwrap_or(0)
        };
        let value = count.to_f64_lossy() * unit;
        if number < 0 { -value } else { value }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_comes_back_within_its_grain() {
        for (grain, exact, worst) in [
            (Grain::Tenths, 204.7, 0.000_8),
            (Grain::Pages, 8_384_512.0, 0.000_8),
            (Grain::Rate, 16_320.0, 0.006),
            (Grain::Count, 2_047.0, 0.000_8),
        ] {
            for power in 0..110 {
                let value = 0.013 * 1.37_f64.powi(power);
                for value in [value, -value] {
                    let back = grain.value_of(grain.number_of(value));
                    let off = (back - value).abs();
                    let (unit, _) = grain.measure();
                    if value.abs() <= exact {
                        assert!(off <= unit * 0.500_001, "{grain:?} {value} {back}");
                    } else {
                        assert!(off <= value.abs() * worst, "{grain:?} {value} {back}");
                    }
                    let again = grain.value_of(grain.number_of(back));
                    assert_eq!(again, back, "kept twice, it stays");
                }
            }
        }
    }

    /// A slow rise is a step of one, wherever it is.
    #[test]
    fn neighbours_have_neighbouring_numbers() {
        for grain in Grain::ALL {
            assert_eq!(Grain::from_code(grain.code()), Some(grain));
            for number in 0..5_000 {
                assert_eq!(grain.number_of(grain.value_of(number)), number, "{grain:?}");
                assert!(grain.value_of(number) < grain.value_of(number + 1));
            }
        }
        assert_eq!(Grain::from_code(4), None);
        assert_eq!(
            Grain::Tenths.number_of(f64::INFINITY),
            Grain::Tenths.number_of(1e17)
        );
        assert!(Grain::Pages.value_of(i64::MIN).is_finite(), "a damaged one");
    }
}

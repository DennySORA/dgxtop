//! A series of whole numbers, each told by how it differs from the one
//! before it. Zero is a case of its own: a rate at rest, a time without
//! data.

use crate::coder::{Chance, Coder};

/// More binary digits than any step has.
const LENGTHS: usize = 65;
/// How large the steps were of late: at rest up to jumping.
const MOODS: usize = 5;

#[derive(Debug, Clone)]
pub(crate) struct Numbers {
    last: i64,
    was_zero: bool,
    mood: usize,
    /// Of the last step: none yet, up or down.
    direction: usize,
    is_zero: [Chance; 2],
    stays: [Chance; MOODS],
    falls: [Chance; 3],
    /// Whether a step has no more binary digits, by those it has.
    ends: [[Chance; LENGTHS]; MOODS],
    /// Its second digit, by how many it has. The later ones are even.
    second: [Chance; LENGTHS],
}

impl Numbers {
    pub(crate) const fn new() -> Self {
        Self {
            last: 0,
            was_zero: true,
            mood: 0,
            direction: 0,
            is_zero: [Chance::EVEN; 2],
            stays: [Chance::EVEN; MOODS],
            falls: [Chance::EVEN; 3],
            ends: [[Chance::EVEN; LENGTHS]; MOODS],
            second: [Chance::EVEN; LENGTHS],
        }
    }

    /// The next number: `next` for a writer; a reader hears it.
    pub(crate) fn next(&mut self, coder: &mut impl Coder, next: i64) -> i64 {
        let is_zero = &mut self.is_zero[usize::from(self.was_zero)];
        self.was_zero = coder.ask(is_zero, next == 0);
        if self.was_zero {
            return 0;
        }
        let step = next.wrapping_sub(self.last);
        if coder.ask(&mut self.stays[self.mood], step == 0) {
            self.mood /= 2;
            return self.last;
        }
        let falls = coder.ask(&mut self.falls[self.direction], step < 0);
        self.direction = if falls { 1 } else { 2 };
        let size = self.size(coder, step.unsigned_abs()).cast_signed();
        self.last = if falls {
            self.last.wrapping_sub(size)
        } else {
            self.last.wrapping_add(size)
        };
        self.last
    }

    /// A step's size: how many binary digits it has, then those.
    fn size(&mut self, coder: &mut impl Coder, size: u64) -> u64 {
        let digits = usize::try_from(size.bit_width()).unwrap_or(0);
        let ends = &mut self.ends[self.mood];
        let mut length = 1;
        while length < LENGTHS - 1 && !coder.ask(&mut ends[length], length == digits) {
            length += 1;
        }
        self.mood = usize::midpoint(self.mood, length + 1).min(MOODS - 1);
        (0..length - 1).rev().fold(1, |told, place| {
            let digit = size >> place & 1 == 1;
            let digit = if place + 2 == length {
                coder.ask(&mut self.second[length], digit)
            } else {
                coder.ask(&mut { Chance::EVEN }, digit)
            };
            told << 1 | u64::from(digit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coder::{Reader, Writer};

    fn written(numbers: &[i64]) -> Vec<u8> {
        let (mut writer, mut told) = (Writer::new(), Numbers::new());
        for number in numbers {
            assert_eq!(told.next(&mut writer, *number), *number);
        }
        writer.finish()
    }

    fn read(bytes: &[u8], count: usize) -> Vec<i64> {
        let (mut reader, mut heard) = (Reader::new(bytes), Numbers::new());
        (0..count).map(|_| heard.next(&mut reader, 0)).collect()
    }

    #[test]
    fn numbers_come_back_as_they_were_written() {
        let steps = (0..64).flat_map(|digits| [1_i64 << digits.min(62), 0, -(1 << (digits / 2))]);
        for numbers in [
            vec![],
            vec![0; 5],
            vec![0, 7, 7, 0, 7, 8, -3],
            vec![i64::MAX, i64::MIN, -1, i64::MIN, 0, i64::MAX],
            steps.collect(),
        ] {
            let bytes = written(&numbers);
            assert_eq!(read(&bytes, numbers.len()), numbers, "{bytes:?}");
        }
    }

    /// What does not change costs next to nothing: 900 seconds a few bytes.
    #[test]
    fn numbers_at_rest_take_no_room() {
        assert_eq!(written(&[0; 900]), [0_u8; 0]);
        assert!(written(&[42; 900]).len() <= 6);
        let slow: Vec<i64> = (0..900).map(|second| 400 + second / 90).collect();
        assert!(written(&slow).len() <= 40, "{}", written(&slow).len());
    }

    /// Bytes nobody wrote give some numbers, and never an endless loop.
    #[test]
    fn damaged_bytes_still_read_as_numbers() {
        let mut noise = 1_u32;
        let mut byte = || {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noise.to_be_bytes()[0]
        };
        for length in [0, 1, 40, 4_000] {
            let bytes: Vec<u8> = std::iter::repeat_with(&mut byte).take(length).collect();
            assert_eq!(read(&bytes, 900).len(), 900);
        }
        assert_eq!(read(&[0xff; 100], 900).len(), 900);
    }
}

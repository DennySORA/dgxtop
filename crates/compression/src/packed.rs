//! The strips of one block as bytes: how many, what each is of and how long
//! it is, then the strips themselves. Strips that are the same, as the
//! memory of a GPU's only process and that GPU's, are told once.

use std::collections::BTreeMap;
use std::collections::hash_map::{Entry, HashMap};
use std::ops::Range;

use crate::grain::Grain;
use crate::strip::Strip;

/// What a strip is of: the number of a series or of a run, and which of the
/// run's figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Track {
    pub number: u32,
    pub part: u8,
}

pub type Strips = BTreeMap<Track, Strip>;

/// Packs the strips of a block of `steps` steps.
#[must_use]
pub fn pack(strips: &Strips, steps: usize) -> Vec<u8> {
    let filled = || strips.iter().filter(|(_, strip)| !strip.is_empty());
    let (mut bytes, mut packed) = (Vec::new(), Vec::new());
    put_number(&mut bytes, filled().count());
    let (mut before, mut known) = (0, HashMap::new());
    for (index, (track, strip)) in filled().enumerate() {
        put_number(&mut bytes, usize_of(track.number - before));
        before = track.number;
        bytes.extend([track.part, strip.grain().code()]);
        match known.entry(strip.pack(steps)) {
            // No strip that holds something is empty.
            Entry::Occupied(same) => {
                put_number(&mut bytes, 0);
                put_number(&mut bytes, *same.get());
            }
            Entry::Vacant(new) => {
                put_number(&mut bytes, new.key().len());
                packed.extend_from_slice(new.key());
                new.insert(index);
            }
        }
    }
    bytes.append(&mut packed);
    bytes
}

/// A block's bytes, and where in them each strip is.
#[derive(Debug, Clone)]
pub struct Packed {
    bytes: Vec<u8>,
    steps: usize,
    /// Where the strips begin.
    strips_from: usize,
    /// By track.
    places: Vec<Place>,
}

#[derive(Debug, Clone)]
struct Place {
    track: Track,
    grain: Grain,
    /// In the strips.
    range: Range<usize>,
}

impl Packed {
    /// `None` for bytes that hold no block.
    #[must_use]
    pub fn open(bytes: Vec<u8>, steps: usize) -> Option<Self> {
        let mut rest = bytes.as_slice();
        let count = take_number(&mut rest)?;
        let (mut number, mut length) = (0_u32, 0_usize);
        let mut places: Vec<Place> = Vec::new();
        for _ in 0..count {
            number = number.checked_add(u32::try_from(take_number(&mut rest)?).ok()?)?;
            let ([part, grain], after) = rest.split_first_chunk()?;
            rest = after;
            let range = match take_number(&mut rest)? {
                0 => places.get(take_number(&mut rest)?)?.range.clone(),
                size => {
                    let start = length;
                    length = length.checked_add(size)?;
                    start..length
                }
            };
            places.push(Place {
                track: Track {
                    number,
                    part: *part,
                },
                grain: Grain::from_code(*grain)?,
                range,
            });
        }
        let (is_whole, strips_from) = (rest.len() == length, bytes.len() - rest.len());
        is_whole.then_some(Self {
            bytes,
            steps,
            strips_from,
            places,
        })
    }

    /// How many bytes it takes.
    #[must_use]
    pub const fn size(&self) -> usize {
        self.bytes.len()
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn strip(&self, track: Track) -> Option<Strip> {
        let place = self
            .places
            .binary_search_by_key(&track, |place| place.track);
        self.unpack(self.places.get(place.ok()?)?)
    }

    /// Every strip.
    #[must_use]
    pub fn strips(&self) -> Strips {
        let places = self.places.iter();
        places
            .filter_map(|place| Some((place.track, self.unpack(place)?)))
            .collect()
    }

    fn unpack(&self, place: &Place) -> Option<Strip> {
        let strips = self.bytes.get(self.strips_from..)?;
        let bytes = strips.get(place.range.clone())?;
        Some(Strip::unpack(bytes, place.grain, self.steps))
    }
}

/// Seven binary digits a byte, the last ones first.
fn put_number(bytes: &mut Vec<u8>, mut number: usize) {
    while number >= 0x80 {
        bytes.push(number.to_le_bytes()[0] | 0x80);
        number >>= 7;
    }
    bytes.push(number.to_le_bytes()[0]);
}

fn take_number(bytes: &mut &[u8]) -> Option<usize> {
    let mut number = 0;
    for digits in (0..35).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        number |= usize::from(byte & 0x7f) << digits;
        if byte & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

fn usize_of(number: u32) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strip::Sample;

    const STEPS: usize = 900;

    fn strip(grain: Grain, value: impl Fn(u16) -> f32) -> Strip {
        let mut strip = Strip::new(grain);
        for step in 0..900 {
            let mean = value(step);
            let sample = Sample {
                held_s: 1,
                mean,
                peak: mean,
            };
            strip.put(usize::from(step), sample);
        }
        strip
    }

    fn block() -> Strips {
        let track = |number, part| Track { number, part };
        let memory = strip(Grain::Pages, |step| f32::from(step / 300) * 4_096.0);
        BTreeMap::from([
            (
                track(1, 0),
                strip(Grain::Tenths, |step| f32::from(step % 7)),
            ),
            (track(1, 3), memory.clone()),
            (track(2, 0), Strip::new(Grain::Rate)),
            (track(70_000, 26), memory),
            (track(70_001, 1), strip(Grain::Count, |_| 0.0)),
        ])
    }

    #[test]
    fn a_block_comes_back_strip_by_strip() {
        let strips = block();
        let packed = Packed::open(pack(&strips, STEPS), STEPS).unwrap();
        let mut filled = strips.clone();
        filled.retain(|_, strip| !strip.is_empty());
        assert_eq!(packed.strips(), filled, "an empty one is not kept");
        for (track, strip) in &strips {
            let kept = Some(strip).filter(|strip| !strip.is_empty());
            assert_eq!(packed.strip(*track).as_ref(), kept);
        }
        assert_eq!(packed.strip(Track { number: 3, part: 0 }), None);
        let nothing = Packed::open(pack(&Strips::new(), STEPS), STEPS).unwrap();
        assert!(nothing.strips().is_empty());
        assert_eq!(nothing.size(), 1);
    }

    #[test]
    fn equal_strips_are_told_once() {
        let mut strips = block();
        let with_both = pack(&strips, STEPS).len();
        strips.remove(&Track {
            number: 70_000,
            part: 26,
        });
        assert!(with_both - pack(&strips, STEPS).len() < 8);
    }

    /// Whatever the bytes: a block, or none, and never a panic.
    #[test]
    fn damaged_bytes_are_no_block_or_another_one() {
        let bytes = pack(&block(), STEPS);
        for length in 0..bytes.len() {
            assert!(Packed::open(bytes[..length].to_vec(), STEPS).is_none());
        }
        let mut readable = 0;
        for place in 0..bytes.len() {
            for flipped in [0x01, 0x80, 0xff] {
                let mut bytes = bytes.clone();
                bytes[place] ^= flipped;
                if let Some(packed) = Packed::open(bytes, STEPS) {
                    readable += packed.strips().len().min(1);
                }
            }
        }
        assert!(readable > 0, "only the strips themselves were hit");
        assert!(Packed::open(vec![0xff; 40], STEPS).is_none());
        assert!(Packed::open(vec![1, 5, 0, 0, 0, 7], STEPS).is_none());
    }
}

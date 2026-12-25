//! What the adapters tell: the catalog when it is another one, and readings
//! by the places of its sources.

use std::io;
use std::ops::Range;

use dgxtop_core::reading::{Absence, Catalog, Missing, Readings, Sample};

use crate::files::missing;

/// The catalog an adapter told last.
#[derive(Debug, Default)]
pub(crate) struct Told(Option<Catalog>);

impl Told {
    /// `found` where it is news.
    pub(crate) fn news(&mut self, found: Catalog) -> Option<Catalog> {
        if self.0.as_ref() == Some(&found) {
            return None;
        }
        self.0.insert(found).clone().into()
    }
}

/// The place the next source gets that is added to `found`.
pub(crate) fn next_place(found: &Catalog) -> u32 {
    u32::try_from(found.sources.len()).unwrap_or(u32::MAX)
}

/// Notes that this host does not tell `what`, because of `error`.
pub(crate) fn lacks(found: &mut Catalog, what: &str, error: &io::Error) {
    found.absent.push(Absence {
        what: what.to_owned(),
        why: error.to_string(),
    });
}

/// Tells what one row gives to the `N` sources from the place `first` on.
pub(crate) fn tell_row<const N: usize>(
    readings: &mut Readings,
    first: u32,
    row: Result<[Sample; N], Missing>,
) {
    for (source, nth) in (first..).zip(0..N) {
        readings.tell(source, row.map(|samples| samples[nth]));
    }
}

/// Tells of all sources at `places` that their file cannot be read.
pub(crate) fn fail(readings: &mut Readings, places: &Range<u32>, error: &io::Error) {
    for source in places.clone() {
        readings.tell(source, Err(missing(error)));
    }
}

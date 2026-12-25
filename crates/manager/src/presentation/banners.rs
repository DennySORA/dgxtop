//! What every view says above its panels, the worst first: a history that is
//! not kept, a reader in trouble, a GPU its driver slows down.

use std::cmp::Reverse;

use dgxtop_core::view::{Banner, BannerLevel, DiskHistory, ReaderState, ReaderStatus};

use super::Moment;
use super::gpus::label_of;
use super::labels::{note_text, reader_text};
use super::slowdown_banner::slowdown_banner;

const MAX_BANNERS: usize = 8;

pub(crate) fn banners(moment: &Moment<'_>) -> Vec<Banner> {
    let mut banners = Vec::new();
    if let DiskHistory::Failed(why) = moment.disk_history {
        let text = format!("history is not saved: {why}; it is kept in memory only");
        banners.push(Banner::new(BannerLevel::Error, note_text(&text)));
    }
    banners.extend(moment.unwell().map(reader_banner));
    banners.extend(moment.slowdowns.iter().map(|slowdown| {
        let gpu = label_of(moment.snapshot, &slowdown.gpu);
        slowdown_banner(&gpu, slowdown)
    }));
    banners.sort_by_key(|banner| Reverse(banner.level));
    banners.truncate(MAX_BANNERS);
    banners
}

/// A reader that hangs in the kernel stays so until something outside
/// dgxtop ends it; the others are asked again.
fn reader_banner(reader: &ReaderStatus) -> Banner {
    let level = if reader.state == ReaderState::Stuck {
        BannerLevel::Error
    } else {
        BannerLevel::Warning
    };
    Banner::new(level, reader_text(reader.adapter.name(), reader))
}

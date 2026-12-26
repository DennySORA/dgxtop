//! The header: the brand, the tabs and, at the right, the machine watched
//! and what is not as usual about it.

use dgxtop_core::action::Stopping;
use dgxtop_core::entity::attributes::DRIVER_VERSION;
use dgxtop_core::reading::AdapterId;
use dgxtop_core::view::{MetricCell, ReaderState};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use crate::format::{cell_tone, clean, counted, format_age, format_span_seconds, value_text};
use crate::modules::Show;
use crate::modules::gpu::busiest_gpu;
use crate::num::saturate_u16;
use crate::scene::{Brand, Canvas, Hit, Light};
use crate::theme::ThemePalette;
use crate::views::Tab;

const BRAND: &str = "DGXTOP";
/// Beats with every new reading, in the color of the busiest GPU.
const HEART: &str = "●";
/// Between two facts at the right.
const GAP: &str = "  ";
/// Readings older than this many sampling intervals, and at least this old,
/// say so.
const OLD_INTERVALS: u64 = 3;
const OLD_MS: u64 = 5_000;

/// What is not as usual keeps its room beside the tabs. The host and all
/// below it only take what the names of the tabs leave.
const UNUSUAL_RANK: u8 = 96;
const HOST_RANK: u8 = 95;
const TOTAL_POWER_RANK: u8 = 90;

/// What the header tells.
#[derive(Debug, Clone, Copy)]
pub(super) struct Header<'a> {
    pub show: Show<'a>,
    /// The tab shown.
    pub tab: Tab,
    /// How long ago the readings came.
    pub age_ms: u64,
}

/// How the tabs are called. A tab always has a name (D-179): a narrow row
/// shortens the names, and the narrowest leaves out the digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// ` 3 Overview History `
    Titles,
    /// ` 3 Over Hist `, the tab shown with its title.
    ShortBesideTitle,
    Short,
    /// ` 3 OvH `, the tab shown with its title.
    LettersBesideTitle,
    Letters,
    /// `OvH`
    LettersAlone,
}

impl Named {
    const WIDEST_FIRST: [Self; 6] = [
        Self::Titles,
        Self::ShortBesideTitle,
        Self::Short,
        Self::LettersBesideTitle,
        Self::Letters,
        Self::LettersAlone,
    ];

    const fn name(self, tab: Tab, is_shown: bool) -> &'static str {
        match self {
            Self::Titles => tab.title(),
            Self::ShortBesideTitle | Self::LettersBesideTitle if is_shown => tab.title(),
            Self::ShortBesideTitle | Self::Short => tab.short(),
            Self::LettersBesideTitle | Self::Letters | Self::LettersAlone => tab.letters(),
        }
    }

    const fn has_digits(self) -> bool {
        !matches!(self, Self::LettersAlone)
    }

    fn label(self, tab: Tab, shown: Tab) -> String {
        let name = self.name(tab, tab == shown);
        if self.has_digits() {
            format!(" {} {name} ", tab.number())
        } else {
            name.to_owned()
        }
    }

    /// Columns between two tabs.
    const fn gap(self) -> u16 {
        match self {
            Self::LettersBesideTitle | Self::Letters => 0,
            Self::Titles | Self::ShortBesideTitle | Self::Short | Self::LettersAlone => 1,
        }
    }

    fn width(self, shown: Tab) -> u16 {
        let widths = Tab::ALL.map(|tab| saturate_u16(self.label(tab, shown).len()) + self.gap());
        widths.iter().sum()
    }
}

impl Header<'_> {
    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, area: Rect) {
        let theme = self.show.theme;
        let busiest = Style::new().fg(theme.level_color(busiest_gpu(self.show.model)));
        let after_brand = draw_brand(canvas, area, busiest, theme);
        let facts = self.facts(theme);
        let kept: usize = facts
            .iter()
            .filter(|fact| fact.rank >= UNUSUAL_RANK)
            .map(|fact| fact.width() + GAP.len())
            .sum();
        let left = area.right().saturating_sub(after_brand);
        let beside = left.saturating_sub(saturate_u16(kept));
        let named = Named::WIDEST_FIRST
            .into_iter()
            .find(|named| named.width(self.tab) <= beside)
            .unwrap_or(Named::LettersAlone);
        let tabs = Rect::new(after_brand, area.y, left, 1);
        let after_tabs = self.draw_tabs(canvas, tabs, named, theme);
        let room = usize::from(area.right().saturating_sub(after_tabs).saturating_sub(1));
        draw_facts(canvas, area, fitting(facts, room), theme);
    }

    /// The tabs from the left of `area`; the column after the last.
    fn draw_tabs(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        named: Named,
        theme: &ThemePalette,
    ) -> u16 {
        let mut x = area.x;
        for tab in Tab::ALL {
            let shown = tab == self.tab;
            let label = named.label(tab, self.tab);
            let place = Rect::new(x, area.y, saturate_u16(label.len()), 1);
            if place.right() > area.right() {
                break;
            }
            canvas
                .buffer_mut()
                .set_string(x, area.y, &label, theme.label_style());
            if named.has_digits() {
                let number = Rect::new(x + 1, area.y, 1, 1);
                canvas
                    .buffer_mut()
                    .set_style(number, Style::new().fg(theme.accent));
                canvas.key(number, tab.key(), theme.accent.into());
            }
            if shown {
                let [_, middle, last] = theme.brand;
                canvas.light(Light {
                    of: "tab",
                    area: place,
                    fill: (middle, last),
                    ink: Some(theme.ground),
                });
            }
            canvas.hit(place, Hit::Tab(tab));
            x = place.right() + named.gap();
        }
        x.min(area.right())
    }

    fn facts(&self, theme: &ThemePalette) -> Vec<Fact> {
        let Show { model, ui, .. } = self.show;
        let header = &model.header;
        let warning = Style::new().fg(theme.warning).add_modifier(Modifier::BOLD);
        let mut facts = Vec::new();
        if header.is_replay {
            let style = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
            facts.push(Fact::new("[REPLAY · recorded data]", style, 99));
        }
        if ui.settings.stopping == Stopping::Never {
            facts.push(Fact::new("READ-ONLY", warning, 98));
        } else if model.held.any_user {
            // K/F9 reach every user's processes this run (D-127).
            facts.push(Fact::new("ANY-USER", warning, 98));
        }
        if let Some(trouble) = trouble(&header.unwell) {
            facts.push(Fact::new(trouble, warning, 97));
        }
        if is_old(self.age_ms, model.settings.interval_ms) {
            let text = format!("updated {}", format_age(self.age_ms));
            facts.push(Fact::new(text, warning, 96));
        }
        facts.push(Fact::new(
            clean(&header.host_name),
            theme.title_style(),
            HOST_RANK,
        ));
        facts.extend(total_power(&header.total_power, theme));
        let gpu = model.modules.gpu.as_deref();
        let cards = gpu.map_or(&[][..], |gpu| &gpu.cards);
        if !cards.is_empty() {
            let text = format!("{}x GPU", cards.len());
            facts.push(Fact::new(text, theme.label_style(), 60));
        }
        let driver = cards
            .iter()
            .flat_map(|card| &card.metadata)
            .find(|(key, _)| key == DRIVER_VERSION);
        if let Some((_, version)) = driver {
            let text = format!("drv:{}", clean(version));
            facts.push(Fact::new(text, theme.muted_style(), 40));
        }
        if let Some(uptime) = header.uptime_s {
            let text = format!("up {}", format_span_seconds(uptime));
            facts.push(Fact::new(text, theme.muted_style(), 50));
        }
        let version = format!("v{}", dgxtop_core::VERSION);
        facts.push(Fact::new(version, theme.muted_style(), 20));
        facts
    }
}

/// The heart and the brand, each letter a step of the theme's gradient
/// (D-129); the column after them.
pub(super) fn draw_brand(
    canvas: &mut Canvas<'_>,
    area: Rect,
    heart: Style,
    theme: &ThemePalette,
) -> u16 {
    let buffer = canvas.buffer_mut();
    buffer.set_string(area.x + 1, area.y, HEART, heart);
    let first = area.x + 3;
    let last = f64::from(saturate_u16(BRAND.len() - 1));
    for (x, letter) in (first..).zip(BRAND.chars()) {
        let hue = theme.brand_color(f64::from(x - first) / last);
        let style = Style::new().fg(hue.into()).add_modifier(Modifier::BOLD);
        buffer.set_string(x, area.y, letter.to_string(), style);
    }
    let letters = Rect::new(first, area.y, saturate_u16(BRAND.len()), 1);
    canvas.pulse(Rect::new(area.x + 1, area.y, 1, 1));
    canvas.brand(Brand {
        area: letters,
        hues: theme.brand,
    });
    letters.right() + 2
}

/// One thing told at the right; narrow rows keep the highest ranks.
struct Fact {
    spans: Vec<Span<'static>>,
    rank: u8,
}

impl Fact {
    fn new(text: impl Into<String>, style: Style, rank: u8) -> Self {
        Self {
            spans: vec![Span::styled(text.into(), style)],
            rank,
        }
    }

    fn width(&self) -> usize {
        self.spans.iter().map(Span::width).sum()
    }
}

/// The facts that fit in `room` columns, the highest ranks first, in their
/// order.
fn fitting(facts: Vec<Fact>, room: usize) -> Vec<Fact> {
    let mut ranks: Vec<(u8, usize)> = facts
        .iter()
        .enumerate()
        .map(|(index, fact)| (fact.rank, index))
        .collect();
    ranks.sort_by_key(|(rank, index)| (std::cmp::Reverse(*rank), *index));
    let mut keeps = vec![false; facts.len()];
    let mut used = 0;
    for (_, index) in ranks {
        let wanted = facts[index].width() + if used == 0 { 0 } else { GAP.len() };
        if used + wanted <= room {
            used += wanted;
            keeps[index] = true;
        }
    }
    facts
        .into_iter()
        .zip(keeps)
        .filter_map(|(fact, kept)| kept.then_some(fact))
        .collect()
}

fn draw_facts(canvas: &mut Canvas<'_>, area: Rect, facts: Vec<Fact>, theme: &ThemePalette) {
    let mut spans = Vec::new();
    for fact in facts {
        if !spans.is_empty() {
            spans.push(Span::styled(GAP, theme.muted_style()));
        }
        spans.extend(fact.spans);
    }
    let width: usize = spans.iter().map(Span::width).sum();
    let mut x = area.right().saturating_sub(saturate_u16(width) + 1);
    for span in &spans {
        let left = area.right().saturating_sub(x);
        (x, _) = canvas.buffer_mut().set_span(x, area.y, span, left);
    }
}

/// `⚡152 W total`: what the CPU and the GPUs draw together (D-106), while
/// it can be read.
fn total_power(cell: &MetricCell, theme: &ThemePalette) -> Option<Fact> {
    if !(cell.state.has_value() && cell.value.is_some()) {
        return None;
    }
    Some(Fact {
        spans: vec![
            Span::styled("⚡", Style::new().fg(theme.warning)),
            Span::styled(value_text(cell), theme.tone_style(cell_tone(cell))),
            Span::styled(" total", theme.label_style()),
        ],
        rank: TOTAL_POWER_RANK,
    })
}

/// `GPU reader not answering`, `… · 2 more readers`: which readings may be
/// missing, and why.
fn trouble(unwell: &[(AdapterId, ReaderState)]) -> Option<String> {
    let ((adapter, state), others) = unwell.split_first()?;
    let first = format!("{} {}", reader(*adapter), state.label());
    Some(match others.len() {
        0 => first,
        more => format!("{first} · {}", counted(more, "more reader")),
    })
}

/// The reader of `adapter`, named by what it reads.
const fn reader(adapter: AdapterId) -> &'static str {
    match adapter {
        AdapterId::Procfs => "CPU and memory reader",
        AdapterId::Hwmon => "sensor reader",
        AdapterId::Thermal => "temperature reader",
        AdapterId::Powercap => "CPU power reader",
        AdapterId::Nvml => "GPU reader",
        AdapterId::Network => "network reader",
        AdapterId::Filesystem => "disk space reader",
        AdapterId::Replay => "recording",
    }
}

/// Whether the readings are older than a few sampling intervals.
fn is_old(age_ms: u64, interval_ms: u32) -> bool {
    age_ms > (u64::from(interval_ms) * OLD_INTERVALS).max(OLD_MS)
}

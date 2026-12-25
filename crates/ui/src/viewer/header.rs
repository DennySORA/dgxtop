//! The header: the brand, the tabs and, at the right, the machine watched
//! and what is not as usual about it.

use dgxtop_core::identity::ModuleId;
use dgxtop_core::view::{MetricCell, OverloadState, ViewModel};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::hitmap::HitMap;
use crate::format::{
    cell_tone, clean, format_age, format_interval_ms, format_span_seconds, value_text,
};
use crate::modules::gpu::busiest_gpu;
use crate::num::saturate_u16;
use crate::registry::HitTarget;
use crate::scene::{Brand, Canvas, Light};
use crate::theme::ThemePalette;
use crate::views::{OFFERED_TABS, Tab};

const BRAND: &str = "DGXTOP";
/// Beats with every new reading, in the color of the busiest GPU.
const HEART: &str = "●";
/// Between two facts at the right.
const GAP: &str = "  ";
/// A projection older than this many sampling intervals, and at least this
/// old, says so.
const OLD_INTERVALS: u64 = 3;
const OLD_MS: u64 = 5_000;
/// Metadata key of the GPU driver version.
const DRIVER_VERSION_KEY: &str = "driver_version";

/// The host keeps its room beside the tabs, and so does what ranks higher.
const HOST_RANK: u8 = 95;
const TOTAL_POWER_RANK: u8 = 90;

/// What the header tells.
#[derive(Debug, Clone, Copy)]
pub(super) struct Header<'a> {
    pub model: &'a ViewModel,
    /// The tab shown; `None` for a view without one.
    pub tab: Option<Tab>,
    pub projection_age_ms: u64,
    /// The module id stamped on the tabs' hit targets.
    pub chrome_id: Option<&'a ModuleId>,
}

impl Header<'_> {
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        theme: &ThemePalette,
        hits: &mut HitMap,
    ) {
        if area.is_empty() {
            return;
        }
        let busiest = Style::new().fg(theme.level_color(busiest_gpu(self.model)));
        let after_brand = draw_brand(canvas, area, busiest, theme);
        let facts = self.facts(theme);
        let kept: usize = facts
            .iter()
            .filter(|fact| fact.rank >= HOST_RANK)
            .map(|fact| fact.width() + GAP.len())
            .sum();
        let left = area.right().saturating_sub(after_brand);
        let tabs = Rect::new(
            after_brand,
            area.y,
            left.saturating_sub(saturate_u16(kept)),
            1,
        );
        let after_tabs = self.draw_tabs(canvas, tabs, theme, hits);
        let room = usize::from(area.right().saturating_sub(after_tabs).saturating_sub(1));
        draw_facts(canvas, area, fitting(facts, room), theme);
    }

    /// The tabs from the left of `area`; the column after the last. Where
    /// their names do not all fit, only the one shown keeps its name.
    fn draw_tabs(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        theme: &ThemePalette,
        hits: &mut HitMap,
    ) -> u16 {
        let named = |tab: Tab| format!(" {} {} ", tab.number(), tab.title());
        let all: usize = OFFERED_TABS.iter().map(|tab| named(*tab).len() + 1).sum();
        let numbers_only = all > usize::from(area.width);
        let mut x = area.x;
        for tab in OFFERED_TABS {
            let shown = Some(tab) == self.tab;
            let label = if numbers_only && !shown {
                format!(" {} ", tab.number())
            } else {
                named(tab)
            };
            let place = Rect::new(x, area.y, saturate_u16(label.len()), 1);
            if place.right() > area.right() {
                break;
            }
            canvas
                .buffer_mut()
                .set_string(x, area.y, &label, theme.label_style());
            let number = Rect::new(x + 1, area.y, 1, 1);
            canvas
                .buffer_mut()
                .set_style(number, Style::new().fg(theme.accent));
            canvas.key(number, &tab.number().to_string(), theme.accent.into());
            if shown {
                let [_, middle, last] = theme.brand;
                canvas.light(Light {
                    of: "tab",
                    area: place,
                    fill: (middle, last),
                    ink: Some(theme.ground),
                });
            }
            if let Some(module_id) = self.chrome_id {
                hits.push_clipped(
                    HitTarget {
                        frame_revision: hits.frame_revision(),
                        module_id: module_id.clone(),
                        control_id: tab.control_id(),
                        entity_id: None,
                        process_key: None,
                        rect: place,
                    },
                    area,
                );
            }
            x = place.right() + 1;
        }
        x.min(area.right())
    }

    fn facts(&self, theme: &ThemePalette) -> Vec<Fact> {
        let header = &self.model.header;
        let warning = Style::new().fg(theme.warning).add_modifier(Modifier::BOLD);
        let mut facts = Vec::new();
        if let Some(namespace) = header.namespace_label.as_deref() {
            let text = format!("[{} · simulated data]", clean(namespace).to_uppercase());
            let style = Style::new().fg(theme.accent).add_modifier(Modifier::BOLD);
            facts.push(Fact::new(text, style, 99));
        }
        if header.read_only {
            facts.push(Fact::new("READ-ONLY", warning, 98));
        } else if header.any_user {
            // K/F9 reach every user's processes this run (D-127).
            facts.push(Fact::new("ANY-USER", warning, 98));
        }
        if header.overload != OverloadState::Normal {
            let text = format!("overload {}", header.overload.label());
            facts.push(Fact::new(text, warning, 97));
        }
        if header.hosts_healthy < header.hosts_total {
            let text = format!(
                "hosts {}/{} healthy",
                header.hosts_healthy, header.hosts_total
            );
            facts.push(Fact::new(text, warning, 96));
        }
        if is_old(self.projection_age_ms, header.effective_interval_ms) {
            let text = format!("updated {}", format_age(self.projection_age_ms));
            facts.push(Fact::new(text, warning, 96));
        }
        facts.push(Fact::new(
            clean(&header.host_name),
            theme.title_style(),
            HOST_RANK,
        ));
        facts.extend(total_power(&header.total_power, theme));
        let cards = self
            .model
            .modules
            .gpu
            .as_deref()
            .map_or(&[][..], |gpu| gpu.cards.as_slice());
        if !cards.is_empty() {
            let text = format!("{}x GPU", cards.len());
            facts.push(Fact::new(text, theme.label_style(), 60));
        }
        let driver = cards
            .iter()
            .flat_map(|card| &card.metadata)
            .find(|(key, _)| key == DRIVER_VERSION_KEY);
        if let Some((_, version)) = driver {
            let text = format!("drv:{}", clean(version));
            facts.push(Fact::new(text, theme.muted_style(), 40));
        }
        if let Some(uptime) = header.uptime_s {
            let text = format!("up {}", format_span_seconds(uptime));
            facts.push(Fact::new(text, theme.muted_style(), 50));
        }
        let version = format!("v{}", clean(&header.version));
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

/// Whether the projection is older than a few sampling intervals.
fn is_old(age_ms: u64, interval_ms: u32) -> bool {
    age_ms > (u64::from(interval_ms) * OLD_INTERVALS).max(OLD_MS)
}

/// `1 s`, or `2 s (effective 4 s)` while the overload control stretches it.
pub(super) fn interval_text(model: &ViewModel) -> String {
    let header = &model.header;
    let configured = format_interval_ms(header.configured_interval_ms);
    if header.configured_interval_ms == header.effective_interval_ms {
        return configured;
    }
    let effective = format_interval_ms(header.effective_interval_ms);
    format!("{configured} (effective {effective})")
}

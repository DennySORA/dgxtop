//! The live view: what the GPUs do, to be read from across the room.
//!
//! Each GPU's utilization stands in digits many rows high, its memory and
//! readings under them, over its last minutes as a skyline. Behind it all
//! hang the northern lights, which brighten with the load.

use dgxtop_core::entity::gpu_with_model;
use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::view::{GpuCard, ProcessRowView, ViewModel};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::header::draw_brand;
use crate::format::{clean, display_width, format_bytes, truncate_to_width, value_text};
use crate::modules::Show;
use crate::modules::figures::swatch;
use crate::modules::gpu::{busiest_gpu, draw_memory, live_facts, memory_width};
use crate::num::{mark, saturate_u16};
use crate::scene::{Canvas, Figure, Meteors, Sky};
use crate::stage::{Place, rows_for_percent};
use crate::theme::{LevelScale, ThemePalette};
use crate::views::Tab;
use crate::widgets::{Caps, Chart};

/// GPUs side by side before a second row begins.
const ABREAST: usize = 4;
/// Columns between two GPUs, and on a screen too narrow for that.
const GUTTER: u16 = 4;
const NARROW_GUTTER: u16 = 1;
const NARROW: u16 = 80;
/// The highest digits and the highest skyline, in rows, and the lowest
/// digits that can be read; below them the number is plain text.
const DIGIT_ROWS: u16 = 15;
const LEAST_DIGIT_ROWS: u16 = 3;
const SKYLINE_ROWS: u16 = 12;
/// Rows of a GPU beside its digits and its skyline: its name, its memory,
/// its readings, its process and a blank row above, between and below them.
const TEXT_ROWS: u16 = 8;
/// The widest block of text under the digits.
const TEXT_COLUMNS: u16 = 64;
/// How much of its color an idle GPU's number keeps, and the utilization
/// from which on it shines in full.
const ASLEEP: f32 = 0.42;
const AWAKE: f64 = 0.15;
/// Columns of the brand at the top left and the blanks around the words at
/// its right.
const BRAND_ROOM: u16 = 14;
/// The share of the screen the lights rise over.
const SKY_SHARE: u16 = 80;

pub(super) fn draw(canvas: &mut Canvas<'_>, show: &Show<'_>) -> Place {
    let (model, theme) = (show.model, show.theme);
    let screen = canvas.area();
    let busiest = busiest_gpu(model);
    let heart = Style::new().fg(theme.level_color(busiest));
    draw_brand(canvas, screen, heart, theme);
    draw_machine(canvas, screen, model, theme);
    draw_keys(canvas, screen, show);
    let body = Rect::new(
        screen.x,
        screen.y + 1,
        screen.width,
        screen.height.saturating_sub(2),
    );
    if let Some(gpu) = model.modules.gpu.as_deref() {
        let memory = memory_width(gpu);
        for (card, place) in gpu.cards.iter().zip(places(body, gpu.cards.len())) {
            draw_gpu(canvas, place, (card, memory), model, theme);
        }
    }
    // A run that finished is worth a shower in its color.
    let told = show.ui.finished.told();
    let meteors = told.map_or(Meteors::Rare, |told| Meteors::Shower {
        number: told.turn,
        hue: theme.job_color(told.run.slot).into(),
    });
    canvas.sky(Sky {
        area: screen,
        reach: screen.height * SKY_SHARE / 100,
        load: mark(busiest),
        ground: theme.ground,
        hues: theme.brand,
        meteors,
    });
    Place {
        tab: 0,
        body: screen,
        ground: theme.ground,
    }
}

/// An even part of `body` for each of `count` GPUs, row by row.
fn places(body: Rect, count: usize) -> Vec<Rect> {
    let lines = count.div_ceil(ABREAST).max(1);
    let abreast = count.div_ceil(lines).max(1);
    let (lines, abreast) = (saturate_u16(lines), saturate_u16(abreast));
    let gutter = if body.width < NARROW {
        NARROW_GUTTER
    } else {
        GUTTER
    };
    let width = body.width.saturating_sub(gutter * (abreast + 1)) / abreast;
    let height = body.height / lines;
    (0..saturate_u16(count))
        .map(|index| {
            Rect::new(
                body.x + gutter + index % abreast * (width + gutter),
                body.y + index / abreast * height,
                width,
                height,
            )
        })
        .collect()
}

fn draw_gpu(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (card, memory): (&GpuCard, u16),
    model: &ViewModel,
    theme: &ThemePalette,
) {
    let skyline = (area.height / 4).clamp(1, SKYLINE_ROWS);
    let digits = rows_for_percent(area.width)
        .min(DIGIT_ROWS)
        .min(area.height.saturating_sub(skyline + TEXT_ROWS));
    let digits = if digits < LEAST_DIGIT_ROWS { 1 } else { digits };
    let used = digits + TEXT_ROWS + skyline;
    let mut rows = Rows {
        area,
        next: area.y + (area.height.saturating_sub(used)) / 3 + 1,
    };
    let (label, name) = (clean(&card.label), clean(&card.name));
    let mut name = gpu_with_model(&label, &name);
    if display_width(&name) > usize::from(area.width) {
        name = label;
    }
    let name_style = theme
        .gpu_style(&card.label, theme.title_style())
        .add_modifier(Modifier::BOLD);
    rows.centered(canvas, &Line::styled(name, name_style));
    rows.skip(1);
    draw_utilization(canvas, rows.take(digits), card, theme);
    rows.skip(1);
    let block = area.width.min(TEXT_COLUMNS);
    let gauge = rows.take(1);
    if gauge.height > 0 {
        let left = gauge.x + (gauge.width - block) / 2;
        let gauge = Rect::new(left, gauge.y, block, 1);
        draw_memory(canvas, gauge, (card, memory), theme);
    }
    rows.centered(canvas, &live_facts(card, theme, usize::from(area.width)));
    if let Some(line) = job(card, model, theme, usize::from(area.width)) {
        rows.centered(canvas, &line);
    }
    let foot = Rect::new(area.x, area.bottom() - skyline, area.width, skyline);
    Chart::new(&card.utilization_trend, theme.ramp(LevelScale::PERCENT))
        .max(Some(100.0))
        .fading(theme.ground)
        .draw(canvas, foot);
}

/// The utilization in large digits, or its state in words.
fn draw_utilization(canvas: &mut Canvas<'_>, area: Rect, card: &GpuCard, theme: &ThemePalette) {
    let text = value_text(&card.utilization);
    let Some(percent) = card.utilization.value_f64() else {
        let middle = Rect::new(area.x, area.y + area.height / 2, area.width, 1);
        center(canvas, middle, &Line::styled(text, theme.muted_style()));
        return;
    };
    if area.height < LEAST_DIGIT_ROWS {
        let style = theme.percent_style(&card.utilization);
        let style = style.add_modifier(Modifier::BOLD);
        center(canvas, area, &Line::styled(text, style));
        return;
    }
    let share = (percent / 100.0).clamp(0.0, 1.0);
    let awake = mark((share / AWAKE).min(1.0));
    let color = theme
        .ground
        .mix(theme.level(share), ASLEEP + (1.0 - ASLEEP) * awake);
    canvas.figure(Figure {
        of: card.entity_id.as_str().to_owned(),
        area,
        digits: format!("{percent:.0}"),
        color,
    });
}

/// `■ python · 7.6 GiB · +1 more`: what computes on the GPU, the largest
/// first; nothing for the desktop's own windows.
fn job(
    card: &GpuCard,
    model: &ViewModel,
    theme: &ThemePalette,
    room: usize,
) -> Option<Line<'static>> {
    let table = model.modules.processes.as_deref()?;
    let mut jobs: Vec<(&ProcessRowView, u64)> = table
        .rows
        .iter()
        .filter_map(|row| {
            row.gpus
                .iter()
                .find(|gpu| {
                    gpu.gpu_entity_id == card.entity_id && gpu.usage != GpuUsageKind::Graphics
                })
                .map(|gpu| (row, gpu.memory_bytes.unwrap_or(0)))
        })
        .collect();
    jobs.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    let (largest, bytes) = jobs.first()?;
    let color = theme.job_color(largest.color_slot);
    let mut spans = vec![
        swatch(color),
        Span::styled(
            truncate_to_width(&clean(&largest.name), room / 2),
            theme.title_style(),
        ),
    ];
    if *bytes > 0 {
        let held = format_bytes(*bytes);
        spans.push(Span::styled(format!("  {held}"), theme.text_style()));
    }
    if jobs.len() > 1 {
        let more = format!("  +{} more", jobs.len() - 1);
        spans.push(Span::styled(more, theme.label_style()));
    }
    Some(Line::from(spans))
}

/// The machine in a few words at the top right, as many as fit whole beside
/// the brand.
fn draw_machine(canvas: &mut Canvas<'_>, screen: Rect, model: &ViewModel, theme: &ThemePalette) {
    let mut facts: Vec<Line<'_>> = Vec::new();
    let mut fact = |name: &'static str, value: String, style: Style| {
        let name = Span::styled(name, theme.label_style());
        facts.push(Line::from(vec![name, Span::styled(value, style)]));
    };
    if let Some(cpu) = model.modules.cpu.as_deref() {
        let style = theme.percent_style(&cpu.total);
        fact("CPU ", value_text(&cpu.total), style);
    }
    if let Some(memory) = model.modules.memory.as_deref() {
        let of = memory.used.value_f64().zip(memory.total.value_f64());
        let share = of.map(|(used, total)| used / total.max(1.0));
        let style = share.map_or_else(
            || theme.muted_style(),
            |share| Style::new().fg(theme.level_color(share)),
        );
        fact("RAM ", value_text(&memory.used), style);
    }
    fact("", clean(&model.header.host_name), theme.title_style());
    let room = screen.width.saturating_sub(BRAND_ROOM);
    let mut line = Line::default();
    for fact in facts {
        let gap = if line.spans.is_empty() { "" } else { "   " };
        let gap = Line::raw(gap);
        if line.width() + gap.width() + fact.width() <= usize::from(room) {
            line.extend(gap.into_iter().chain(fact));
        }
    }
    let width = saturate_u16(line.width());
    let place = Rect::new(screen.right() - width.min(room) - 1, screen.y, width, 1);
    canvas.line(place, &line);
}

/// Where the screen has no room for the panels, there is none to go back to.
fn draw_keys(canvas: &mut Canvas<'_>, screen: Rect, show: &Show<'_>) {
    let row = Rect::new(screen.x, screen.bottom() - 1, screen.width, 1);
    let mut caps = Caps::new(canvas, row, show.theme);
    if show.ui.asked.live {
        caps.cap("0", "back");
    }
    caps.cap(&format!("1–{}", Tab::ALL.len()), "views");
    caps.cap("q", "quit");
}

/// The rows of a GPU from the top, as far as there are any.
struct Rows {
    area: Rect,
    next: u16,
}

impl Rows {
    fn take(&mut self, rows: u16) -> Rect {
        let taken = Rect::new(self.area.x, self.next, self.area.width, rows);
        self.next += rows;
        taken.intersection(self.area)
    }

    const fn skip(&mut self, rows: u16) {
        self.next += rows;
    }

    fn centered(&mut self, canvas: &mut Canvas<'_>, line: &Line<'_>) {
        let row = self.take(1);
        center(canvas, row, line);
    }
}

fn center(canvas: &mut Canvas<'_>, row: Rect, line: &Line<'_>) {
    if row.is_empty() {
        return;
    }
    let width = saturate_u16(line.width()).min(row.width);
    let x = row.x + (row.width - width) / 2;
    canvas.buffer_mut().set_line(x, row.y, line, width);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::HALF;
    use crate::stage::{Screen, at_rest};
    use crate::state::UiState;
    use crate::test_fixtures::view_model;
    use dgxtop_core::commands::ViewKind;

    #[test]
    fn every_gpu_has_a_place_of_its_own() {
        for (columns, rows) in [(60, 16), (136, 38), (213, 39)] {
            let body = Rect::new(0, 1, columns, rows);
            for count in 1..=12 {
                let places = places(body, count);
                assert_eq!(places.len(), count);
                for (index, place) in places.iter().enumerate() {
                    assert_eq!(place.intersection(body), *place, "{count} in {body}");
                    assert!(!place.is_empty(), "{count} in {body}");
                    let others = places.iter().skip(index + 1);
                    assert!(others.clone().all(|other| !place.intersects(*other)));
                }
            }
        }
    }

    fn drawn(columns: u16, rows: u16, percent: f64) -> Screen {
        let mut model = view_model(ViewKind::Overview, 1);
        let gpu = std::sync::Arc::make_mut(model.modules.gpu.as_mut().unwrap());
        for card in &mut gpu.cards {
            card.utilization =
                crate::test_fixtures::ok(percent, dgxtop_core::metric::Unit::Percent);
        }
        let mut ui = UiState::default();
        ui.asked.live = true;
        let show = Show {
            model: &model,
            ui: &ui,
            theme: ThemePalette::dark(),
        };
        at_rest(Rect::new(0, 0, columns, rows), |canvas| {
            draw(canvas, &show);
        })
    }

    /// The words on the screen; a blank stays one in the light of a digit.
    fn text(screen: &Screen) -> String {
        screen.text().replace(HALF, " ")
    }

    /// The digits stand beside the names and readings, never over them.
    #[test]
    fn the_digits_leave_every_word_whole() {
        for (columns, rows) in [(80, 24), (136, 40), (213, 41)] {
            for percent in [0.0, 7.0, 88.0, 100.0] {
                let screen = text(&drawn(columns, rows, percent));
                for word in [
                    "DGXTOP",
                    "GPU 0 · ",
                    "VRAM",
                    "CPU ",
                    "0  back",
                    "1–7  views",
                ] {
                    assert!(
                        screen.contains(word),
                        "{word:?} at {columns}x{rows}:\n{screen}"
                    );
                }
            }
        }
    }

    /// Without motion there are no lights, so every half cell is a digit's.
    #[test]
    fn more_digits_cover_more_of_the_screen() {
        let inked = |percent: f64| {
            let screen = drawn(136, 40, percent);
            screen
                .cells
                .content
                .iter()
                .filter(|cell| cell.symbol() == HALF)
                .count()
        };
        let [one, two, three] = [8.0, 88.0, 100.0].map(inked);
        assert!(one > 100, "{one}");
        assert!(two > one * 3 / 2, "{two} after {one}");
        assert!(three > two, "{three} after {two}");
    }
}

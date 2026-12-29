//! The GPU view (D-47 to D-52): one GPU, top to bottom: which one it is, its
//! four live bars ([`readings`](super::readings)), and all else it reports in
//! blocks under a divider ([`blocks`](super::blocks)), on pages where they do
//! not all fit. On a screen too short for that the bars are the first block.

use dgxtop_core::entity::gpu_with_model;
use dgxtop_core::view::{GpuCard, GpuView};
use ratatui::layout::Rect;
use ratatui::text::Span;

use super::blocks::blocks;
use super::readings::status_readings;
use crate::format::{clean, display_width};
use crate::modules::Show;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::widgets::{
    ARROWS_TURN, Block, Choice, RowCursor, blocks_height, crowds_out_the_pages, draw_blocks,
    draw_blocks_alone, draw_choices, draw_titled_panel,
};

/// The keys that act on the view, at the right of its title (D-70): the
/// letters stand in for the arrows on a keyboard without them (D-111).
const SWITCH_KEYS: &[&str] = &["h/l/←/→ switch GPU", "h/l switch GPU"];

/// Draws the GPU view of `shown` into `area`.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (gpu, shown): (&GpuView, &GpuCard),
    show: &Show<'_>,
) {
    let theme = show.theme;
    // The GPU's name in its color (D-123).
    let title = format!("{} · {}", clean(&shown.label), clean(&shown.name));
    let style = theme.gpu_style(&shown.label, theme.section_title_style(&title));
    let title = Span::styled(title, style);
    let mut rows = RowCursor::new(draw_titled_panel(
        canvas,
        area,
        &[title],
        SWITCH_KEYS,
        theme,
    ));
    if let Some(row) = rows.next_row() {
        // The models tell which card each is (D-122).
        let choices = gpu.cards.iter().map(|card| Choice {
            badge: None,
            text: gpu_with_model(&clean(&card.label), &clean(&card.name)),
            chosen: card.entity_id == shown.entity_id,
            color: theme.gpu_label_color(&card.label),
            hit: Hit::Gpu(card.entity_id.clone()),
        });
        draw_choices(canvas, row, "gpu", choices, theme);
    }
    let page = (show.ui.page(), ARROWS_TURN);
    let readings = status_readings(shown);
    let mut blocks = blocks(shown, show.model.header.kernel.as_deref(), theme);
    let top = saturate_u16(readings.len());
    let under = (rows.width(), rows.remaining().saturating_sub(top));
    let needed = blocks_height(&blocks, under);
    if crowds_out_the_pages(top, needed, rows.remaining()) {
        let bars = readings.iter().map(|reading| Some(reading.row(theme)));
        blocks.splice(0..0, Block::of("Now", bars));
        if let Some(rest) = rows.rest() {
            draw_blocks_alone(canvas, rest, &blocks, page, theme);
        }
        return;
    }
    let values = readings.iter().map(|reading| display_width(&reading.value));
    let room = saturate_u16(values.max().unwrap_or(0));
    for reading in &readings {
        if let Some(bar) = rows.next_row() {
            reading.draw(canvas, bar, (0, room), theme);
        }
    }
    if let Some(rest) = rows.rest() {
        draw_blocks(canvas, rest, &blocks, page, theme);
    }
}

#[cfg(test)]
mod tests {
    use crate::modules::gpu::draw_view;
    use crate::stage::Screen;
    use crate::test_fixtures::{drawn, on};
    use crate::theme::ThemePalette;
    use crate::views::Tab;

    /// The GPU view, its sections turned to page `page`.
    fn shown(page: usize, size: (u16, u16)) -> Screen {
        let (model, mut ui) = on(Tab::Gpu);
        ui.pages[Tab::Gpu as usize] = page;
        drawn(&model, &ui, size, draw_view)
    }

    /// The selector and the bars stay put over the divider joined to the
    /// panel's borders (D-116), which says the page, what the next holds
    /// and the keys turning pages; the title keeps the keys switching the
    /// GPU. Every section on one page leaves a bare divider.
    #[test]
    fn the_divider_names_the_pages_under_the_fixed_bars() {
        // The title, the selector and four bars, then the divider.
        const DIVIDER: usize = 6;
        let screen = shown(0, (137, 38));
        let (first, text) = (screen.rows(), screen.text());
        assert!(first[0].ends_with(" h/l/←/→ switch GPU ╮"), "{text}");
        assert!(!first[0].contains("page") && !first[1].contains("page"));
        let divider = &first[DIVIDER];
        assert!(divider.starts_with('├'), "{text}");
        assert!(divider.contains("─ page 1 of 2 · next: "), "{text}");
        assert!(divider.ends_with("  j/k/↑/↓ page ┤"), "{text}");
        assert_eq!((screen.scene.pages.above, screen.scene.pages.below), (0, 1));
        let screen = shown(1, (137, 38));
        let second = screen.rows();
        assert_eq!(second[..DIVIDER], first[..DIVIDER], "the bars stay put");
        assert!(
            second[DIVIDER].ends_with("─ page 2 of 2  j/k/↑/↓ page ┤"),
            "{}",
            screen.text()
        );
        assert_eq!((screen.scene.pages.above, screen.scene.pages.below), (1, 0));
        let roomy = shown(0, (213, 60)).rows();
        let divider = &roomy[DIVIDER];
        assert!(divider.starts_with("├─"), "{divider}");
        assert_eq!(divider.trim_matches(['├', '─', '┤']), "");
    }

    /// The title names the GPU in its color, and each GPU's chip is in its
    /// own (D-123), the selected one also highlighted and bold.
    #[test]
    fn the_selector_draws_each_gpu_in_its_color() {
        let theme = ThemePalette::dark();
        let screen = shown(0, (137, 38));
        let title = screen.row(0);
        assert!(title.starts_with("╭ GPU 0 · NVIDIA GB10 "), "{title}");
        assert_eq!(screen[(2, 0)].fg, theme.gpu_color(0));
        let row = screen.row(1);
        for (number, chip) in [(0, " GPU 0 · GB10 "), (1, " GPU 1 · GB10 ")] {
            let at = row.find(chip).unwrap_or_else(|| panic!("{chip} in {row}"));
            let x = u16::try_from(row.get(..at).unwrap().chars().count()).unwrap() + 1;
            assert_eq!(screen[(x, 1)].fg, theme.gpu_color(number), "{chip}");
        }
        let selected = &screen[(2, 1)];
        assert_ne!(selected.bg, screen[(20, 1)].bg, "a light is behind it");
        assert!(selected.modifier.contains(ratatui::style::Modifier::BOLD));
    }
}

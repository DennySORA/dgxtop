//! What a chart shows of its series at one moment.

use ratatui::buffer::Buffer;

use super::*;

const RED: Rgb = Rgb(200, 0, 0);
const BLUE: Rgb = Rgb(0, 0, 200);
const BARS: Pace = Pace::Bars { came_ns: None };
const FLOWING: Pace = Pace::Flowing {
    end_ns: 0,
    step_ns: 1,
};

fn plot(steps: &[Option<f64>], pace: Pace, area: Rect) -> Plot {
    Plot {
        area,
        pace,
        whole: Curve::of(steps.iter().copied()),
        color: RED.into(),
        parts: Vec::new(),
        is_raised: false,
        scale: 100.0,
        ground: None,
        gap: None,
        blank: (Color::Reset, Color::Reset),
    }
}

fn painted(plot: &Plot, before: f64) -> Buffer {
    let mut cells = Buffer::empty(plot.area);
    let moment = Moment {
        before,
        scale: plot.scale,
        risen: 1.0,
    };
    plot.paint(&mut cells, &moment);
    cells
}

fn rows(cells: &Buffer) -> Vec<String> {
    let rows = cells.content.chunks(usize::from(cells.area.width));
    rows.map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
        .collect()
}

/// `count` steps of `level`.
fn held(level: f64, count: usize) -> Vec<Option<f64>> {
    vec![Some(level); count]
}

#[test]
fn a_cell_shows_two_values() {
    let halves = [0.0, 100.0, 100.0, 0.0, 50.0, 50.0].map(Some);
    let two_rows = plot(&halves, BARS, Rect::new(0, 0, 3, 2));
    assert_eq!(rows(&painted(&two_rows, 0.0)), ["▗▖ ", "▐▌▇"]);
    // What nothing is known of is blank, or marked where the chart says so.
    let gaps = [Some(100.0), None, None, None, Some(100.0), Some(100.0)];
    let mut one_row = plot(&gaps, BARS, Rect::new(0, 0, 3, 1));
    assert_eq!(rows(&painted(&one_row, 0.0)), ["▖ ▆"]);
    one_row.gap = Some(("┈", Color::Gray));
    assert_eq!(rows(&painted(&one_row, 0.0)), ["▖┈▆"]);
}

/// Each half is the mean over as much time as a column has, so an edge
/// passes a cell little by little and never in a jump.
#[test]
fn a_chart_moves_on_with_time() {
    let steps = [held(0.0, 30), held(100.0, 20)].concat();
    let area = Rect::new(0, 0, 6, 2);
    let chart = plot(&steps, FLOWING, area);
    let heights = |before: f64| -> Vec<u32> {
        let cells = painted(&chart, before);
        let filled = |glyph: &str| match glyph {
            " " => 0,
            "▖" | "▗" => 2,
            "▄" | "▐" | "▌" => 4,
            "▙" | "▟" => 6,
            other => {
                (1..)
                    .zip(LEVELS)
                    .find(|(_, level)| *level == other)
                    .unwrap()
                    .0
            }
        };
        let column = |x: u16| (0..2).map(|y| filled(cells[(x, y)].symbol())).sum();
        (0..area.width).map(column).collect()
    };
    let mut last = heights(20.0);
    assert_eq!(last, [1; 6], "the edge is still to come");
    for tenth in (0..200).rev() {
        let next = heights(f64::from(tenth) / 10.0);
        // A glyph is a quarter of a cell off at most.
        let steady = |(next, last): (&u32, &u32)| next + 2 >= *last && last + 4 >= *next;
        let steps = next.iter().zip(&last);
        assert!(steps.clone().all(steady), "{last:?} to {next:?}");
        last = next;
    }
    assert_eq!(last, [1, 10, 14, 14, 14, 14]);
}

#[test]
fn a_time_half_unknown_is_a_gap() {
    let steps = [held(80.0, 4), vec![None; 4], held(80.0, 4)].concat();
    let curve = Curve::of(steps);
    assert_eq!(curve.mean(12.0, 8.0), Some(80.0));
    assert_eq!(curve.mean(10.1, 6.1), Some(80.0), "most of it is known");
    assert_eq!(curve.mean(10.0, 6.0), None);
    assert_eq!(curve.mean(8.0, 4.0), None);
    assert_eq!(curve.mean(40.0, 20.0), None, "before the first");
    assert_eq!(curve.peak(FLOWING, 9), Some(80.0));
    let left = Curve::of([90.0, 10.0, 20.0].map(Some));
    assert_eq!(left.peak(BARS, 1), Some(20.0), "only what shows");
    assert_eq!(Curve::of([None, Some(f64::NAN)]).peak(FLOWING, 9), None);
}

/// The tops are exact while the bodies stay calm: one color from the foot up
/// to the top of a chart whose values jump about their mean.
#[test]
fn a_body_takes_the_color_of_the_time_around_it() {
    let steps: Vec<_> = (0..64)
        .map(|half| Some(if half % 2 == 0 { 50.0 } else { 100.0 }))
        .collect();
    let mut chart = plot(&steps, BARS, Rect::new(0, 0, 20, 4));
    let colors = std::sync::Arc::from([BLUE, RED]);
    chart.color = Ramp::new(colors, 0.0, 100.0);
    let feet = painted(&chart, 0.0);
    let feet = feet.content.iter().skip(3 * 20);
    assert!(feet.clone().all(|cell| cell.symbol() == "█"));
    assert!(feet.clone().all(|cell| cell.fg == RED.into()));
    chart.ground = Some(Rgb(0, 0, 0));
    let cells = painted(&chart, 0.0);
    let red = |y: u16| Rgb::from(cells[(9, y)].fg).0;
    assert!(red(1) > red(2) && red(2) > red(3), "it fades to its foot");
}

/// Where the halves of a cell hold different parts, it shows what leaves
/// the least of it wrong, and nothing of either half is lost.
#[test]
fn halves_with_different_parts_share_a_cell() {
    let mut chart = plot(&held(100.0, 2), BARS, Rect::new(0, 0, 1, 2));
    let look = |chart: &Plot| {
        let cells = painted(chart, 0.0);
        let cells = cells.content.into_iter();
        let cell = |cell: ratatui::buffer::Cell| (cell.symbol().to_owned(), cell.fg, cell.bg);
        cells.map(cell).collect::<Vec<_>>()
    };
    // A part that began in the right half.
    chart.parts = vec![(Curve::of([None, Some(100.0)]), BLUE)];
    let cell = |glyph: &str, front: Rgb, behind: Color| (glyph.to_owned(), front.into(), behind);
    assert_eq!(
        look(&chart),
        [cell("▆", RED, Color::Reset), cell("▌", RED, BLUE.into())]
    );
    // A whole that began there.
    chart.whole = Curve::of([None, Some(100.0)]);
    let blue = |glyph: &str| cell(glyph, BLUE, Color::Reset);
    assert_eq!(look(&chart), [blue("▗"), blue("▐")]);
}

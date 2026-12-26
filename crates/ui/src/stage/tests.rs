//! Motion driven by a clock of its own: what stands where, and when nothing
//! moves any more.

use crossterm::event::KeyCode;
use ratatui::style::{Color, Style};

use super::*;
use crate::color::Rgb;
use crate::scene::{Above, BAR_CELL, Brand, HALF, Mark, Meteors, Sky};
use crate::test_fixtures::trend;
use crate::widgets::Chart;

const GROUND: Rgb = Rgb(0, 0, 0);
const TRACK: Rgb = Rgb(40, 40, 40);
const FILL: Rgb = Rgb(0, 200, 0);
const AREA: Rect = Rect::new(0, 0, 20, 4);

const fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

const fn place(tab: usize) -> Place {
    Place {
        tab,
        body: AREA,
        ground: GROUND,
    }
}

/// A bar on the first row that is `cells` long.
fn bar(canvas: &mut Canvas<'_>, cells: f32) {
    let mark = Mark {
        end: cells,
        color: FILL,
    };
    canvas.bar(Rect::new(0, 0, 20, 1), (TRACK, false), [mark]);
}

/// How much of the first row a bar fills in `frame`, in cells.
fn filled(frame: &Buffer) -> f32 {
    (0..AREA.width)
        .map(|x| {
            let cell = &frame[(x, 0)];
            assert_eq!(cell.symbol(), BAR_CELL);
            let green = Rgb::of(cell.fg, GROUND).1;
            f32::from(green - TRACK.1) / f32::from(FILL.1 - TRACK.1)
        })
        .sum()
}

/// A stage nobody watches, so only what changes moves.
fn stage() -> Stage {
    let mut stage = Stage::new(Motion::Full, false);
    stage.set_watched(false);
    stage
}

#[test]
fn a_new_value_glides_to_its_place_and_then_nothing_moves() {
    let mut stage = stage();
    stage.draw(AREA, ms(0), |canvas| {
        bar(canvas, 4.0);
        None
    });
    let (frame, need) = stage.frame(ms(0));
    assert!(
        (filled(frame.cells()) - 4.0).abs() < 0.05,
        "{}",
        filled(frame.cells())
    );
    assert_eq!(need, Need::Rest);

    stage.draw(AREA, ms(1000), |canvas| {
        bar(canvas, 12.0);
        None
    });
    let (frame, need) = stage.frame(ms(1000));
    assert!(
        (filled(frame.cells()) - 4.0).abs() < 0.05,
        "it starts where it was"
    );
    assert_eq!(need, Need::Glide);
    let (frame, _) = stage.frame(ms(1150));
    let on_the_way = filled(frame.cells());
    assert!((5.0..11.9).contains(&on_the_way), "{on_the_way}");

    // A newer value on the way: no jump back and none forward.
    stage.draw(AREA, ms(1150), |canvas| {
        bar(canvas, 2.0);
        None
    });
    let (frame, _) = stage.frame(ms(1150));
    assert!((filled(frame.cells()) - on_the_way).abs() < 0.3);
    let (frame, need) = stage.frame(ms(4000));
    assert!((filled(frame.cells()) - 2.0).abs() < 0.05);
    assert_eq!(need, Need::Rest);
}

/// A chart of a beat a second moves on between two of them, without a jump,
/// and stands once there is nothing more to show.
#[test]
fn a_chart_flows_from_beat_to_beat() {
    const NOW_NS: u64 = 5_000_000_000;
    let place = Rect::new(0, 2, 8, 2);
    let chart = |motion, load: [f64; 9]| {
        let mut stage = Stage::new(motion, false);
        stage.set_watched(false);
        let load = trend(load.map(Some));
        stage.beat(ms(0), NOW_NS, ms(1000));
        stage.draw(AREA, ms(0), |canvas| {
            Chart::new(&load, FILL).max(Some(100.0)).draw(canvas, place);
            None
        });
        stage
    };
    // The load of the last second only.
    let last = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 100.0];
    let edge = |stage: &mut Stage, at| {
        let (frame, need) = stage.frame(ms(at));
        let edge = [2, 3].map(|y| frame.cells()[(7, y)].symbol().to_owned());
        (edge.concat(), need)
    };
    let mut stage = chart(Motion::Full, last);
    // It stands a beat and a quarter behind the present.
    assert_eq!(edge(&mut stage, 0), (" ▁".into(), Need::Drift));
    assert_eq!(edge(&mut stage, 250), (" ▁".into(), Need::Drift));
    assert_eq!(edge(&mut stage, 750).1, Need::Drift);
    assert_eq!(edge(&mut stage, 1250), ("▗█".into(), Need::Rest));
    assert_eq!(edge(&mut stage, 9000), ("▗█".into(), Need::Rest));
    // Without motion it shows what is known at once.
    let mut stage = chart(Motion::Off, last);
    assert_eq!(edge(&mut stage, 0), ("▗█".into(), Need::Rest));
}

/// The bars of a chart make room for a new one within a second, then rest;
/// those of an earlier time stand still.
#[test]
fn a_new_bar_moves_in_within_a_second() {
    const NOW_NS: u64 = 5_000_000_000;
    let edge = |came_ns, at| {
        let mut stage = Stage::new(Motion::Full, false);
        stage.set_watched(false);
        stage.beat(ms(0), NOW_NS, ms(1000));
        let bars = [0.0, 0.0, 0.0, 100.0].map(Some);
        stage.draw(AREA, ms(0), |canvas| {
            let chart = Chart::of_bars(&bars, came_ns, FILL).max(Some(100.0));
            chart.draw(canvas, Rect::new(0, 3, 1, 1));
            None
        });
        stage.frame(ms(0));
        let (frame, need) = stage.frame(ms(at));
        (frame.cells()[(0, 3)].symbol().to_owned(), need)
    };
    let came = Some(NOW_NS);
    assert_eq!(edge(came, 50), ("▁".into(), Need::Drift));
    assert_eq!(edge(came, 900), ("▗".into(), Need::Drift));
    assert_eq!(edge(came, 1100), ("▗".into(), Need::Rest));
    assert_eq!(edge(Some(1), 50), ("▗".into(), Need::Rest), "long there");
    assert_eq!(edge(None, 50), ("▗".into(), Need::Rest));
}

/// A chart that scales itself to its peak glides to the scale of a new one.
#[test]
fn a_new_peak_changes_the_scale_little_by_little() {
    let mut stage = stage();
    let mut height = |peak: f64, at| {
        let halves = [10.0, 10.0, 10.0, 10.0, peak, peak].map(Some);
        stage.draw(AREA, ms(at), |canvas| {
            Chart::of_bars(&halves, None, FILL).draw(canvas, Rect::new(0, 3, 3, 1));
            None
        });
        [at, at + 200, at + 3000].map(|at| {
            let (frame, need) = stage.frame(ms(at));
            (frame.cells()[(1, 3)].symbol().to_owned(), need)
        })
    };
    let full = || ("▆".to_owned(), Need::Rest);
    assert_eq!(height(10.0, 0), [full(), full(), full()]);
    let [first, later, last] = height(60.0, 4000);
    assert_eq!(first, ("▆".to_owned(), Need::Glide));
    assert!(["▅", "▄", "▃"].contains(&later.0.as_str()), "{later:?}");
    assert_eq!(last, ("▁".to_owned(), Need::Rest));
}

#[test]
fn the_parts_of_a_new_view_rise_from_nothing() {
    let mut stage = stage();
    stage.draw(AREA, ms(0), |canvas| {
        bar(canvas, 4.0);
        Some(place(1))
    });
    stage.frame(ms(0));
    stage.frame(ms(5000));
    stage.draw(AREA, ms(5000), |canvas| {
        bar(canvas, 4.0);
        Some(place(2))
    });
    let (_, need) = stage.frame(ms(5000));
    assert_eq!(need, Need::Answer, "the new view uncovers itself");
    let (frame, need) = stage.frame(ms(6000));
    assert!((filled(frame.cells()) - 4.0).abs() < 0.05);
    assert_eq!(need, Need::Rest);
    // Without motion it stands at once.
    let frame = at_rest(AREA, |canvas| bar(canvas, 4.0)).cells;
    assert!((filled(&frame) - 4.0).abs() < 0.05);
}

#[test]
fn a_light_glides_to_the_row_that_is_chosen() {
    let mut stage = stage();
    let light = |canvas: &mut Canvas<'_>, row: u16| {
        canvas.light(Light {
            of: "row",
            area: Rect::new(0, row, 20, 1),
            fill: (FILL, FILL),
            ink: None,
        });
    };
    let lit = |frame: &Buffer| -> Vec<bool> {
        (0..AREA.height)
            .map(|y| Rgb::of(frame[(3, y)].bg, GROUND).1 > 10)
            .collect()
    };
    stage.draw(AREA, ms(0), |canvas| {
        light(canvas, 0);
        None
    });
    assert_eq!(
        lit(stage.frame(ms(0)).0.cells()),
        [true, false, false, false]
    );
    stage.draw(AREA, ms(100), |canvas| {
        light(canvas, 3);
        None
    });
    let (frame, need) = stage.frame(ms(150));
    assert!(
        lit(frame.cells())[1..3].contains(&true),
        "{:?}",
        lit(frame.cells())
    );
    assert_eq!(need, Need::Answer);
    let (frame, need) = stage.frame(ms(900));
    assert_eq!(lit(frame.cells()), [false, false, false, true]);
    assert_eq!(need, Need::Rest);
}

/// Nothing moves for it: its words stand where they stay, light up from the
/// ground and go out again.
#[test]
fn a_message_fades_in_and_out_again() {
    let mut stage = stage();
    let message = |canvas: &mut Canvas<'_>| {
        canvas.layer("one", Above::Message, Rect::new(10, 1, 9, 1), |line| {
            let style = Style::new().fg(FILL.into()).bg(TRACK.into());
            line.write(line.area(), "a message", style);
        });
        None
    };
    stage.draw(AREA, ms(0), |_| None);
    stage.frame(ms(0));
    stage.draw(AREA, ms(0), message);
    let mut light = |at| {
        let (frame, need) = stage.frame(ms(at));
        let cell = &frame.cells()[(10, 1)];
        assert_eq!(cell.symbol(), "a");
        (Rgb::from(cell.fg).1, need)
    };
    let (first, need) = light(0);
    assert_eq!(need, Need::Answer);
    assert!(first < 40, "{first}");
    let (later, _) = light(80);
    assert!(later > first && later < FILL.1, "{later} after {first}");
    assert_eq!(light(600), (FILL.1, Need::Rest));
    stage.draw(AREA, ms(1000), |_| None);
    assert_eq!(stage.frame(ms(1050)).1, Need::Answer);
    let (frame, need) = stage.frame(ms(1600));
    assert_eq!(frame.cells()[(10, 1)].symbol(), " ");
    assert_eq!(need, Need::Rest);
}

#[test]
fn a_pressed_key_lights_up_where_it_is_named() {
    let mut stage = stage();
    let cap = Rect::new(2, 2, 3, 1);
    stage.draw(AREA, ms(0), |canvas| {
        canvas.key(cap, KeyCode::Char('q'), FILL);
        None
    });
    stage.press(KeyCode::Char('x'), ms(0));
    assert_eq!(stage.frame(ms(0)).0.cells()[(3, 2)].bg, Color::Reset);
    stage.press(KeyCode::Char('q'), ms(10));
    let (frame, need) = stage.frame(ms(10));
    assert_eq!(frame.cells()[(3, 2)].bg, Color::from(FILL));
    assert_eq!(need, Need::Answer);
    let (frame, need) = stage.frame(ms(500));
    assert_eq!(frame.cells()[(3, 2)].bg, Color::Reset);
    assert_eq!(need, Need::Rest);
}

/// What the slow light and a pressed key do at each motion that can be set,
/// and whether a value glides.
#[test]
fn the_motion_that_is_set_says_what_moves() {
    let draw = |canvas: &mut Canvas<'_>, cells: f32| {
        bar(canvas, cells);
        canvas.brand(Brand {
            area: Rect::new(0, 3, 6, 1),
            hues: [FILL, TRACK, FILL],
        });
        canvas.key(Rect::new(8, 3, 3, 1), KeyCode::Char('q'), FILL);
        Some(place(1))
    };
    for (motion, at_rest, glides) in [
        (Motion::Full, Need::Drift, true),
        (Motion::Calm, Need::Rest, true),
        (Motion::Off, Need::Rest, false),
    ] {
        let mut stage = Stage::new(motion, false);
        stage.draw(AREA, ms(0), |canvas| draw(canvas, 4.0));
        let opens = stage.frame(ms(0)).1 == Need::Answer;
        assert_eq!(opens, glides, "{motion:?}: the view uncovers itself");
        assert_eq!(stage.frame(ms(5000)).1, at_rest, "{motion:?}");

        stage.draw(AREA, ms(6000), |canvas| draw(canvas, 12.0));
        let (frame, need) = stage.frame(ms(6000));
        let stands = (filled(frame.cells()) - 12.0).abs() < 0.05;
        assert_eq!(stands, !glides, "{motion:?}");
        assert_eq!(need, if glides { Need::Glide } else { at_rest });

        stage.press(KeyCode::Char('q'), ms(9000));
        let lit = stage.frame(ms(9000)).0.cells()[(9, 3)].bg == Color::from(FILL);
        assert_eq!(lit, glides, "{motion:?}: the key");
    }
}

/// A shower falls once for each number, whether or not somebody watches,
/// and nothing moves before or after it.
#[test]
fn a_shower_falls_once_for_each_number() {
    const NIGHT: Rect = Rect::new(0, 0, 90, 24);
    const FALLS: [(Need, bool); 2] = [(Need::Glide, true), (Need::Rest, false)];
    const STILL: [(Need, bool); 2] = [(Need::Rest, false); 2];
    let falls = |stage: &mut Stage, meteors, at| {
        stage.draw(NIGHT, ms(at), |canvas| {
            canvas.sky(Sky {
                area: NIGHT,
                reach: 0,
                load: 0.0,
                ground: GROUND,
                hues: [FILL; 3],
                meteors,
            });
            None
        });
        stage.frame(ms(at));
        [2000, 6000].map(|later| {
            let (frame, need) = stage.frame(ms(at + later));
            let cells = &frame.cells().content;
            (need, cells.iter().any(|cell| cell.symbol() == HALF))
        })
    };
    let shower = |number| Meteors::Shower { number, hue: FILL };
    let mut unwatched = stage();
    for (meteors, at, expected) in [
        (Meteors::Rare, 0, STILL),
        (shower(1), 10_000, FALLS),
        (shower(1), 20_000, STILL),
        (Meteors::Rare, 30_000, STILL),
        (shower(2), 40_000, FALLS),
    ] {
        assert_eq!(falls(&mut unwatched, meteors, at), expected, "{at} ms");
    }
    for motion in [Motion::Calm, Motion::Off] {
        let mut stage = Stage::new(motion, false);
        assert_eq!(falls(&mut stage, shower(1), 0), STILL, "{motion:?}");
    }
}

/// The bar on its way stands at its place as soon as motion is switched
/// off.
#[test]
fn motion_switched_off_stops_what_moves() {
    let mut stage = stage();
    for (at, cells) in [(0, 4.0), (1000, 12.0)] {
        stage.draw(AREA, ms(at), |canvas| {
            bar(canvas, cells);
            Some(place(1))
        });
    }
    assert_eq!(stage.frame(ms(1010)).1, Need::Glide);
    stage.set_motion(Motion::Off);
    stage.draw(AREA, ms(1020), |canvas| {
        bar(canvas, 12.0);
        Some(place(1))
    });
    let (frame, need) = stage.frame(ms(1020));
    assert!((filled(frame.cells()) - 12.0).abs() < 0.05);
    assert_eq!(need, Need::Rest);
}

/// Another theme crosses the screen as the first view does; the same view
/// in the same colors stays where it is.
#[test]
fn another_theme_comes_over_the_whole_screen() {
    let mut stage = stage();
    let mut shown = |ground, at| {
        stage.draw(AREA, ms(at), |_| Some(Place { ground, ..place(1) }));
        let need = stage.frame(ms(at)).1;
        stage.frame(ms(at + 2000));
        need
    };
    assert_eq!(shown(GROUND, 0), Need::Answer);
    assert_eq!(shown(GROUND, 3000), Need::Rest);
    assert_eq!(shown(TRACK, 6000), Need::Answer);
    assert_eq!(shown(TRACK, 9000), Need::Rest);
}

/// With few colors a cell of a bar has one of them: a shade between the bar
/// and its track would be a color of its own there (D-185).
#[test]
fn a_plain_screen_fills_whole_cells_of_a_bar() {
    for (is_plain, end, shown) in [(true, 4.6, 5.0), (true, 4.4, 4.0), (false, 4.4, 4.4)] {
        let mut stage = Stage::new(Motion::Off, is_plain);
        stage.draw(AREA, ms(0), |canvas| {
            bar(canvas, end);
            None
        });
        let filled = filled(stage.frame(ms(0)).0.cells());
        assert!((filled - shown).abs() < 0.02, "{end}: {filled}");
    }
}

/// With few colors a light has one, and the value chosen on the chosen row
/// is cut out of its light (D-185).
#[test]
fn a_plain_screen_tells_the_chosen_value_from_its_row() {
    let mut stage = Stage::new(Motion::Off, true);
    stage.draw(AREA, ms(0), |canvas| {
        for (of, area, fill) in [
            ("row", Rect::new(0, 1, 20, 1), (FILL, TRACK)),
            ("value", Rect::new(5, 1, 4, 1), (TRACK, FILL)),
            ("other", Rect::new(5, 2, 4, 1), (FILL, TRACK)),
        ] {
            let ink = None;
            canvas.light(Light {
                of,
                area,
                fill,
                ink,
            });
        }
        None
    });
    let cells = stage.frame(ms(0)).0.cells();
    let behind = |x: u16, y: u16| Rgb::of(cells[(x, y)].bg, GROUND);
    assert_eq!([behind(0, 1), behind(19, 1)], [FILL, FILL]);
    assert_eq!([behind(5, 1), behind(8, 1)], [GROUND, GROUND]);
    assert_eq!([behind(5, 2), behind(8, 2)], [FILL, FILL]);
}

/// A frame is composed from the rows that were painted on; it must look as
/// if the whole screen had been composed, and tell every row that changed.
#[test]
fn a_frame_from_some_rows_shows_what_a_whole_one_shows() {
    let draw = |canvas: &mut Canvas<'_>, step: u16| {
        canvas.buffer_mut().set_string(0, 1, "text", Style::new());
        bar(canvas, f32::from(step * 7 % 20));
        canvas.light(Light {
            of: "row",
            area: Rect::new(0, 1 + step % 3, 20, 1),
            fill: (TRACK, FILL),
            ink: None,
        });
        if step % 4 == 2 {
            canvas.layer("one", Above::Message, Rect::new(12, 2, 7, 1), |card| {
                card.write(card.area(), "message", Style::new());
            });
        }
        Some(place(usize::from(step / 5)))
    };
    let mut some = stage();
    let mut whole = stage();
    let mut before = Buffer::empty(AREA);
    for tick in 0..400_u16 {
        let now = ms(u64::from(tick) * 17);
        for stage in [&mut some, &mut whole] {
            if tick % 30 == 0 {
                stage.draw(AREA, now, |canvas| draw(canvas, tick / 30));
            }
        }
        whole.redrawn = true;
        let expected = whole.frame(now).0.cells().clone();
        let (frame, _) = some.frame(now);
        assert_eq!(*frame.cells(), expected, "at {now:?}");
        let old_rows = before.content.chunks(20);
        for ((row, changed), old) in frame.rows().zip(old_rows) {
            assert!(changed || row == old, "a silent change at {now:?}");
        }
        before = expected;
    }
}

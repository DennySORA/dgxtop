//! Motion driven by a clock of its own: what stands where, and when nothing
//! moves any more.

use crossterm::event::KeyCode;
use ratatui::style::{Color, Style};

use super::*;
use crate::color::Rgb;
use crate::scene::{Above, BAR, Brand, Light, Paint};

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
    let paint = Paint::Bar {
        track: TRACK,
        lit: false,
    };
    canvas.part(Rect::new(0, 0, 20, 1), paint, [mark]);
}

/// How much of the first row a bar fills in `frame`, in cells.
fn filled(frame: &Buffer) -> f32 {
    (0..AREA.width)
        .map(|x| {
            let cell = &frame[(x, 0)];
            assert_eq!(cell.symbol(), BAR);
            let green = Rgb::of(cell.fg, GROUND).1;
            f32::from(green - TRACK.1) / f32::from(FILL.1 - TRACK.1)
        })
        .sum()
}

/// A stage nobody watches, so only what changes moves.
fn stage() -> Stage {
    let mut stage = Stage::new(Motion::Full);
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
    assert!((filled(frame.cells()) - on_the_way).abs() < 0.1);
    let (frame, need) = stage.frame(ms(1150) + SETTLE);
    assert!((filled(frame.cells()) - 2.0).abs() < 0.05);
    assert_eq!(need, Need::Rest);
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

#[test]
fn a_message_slides_in_and_out_again() {
    let mut stage = stage();
    let toast = |canvas: &mut Canvas<'_>| {
        canvas.layer("one", Above::Toast, Rect::new(10, 1, 9, 1), |cells| {
            cells.set_string(0, 0, "a message", Style::new());
        });
    };
    let row =
        |frame: &Buffer| -> String { (0..AREA.width).map(|x| frame[(x, 1)].symbol()).collect() };
    stage.draw(AREA, ms(0), |canvas| {
        toast(canvas);
        None
    });
    assert_eq!(
        row(stage.frame(ms(0)).0.cells()).trim(),
        "",
        "still outside"
    );
    assert_eq!(row(stage.frame(ms(600)).0.cells()), "          a message ");
    assert_eq!(stage.frame(ms(700)).1, Need::Rest);
    stage.draw(AREA, ms(1000), |_| None);
    assert_eq!(stage.frame(ms(1050)).1, Need::Answer);
    let (frame, need) = stage.frame(ms(1600));
    assert_eq!(row(frame.cells()).trim(), "");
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
        let mut stage = Stage::new(motion);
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
            canvas.layer("one", Above::Toast, Rect::new(12, 2, 7, 1), |cells| {
                cells.set_string(0, 0, "message", Style::new());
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

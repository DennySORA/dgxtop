//! What the views are built from: bars and charts drawn from numbers,
//! panels and the keys named on them.
//!
//! Bars and charts only say on the [`Canvas`](crate::scene::Canvas) where
//! they stand and what they show; the stage paints them on their way there.
//! A bar's cells are three quarters of a row high and a chart leaves the top
//! quarter of its rows empty (D-52), so neither ever touches its neighbor.

mod bar;
mod chart;
mod choices;
mod keys;
mod panel;
mod rule;

pub(crate) use bar::{Gauge, Segment, draw_shares};
pub(crate) use chart::{Chart, Part};
pub(crate) use choices::{Choice, draw_choices, light_row};
pub(crate) use keys::{Caps, key_name};
pub(crate) use panel::{EDGE, draw_panel, keys_fit, note_hidden_rows, note_on_border, paint_card};
pub(crate) use rule::{Tail, draw_divider, draw_rule};

//! What the views are built from: bars and charts drawn from numbers,
//! tables, panels and the keys named on them.
//!
//! Bars and charts only say on the [`Canvas`](crate::scene::Canvas) where
//! they stand and what they show; the stage paints them on their way there.
//! A bar's cells are three quarters of a row high and a chart leaves the top
//! quarter of its rows empty (D-52), so neither ever touches its neighbor.

mod bar;
mod blocks;
mod chart;
mod choices;
mod keys;
mod meter;
mod panel;
mod parts;
mod rows;
mod rule;
mod scroll;
mod table;

pub(crate) use bar::{Fill, Segment, draw_bar};
pub(crate) use blocks::{
    Block, BlockRow, Lead, Value, blocks_height, crowds_out_the_pages, draw_blocks,
    draw_blocks_alone,
};
pub(crate) use chart::Chart;
pub(crate) use choices::{Choice, choices_width, draw_choices, light_box, light_row};
pub(crate) use keys::{Caps, caps_width, draw_keys, keys_width, with_shift};
pub(crate) use meter::Meter;
pub(crate) use panel::{
    EMPTY_PANEL_ROWS, draw_empty_panel, draw_panel, draw_titled_panel, note_hidden_rows,
    note_on_border, paint_card, say,
};
pub(crate) use parts::{parts_width, write_at_end, write_between, write_cut};
pub(crate) use rows::{RowCursor, split_columns};
pub(crate) use rule::{
    ARROWS_TURN, PAGE_KEYS_TURN, Tail, draw_divider, draw_on_border, draw_rule, page_tails,
};
pub(crate) use scroll::{Window, draw_scrollbar};
pub(crate) use table::{Column, Table, TableCell};

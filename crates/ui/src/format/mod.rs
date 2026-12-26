//! Pure formatting: units, ages, unicode-width-aware text fitting and the
//! evidence-preserving rendering of [`MetricCell`](dgxtop_core::view::MetricCell)
//! values and local wall-clock times. Nothing here performs I/O or reads a
//! clock.

mod age;
mod cell;
mod clock;
mod text;
mod units;

pub use age::{
    format_age, format_countdown_ms, format_interval_ms, format_span, format_span_seconds,
};
pub use cell::{
    CellTone, cell_tone, describe_cell, fitting_text, state_label_for_width, value_text,
};
pub use clock::{
    format_local_clock, format_local_date, format_local_datetime, format_local_second,
    format_local_short,
};
pub use text::{
    clean, counted, display_width, gpu_number, pad_left, pad_right, truncate_middle,
    truncate_to_width, wrap_words,
};
pub use units::{
    NOT_AVAILABLE, fixed, format_bytes, format_compact_count, format_duration_ms, format_energy,
    format_link_speed, format_optional, format_optional_bytes, format_percent, format_scale_top,
    format_si_rate, format_value,
};

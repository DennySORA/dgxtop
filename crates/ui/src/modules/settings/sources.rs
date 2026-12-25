//! Where the readings come from (D-91): each source with what it reads,
//! whether that works and, where it does not, what happens next.

use dgxtop_core::naming::adapters;
use dgxtop_core::view::{HostState, HostStatus};
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::Show;
use crate::format::{clean, counted, format_age, format_countdown_ms};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Sky};
use crate::theme::ThemePalette;
use crate::widgets::{Column, RowCursor, Table, TableCell, draw_panel, say};

/// The columns, that of what goes wrong only while something does.
const fn columns(all_well: bool) -> [Column; 5] {
    [
        Column::left("SOURCE", 10, 100),
        Column::left("STATE", 10, 99),
        Column::right("LAST READ", 9, 90),
        Column::left("READS", 20, 60).prefer(52),
        Column::left("DETAIL", 10, 95)
            .flexible()
            .withdrawn(all_well),
    ]
}

/// Rows of the panel that are no source: its borders, the header of the
/// table and the line under that.
const FRAME_ROWS: usize = 4;
/// The most rows the northern lights rise over.
const SKY_ROWS: u16 = 12;
const NANOS_PER_MILLI: u64 = 1_000_000;

/// The rows it takes: one for each source, or one that says there is none.
pub(super) fn rows(hosts: &[HostStatus]) -> u16 {
    saturate_u16(hosts.len().max(1) + FRAME_ROWS)
}

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, hosts: &[HostStatus], show: &Show<'_>) {
    let theme = show.theme;
    let inner = draw_panel(canvas, area, "Data sources", &[], theme);
    let mut rows = RowCursor::new(inner);
    if hosts.is_empty() {
        if let Some(row) = rows.next_row() {
            say(canvas, row, "no source has answered yet", theme);
        }
    } else {
        draw_table(canvas, &mut rows, hosts, show);
    }
    if let Some(blank) = rows.rest() {
        canvas.sky(Sky {
            area: blank,
            reach: SKY_ROWS,
            load: 0.0,
            ground: theme.surface,
            hues: theme.brand,
            meteors: true,
        });
    }
}

fn draw_table(
    canvas: &mut Canvas<'_>,
    rows: &mut RowCursor,
    hosts: &[HostStatus],
    show: &Show<'_>,
) {
    let theme = show.theme;
    let now_boot_ns = show.model.generated_boot_ns;
    let mut next_row = || rows.next_row().map(indented);
    let (Some(header), Some(divider)) = (next_row(), next_row()) else {
        return;
    };
    let details: Vec<String> = hosts.iter().map(|host| detail(host, now_boot_ns)).collect();
    let all_well = details.iter().all(String::is_empty);
    let table = Table::ruled(&columns(all_well), header.width, theme);
    table.draw_header(canvas, header, &[]);
    table.draw_divider(canvas, divider);
    for (host, detail) in hosts.iter().zip(details) {
        let Some(row) = next_row() else { break };
        let (state, state_style) = state(host.state, theme);
        let cells = [
            TableCell::new(clean(&host.adapter_id), theme.text_style()),
            TableCell::new(format!("● {state}"), state_style),
            TableCell::new(last_read(host, now_boot_ns), theme.label_style()),
            TableCell::new(reads(&host.adapter_id), theme.label_style()),
            TableCell::new(detail, Style::new().fg(theme.warning)),
        ];
        table.draw_row(canvas, row, &cells, None);
    }
}

/// `row` without its first column, so the table stands under the headings
/// of the form.
const fn indented(row: Rect) -> Rect {
    Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(1),
        ..row
    }
}

const fn state(state: HostState, theme: &ThemePalette) -> (&'static str, Style) {
    match state {
        HostState::Starting => ("starting", theme.label_style()),
        HostState::Healthy => ("healthy", Style::new().fg(theme.success)),
        HostState::Degraded => ("failing", Style::new().fg(theme.warning)),
        HostState::CircuitOpen => ("waiting", Style::new().fg(theme.warning)),
        HostState::Quarantined => ("given up", Style::new().fg(theme.danger)),
    }
}

/// What the source `adapter` reads.
fn reads(adapter: &str) -> &'static str {
    match adapter {
        adapters::PROCFS => "CPU, memory, disks and processes, from the kernel",
        adapters::HWMON => "temperature and power of the CPU, heat of the drives",
        adapters::THERMAL => "the thermal zones of the kernel",
        adapters::POWERCAP => "the energy the CPU has used",
        adapters::NVML => "the GPUs, through NVIDIA's driver",
        adapters::NETWORK => "the network interfaces",
        adapters::FILESYSTEM => "the room on the mounted filesystems",
        adapters::REPLAY => "a recording",
        _ => "",
    }
}

/// How long ago it was last read, `never` before the first time.
fn last_read(host: &HostStatus, now_boot_ns: u64) -> String {
    host.last_success_boot_ns.map_or_else(
        || "never".to_owned(),
        |success| format_age(now_boot_ns.saturating_sub(success) / NANOS_PER_MILLI),
    )
}

/// `3 failures · next try in 7s · child not reaped`; nothing while it is
/// read as it should be.
fn detail(host: &HostStatus, now_boot_ns: u64) -> String {
    let mut parts = Vec::new();
    if host.consecutive_failures > 0 {
        let failures = usize::try_from(host.consecutive_failures).unwrap_or(usize::MAX);
        parts.push(counted(failures, "failure"));
    }
    let next = host.backoff_until_boot_ns.unwrap_or(0);
    if next > now_boot_ns {
        let left = format_countdown_ms((next - now_boot_ns).div_ceil(NANOS_PER_MILLI));
        parts.push(format!("next try in {left}"));
    }
    parts.extend(host.detail.as_deref().map(clean));
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures;

    const SECOND: u64 = 1_000_000_000;

    fn host(last_success: Option<u64>, next_try: Option<u64>) -> HostStatus {
        HostStatus {
            last_success_boot_ns: last_success,
            backoff_until_boot_ns: next_try,
            consecutive_failures: 0,
            detail: None,
            ..test_fixtures::host_statuses()[0].clone()
        }
    }

    #[test]
    fn the_last_read_is_an_age_or_never() {
        let now = 100 * SECOND;
        for (success, expected) in [
            (None, "never"),
            (Some(97 * SECOND), "3s ago"),
            (Some(now), "<1s ago"),
            // One stamped after the frame's clock is not a negative age.
            (Some(now + SECOND), "<1s ago"),
        ] {
            assert_eq!(last_read(&host(success, None), now), expected);
        }
    }

    #[test]
    fn a_source_that_waits_counts_down_to_its_next_try() {
        let now = 100 * SECOND;
        for (next_try, expected) in [
            (None, ""),
            (Some(107 * SECOND), "next try in 7s"),
            // Part of a second left still shows a second, never 0s.
            (Some(now + 1), "next try in 1s"),
            (Some(now), ""),
        ] {
            assert_eq!(detail(&host(None, next_try), now), expected);
        }
        let failing = HostStatus {
            consecutive_failures: 3,
            detail: Some("child not reaped".into()),
            ..host(None, Some(107 * SECOND))
        };
        assert_eq!(
            detail(&failing, now),
            "3 failures · next try in 7s · child not reaped"
        );
    }
}

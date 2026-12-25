//! Settings module: saved / effective / origin per field, restart-required
//! and overload notes, pending change and last result, persistence status,
//! the adapter hosts (the data sources block, D-91) and the module list
//! (toggled with `SetModuleEnabled` through the controller).

use dgxtop_core::action::{PersistenceState, PersistenceStatus};
use dgxtop_core::config::ValueOrigin;
use dgxtop_core::view::{SettingField, SettingsView};
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::Show;
use super::common::{
    ColumnSpec, RowCursor, TableCell, draw_line, draw_table_header, draw_table_row, fit_columns,
    message, no_data, panel, panel_with_keys, split_columns,
};
use super::host_status::{host_status_rows, render_host_status};
use crate::format::{clean, format_bytes};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::light_row;
use std::fmt::Write as _;

const MODULE_LIST_WIDTH: u16 = 26;
const SIDE_BY_SIDE: u16 = 140;

const FIELD_COLUMNS: [ColumnSpec; 6] = [
    ColumnSpec::left("SETTING", 16, 100).flexible().prefer(26),
    ColumnSpec::left("SAVED", 9, 80).prefer(12),
    ColumnSpec::left("EFFECTIVE", 9, 95).prefer(12),
    ColumnSpec::left("ORIGIN", 12, 70),
    ColumnSpec::left("RESTART", 16, 60),
    ColumnSpec::left("NOTE", 10, 50).flexible().prefer(24),
];

/// The keys acting on the view, at the right of its title (D-70).
const SETTINGS_KEYS: &str = "j/k/↑/↓ select · Space enable / disable";

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(settings) = show.model.modules.settings.as_deref() else {
        let inner = panel(canvas, area, "Settings", theme);
        message(canvas, inner, &no_data("settings"), theme.muted_style());
        return;
    };
    let title = format!("Settings · revision {}", settings.revision);
    let inner = panel_with_keys(canvas, area, &title, SETTINGS_KEYS, theme);
    let mut rows = RowCursor::new(inner);
    for line in status_lines(settings) {
        let Some(row) = rows.next_row() else { break };
        let line = Line::styled(line, theme.text_style());
        draw_line(canvas.buffer_mut(), row, &line);
    }
    // The data sources block takes at most a third of what is left, so the
    // fields keep most of a short terminal.
    let host_rows = host_status_rows(&settings.hosts).min((rows.remaining() / 3).max(3));
    if let Some(hosts) = rows.take(host_rows) {
        let now_boot_ns = show.model.generated_boot_ns;
        render_host_status(canvas, hosts, (&settings.hosts, now_boot_ns), theme);
    }
    let Some(body) = rows.rest() else {
        return;
    };
    if body.width >= SIDE_BY_SIDE {
        let left = body.width.saturating_sub(MODULE_LIST_WIDTH + 1);
        let (fields, modules) = split_columns(body, left);
        render_fields(canvas, fields, &settings.fields, theme);
        render_modules(canvas, modules, settings, show);
    } else {
        let module_rows = saturate_u16(settings.modules.len() + 1).min(body.height / 2);
        let mut stacked = RowCursor::new(body);
        let field_rows = body.height.saturating_sub(module_rows);
        let fields = stacked.take(field_rows).unwrap_or_default();
        render_fields(canvas, fields, &settings.fields, theme);
        if let Some(modules) = stacked.rest() {
            render_modules(canvas, modules, settings, show);
        }
    }
}

const fn persistence_word(state: PersistenceState) -> &'static str {
    match state {
        PersistenceState::Disabled => "disabled",
        PersistenceState::Healthy => "healthy",
        PersistenceState::Degraded => "degraded",
        PersistenceState::Failed => "failed (writes refused)",
        PersistenceState::ReadOnlyDiagnostic => "read-only diagnostic (newer schema)",
    }
}

/// `config healthy · 12 KiB of 1.0 MiB` plus the optional detail.
fn persistence_text(label: &str, status: &PersistenceStatus) -> String {
    let mut text = format!("{label} {}", persistence_word(status.state));
    if status.bytes_limit > 0 {
        write!(
            text,
            " · {} of {}",
            format_bytes(status.bytes_used),
            format_bytes(status.bytes_limit)
        )
        .unwrap_or_default();
    }
    if status.wal_bytes > 0 {
        write!(text, " · WAL {}", format_bytes(status.wal_bytes)).unwrap_or_default();
    }
    if let Some(detail) = status.detail.as_deref() {
        write!(text, " · {}", clean(detail)).unwrap_or_default();
    }
    text
}

fn status_lines(settings: &SettingsView) -> Vec<String> {
    let mut lines = vec![persistence_text("config", &settings.config_status)];
    lines.push(settings.pending.as_deref().map_or_else(
        || "pending: none".to_owned(),
        |pending| format!("pending: {}", clean(pending)),
    ));
    if let Some(result) = settings.last_result.as_deref() {
        lines.push(format!("last result: {}", clean(result)));
    }
    lines
}

const fn origin_word(origin: ValueOrigin) -> &'static str {
    match origin {
        ValueOrigin::Default => "default",
        ValueOrigin::Saved => "saved",
        ValueOrigin::CliOverride => "CLI override",
    }
}

fn render_fields(
    canvas: &mut Canvas<'_>,
    area: Rect,
    fields: &[SettingField],
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let palette = theme;
    let columns = fit_columns(&FIELD_COLUMNS, area.width);
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        draw_table_header(
            canvas.buffer_mut(),
            header,
            &FIELD_COLUMNS,
            &columns,
            palette.header_style(),
        );
    }
    for field in fields {
        let Some(row) = rows.next_row() else { break };
        let differs = field.saved != field.effective;
        let effective_style = if differs {
            palette.tone_style(crate::format::CellTone::Fallback)
        } else {
            palette.text_style()
        };
        let restart = if field.restart_required {
            "restart required"
        } else {
            "live"
        };
        let cells = [
            TableCell::new(clean(&field.path), palette.text_style()),
            TableCell::new(clean(&field.saved), palette.label_style()),
            TableCell::new(clean(&field.effective), effective_style),
            TableCell::new(origin_word(field.origin), palette.label_style()),
            TableCell::new(restart, palette.label_style()),
            TableCell::new(
                field
                    .overload_note
                    .as_deref()
                    .map_or_else(String::new, clean),
                palette.label_style(),
            ),
        ];
        draw_table_row(canvas.buffer_mut(), row, &columns, &cells, None);
    }
}

fn render_modules(canvas: &mut Canvas<'_>, area: Rect, settings: &SettingsView, show: &Show<'_>) {
    let theme = show.theme;
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        let title = Line::styled("modules", theme.header_style());
        draw_line(canvas.buffer_mut(), header, &title);
    }
    for (index, (module_id, enabled)) in settings.modules.iter().enumerate() {
        let Some(row) = rows.next_row() else { break };
        let is_selected = index == show.ui.setting;
        let marker = if is_selected { "▶" } else { " " };
        let check = if *enabled { "[x]" } else { "[ ]" };
        let state = if *enabled { "enabled" } else { "disabled" };
        let text = format!("{marker} {check} {} · {state}", module_id.as_str());
        let style = if is_selected {
            light_row(canvas, row, "setting", theme);
            theme.chosen_style()
        } else {
            theme.text_style()
        };
        draw_line(canvas.buffer_mut(), row, &Line::styled(text, style));
        canvas.hit(row, Hit::Setting(index));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::commands::ViewKind;

    use super::*;
    use crate::stage::Screen;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, settings_view, view_model};

    #[test]
    fn status_lines_show_pending_and_result() {
        let settings = settings_view();
        let lines = status_lines(&settings);
        assert!(lines[1].starts_with("pending: "));
        assert!(lines.iter().any(|line| line.starts_with("last result:")));
    }

    fn shown(settings: SettingsView, size: (u16, u16)) -> Screen {
        let mut model = view_model(ViewKind::Settings, 1);
        model.modules.settings = Some(Arc::new(settings));
        drawn(&model, &UiState::default(), size, draw)
    }

    fn line_with(screen: &Screen, needle: &str) -> String {
        let row = screen.row_of(needle);
        screen.row(row.unwrap_or_else(|| panic!("{needle} in {}", screen.text())))
    }

    /// The data sources block shows each host's state, last success and
    /// backoff on the projection's clock (D-91).
    #[test]
    fn data_sources_show_host_health_last_success_and_backoff() {
        let wide = shown(settings_view(), (160, 40));
        assert!(wide.contains("data sources"));
        let header = line_with(&wide, "ADAPTER");
        for column in ["STATE", "LAST OK", "BACKOFF", "FAILS", "DETAIL"] {
            assert!(header.contains(column), "{column}: {header}");
        }
        let nvml = line_with(&wide, "nvml");
        assert!(
            nvml.contains("quarantined (requires intervention)"),
            "{nvml}"
        );
        assert!(nvml.contains("never") && nvml.contains("7s"), "{nvml}");
        assert!(nvml.contains("child not reaped"), "{nvml}");
        let procfs = line_with(&wide, "procfs");
        assert!(
            procfs.contains("healthy") && procfs.contains("3s ago"),
            "{procfs}"
        );
        // The fields and the module list still follow the block.
        assert!(wide.contains("SETTING") && wide.contains("modules"));
    }

    /// A narrow terminal keeps each host and its state and gives up the
    /// low-priority columns; nothing panics at the minimum size.
    #[test]
    fn data_sources_fit_a_narrow_terminal() {
        let narrow = shown(settings_view(), (40, 24));
        assert!(narrow.contains("data sources"));
        let header = line_with(&narrow, "ADAPTER");
        assert!(header.contains("STATE"), "{header}");
        assert!(!header.contains("DETAIL"), "{header}");
        assert!(line_with(&narrow, "nvml").contains("quarantined"));
        let tiny = shown(settings_view(), (40, 10));
        assert!(tiny.contains("data sources"));
    }

    #[test]
    fn data_sources_say_when_no_host_reported() {
        let mut settings = settings_view();
        settings.hosts.clear();
        let screen = shown(settings, (120, 30));
        assert!(screen.contains("no adapter hosts reported"));
    }
}

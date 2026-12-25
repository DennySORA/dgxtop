//! The Settings view: every setting with its value, the adapters behind the
//! data and the modules, which `Space` shows or hides.

use dgxtop_core::view::SettingsView;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use super::Show;
use super::figures::NOT_READ;
use super::host_status::{host_status_rows, render_host_status};
use crate::scene::{Canvas, Hit};
use crate::widgets::{RowCursor, draw_empty_panel, draw_panel, light_row, split_columns};

const MODULE_LIST_WIDTH: u16 = 26;

/// The keys acting on the view, at the right of its title (D-70).
const SETTINGS_KEYS: &str = "j/k/↑/↓ select · Space enable / disable";

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(settings) = show.model.modules.settings.as_deref() else {
        draw_empty_panel(canvas, area, "Settings", NOT_READ, theme);
        return;
    };
    let inner = draw_panel(canvas, area, "Settings", &[SETTINGS_KEYS], theme);
    let mut rows = RowCursor::new(inner);
    if let Some(trouble) = &show.model.settings_trouble
        && let Some(row) = rows.next_row()
    {
        canvas.write(row, trouble, theme.text_style());
    }
    // The data sources block takes at most a third of what is left, so the
    // settings keep most of a short terminal.
    let host_rows = host_status_rows(&settings.hosts).min((rows.remaining() / 3).max(3));
    if let Some(hosts) = rows.take(host_rows) {
        let now_boot_ns = show.model.generated_boot_ns;
        render_host_status(canvas, hosts, (&settings.hosts, now_boot_ns), theme);
    }
    let Some(body) = rows.rest() else {
        return;
    };
    let left = body.width.saturating_sub(MODULE_LIST_WIDTH + 1);
    let (values, modules) = split_columns(body, left);
    let mut rows = RowCursor::new(values);
    for (name, value) in show.model.settings.entries() {
        let Some(row) = rows.next_row() else { break };
        let line = Line::from(vec![
            Span::styled(format!("{name:<28}"), theme.label_style()),
            Span::styled(value, theme.text_style()),
        ]);
        canvas.line(row, &line);
    }
    render_modules(canvas, modules, settings, show);
}

fn render_modules(canvas: &mut Canvas<'_>, area: Rect, settings: &SettingsView, show: &Show<'_>) {
    let theme = show.theme;
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        canvas.write(header, "modules", theme.header_style());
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
        canvas.write(row, &text, style);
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
        // The settings and the module list still follow the block.
        assert!(line_with(&wide, "viewer.theme").contains("dark"));
        assert!(wide.contains("[ ] history · disabled"));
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
    #[test]
    fn what_is_wrong_with_the_file_comes_first() {
        let mut model = view_model(ViewKind::Settings, 1);
        model.settings_trouble = Some("settings not saved: disk full".into());
        for size in [(160, 40), (40, 10)] {
            let screen = drawn(&model, &UiState::default(), size, draw);
            assert_eq!(screen.row_of("settings not saved: disk"), Some(1));
        }
    }
}

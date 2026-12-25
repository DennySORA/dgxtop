//! The panels a key folds (D-114): the key each names on its title, and
//! the one row a folded panel keeps, `▸ Disk I/O ───── i unfold`, which a
//! click unfolds too. A key may also fold some of a panel's strips away
//! (D-144): the panel stays and names that key beside its own. A key folds
//! the panel of the place shown (D-148): `t` the whole machine's
//! temperature on the Overview History and the GPU's on the GPU History.

use ratatui::layout::Rect;
use ratatui::text::Span;

use crate::color::Rgb;
use crate::format::clean;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::views::Tab;
use crate::widgets::draw_rule;

/// One foldable panel, or the strips of a panel a key folds away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fold {
    /// Its id in `config::FOLDABLE_PANELS`.
    pub(crate) panel: &'static str,
    pub(crate) key: char,
    /// What the key is named for on the panel's title: `fold` for a
    /// panel, what they show for strips.
    pub(crate) names: &'static str,
    /// Where it stands, and so where its key folds it.
    pub(crate) place: Tab,
}

/// What a key that folds a whole panel is named for.
const FOLDS_PANEL: &str = "fold";
/// The memory panel's stall pressure strips (D-144).
pub(crate) const MEMORY_PRESSURE_STRIPS: &str = "history.memory_pressure";

/// A panel of `place` that `key` folds away.
const fn panel(panel: &'static str, key: char, place: Tab) -> Fold {
    Fold {
        panel,
        key,
        names: FOLDS_PANEL,
        place,
    }
}

/// Every foldable panel, in the order of `config::FOLDABLE_PANELS`.
pub(crate) const FOLDS: [Fold; 13] = [
    panel("disk", 'i', Tab::Overview),
    panel("network", 'n', Tab::Overview),
    panel("history.cpu", 'c', Tab::OverviewHistory),
    panel("history.memory", 'm', Tab::OverviewHistory),
    Fold {
        panel: MEMORY_PRESSURE_STRIPS,
        key: 's',
        names: "pressure",
        place: Tab::OverviewHistory,
    },
    panel("history.host_temperature", 't', Tab::OverviewHistory),
    panel("history.host_power", 'p', Tab::OverviewHistory),
    panel("history.disk", 'i', Tab::OverviewHistory),
    panel("history.network", 'n', Tab::OverviewHistory),
    panel("history.gpu_utilization", 'u', Tab::GpuHistory),
    panel("history.gpu_memory", 'v', Tab::GpuHistory),
    panel("history.gpu_thermal", 't', Tab::GpuHistory),
    panel("history.gpu_power", 'p', Tab::GpuHistory),
];

/// The fold of `panel`.
pub(crate) fn fold_of(panel: &str) -> Option<Fold> {
    FOLDS.iter().copied().find(|fold| fold.panel == panel)
}

/// The panel `key` folds in `place`.
pub(crate) fn fold_at(place: Tab, key: char) -> Option<Fold> {
    FOLDS
        .iter()
        .copied()
        .find(|fold| fold.place == place && fold.key == key)
}

/// `i fold`: the keys a foldable panel names at the right of its title;
/// `s pressure` for strips a key folds away.
pub(crate) fn fold_keys(panel: &str) -> String {
    fold_of(panel).map_or_else(String::new, |fold| format!("{} {}", fold.key, fold.names))
}

/// The one row a folded panel keeps, at the top of `area`; a click on it
/// unfolds the panel.
pub(crate) fn draw_folded(
    canvas: &mut Canvas<'_>,
    area: Rect,
    title: &str,
    panel: &'static str,
    theme: &ThemePalette,
) {
    if area.is_empty() {
        return;
    }
    let row = Rect { height: 1, ..area };
    let style = theme.section_title_style(title);
    let lead = [
        Span::styled("▸ ", theme.muted_style()),
        Span::styled(clean(title), style),
    ];
    let hue = style.fg.map_or_else(Rgb::default, Rgb::from);
    let keys = fold_of(panel).map_or_else(String::new, |fold| format!("{} unfold", fold.key));
    draw_rule(canvas, row, (&lead, hue), &[("", &keys)], theme);
    canvas.hit(row, Hit::Unfold(panel));
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::config::FOLDABLE_PANELS;

    #[test]
    fn every_foldable_panel_has_its_key_and_name_in_order() {
        let panels: Vec<&str> = FOLDS.iter().map(|fold| fold.panel).collect();
        assert_eq!(panels, FOLDABLE_PANELS);
        assert_eq!(fold_keys("history.host_power"), "p fold");
        // A key folds the panel of the place shown (D-148).
        let at = |place, key| fold_at(place, key).map(|fold| fold.panel);
        assert_eq!(
            at(Tab::OverviewHistory, 't'),
            Some("history.host_temperature")
        );
        assert_eq!(at(Tab::GpuHistory, 't'), Some("history.gpu_thermal"));
        assert_eq!(at(Tab::Overview, 'i'), Some("disk"));
        assert_eq!(at(Tab::OverviewHistory, 'i'), Some("history.disk"));
        assert_eq!(at(Tab::GpuHistory, 'c'), None);
        for (index, fold) in FOLDS.iter().enumerate() {
            let twice = FOLDS[..index]
                .iter()
                .any(|other| other.place == fold.place && other.key == fold.key);
            assert!(!twice, "{fold:?} shares its key in its place");
        }
        assert_eq!(fold_keys(MEMORY_PRESSURE_STRIPS), "s pressure");
        assert_eq!(fold_keys("processes"), "");
    }
}

//! A resource's stall pressure (D-135), where the kernel reports any: a host
//! without it gets no pressure at all instead of a row of missing values.

use dgxtop_core::pressure::{PRESSURE_WINDOWS, PressureKind, PressureResource};
use dgxtop_core::view::PressureView;

use super::cells::Cells;

/// The pressure of `resource`, told of `entity`.
pub(crate) fn pressure_view(
    cells: &Cells<'_>,
    resource: PressureResource,
    entity: &str,
) -> Option<PressureView> {
    let metrics: Vec<_> = resource.metrics().collect();
    if !cells.has_any(&metrics, entity) {
        return None;
    }
    let averages = |kind| {
        let metrics = PRESSURE_WINDOWS.map(|window| resource.metric(kind, window));
        let [Some(short), Some(middle), Some(long)] = metrics else {
            return None;
        };
        Some([short, middle, long].map(|metric| cells.cell(metric, entity)))
    };
    Some(PressureView {
        some: averages(PressureKind::Some)?,
        full: averages(PressureKind::Full),
    })
}

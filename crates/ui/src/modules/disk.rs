//! Disk module in the reference layout (D-38): one table of the block
//! devices that hold a filesystem (busiest first, D-124) with the capacity
//! of the filesystem each one holds, then the read and write rates of the
//! busiest whole disk, the one the title names, which counts the rows on
//! it; its own row, where it has one, is highlighted. A device's name
//! follows the name of its filesystem's mount point in brackets (D-130:
//! `[DennySORA_SSD] nvme0n1p3`). Filesystems on no listed device follow as
//! rows of their own. The last row is the host's I/O stall pressure, where
//! the kernel reports it (D-135). The filesystem type, its free
//! space (reserved blocks included, beside what is available to users), the
//! drive's temperature (D-92; blank when the drive reports none) and the
//! device's await time are the first columns a narrow panel gives up.

use dgxtop_core::identity::EntityId;
use dgxtop_core::view::{DiskDeviceView, DiskView, FilesystemView, MetricCell};
use ratatui::layout::Rect;

use super::figures::NOT_READ;
use super::rates::{Rate, RatePanel, reading};
use super::{Show, pressure, rates};
use crate::format::{
    clean, display_width, fitting_text, state_label_for_width, truncate_middle, value_text,
};
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{Column, EMPTY_PANEL_ROWS, TableCell, draw_empty_panel};

/// Text of a cell that does not apply to the row (no filesystem, no device).
const NOT_APPLICABLE: &str = "–";
/// Columns the brackets and the gap around a mount point take.
const MOUNT_MARKS: usize = 3;

const COLUMNS: [Column; 12] = [
    // Room for `[DennySORA_SSD] nvme0n1p3` (D-130): the optional columns
    // give way to it first.
    Column::left("Device", 8, 100).flexible().prefer(26),
    Column::left("Type", 5, 20),
    Column::right("Used", 8, 70),
    Column::right("Free", 8, 25),
    Column::right("Avail", 8, 60),
    Column::right("Use%", 6, 80),
    Column::right("Read", 10, 90),
    Column::right("Write", 10, 90),
    Column::right("Busy", 6, 45),
    Column::right("IOPS", 10, 40),
    Column::right("Await", 8, 35),
    Column::right("Temp", 5, 30),
];
/// The columns whose place is asked for.
const DEVICE: usize = 0;
const READ: usize = 6;
const WRITE: usize = 7;
#[cfg(test)]
const TEMPERATURE: usize = 11;

/// The rows it takes.
pub(crate) fn rows(show: &Show<'_>) -> u16 {
    let disk = show.model.modules.disk.as_deref();
    disk.map_or(EMPTY_PANEL_ROWS, |disk| {
        let stalls = pressure::telling(disk.pressure.as_ref());
        rates::rows(table_rows(disk).len(), stalls.is_some())
    })
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(disk) = show.model.modules.disk.as_deref() else {
        draw_empty_panel(canvas, area, "Disk I/O", NOT_READ, theme);
        return;
    };
    let charted = disk.charted.as_ref();
    let title = charted.map_or_else(
        || "Disk I/O".to_owned(),
        |charted| format!("Disk I/O [{}]", clean(&charted.name)),
    );
    let devices = table_rows(disk);
    let panel = RatePanel {
        id: "disk",
        title,
        columns: &COLUMNS,
        devices: &devices,
        count: devices.len(),
        nothing: "no block devices or filesystems reported",
        rates: charted.map(|charted| {
            [
                Rate {
                    mark: "R",
                    column: READ,
                    color: theme.success,
                    now: &charted.read_bps,
                    points: &disk.read_trend.points,
                },
                Rate {
                    mark: "W",
                    column: WRITE,
                    color: theme.warning,
                    now: &charted.write_bps,
                    points: &disk.write_trend.points,
                },
            ]
        }),
        foot: pressure::telling(disk.pressure.as_ref())
            .map(|pressure| pressure::line(pressure, theme)),
        filler: None,
    };
    panel.draw(canvas, area, show, |row, table| {
        let id = row.device.map(|device| &device.entity_id);
        let is_charted = id.is_some() && id == charted.map(|charted| &charted.entity_id);
        let name_width = usize::from(table.width_of(DEVICE).unwrap_or(0));
        (row_cells(row, name_width, theme).into(), is_charted)
    });
}

/// One table row: a device with the capacity of the filesystem it holds, or
/// a filesystem on no listed device.
#[derive(Debug, Clone, Copy)]
struct DiskRow<'a> {
    device: Option<&'a DiskDeviceView>,
    filesystem: Option<&'a FilesystemView>,
}

impl DiskRow<'_> {
    /// The row's name in `width` columns (D-130): a device's after the name
    /// of its filesystem's mount point, a filesystem on no listed device by
    /// that name alone.
    fn name(&self, width: usize) -> String {
        let mount = self
            .filesystem
            .map(|filesystem| clean(mount_name(&filesystem.mount_point)));
        match (self.device, mount) {
            (Some(device), Some(mount)) => mounted_name(&mount, &clean(&device.name), width),
            (Some(device), None) => clean(&device.name),
            (None, Some(mount)) => format!("[{mount}]"),
            (None, None) => String::new(),
        }
    }
}

/// What tells a mount point apart (D-130): its last component, the name
/// the path ends in (`/mnt/DennySORA_SSD` → `DennySORA_SSD`); `/` itself.
fn mount_name(mount_point: &str) -> &str {
    mount_point
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(mount_point)
}

/// `[DennySORA_SSD] nvme0n1p3` (D-130); a mount's name too long for
/// `width` loses its middle, the device's name staying whole
/// (`[Den…_SSD] nvme0n1p3`).
fn mounted_name(mount: &str, device: &str, width: usize) -> String {
    let room = width.saturating_sub(display_width(device) + MOUNT_MARKS);
    if room == 0 {
        // The column cuts what it cannot hold.
        return format!("[{mount}] {device}");
    }
    format!("[{}] {device}", truncate_middle(mount, room))
}

/// Devices in their order, each with the first filesystem (by mount
/// point) it holds, then the filesystems no listed device holds.
fn table_rows(disk: &DiskView) -> Vec<DiskRow<'_>> {
    let held_by = |device: &EntityId| {
        disk.filesystems
            .iter()
            .find(|filesystem| filesystem.block_device.as_ref() == Some(device))
    };
    let listed = |filesystem: &FilesystemView| {
        filesystem.block_device.as_ref().is_some_and(|device| {
            disk.devices
                .iter()
                .any(|listed| &listed.entity_id == device)
        })
    };
    disk.devices
        .iter()
        .map(|device| DiskRow {
            device: Some(device),
            filesystem: held_by(&device.entity_id),
        })
        .chain(
            disk.filesystems
                .iter()
                .filter(|filesystem| !listed(filesystem))
                .map(|filesystem| DiskRow {
                    device: None,
                    filesystem: Some(filesystem),
                }),
        )
        .collect()
}

fn row_cells(row: &DiskRow<'_>, name_width: usize, theme: &ThemePalette) -> [TableCell; 12] {
    let absent = || TableCell::new(NOT_APPLICABLE, theme.muted_style());
    let capacity = |cell: fn(&FilesystemView) -> &MetricCell, width: usize| {
        row.filesystem
            .map_or_else(absent, |filesystem| reading(cell(filesystem), width, theme))
    };
    let rate = |cell: fn(&DiskDeviceView) -> &MetricCell, width: usize| {
        row.device
            .map_or_else(absent, |device| reading(cell(device), width, theme))
    };
    let fs_type = row
        .filesystem
        .map(|filesystem| clean(&filesystem.fs_type))
        .filter(|fs_type| !fs_type.is_empty())
        .map_or_else(absent, |fs_type| {
            TableCell::new(fs_type, theme.label_style())
        });
    let name_style = if row.device.is_some() {
        theme.text_style()
    } else {
        theme.label_style()
    };
    [
        TableCell::new(row.name(name_width), name_style),
        fs_type,
        capacity(|filesystem| &filesystem.used, 8),
        capacity(|filesystem| &filesystem.free, 8),
        capacity(|filesystem| &filesystem.available, 8),
        row.filesystem.map_or_else(absent, |filesystem| {
            share_cell(&filesystem.use_percent, theme)
        }),
        rate(|device| &device.read_bps, 10),
        rate(|device| &device.write_bps, 10),
        row.device
            .map_or_else(absent, |device| share_cell(&device.busy, theme)),
        row.device.map_or_else(absent, |device| {
            TableCell::new(iops_text(device), theme.text_style())
        }),
        rate(|device| &device.await_ms, 8),
        row.device
            .map_or_else(absent, |device| temperature_cell(device, theme)),
    ]
}

/// How full a filesystem or how busy a device is, in the level color of a
/// gauge that full (D-104, D-125), or the tone that says it was not read as
/// it should be.
fn share_cell(share: &MetricCell, theme: &ThemePalette) -> TableCell {
    TableCell::new(fitting_text(share, 6), theme.percent_style(share))
}

/// The drive's temperature in its level color (D-104), or blank when it
/// reports none: a drive without a sensor is not an error and never
/// reads 0.
fn temperature_cell(device: &DiskDeviceView, theme: &ThemePalette) -> TableCell {
    let cell = &device.temperature;
    if cell.value_f64().is_none() {
        return TableCell::new("", theme.muted_style());
    }
    TableCell::new(value_text(cell), theme.temperature_style(cell))
}

/// `12/340` read/write operations per second, or each side's state label.
fn iops_text(device: &DiskDeviceView) -> String {
    let side = |cell: &MetricCell| {
        cell.value_f64().map_or_else(
            || state_label_for_width(cell.state, 4).to_owned(),
            |value| format!("{value:.0}"),
        )
    };
    format!("{}/{}", side(&device.read_iops), side(&device.write_iops))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::Screen;
    use crate::state::UiState;
    use crate::test_fixtures::{self, disk_view};
    use dgxtop_core::commands::ViewKind;

    /// A name column wide enough for any fixture's name.
    const WIDE: usize = 40;

    fn shown(disk: DiskView, size: (u16, u16)) -> Screen {
        let mut model = test_fixtures::view_model(ViewKind::Overview, 1);
        model.modules.disk = Some(std::sync::Arc::new(disk));
        test_fixtures::drawn(&model, &UiState::default(), size, draw)
    }

    fn header_and_root_row(width: u16) -> (String, String) {
        let screen = shown(disk_view(), (width, 12));
        (screen.row(1), screen.row(2))
    }

    fn own_rows(disk: DiskView) -> u16 {
        let mut model = test_fixtures::view_model(ViewKind::Overview, 1);
        model.modules.disk = Some(std::sync::Arc::new(disk));
        rows(&Show {
            model: &model,
            ui: &UiState::default(),
            theme: ThemePalette::dark(),
        })
    }

    /// A wide panel shows the filesystem type, its free and available
    /// space, how busy the device is, its await time and the drive's
    /// temperature beside the I/O rates.
    #[test]
    fn a_wide_panel_shows_type_free_space_await_and_temperature() {
        let (header, row) = header_and_root_row(130);
        for title in ["Type", "Free", "Avail", "Busy", "Await", "Temp"] {
            assert!(header.contains(title), "{header}");
        }
        for value in ["ext4", "988 GiB", "900 GiB", "0.4 ms", "59°C"] {
            assert!(row.contains(value), "{value} missing in {row}");
        }
    }

    /// A drive's temperature is written in its level color (D-104).
    #[test]
    fn a_drive_temperature_takes_its_level_color() {
        let theme = ThemePalette::dark();
        let disk = disk_view();
        let rows = table_rows(&disk);
        let cell = &row_cells(&rows[0], WIDE, theme)[TEMPERATURE];
        assert_eq!(cell.text, "59°C");
        assert_eq!(cell.style.fg, Some(test_fixtures::temperature_color(59.0)));
    }

    /// The host's I/O stall pressure takes the panel's last row, under the
    /// rate histories (D-135), and gives way first where the panel is
    /// short; a kernel without PSI keeps the panel as it was.
    #[test]
    fn the_io_pressure_takes_the_last_row() {
        let without = own_rows(disk_view());
        let mut disk = disk_view();
        disk.pressure = Some(test_fixtures::pressure_view(
            [0.0, 0.1, 0.4],
            Some([0.0, 0.1, 0.3]),
        ));
        let rows = own_rows(disk.clone());
        assert_eq!(rows, without + 1);
        let screen = shown(disk.clone(), (100, rows));
        let last = screen.row(rows - 2);
        assert!(
            last.contains("pressure some 0.0% 0.1% 0.4% │ full 0.0% 0.1% 0.3%  (10s 1m 5m)"),
            "{last}"
        );
        let write = screen.row(rows - 3);
        assert!(write.contains('W') && write.contains("peak"), "{write}");
        let short = shown(disk, (100, 6));
        assert!(!short.contains("pressure") && short.contains("peak"));
        // While no task waited for I/O the pressure has no row (D-143).
        let mut idle = disk_view();
        idle.pressure = Some(test_fixtures::pressure_view(
            [0.0, 0.0, 0.0],
            Some([0.0, 0.0, 0.0]),
        ));
        assert_eq!(own_rows(idle.clone()), without);
        assert!(!shown(idle, (100, rows)).contains("pressure"));
    }

    /// The used share is written in the level color of a gauge that full
    /// (D-104, D-125); one not read as it should be keeps its tone.
    #[test]
    fn the_use_percentage_takes_its_level_color() {
        let theme = ThemePalette::dark();
        let mut disk = disk_view();
        let cell = &row_cells(&table_rows(&disk)[0], WIDE, theme)[5];
        assert_eq!(cell.text, value_text(&disk.filesystems[0].use_percent));
        assert_eq!(cell.style.fg, Some(theme.level_color(0.451)));
        disk.filesystems[0].use_percent =
            test_fixtures::stale(dgxtop_core::metric::Unit::Percent, 45.1, 9_000);
        let cell = &row_cells(&table_rows(&disk)[0], WIDE, theme)[5];
        assert_eq!(cell.style, theme.tone_style(crate::format::CellTone::Stale));
    }

    /// A drive without a temperature leaves the cell blank, never 0 or a
    /// state word; a row without a device marks it not applicable.
    #[test]
    fn an_unknown_drive_temperature_is_blank() {
        let theme = ThemePalette::dark();
        let mut disk = disk_view();
        disk.devices[0].temperature = MetricCell::missing(
            dgxtop_core::metric::Unit::DegC,
            dgxtop_core::view::CellState::Unavailable,
        );
        let mut network = disk.filesystems[0].clone();
        network.mount_point = "/net".into();
        network.block_device = None;
        disk.filesystems.push(network);
        let rows = table_rows(&disk);
        assert_eq!(row_cells(&rows[0], WIDE, theme)[TEMPERATURE].text, "");
        assert_eq!(
            row_cells(&rows[1], WIDE, theme)[TEMPERATURE].text,
            NOT_APPLICABLE
        );
    }

    /// A narrow panel gives up the type, the free space and the await time
    /// first and keeps the capacity and the rates.
    #[test]
    fn a_narrow_panel_drops_the_detail_columns_first() {
        let (header, row) = header_and_root_row(70);
        for title in ["Used", "Avail", "Use%", "Read", "Write"] {
            assert!(header.contains(title), "{header}");
        }
        for title in ["Type", "Free", "Await", "Temp"] {
            assert!(!header.contains(title), "{title} kept in {header}");
        }
        assert!(!row.contains("ext4"), "{row}");
        let (header, _) = header_and_root_row(36);
        assert!(header.contains("Device"), "{header}");
    }

    /// A row without a filesystem, or a filesystem without a type, shows
    /// the not-applicable mark instead of an empty type.
    #[test]
    fn a_missing_filesystem_type_is_not_left_blank() {
        let theme = ThemePalette::dark();
        let mut disk = disk_view();
        disk.filesystems[0].fs_type = String::new();
        let rows = table_rows(&disk);
        assert_eq!(row_cells(&rows[0], WIDE, theme)[1].text, NOT_APPLICABLE);
    }

    #[test]
    fn devices_carry_the_capacity_of_the_filesystem_they_hold() {
        let mut disk = disk_view();
        let mut boot = disk.filesystems[0].clone();
        boot.mount_point = "/boot".into();
        boot.block_device = Some("disk:nvme0n1p1".into());
        let mut network = disk.filesystems[0].clone();
        network.mount_point = "/net".into();
        network.block_device = None;
        disk.filesystems.extend([boot, network]);
        let rows = table_rows(&disk);
        let names: Vec<String> = rows.iter().map(|row| row.name(WIDE)).collect();
        // nvme0n1 holds "/"; "/boot" names an unlisted device and "/net" none.
        assert_eq!(names, vec!["[/] nvme0n1", "[boot]", "[net]"]);
        assert_eq!(
            rows[0].filesystem.map(|fs| fs.mount_point.as_str()),
            Some("/")
        );
        assert!(rows[1].device.is_none() && rows[2].device.is_none());
    }

    /// The title and the rate rows follow the charted whole disk (D-124),
    /// which need not be a row: the table lists the partition holding the
    /// filesystem, and only the charted device's own row is highlighted.
    #[test]
    fn the_charted_disk_names_the_panel_and_carries_the_rates() {
        let highlight = ratatui::style::Color::from(ThemePalette::dark().raised);
        let listed = disk_view();
        let screen = shown(listed.clone(), (130, 12));
        let row = screen.row_of("ext4").unwrap();
        assert_eq!(screen[(1, row)].bg, highlight, "the charted row");

        let mut partition_only = listed;
        let mut partition = partition_only.devices[0].clone();
        partition.entity_id = "disk:nvme0n1p2".into();
        partition.name = "nvme0n1p2".into();
        partition.read_bps = test_fixtures::ok(1024.0, dgxtop_core::metric::Unit::BytesPerSecond);
        let row_read = value_text(&partition.read_bps);
        partition_only.devices = vec![partition];
        partition_only.filesystems[0].block_device = Some("disk:nvme0n1p2".into());
        let charted_read = value_text(&partition_only.charted.as_ref().unwrap().read_bps);
        let screen = shown(partition_only, (130, 12));
        assert!(screen.contains("Disk I/O [nvme0n1]"));
        let row = screen.row_of("nvme0n1p2").unwrap();
        assert_ne!(screen[(1, row)].bg, highlight, "no row is the charted disk");
        let reads = screen.row(screen.row_of("│R ").unwrap());
        assert!(
            reads.contains(&charted_read) && !reads.contains(&row_read),
            "{reads}"
        );
    }

    /// A device's name follows the name of the mount point it holds, in
    /// brackets (D-130): the path's last component, `/` itself; a name too
    /// long loses its middle, never the device's; a column too narrow for
    /// even that cuts the end.
    #[test]
    fn a_device_is_named_after_the_mount_point_it_holds() {
        for (mount_point, name) in [
            ("/", "/"),
            ("/mnt/DennySORA_SSD", "DennySORA_SSD"),
            ("/boot/efi", "efi"),
            ("/mnt/data/", "data"),
        ] {
            assert_eq!(mount_name(mount_point), name, "{mount_point}");
        }
        assert_eq!(
            mounted_name("DennySORA_SSD", "nvme0n1p3", 40),
            "[DennySORA_SSD] nvme0n1p3"
        );
        let short = mounted_name("DennySORA_SSD", "nvme0n1p3", 20);
        assert_eq!(short, "[Den…_SSD] nvme0n1p3");
        assert_eq!(display_width(&short), 20);
        assert_eq!(mounted_name("data", "nvme0n1p3", 5), "[data] nvme0n1p3");
    }

    #[test]
    fn iops_show_both_directions_or_their_state() {
        let device = disk_view().devices[0].clone();
        // The fixture's write IOPS is still warming up.
        assert_eq!(iops_text(&device), "120/warmup");
    }
}

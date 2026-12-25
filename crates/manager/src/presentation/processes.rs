//! Processes module projection: every process that uses a GPU (D-36), named
//! and colored. The screen filters and sorts them.

use dgxtop_core::canonical::{ProcessRow, ProcessTable};
use dgxtop_core::process_model::ProcessHistoryModel;
use dgxtop_core::text::{MAX_BASENAME_BYTES, sanitize_display};
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{ProcessGpuView, ProcessRowView, ProcessesView};

use super::gpu_directory::GpuDirectory;
use super::labels::note_text;

const MAX_LINKS_PER_ROW: usize = 16;
const UNKNOWN_USER: &str = "unknown";
const UNNAMED_PROCESS: &str = "?";

/// What a row's figures are named and colored by.
pub(crate) struct RowNames<'a> {
    /// Each GPU's label.
    pub(crate) directory: &'a GpuDirectory<'a>,
    /// The tracked processes' colors.
    pub(crate) colors: &'a ProcessHistoryModel,
    /// The login names of the host's users (D-138).
    pub(crate) users: &'a UserNames,
}

pub(crate) fn build_processes_view(table: &ProcessTable, names: &RowNames<'_>) -> ProcessesView {
    let on_a_gpu = table.rows.iter().filter(|row| !row.gpu.is_empty());
    ProcessesView {
        rows: on_a_gpu.map(|row| row_view(row, names)).collect(),
        truncated: table.gpu_rows_incomplete(),
    }
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

/// A process name as the views show it.
pub(crate) fn display_name(name: &str) -> String {
    let name = sanitize_display(name, MAX_BASENAME_BYTES);
    if name.is_empty() {
        UNNAMED_PROCESS.to_owned()
    } else {
        name
    }
}

/// A process's owner as the table writes it (D-138): the login name the
/// host's passwd file gives its uid, else the uid itself; `unknown` while
/// the owner is unread.
fn user_text(uid: Option<u32>, users: &UserNames) -> String {
    let Some(uid) = uid else {
        return UNKNOWN_USER.to_owned();
    };
    users
        .name_of(uid)
        .map_or_else(|| uid.to_string(), str::to_owned)
}

fn row_view(row: &ProcessRow, names: &RowNames<'_>) -> ProcessRowView {
    let (directory, colors) = (names.directory, names.colors);
    ProcessRowView {
        key: row.key.clone(),
        name: display_name(&row.name),
        user: user_text(row.uid, names.users),
        state: row.state.filter(char::is_ascii_graphic),
        cpu_percent: finite(row.cpu_percent),
        rss_bytes: row.rss_bytes,
        missing_reason: row.missing_reason.as_deref().map(note_text),
        gpus: row
            .gpu
            .iter()
            .take(MAX_LINKS_PER_ROW)
            .map(|link| ProcessGpuView {
                gpu_entity_id: link.gpu_entity_id.clone(),
                gpu_label: directory.label_of(&link.gpu_entity_id),
                usage: link.usage,
                utilization_percent: finite(link.utilization_percent),
                encoder_percent: finite(link.encoder_percent),
                decoder_percent: finite(link.decoder_percent),
                memory_bytes: link.memory_bytes,
            })
            .collect(),
        color_slot: colors.slot_of(&row.key),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::index::SnapshotLookup;
    use crate::presentation::testkit::{Fixture, entity_record, gpu_link, process_row};
    use dgxtop_core::identity::EntityId;
    use dgxtop_core::naming::attributes;
    use dgxtop_core::observation::EntityKind;

    const GPU_A: &str = "gpu:GPU-aaaa1111";
    const GPU_B: &str = "gpu:GPU-bbbb2222";

    fn build(fixture: &Fixture) -> ProcessesView {
        let index = SnapshotLookup::new(&fixture.snapshot);
        let directory = GpuDirectory::new(&fixture.catalog, index);
        build_processes_view(
            &fixture.snapshot.process_table,
            &RowNames {
                directory: &directory,
                colors: &fixture.processes,
                users: &fixture.facts.users,
            },
        )
    }

    fn with_gpus() -> Fixture {
        let mut fixture = Fixture::new();
        for (id, index) in [(GPU_A, "0"), (GPU_B, "1")] {
            fixture.add_entity(entity_record(
                id,
                EntityKind::Gpu,
                "NVIDIA H100",
                &[(attributes::NVML_INDEX, index)],
            ));
        }
        fixture
    }

    /// A tracked process's row names its color slot (D-64), so the table
    /// says which process each color of the memory bars is; a process
    /// without known GPU memory has none.
    #[test]
    fn tracked_rows_carry_their_color_slot() {
        let mut fixture = with_gpus();
        let mut train = process_row(1, "train");
        train.gpu = vec![gpu_link(GPU_A, None, Some(8 << 30))];
        let mut idle = process_row(2, "idle");
        idle.gpu = vec![gpu_link(GPU_B, None, None)];
        let key = train.key.clone();
        fixture.set_processes(vec![train, idle]);
        // The color the history's process actor gave `train`.
        fixture.processes.tracked = vec![dgxtop_core::process_model::TrackedProcess {
            slot: 3,
            key,
            pid: 1,
            name: "train".to_owned(),
            current: vec![(EntityId::new(GPU_A).unwrap(), 8 << 30)],
        }];
        let view = build(&fixture);
        let slots: Vec<(&str, Option<u8>)> = view
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.color_slot))
            .collect();
        assert_eq!(slots, vec![("train", Some(3)), ("idle", None)]);
    }

    /// A process's owner is the login name the host's passwd file gives
    /// its uid (D-138); a uid the file does not list keeps its number, and
    /// an owner that was never read stays `unknown`.
    #[test]
    fn owners_are_named_by_the_hosts_passwd_or_keep_their_uid() {
        let mut fixture = with_gpus();
        let on_gpu = |pid: i64, name: &str, uid: Option<u32>| {
            let mut row = process_row(pid, name);
            row.uid = uid;
            row.gpu = vec![gpu_link(GPU_A, None, Some(1 << 30))];
            row
        };
        fixture.set_processes(vec![
            on_gpu(1, "train", Some(1000)),
            on_gpu(2, "serve", Some(4242)),
            on_gpu(3, "probe", None),
        ]);
        let owners = |fixture: &Fixture| -> Vec<(String, String)> {
            let mut owners: Vec<(String, String)> = build(fixture)
                .rows
                .iter()
                .map(|row| (row.name.clone(), row.user.clone()))
                .collect();
            owners.sort();
            owners
        };
        let pair = |name: &str, user: &str| (name.to_owned(), user.to_owned());
        assert_eq!(
            owners(&fixture),
            vec![
                pair("probe", "unknown"),
                pair("serve", "4242"),
                pair("train", "1000")
            ],
            "no passwd file read: every owner keeps its uid"
        );
        fixture.facts.users = UserNames::from_passwd("alice:x:1000:1000::/home/alice:/bin/sh\n");
        assert_eq!(
            owners(&fixture),
            vec![
                pair("probe", "unknown"),
                pair("serve", "4242"),
                pair("train", "alice")
            ]
        );
    }

    /// The collector keeps GPU processes first, so a cut that also kept a
    /// process without a GPU dropped none of the GPU processes this table
    /// lists: the listed rows are complete.
    #[test]
    fn a_cut_of_processes_without_a_gpu_is_not_reported_as_truncated() {
        let mut fixture = with_gpus();
        let mut gpu = process_row(1, "python");
        gpu.gpu = vec![gpu_link(GPU_A, Some(90.0), Some(64 << 30))];
        let cpu_only = process_row(2, "bash");
        fixture.set_processes(vec![gpu, cpu_only]);
        let truncate = |fixture: &mut Fixture, links: bool| {
            fixture.snapshot.process_table = std::sync::Arc::new(ProcessTable {
                truncated: true,
                gpu_links_truncated: links,
                ..(*fixture.snapshot.process_table).clone()
            });
        };
        truncate(&mut fixture, false);
        let view = build(&fixture);
        let names: Vec<&str> = view.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["python"], "only a process on a GPU is listed");
        assert!(!view.truncated);
        // Dropped GPU links still leave the listed rows incomplete.
        truncate(&mut fixture, true);
        assert!(build(&fixture).truncated);
    }

    #[test]
    fn rows_carry_gpu_labels_numeric_users_and_sanitized_names() {
        let mut fixture = with_gpus();
        let mut row = process_row(7, "evil\u{1b}[2Jname");
        row.uid = None;
        row.state = Some('\u{7}');
        row.cpu_percent = Some(f64::NAN);
        row.gpu = vec![
            gpu_link(GPU_B, None, Some(1024)),
            gpu_link("gpu:GPU-ffff0000", Some(1.0), None),
        ];
        row.gpu[1].encoder_percent = Some(f64::INFINITY);
        row.gpu[1].decoder_percent = Some(12.0);
        let mut plain = process_row(8, "");
        plain.state = Some('R');
        plain.gpu = vec![gpu_link(GPU_A, None, None)];
        fixture.set_processes(vec![row, plain]);
        fixture.snapshot.process_table = std::sync::Arc::new(ProcessTable {
            truncated: true,
            ..(*fixture.snapshot.process_table).clone()
        });
        let view = build(&fixture);
        assert!(view.truncated);
        let first = &view.rows[0];
        assert_eq!(first.name, "evilname");
        assert_eq!(first.user, "unknown");
        assert_eq!(first.state, None);
        assert_eq!(first.cpu_percent, None);
        let labels: Vec<&str> = first
            .gpus
            .iter()
            .map(|gpu| gpu.gpu_label.as_str())
            .collect();
        assert_eq!(labels, vec!["GPU 1", "GPU ffff0000"]);
        let video = &first.gpus[1];
        assert_eq!(
            (video.encoder_percent, video.decoder_percent),
            (None, Some(12.0)),
            "what is no number is unread"
        );
        assert_eq!(view.rows[1].name, "?");
        assert_eq!(view.rows[1].user, "1000");
        assert_eq!(view.rows[1].state, Some('R'));
    }
}

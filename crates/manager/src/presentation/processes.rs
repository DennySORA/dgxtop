//! The Processes panel: every process that uses a GPU (D-36), named and
//! colored. The screen filters and sorts them.

use dgxtop_core::process_model::ProcessHistoryModel;
use dgxtop_core::process_table::{ProcessGpuLink, ProcessRow};
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::text::{MAX_BASENAME_BYTES, sanitize_display};
use dgxtop_core::users::UserNames;
use dgxtop_core::view::{ProcessGpuView, ProcessRowView, ProcessesView};

use super::gpus::label_of;

const UNKNOWN_USER: &str = "unknown";
const UNNAMED_PROCESS: &str = "?";

pub(crate) fn processes_view(
    snapshot: &Snapshot,
    history: &ProcessHistoryModel,
    users: &UserNames,
) -> ProcessesView {
    let table = &snapshot.processes;
    let on_a_gpu = table.rows.iter().filter(|row| !row.gpus.is_empty());
    ProcessesView {
        rows: on_a_gpu
            .map(|row| row_view(snapshot, history, users, row))
            .collect(),
        truncated: table.gpu_rows_incomplete(),
    }
}

fn row_view(
    snapshot: &Snapshot,
    history: &ProcessHistoryModel,
    users: &UserNames,
    row: &ProcessRow,
) -> ProcessRowView {
    let gpu_view = |link: &ProcessGpuLink| ProcessGpuView {
        gpu_entity_id: link.gpu.clone(),
        gpu_label: label_of(snapshot, &link.gpu),
        usage: link.usage,
        utilization_percent: link.utilization_percent,
        encoder_percent: link.encoder_percent,
        decoder_percent: link.decoder_percent,
        memory_bytes: link.memory_bytes,
    };
    ProcessRowView {
        key: row.key.clone(),
        name: display_name(&row.name),
        user: user_text(row.uid, users),
        cpu_percent: row.cpu_percent,
        rss_bytes: row.rss_bytes,
        gpus: row.gpus.iter().map(gpu_view).collect(),
        color_slot: history.slot_of(&row.key),
    }
}

/// A process name as every view shows it.
pub(crate) fn display_name(name: &str) -> String {
    let name = sanitize_display(name, MAX_BASENAME_BYTES);
    if name.is_empty() {
        UNNAMED_PROCESS.to_owned()
    } else {
        name
    }
}

/// The owner by the login name the host's passwd file gives, else by the uid
/// (D-138).
fn user_text(uid: Option<u32>, users: &UserNames) -> String {
    let Some(uid) = uid else {
        return UNKNOWN_USER.to_owned();
    };
    users
        .name_of(uid)
        .map_or_else(|| uid.to_string(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{Entity, EntityKind, attributes};
    use dgxtop_core::process_model::TrackedProcess;
    use dgxtop_core::testing::{gpu_process, process_table, snapshot, test_process_key};

    use super::*;

    #[test]
    fn only_processes_on_a_gpu_are_listed_by_name_owner_and_color() {
        let mut snapshot = snapshot();
        let gpu =
            Entity::new("gpu:GPU-1", EntityKind::Gpu, "RTX").with(attributes::NVML_INDEX, "1");
        snapshot.entities.insert(gpu.id.clone(), gpu);
        let held = [("gpu:GPU-1", Some(8)), ("gpu:GPU-gone", None)];
        let mut stranger = gpu_process(12, "\u{1b}[2J", &held[..1]);
        stranger.uid = None;
        let mut unlisted = gpu_process(13, "py", &held[..1]);
        unlisted.uid = Some(4);
        let rows = vec![
            gpu_process(11, "train", &held),
            gpu_process(10, "bash", &[]),
            stranger,
            unlisted,
        ];
        snapshot.processes = process_table(1, rows);
        let history = ProcessHistoryModel {
            tracked: vec![TrackedProcess {
                slot: 3,
                key: test_process_key(11),
                pid: 11,
                name: "train".to_owned(),
                current: Vec::new(),
            }],
            ..ProcessHistoryModel::default()
        };
        let users = UserNames::from_passwd("ada:x:1000:1000::/home/ada:/bin/sh\n");
        let view = processes_view(&snapshot, &history, &users);
        let listed: Vec<_> = view
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.user.as_str(), row.color_slot))
            .collect();
        assert_eq!(
            listed,
            [
                ("train", "ada", Some(3)),
                (UNNAMED_PROCESS, UNKNOWN_USER, None),
                ("py", "4", None),
            ]
        );
        let labels: Vec<&str> = view.rows[0]
            .gpus
            .iter()
            .map(|gpu| gpu.gpu_label.as_str())
            .collect();
        assert_eq!(labels, ["GPU 1", "GPU gone"]);
        assert!(!view.truncated);
    }

    /// The table keeps the processes on a GPU first, so more of them can be
    /// missing only when nothing else is in it.
    #[test]
    fn a_full_table_says_so_when_gpu_processes_may_be_missing() {
        let mut snapshot = snapshot();
        let is_cut = |snapshot: &Snapshot| {
            processes_view(
                snapshot,
                &ProcessHistoryModel::default(),
                &UserNames::default(),
            )
            .truncated
        };
        snapshot.processes = process_table(1, vec![gpu_process(1, "a", &[("gpu:G", None)])]);
        snapshot.processes.truncated = true;
        assert!(is_cut(&snapshot));
        snapshot.processes.rows.push(gpu_process(2, "b", &[]));
        assert!(!is_cut(&snapshot));
    }
}

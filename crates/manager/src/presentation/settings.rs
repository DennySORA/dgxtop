//! What only the Settings view shows: how the reader of each source does.
//! The settings themselves are in every projection.

use dgxtop_core::view::{HostStatus, SettingsView};

use super::labels::{label_text, note_text};

/// Adapters listed at most.
const MAX_HOSTS: usize = 16;

pub(crate) fn build_settings_view(hosts: &[HostStatus]) -> SettingsView {
    SettingsView {
        hosts: hosts.iter().take(MAX_HOSTS).map(bounded_host).collect(),
    }
}

/// A host status whose texts are bounded like every other label.
fn bounded_host(status: &HostStatus) -> HostStatus {
    HostStatus {
        adapter_id: label_text(&status.adapter_id),
        detail: status.detail.as_deref().map(note_text),
        ..status.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presentation::testkit::host_status;
    use dgxtop_core::view::HostState;

    /// Each adapter is listed with its timing facts, bounded in count and
    /// text (D-91).
    #[test]
    fn the_view_lists_bounded_adapters() {
        let mut nvml = host_status("nvml", HostState::CircuitOpen, Some(&"x".repeat(400)));
        nvml.last_success_boot_ns = Some(3_000_000_000);
        nvml.backoff_until_boot_ns = Some(9_000_000_000);
        let view = build_settings_view(&[nvml]);
        let host = &view.hosts[0];
        assert_eq!(host.adapter_id, "nvml");
        assert_eq!(host.state, HostState::CircuitOpen);
        assert_eq!(host.last_success_boot_ns, Some(3_000_000_000));
        assert_eq!(host.backoff_until_boot_ns, Some(9_000_000_000));
        assert!(host.detail.as_ref().unwrap().len() <= 256);

        let many = vec![host_status("acme", HostState::Healthy, None); 40];
        assert_eq!(build_settings_view(&many).hosts.len(), MAX_HOSTS);
    }
}

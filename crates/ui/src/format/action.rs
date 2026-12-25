//! Words of process actions: each action state's honest label ("signal
//! sent" is not "terminated") and the details of a pending confirmation,
//! which the never-clipped banner shows in every view (D-91).

use dgxtop_core::action::ActionState;

/// Human state words. `SignalSent` deliberately says nothing about exit.
#[must_use]
pub const fn action_state_label(state: ActionState) -> &'static str {
    match state {
        ActionState::Requested => "requested",
        ActionState::Prepared => "awaiting confirmation",
        ActionState::Confirming => "confirming",
        ActionState::IntentPending => "recording intent",
        ActionState::IntentCommitted => "intent recorded",
        ActionState::Sending => "sending",
        ActionState::SignalSent => "signal sent (exit not observed)",
        ActionState::ExitObserved => "exit observed",
        ActionState::StillRunning => "still running",
        ActionState::Cancelled => "cancelled",
        ActionState::Expired => "expired",
        ActionState::Rejected => "rejected",
        ActionState::NotSent => "not sent",
        ActionState::Unknown => "unknown outcome",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_sent_is_never_called_terminated() {
        let label = action_state_label(ActionState::SignalSent);
        assert!(label.contains("signal sent"));
        assert!(!label.contains("terminated"));
        assert!(!label.contains("killed"));
        for state in [
            ActionState::Requested,
            ActionState::Sending,
            ActionState::StillRunning,
            ActionState::Unknown,
        ] {
            assert!(!action_state_label(state).contains("terminated"));
        }
    }
}

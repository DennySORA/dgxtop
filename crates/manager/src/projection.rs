//! `PresentationService`: frame intervals and byte accounting of projections
//! (AT13).
//!
//! The view models themselves are built by `crate::presentation`;
//! `crate::pacing` decides *when* the screen gets one (data at most
//! [`MAX_FPS`] times a second, ≤ 2 outside the normal overload state) and
//! this service makes sure every published projection holds a
//! presentation-partition `BytePermit`. A whole
//! [`MAX_PROJECTION_BYTES`] is reserved *before* a model is built
//! (AT21: the peak is admitted before it is allocated) and shrunk to the
//! measured size afterwards. A frame the ledger cannot admit is skipped
//! before building, and a projection larger than the cap is dropped, instead
//! of over-committing. The previous pending projection
//! is released before the reservation so there is never need of room for
//! more than one pending plus the renderer's active frame.

use std::sync::Arc;

use dgxtop_core::budget::{ByteLedger, BytePermit, Partition};
use dgxtop_core::clock::{NANOS_PER_MILLI, NANOS_PER_SECOND};
use dgxtop_core::view::ViewModel;

use crate::session::Session;

/// Frames that new data asks for in a second at most.
pub(crate) const MAX_FPS: u32 = 4;
/// Largest projection.
pub(crate) const MAX_PROJECTION_BYTES: u32 = 1 << 20;

/// Outcome of publishing one projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublishOutcome {
    Published { bytes: u64 },
    TooLarge { bytes: u64 },
    LedgerFull { bytes: u64 },
}

#[derive(Debug)]
pub(crate) struct PresentationService {
    ledger: ByteLedger,
    max_projection_bytes: u64,
    frame_counter: u64,
}

impl PresentationService {
    pub(crate) fn new(ledger: ByteLedger, max_projection_bytes: u32) -> Self {
        Self {
            ledger,
            max_projection_bytes: u64::from(max_projection_bytes),
            frame_counter: 0,
        }
    }

    /// Next global frame revision (monotonic, never reused).
    pub(crate) const fn next_frame_revision(&mut self) -> u64 {
        self.frame_counter = self.frame_counter.saturating_add(1);
        self.frame_counter
    }

    /// Reserves a whole projection's worth of presentation bytes before the
    /// model is built; the pending projection is released first.
    pub(crate) fn reserve_frame(&self, session: &Session) -> Result<BytePermit, PublishOutcome> {
        session.discard_pending_projection();
        self.ledger
            .try_reserve(Partition::Presentation, self.max_projection_bytes)
            .map_err(|_cause| PublishOutcome::LedgerFull {
                bytes: self.max_projection_bytes,
            })
    }

    /// Publishes a model built under `permit`, keeping only its measured size.
    pub(crate) fn publish_reserved(
        &self,
        mut model: ViewModel,
        measured_bytes: usize,
        mut permit: BytePermit,
        session: &Session,
    ) -> PublishOutcome {
        let bytes = u64::try_from(measured_bytes).unwrap_or(u64::MAX);
        if bytes > self.max_projection_bytes {
            return PublishOutcome::TooLarge { bytes };
        }
        permit.shrink_to(bytes);
        model.permit = Some(permit);
        session.publish(Arc::new(model));
        PublishOutcome::Published { bytes }
    }

    /// Reserve, then publish an already built model (tests).
    #[cfg(test)]
    pub(crate) fn publish(&self, model: ViewModel, session: &Session) -> PublishOutcome {
        match self.reserve_frame(session) {
            Ok(permit) => {
                let measured = model.estimated_bytes();
                self.publish_reserved(model, measured, permit, session)
            }
            Err(skipped) => skipped,
        }
    }
}

/// Minimum spacing of frames at `fps` frames per second.
pub(crate) fn frame_interval_ns(fps: u32) -> u64 {
    NANOS_PER_SECOND.div_ceil(u64::from(fps.max(1)))
}

/// Spacing of input-driven projections in the normal state.
const PROJECTION_INTERVAL_NS: u64 = 50 * NANOS_PER_MILLI;

/// Minimum spacing of any two projections, what input waits for. In the
/// normal state a key is answered within 50 ms while data frames follow
/// `fps` (`crate::pacing`); outside it everything follows the
/// reduced frame rate to shed work.
pub(crate) fn projection_interval_ns(normal: bool, fps: u32) -> u64 {
    let frame = frame_interval_ns(fps);
    if normal {
        frame.min(PROJECTION_INTERVAL_NS)
    } else {
        frame
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::ports::SessionPort;

    use super::*;
    use crate::session::SessionHandle;
    use crate::shutdown::ShutdownSignal;
    use crate::test_support::empty_model;

    fn model(frame: u64, padding: usize) -> ViewModel {
        let mut model = empty_model(frame);
        model.header.host_name = "x".repeat(padding);
        model
    }

    fn session() -> (Session, SessionHandle) {
        let (wake, _woken) = crossbeam_channel::bounded(1);
        let (session, handle, _commands) = Session::open(Arc::new(ShutdownSignal::new(wake)));
        (session, handle)
    }

    #[test]
    fn published_projection_holds_its_bytes_until_dropped() {
        let ledger = ByteLedger::for_memory_limit_mib(256);
        let mut service = PresentationService::new(ledger.clone(), 1_048_576);
        let (session, screen) = session();
        let frame = service.next_frame_revision();
        let PublishOutcome::Published { bytes } = service.publish(model(frame, 10), &session)
        else {
            panic!("published expected");
        };
        assert_eq!(ledger.used(Partition::Presentation), bytes);
        // A newer projection replaces the pending one (latest only).
        let newer = service.next_frame_revision();
        service.publish(model(newer, 10), &session);
        assert!(ledger.used(Partition::Presentation) <= bytes + 2);
        let taken = screen.take_projection().unwrap();
        assert_eq!(taken.frame_revision, newer);
        assert!(
            ledger.used(Partition::Presentation) > 0,
            "active frame still accounted"
        );
        drop(taken);
        assert_eq!(ledger.used(Partition::Presentation), 0);
        assert!(newer > frame);
    }

    #[test]
    fn oversized_or_unadmitted_projections_are_skipped() {
        let ledger = ByteLedger::for_memory_limit_mib(256);
        let service = PresentationService::new(ledger.clone(), 65_536);
        let (session, screen) = session();
        assert!(matches!(
            service.publish(model(1, 100_000), &session),
            PublishOutcome::TooLarge { .. }
        ));
        // Fill the presentation partition so the next reservation fails.
        let limit = ledger.limits().limit(Partition::Presentation);
        let _hog = ledger.try_reserve(Partition::Presentation, limit).unwrap();
        assert!(matches!(
            service.publish(model(2, 10), &session),
            PublishOutcome::LedgerFull { .. }
        ));
        assert!(screen.take_projection().is_none());
    }

    #[test]
    fn a_full_projection_budget_is_reserved_before_building_and_shrunk_after() {
        let ledger = ByteLedger::for_memory_limit_mib(256);
        let service = PresentationService::new(ledger.clone(), 65_536);
        let (session, screen) = session();
        let permit = service.reserve_frame(&session).unwrap();
        // AT21: the peak is admitted before the model is allocated.
        assert_eq!(ledger.used(Partition::Presentation), 65_536);
        let built = model(1, 10);
        let measured = built.estimated_bytes();
        assert!(matches!(
            service.publish_reserved(built, measured, permit, &session),
            PublishOutcome::Published { .. }
        ));
        assert_eq!(
            ledger.used(Partition::Presentation),
            u64::try_from(measured).unwrap()
        );
        drop(screen.take_projection());
        assert_eq!(ledger.used(Partition::Presentation), 0);
    }

    #[test]
    fn a_ledger_without_room_for_a_full_projection_skips_the_frame_before_building() {
        let ledger = ByteLedger::for_memory_limit_mib(256);
        let service = PresentationService::new(ledger.clone(), 65_536);
        let (session, _screen) = session();
        let limit = ledger.limits().limit(Partition::Presentation);
        // Leaves less than one full projection of room.
        let _hog = ledger
            .try_reserve(Partition::Presentation, limit - 65_535)
            .unwrap();
        assert!(matches!(
            service.reserve_frame(&session),
            Err(PublishOutcome::LedgerFull { .. })
        ));
        assert_eq!(ledger.used(Partition::Presentation), limit - 65_535);
    }
}

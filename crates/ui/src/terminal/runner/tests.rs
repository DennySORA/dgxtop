//! Runner driven deterministically: fake `SessionPort`, scripted input on a
//! fake clock and a fake `TerminalTransport` that can accept N bytes per call,
//! block, block for a while, or fail.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use dgxtop_core::commands::{
    CommandBody, CommandEnvelope, CommandRejection, CommandResult, ViewKind,
};
use dgxtop_core::identity::SessionId;
use dgxtop_core::metric::CanonicalUnit;
use dgxtop_core::ports::{SessionPort, TerminalTransport, Wake};
use dgxtop_core::view::{CellState, ViewModel};

use super::*;
use crate::controller::ModeKind;
use crate::test_fixtures;

#[derive(Clone, Default)]
struct FakeTime(Arc<Mutex<Duration>>);

impl FakeTime {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap()
    }

    fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

struct FakeClock(FakeTime);

impl LoopClock for FakeClock {
    fn now(&self) -> Duration {
        self.0.now()
    }
}

enum Step {
    Event(Event),
    Wait(Duration),
    /// The Manager woke the loop: the poll ends at once without an event.
    Wake,
    HangUp,
}

#[derive(Clone, Default)]
struct Script(Arc<Mutex<VecDeque<Step>>>);

impl Script {
    fn push(&self, step: Step) {
        self.0.lock().unwrap().push_back(step);
    }

    fn key(&self, character: char) {
        let modifiers = if character.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        self.push(Step::Event(Event::Key(KeyEvent::new(
            KeyCode::Char(character),
            modifiers,
        ))));
    }
}

/// Polls consume fake time: a wait step or an empty script advances the
/// clock by the poll timeout, exactly like a real blocking poll would.
struct ScriptedInput {
    time: FakeTime,
    script: Script,
    polls: Arc<Mutex<Vec<(Duration, bool)>>>,
}

impl InputSource for ScriptedInput {
    fn poll_event(&mut self, timeout: Duration) -> Result<Option<Event>, TuiError> {
        let mut script = self.script.0.lock().unwrap();
        let event = match script.front_mut() {
            // A hung-up terminal stays hung up.
            Some(Step::HangUp) => return Err(TuiError::InputClosed),
            Some(Step::Event(_) | Step::Wake) => match script.pop_front() {
                Some(Step::Event(event)) => Some(event),
                _ => None,
            },
            Some(Step::Wait(remaining)) => {
                let spent = (*remaining).min(timeout);
                self.time.advance(spent);
                *remaining -= spent;
                if remaining.is_zero() {
                    script.pop_front();
                    drop(script);
                }
                None
            }
            None => {
                self.time.advance(timeout);
                None
            }
        };
        self.polls.lock().unwrap().push((timeout, event.is_some()));
        Ok(event)
    }
}

#[derive(Clone, Copy)]
enum Mode {
    AcceptAll,
    PerCall(usize),
    Blocked,
    Fail(io::ErrorKind),
}

struct TransportState {
    accepted: Vec<u8>,
    mode: Mode,
    restored: usize,
}

struct FakeTransport {
    state: Arc<Mutex<TransportState>>,
    time: FakeTime,
}

impl TerminalTransport for FakeTransport {
    fn write_nonblocking(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.state.lock().unwrap();
        let accepted = match state.mode {
            Mode::AcceptAll => bytes.len(),
            Mode::PerCall(limit) => limit.min(bytes.len()),
            Mode::Blocked => 0,
            Mode::Fail(kind) => return Err(io::Error::from(kind)),
        };
        state.accepted.extend_from_slice(&bytes[..accepted]);
        drop(state);
        Ok(accepted)
    }

    fn wait_writable(&mut self, timeout: Duration) -> io::Result<bool> {
        self.time.advance(timeout);
        Ok(!matches!(self.state.lock().unwrap().mode, Mode::Blocked))
    }

    fn restore(&mut self) -> io::Result<()> {
        self.state.lock().unwrap().restored += 1;
        Ok(())
    }
}

#[derive(Default)]
struct SessionState {
    submitted: Vec<CommandEnvelope>,
    slot: Option<Arc<ViewModel>>,
    results: VecDeque<CommandResult>,
    shutdown_reasons: Vec<String>,
    manager_shutdown: bool,
    viewports: Vec<(u16, u16)>,
    takes: usize,
}

struct FakeSession {
    id: SessionId,
    state: Arc<Mutex<SessionState>>,
}

impl SessionPort for FakeSession {
    fn session_id(&self) -> &SessionId {
        &self.id
    }

    fn wake_with(&self, _wake: Arc<dyn Wake>) {}

    fn submit(&self, command: CommandEnvelope) -> Result<(), CommandRejection> {
        self.state.lock().unwrap().submitted.push(command);
        Ok(())
    }

    fn take_projection(&self) -> Option<Arc<ViewModel>> {
        let mut state = self.state.lock().unwrap();
        let projection = state.slot.take();
        if projection.is_some() {
            state.takes += 1;
        }
        projection
    }

    fn drain_results(&self, max: usize) -> Vec<CommandResult> {
        let mut state = self.state.lock().unwrap();
        let count = max.min(state.results.len());
        state.results.drain(..count).collect()
    }

    fn request_shutdown(&self, reason: &str) {
        self.state
            .lock()
            .unwrap()
            .shutdown_reasons
            .push(reason.to_owned());
    }

    fn shutdown_requested(&self) -> bool {
        self.state.lock().unwrap().manager_shutdown
    }

    fn set_viewport(&self, columns: u16, rows: u16) {
        self.state.lock().unwrap().viewports.push((columns, rows));
    }
}

struct Rig {
    time: FakeTime,
    script: Script,
    polls: Arc<Mutex<Vec<(Duration, bool)>>>,
    session: Arc<Mutex<SessionState>>,
    transport: Arc<Mutex<TransportState>>,
    tui: TuiLoop,
}

impl Rig {
    fn new(mode: Mode, viewport: (u16, u16)) -> Self {
        let time = FakeTime::default();
        let script = Script::default();
        let polls = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(Mutex::new(SessionState::default()));
        let transport = Arc::new(Mutex::new(TransportState {
            accepted: Vec::new(),
            mode,
            restored: 0,
        }));
        let tui = TuiLoop::new(
            Box::new(FakeSession {
                id: SessionId::new("tui").unwrap(),
                state: Arc::clone(&session),
            }),
            Box::new(FakeTransport {
                state: Arc::clone(&transport),
                time: time.clone(),
            }),
            Box::new(ScriptedInput {
                time: time.clone(),
                script: script.clone(),
                polls: Arc::clone(&polls),
            }),
            Box::new(FakeClock(time.clone())),
            Pace::LOCAL,
            viewport,
        );
        Self {
            time,
            script,
            polls,
            session,
            transport,
            tui,
        }
    }

    fn publish(&self, model: ViewModel) {
        self.session.lock().unwrap().slot = Some(Arc::new(model));
        self.script.push(Step::Wake);
    }

    fn publish_revision(&self, view: ViewKind, revision: u64) {
        self.publish(test_fixtures::view_model(view, revision));
    }

    /// Steps until `done` holds (or the bound is hit); returns an exit reason if one occurred.
    fn steps_until(
        &mut self,
        bound: usize,
        mut done: impl FnMut(&Self) -> bool,
    ) -> Option<TuiExitReason> {
        for _ in 0..bound {
            if done(self) {
                return None;
            }
            if let Some(reason) = self.tui.step().unwrap() {
                return Some(reason);
            }
        }
        None
    }

    /// Steps for `span` of the fake time.
    fn run_for(&mut self, span: Duration) {
        let end = self.time.now() + span;
        let exit = self.steps_until(100_000, |rig| rig.time.now() >= end);
        assert_eq!(exit, None);
        assert!(self.time.now() >= end, "the loop spins");
    }

    /// The frames the terminal took, each a synchronized update.
    fn frames(&self) -> usize {
        frames(&self.accepted()).len()
    }

    fn accepted(&self) -> Vec<u8> {
        self.transport.lock().unwrap().accepted.clone()
    }

    fn submitted_bodies(&self) -> Vec<CommandBody> {
        self.session
            .lock()
            .unwrap()
            .submitted
            .iter()
            .map(|envelope| envelope.body.clone())
            .collect()
    }
}

const BEGIN: &str = "\u{1b}[?2026h";
const END: &str = "\u{1b}[?2026l";

/// What stands in `sent` between the marks of each synchronized update.
fn frames(sent: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(sent)
        .split(BEGIN)
        .skip(1)
        .map(str::to_owned)
        .collect()
}

/// The first view opens with its readings, not over blanks that are still
/// to come; readings that stay out do not keep it closed for long.
#[test]
fn the_first_view_opens_on_its_readings() {
    let unread = || {
        let mut model = test_fixtures::view_model(ViewKind::Overview, 1);
        let cpu = Arc::make_mut(model.modules.cpu.as_mut().unwrap());
        cpu.total = test_fixtures::missing(CanonicalUnit::Percent, CellState::Warmup);
        model
    };
    let opened = |rig: &Rig| rig.tui.drawn.is_some_and(|drawn| drawn.revision.is_some());

    let mut rig = Rig::new(Mode::AcceptAll, (160, 50));
    rig.publish(unread());
    rig.run_for(Duration::from_millis(300));
    assert!(!opened(&rig));
    rig.publish_revision(ViewKind::Overview, 2);
    rig.run_for(Duration::from_millis(300));
    assert!(opened(&rig));

    let mut late = Rig::new(Mode::AcceptAll, (160, 50));
    late.publish(unread());
    late.run_for(OPENING / 2);
    assert!(!opened(&late));
    late.run_for(OPENING);
    assert!(opened(&late));
}

/// New readings are on their way to the terminal at once and glide to their
/// place; then only the slow light moves.
#[test]
fn new_readings_are_drawn_at_once() {
    let mut rig = Rig::new(Mode::AcceptAll, (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.steps_until(5, |rig| rig.frames() == 1);
    assert_eq!(rig.frames(), 1);
    rig.run_for(Duration::from_secs(1));
    let before = rig.frames();
    let published = rig.time.now();
    rig.publish_revision(ViewKind::Overview, 2);
    rig.steps_until(5, |rig| rig.frames() > before);
    assert!(rig.frames() > before);
    assert!(rig.time.now().saturating_sub(published) <= Duration::from_millis(17));
}

/// Nobody watches once no key came for a while: the light stands still, and
/// the loop only wakes for the age of its readings.
#[test]
fn an_idle_loop_rests() {
    let mut rig = Rig::new(Mode::AcceptAll, (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.run_for(ATTENTION);
    let wakes = |rig: &mut Rig| {
        rig.polls.lock().unwrap().clear();
        rig.run_for(Duration::from_secs(10));
        rig.polls.lock().unwrap().len()
    };
    let resting = wakes(&mut rig);
    assert!(resting <= 20, "{resting} wakes in 10 s");
    // A key wakes the light again, and losing the focus stops it.
    rig.script.key('j');
    let watched = wakes(&mut rig);
    assert!((60..=200).contains(&watched), "{watched} wakes in 10 s");
    rig.script.push(Step::Event(Event::FocusLost));
    rig.run_for(Duration::from_secs(1));
    let away = wakes(&mut rig);
    assert!(away <= 20, "{away} wakes in 10 s");
}

#[test]
fn q_requests_shutdown_and_restores_the_terminal() {
    let mut rig = Rig::new(Mode::AcceptAll, (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.script.push(Step::Wait(Duration::from_millis(100)));
    rig.script.key('q');
    let exit = rig.tui.run().unwrap();
    assert_eq!(exit.reason, TuiExitReason::UserQuit);
    assert!(exit.restored);
    assert_eq!(rig.session.lock().unwrap().shutdown_reasons, ["user"]);
    assert!(rig.transport.lock().unwrap().restored >= 1);
    let accepted = rig.accepted();
    assert!(accepted.starts_with(&setup::enter_sequence()));
    assert!(accepted.ends_with(&setup::restore_sequence()));
}

#[test]
fn manager_shutdown_ends_the_loop() {
    let mut rig = Rig::new(Mode::AcceptAll, (100, 30));
    rig.session.lock().unwrap().manager_shutdown = true;
    let exit = rig.tui.run().unwrap();
    assert_eq!(exit.reason, TuiExitReason::ManagerShutdown);
    assert_eq!(rig.session.lock().unwrap().shutdown_reasons.len(), 0);
}

#[test]
fn terminal_hang_up_stops_rendering_and_requests_shutdown() {
    let mut rig = Rig::new(Mode::AcceptAll, (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.script.push(Step::Wait(Duration::from_millis(100)));
    rig.script.push(Step::HangUp);
    let exit = rig.tui.run().unwrap();
    assert_eq!(exit.reason, TuiExitReason::InputClosed);
    assert!(!exit.restored);
    let reasons = rig.session.lock().unwrap().shutdown_reasons.clone();
    assert_eq!(reasons, ["terminal hung up"]);
    // Descriptor flags are restored; no restore bytes go to a dead terminal.
    assert!(rig.transport.lock().unwrap().restored >= 1);
    assert!(!rig.accepted().ends_with(&setup::restore_sequence()));
}

#[test]
fn output_errors_stop_rendering_and_request_shutdown() {
    let mut rig = Rig::new(Mode::Fail(io::ErrorKind::BrokenPipe), (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    let exit = rig.tui.run().unwrap();
    assert!(matches!(exit.reason, TuiExitReason::OutputClosed(_)));
    assert!(!exit.restored);
    let reasons = rig.session.lock().unwrap().shutdown_reasons.clone();
    assert_eq!(reasons, ["terminal output closed"]);
}

/// A terminal that takes seven bytes at a time still gets whole frames, one
/// after the other.
#[test]
fn frames_never_mix_under_partial_writes() {
    let mut rig = Rig::new(Mode::PerCall(7), (100, 30));
    for revision in 1..=4 {
        rig.publish_revision(ViewKind::Overview, revision);
        rig.run_for(Duration::from_millis(400));
    }
    rig.steps_until(1_000, |rig| !rig.tui.output.is_pending());
    let accepted = rig.accepted();
    let frames = frames(&accepted);
    assert!(frames.len() > 4, "{}", frames.len());
    for frame in &frames {
        assert!(frame.ends_with(END), "{frame:?}");
        assert_eq!(frame.matches(END).count(), 1);
    }
}

#[test]
fn input_and_q_still_work_while_output_is_blocked_for_30_seconds() {
    let mut rig = Rig::new(Mode::Blocked, (100, 30));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.steps_until(10, |rig| rig.tui.output.is_pending());
    assert!(rig.tui.output.is_pending(), "the first frame is stuck");
    rig.script.push(Step::Wait(Duration::from_secs(30)));
    rig.script.key('j');
    rig.script.key('q');
    let mut published_newer = false;
    let exit = rig.steps_until(10_000, |rig| {
        if !published_newer && rig.time.now() > Duration::from_secs(15) {
            let newer = test_fixtures::view_model(ViewKind::Overview, 2);
            rig.session.lock().unwrap().slot = Some(Arc::new(newer));
            published_newer = true;
        }
        false
    });
    assert_eq!(exit, Some(TuiExitReason::UserQuit));
    assert!(rig.time.now() >= Duration::from_secs(30));
    let session = rig.session.lock().unwrap();
    assert_eq!(session.takes, 1, "nothing is drawn that cannot be shown");
    assert!(session.slot.is_some());
    let moved = |body: &CommandBody| matches!(body, CommandBody::UpdateViewSession { .. });
    assert!(
        session
            .submitted
            .iter()
            .any(|envelope| moved(&envelope.body)),
        "keys were turned into commands while blocked"
    );
    drop(session);
    let quit_at = rig.time.now();
    let exit = rig.tui.finish(TuiExitReason::UserQuit);
    assert!(
        !exit.restored,
        "a terminal that reads nothing shows nothing"
    );
    assert!(rig.time.now().saturating_sub(quit_at) <= EXIT_WAIT + Duration::from_millis(20));
}

#[test]
fn confirmation_tokens_come_from_drained_results() {
    let mut rig = Rig::new(Mode::AcceptAll, (160, 50));
    rig.publish_revision(ViewKind::Overview, 1);
    rig.steps_until(20, |rig| rig.frames() == 1);
    rig.script.key('K');
    rig.steps_until(20, |rig| !rig.submitted_bodies().is_empty());
    let prepare = rig.session.lock().unwrap().submitted.pop().unwrap();
    assert!(matches!(prepare.body, CommandBody::PrepareSignal { .. }));
    let mut result = CommandResult::completed(prepare.request_id, "prepared");
    result.confirmation_token = Some(test_fixtures::token());
    rig.session.lock().unwrap().results.push_back(result);
    rig.steps_until(20, |rig| rig.tui.controller.mode() == ModeKind::Confirm);
    assert_eq!(rig.tui.controller.mode(), ModeKind::Confirm);
    rig.script.key('y');
    rig.steps_until(20, |rig| !rig.submitted_bodies().is_empty());
    let bodies = rig.submitted_bodies();
    assert!(
        matches!(&bodies[0], CommandBody::ConfirmSignal { confirmation_token } if *confirmation_token == test_fixtures::token())
    );
}

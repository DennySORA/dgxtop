//! The controller at a desk: a screen drawn from the readings and the state
//! as the program draws it, keys pressed and words clicked on it, and the
//! commands that leave.

use std::cell::RefCell;
use std::sync::Arc;

use dgxtop_core::action::Stopping;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::config::{Motion, OverviewPanel, Theme};
use dgxtop_core::process_history::EndCause;
use dgxtop_core::view::{Alert, FinishedRun};
use ratatui::layout::Rect;

use super::*;
use crate::scene::Hit;
use crate::stage::{Screen, at_rest};
use crate::state::Message;
use crate::test_fixtures::{self, finished_run, process_key, processes_view};
use crate::viewer;

mod system;

/// A controller and the screen in front of it. A Manager that answers at
/// once has the readings of the view asked for ready with the next key.
struct Desk {
    controller: Controller,
    model: ViewModel,
    size: (u16, u16),
    now: Duration,
    sent: RefCell<Vec<Command>>,
    /// The Manager takes no command.
    busy: bool,
    /// The Manager takes commands and does not come to answer.
    slow: bool,
}

impl Desk {
    fn new() -> Self {
        Self {
            controller: Controller::default(),
            model: test_fixtures::view_model(ViewKind::Overview, 1),
            size: (150, 44),
            now: Duration::ZERO,
            sent: RefCell::default(),
            busy: false,
            slow: false,
        }
    }

    /// With `tab` shown.
    fn on(tab: Tab) -> Self {
        let mut desk = Self::new();
        desk.event(&Event::Key(tab.key().into()));
        desk.sent.take();
        desk
    }

    fn ui(&self) -> &UiState {
        &self.controller.ui
    }

    fn screen(&self) -> Screen {
        let input = viewer::Input {
            model: Some(&self.model),
            ui: self.ui(),
            age_ms: 0,
        };
        at_rest(Rect::new(0, 0, self.size.0, self.size.1), |canvas| {
            viewer::draw(canvas, &input);
        })
    }

    fn event(&mut self, event: &Event) -> Option<KeyCode> {
        let screen = self.screen();
        let send = |command| {
            if !self.busy {
                self.sent.borrow_mut().push(command);
            }
            !self.busy
        };
        let seen = Seen {
            model: Some(&self.model),
            scene: &screen.scene,
            now: self.now,
            send: &send,
        };
        let key = self.controller.handle(event, &seen);
        self.settle();
        key
    }

    /// Asks the Manager for what is shown, and takes its answer: readings
    /// made with the settings it was sent.
    fn settle(&mut self) {
        let send = |command| {
            if !self.busy {
                self.sent.borrow_mut().push(command);
            }
            !self.busy
        };
        self.controller.ask(&send);
        let asked = self
            .sent
            .borrow()
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::Show(session) => Some(session.clone()),
                _ => None,
            });
        if self.slow {
            return;
        }
        for command in self.sent.borrow().iter() {
            if let Command::Set(setting) = command {
                self.model.settings.set(setting);
            }
        }
        if let Some(session) = asked {
            self.model.session = session;
        }
        self.controller.on_model(&self.model, self.now);
    }

    /// New readings come.
    fn read(&mut self) {
        self.controller.on_model(&self.model, self.now);
        self.settle();
    }

    /// Nothing happens for `seconds`.
    fn wait(&mut self, seconds: u64) {
        self.now += Duration::from_secs(seconds);
        self.controller.tick(self.now);
    }

    /// New readings say that the runs `pids` finished.
    fn finish(&mut self, pids: impl IntoIterator<Item = i64>) {
        self.model
            .finished
            .extend(pids.into_iter().map(finished_run));
        self.read();
    }

    /// Presses the keys named, with a blank between two.
    fn keys(&mut self, names: &str) {
        for name in names.split(' ') {
            self.event(&Event::Key(key(name)));
        }
    }

    /// Clicks on the first cell of `words`.
    fn click(&mut self, words: &str) {
        let screen = self.screen();
        let place = screen.place_of(words);
        let place = place.unwrap_or_else(|| panic!("no {words}: {}", screen.text()));
        self.mouse(MouseEventKind::Down(MouseButton::Left), place);
    }

    fn click_on(&mut self, hit: &Hit) {
        let area = self.screen().area_of(hit);
        let area = area.unwrap_or_else(|| panic!("nowhere {hit:?}"));
        self.mouse(MouseEventKind::Down(MouseButton::Left), (area.x, area.y));
    }

    fn mouse(&mut self, kind: MouseEventKind, (column, row): (u16, u16)) {
        self.event(&Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    /// The commands sent since the last look, without the views asked for.
    fn commands(&self) -> Vec<Command> {
        let mut sent = self.sent.take();
        sent.retain(|command| !matches!(command, Command::Show(_)));
        sent
    }

    /// What the line for messages says of what was just done.
    fn answer(&self) -> Option<&str> {
        match self.ui().messages.now(&self.model.alerts)? {
            (Message::Answer(answer), _) => Some(&answer.text),
            _ => None,
        }
    }

    fn selected(&self) -> Option<i32> {
        let selected = self.ui().processes.selected.as_ref();
        selected.map(|key| key.pid.get())
    }

    /// The pid of the run the line for messages is about.
    fn told(&self) -> Option<i32> {
        let (message, _) = self.ui().messages.now(&self.model.alerts)?;
        message.run().map(|run| run.pid.get())
    }

    /// The tab shown.
    fn tab(&self) -> Tab {
        self.ui().shown.tab
    }

    /// The pid of the run that is open.
    fn opened(&self) -> Option<i32> {
        self.ui().history.opened_from.and_then(|_| self.run())
    }

    /// The pid of the run under the cursor.
    fn run(&self) -> Option<i32> {
        self.ui().history.run.as_ref().map(|key| key.pid.get())
    }

    fn processes(&mut self) -> &mut ProcessesView {
        Arc::make_mut(self.model.modules.processes.as_mut().unwrap())
    }

    fn runs(&mut self) -> &mut ProcessHistoryView {
        Arc::make_mut(self.model.modules.process_history.as_mut().unwrap())
    }

    /// Fills the run list with `count` ended runs, pid 1000 the first.
    fn many_runs(&mut self, count: usize) {
        let view = self.runs();
        let ended = view.runs[0].clone();
        view.runs = (0..count)
            .map(|index| dgxtop_core::view::RunRowView {
                key: process_key(1000 + i64::try_from(index).unwrap(), 9),
                ..ended.clone()
            })
            .collect();
        self.read();
    }
}

/// The key a test names: `^C`, `Esc`, `F9`, `g`.
fn key(name: &str) -> KeyEvent {
    let letter = |name: &str| KeyCode::Char(name.chars().next().unwrap());
    match name {
        "Enter" => KeyCode::Enter.into(),
        "Esc" => KeyCode::Esc.into(),
        "Tab" => KeyCode::Tab.into(),
        "BackTab" => KeyCode::BackTab.into(),
        "Space" => KeyCode::Char(' ').into(),
        "Up" => KeyCode::Up.into(),
        "Down" => KeyCode::Down.into(),
        "Left" => KeyCode::Left.into(),
        "Right" => KeyCode::Right.into(),
        "S-Left" => KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT),
        "S-Right" => KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT),
        "PgUp" => KeyCode::PageUp.into(),
        "PgDn" => KeyCode::PageDown.into(),
        "Home" => KeyCode::Home.into(),
        "End" => KeyCode::End.into(),
        "Back" => KeyCode::Backspace.into(),
        "Del" => KeyCode::Delete.into(),
        "F2" => KeyCode::F(2).into(),
        "F9" => KeyCode::F(9).into(),
        _ => name.strip_prefix('^').map_or_else(
            || letter(name).into(),
            |name| KeyEvent::new(letter(&name.to_lowercase()), KeyModifiers::CONTROL),
        ),
    }
}

const NOTHING_SELECTED: &str = "no visible selected process: select one in the process table first";

/// Every key that a screen names does something there, and so does a click
/// on its name.
#[test]
fn every_key_a_screen_names_does_something() {
    type Prepare = fn(&mut Desk);
    let screens: [(Tab, Prepare); 21] = [
        (Tab::Overview, |desk| desk.keys("j")),
        (Tab::Overview, |desk| desk.keys("j z")),
        (Tab::Overview, |desk| desk.keys("i n")),
        (Tab::Overview, |desk| desk.keys("j K")),
        (Tab::Overview, |desk| desk.keys("0")),
        (Tab::Overview, |desk| {
            desk.read();
            desk.finish([7]);
        }),
        (Tab::Gpu, |desk| desk.size = (100, 30)),
        (Tab::OverviewHistory, |desk| desk.size = (150, 24)),
        (Tab::GpuHistory, |desk| desk.size = (150, 24)),
        (Tab::ProcessHistory, |_| {}),
        (Tab::ProcessHistory, |desk| {
            desk.size = (150, 30);
            desk.keys("Enter");
        }),
        (Tab::ProcessHistory, |desk| desk.keys("Space d")),
        (Tab::System, |desk| system::prepare(desk, "Z [")),
        (Tab::System, |desk| system::prepare(desk, "l [")),
        (Tab::System, |desk| system::prepare(desk, "l [ Enter")),
        (Tab::System, |desk| system::prepare(desk, "p")),
        (Tab::System, |desk| system::prepare(desk, "p Z [")),
        (Tab::System, |desk| system::prepare(desk, "p p ,")),
        (Tab::System, |desk| system::prepare(desk, "t z z z ,")),
        (Tab::System, |desk| system::prepare(desk, "t Enter")),
        // A setting with values on both sides of the one it has.
        (Tab::Settings, |desk| desk.keys("j j")),
    ];
    // At an end already, or without anything to go to from there.
    let idle = ["Up", "PageUp", "Char('k')", "Char('g')", "Home"];
    for (index, (tab, prepare)) in screens.into_iter().enumerate() {
        let desk = || {
            let mut desk = Desk::on(tab);
            prepare(&mut desk);
            desk
        };
        let screen = desk().screen();
        let mut named = 0;
        for (area, hit) in &screen.scene.hits {
            let Hit::Key(key) = hit else { continue };
            named += 1;
            let mut desk = desk();
            desk.mouse(MouseEventKind::Down(MouseButton::Left), (area.x, area.y));
            let text = screen.text();
            let changed = desk.ui().session() != Desk::on(tab).ui().session()
                || desk.screen().text() != text
                || !desk.commands().is_empty()
                || desk.controller.quit_requested()
                || desk.controller.clipboard.is_some();
            let name = format!("{key:?}");
            assert!(
                changed || idle.contains(&name.as_str()),
                "{name} changes nothing on screen {index} ({tab:?}):\n{text}"
            );
        }
        assert!(named >= 2, "screen {index} names {named} keys");
    }
}

#[test]
fn q_and_ctrl_c_quit_and_typed_letters_are_text() {
    for keys in ["q", "^C", "/ ^C", "j K q"] {
        let mut desk = Desk::new();
        desk.keys(keys);
        assert!(desk.controller.quit_requested(), "{keys}");
    }
    let mut desk = Desk::new();
    desk.keys("/ K q ^A");
    assert_eq!(desk.ui().processes.filter.halves(), ("", "Kq"));
    assert!(!desk.controller.quit_requested());
    assert_eq!(desk.commands(), []);
}

/// The digits, the arrows of `Tab` and a click on a title show the views,
/// the last beside the first.
#[test]
fn digits_tab_and_clicks_switch_the_views() {
    let mut desk = Desk::new();
    for (key, tab) in [
        ("2", Tab::Gpu),
        ("Tab", Tab::OverviewHistory),
        ("BackTab", Tab::Gpu),
        ("5", Tab::System),
        ("6", Tab::ProcessHistory),
        ("7", Tab::Settings),
        ("Tab", Tab::Overview),
        ("BackTab", Tab::Settings),
        ("1", Tab::Overview),
        ("F2", Tab::Settings),
    ] {
        desk.keys(key);
        assert_eq!(desk.tab(), tab, "{key}");
    }
    desk.click("GPU History");
    assert_eq!(desk.tab(), Tab::GpuHistory);
    desk.click("Process History");
    assert_eq!(desk.tab(), Tab::ProcessHistory);
}

/// What the Manager could not take is asked for again, and the view shows
/// once its readings are there.
#[test]
fn a_view_is_asked_for_until_the_manager_takes_it() {
    let mut desk = Desk::new();
    desk.busy = true;
    desk.keys("2");
    assert!(desk.sent.borrow().is_empty());
    assert!(
        desk.screen().contains("GPU Processes"),
        "the old view stays"
    );
    desk.busy = false;
    desk.settle();
    let sent = desk.sent.take();
    assert!(matches!(&sent[..], [Command::Show(session)] if session.view == ViewKind::GpuDetail));
    assert!(desk.screen().contains("switch GPU"));
    desk.settle();
    assert!(desk.sent.take().is_empty(), "asked once");
}

/// A process is selected by what it is: it stays selected when the list
/// is sorted anew, and one that ended leaves the next key at the top.
#[test]
fn a_process_is_selected_by_its_identity() {
    let mut desk = Desk::new();
    desk.keys("j");
    assert_eq!(desk.selected(), Some(4242), "the first with no selection");
    desk.keys("j");
    assert_eq!(desk.selected(), Some(4243));
    desk.processes().rows[1].gpus[0].memory_bytes = Some(u64::MAX / 2);
    desk.keys("k");
    assert_eq!(desk.selected(), Some(4243), "it leads the list now");
    desk.keys("G");
    assert_eq!(desk.selected(), Some(4253));
    desk.keys("Home");
    assert_eq!(desk.selected(), Some(4243));
    desk.processes().rows.remove(1);
    desk.keys("Down");
    assert_eq!(desk.selected(), Some(4242));
    desk.click("worker-4");
    assert_eq!(desk.selected(), Some(4246));
    desk.mouse(MouseEventKind::ScrollDown, (80, 40));
    assert_eq!(desk.selected(), Some(4247), "the wheel goes along the list");
}

/// `Enter` on a process, or a second click, opens all that is recorded of
/// it, and leads back.
#[test]
fn a_selected_process_opens_its_whole_history() {
    let mut desk = Desk::new();
    let known = desk.runs().runs[1].key.clone();
    desk.processes().rows[0].key = known;
    desk.keys("6 / x x Enter 1 Enter");
    assert_eq!(desk.tab(), Tab::Overview, "none is selected yet");
    assert_eq!(desk.selected(), Some(41));
    for back in ["Esc", "Enter"] {
        desk.keys("Enter");
        assert_eq!(desk.opened(), Some(41));
        assert!(desk.ui().history.filter.is_empty(), "no filter hides it");
        assert!(desk.screen().contains("acme_llm.train │ PID 41"));
        desk.keys(back);
        assert_eq!(desk.tab(), Tab::Overview, "{back}");
        assert_eq!(desk.selected(), Some(41));
    }
    desk.click("python3");
    assert_eq!(desk.tab(), Tab::ProcessHistory, "the second click");
    // From the list it leads back to the list.
    desk.keys("6 Esc 6 Enter Enter");
    assert_eq!((desk.tab(), desk.opened()), (Tab::ProcessHistory, None));
}

/// A run that ends well is told once and for a while, several together;
/// those from before the first readings are not.
#[test]
fn a_run_that_ends_well_is_told_for_a_while() {
    let mut desk = Desk::new();
    desk.finish([1]);
    assert_eq!(desk.told(), None, "it ended before the screen was there");
    assert!(!desk.controller.is_timed());
    desk.finish([2]);
    let words = "job-2 finished after 2h 15m, at 14:02   f  open";
    assert!(desk.screen().contains(words), "{}", desk.screen().text());
    desk.wait(7);
    desk.read();
    assert_eq!(desk.told(), Some(2));
    desk.wait(1);
    desk.read();
    assert_eq!(desk.told(), None);
    assert!(!desk.controller.is_timed(), "nothing is left to wait for");
    desk.finish([3, 4, 5]);
    assert_eq!(desk.told(), Some(5));
    assert!(desk.screen().contains("at 14:02  +2"));
    desk.wait(8);
    assert_eq!(desk.told(), None, "all of them were told");
}

/// `f` or a click on its name opens what is recorded of the run that the
/// message is about, from any view, and leads back there.
#[test]
fn a_run_that_ended_opens_its_history() {
    for prepare in ["1", "4", "5", "7", "0", "4 0"] {
        for click in [false, true] {
            let mut desk = Desk::new();
            desk.keys(prepare);
            let before = desk.ui().shown;
            desk.finish([2]);
            if click {
                desk.click("f  open");
            } else {
                desk.keys("f");
            }
            assert_eq!(desk.tab(), Tab::ProcessHistory, "{prepare}, {click}");
            assert_eq!(desk.opened(), Some(2), "{prepare}, {click}");
            assert_eq!(desk.told(), None, "it was seen");
            desk.keys("Esc");
            assert_eq!((desk.ui().shown, desk.opened()), (before, None));
        }
    }
}

/// What failed stays until somebody saw it. `Esc` hides one after another,
/// the most serious first, and then does what it does here.
#[test]
fn what_needs_the_owner_stays_until_it_is_hidden() {
    let alert = |severity, text: &str| Alert {
        severity,
        text: text.to_owned(),
        subject: text.to_owned(),
        run: None,
    };
    let (heat, full) = (
        alert(Severity::Error, "GPU 0 is slowed by heat"),
        alert(Severity::Warning, "RAM is full in about 2 h"),
    );
    let mut desk = Desk::new();
    desk.read();
    desk.model.alerts = vec![heat.clone(), full];
    desk.model.finished = vec![FinishedRun {
        cause: EndCause::OutOfMemory,
        ..finished_run(2)
    }];
    desk.keys("z");
    desk.wait(3_600);
    assert!(!desk.controller.is_timed());
    for (told, more) in [
        ("is slowed by heat", "  +2"),
        ("job-2 ran out of memory", "  +1"),
        ("RAM is full in about 2 h", ""),
    ] {
        let screen = desk.screen();
        let row = screen.row(desk.size.1 - 1);
        assert!(row.contains(told) && row.contains(more), "{row}");
        assert!(desk.ui().zoomed, "the message goes first");
        desk.click("Esc");
    }
    assert_eq!(desk.told(), None);
    desk.keys("Esc");
    assert!(!desk.ui().zoomed);
    desk.model.alerts = vec![heat, alert(Severity::Error, "GPU 1 is slowed by heat")];
    let screen = desk.screen();
    assert!(screen.contains("GPU 1 is slowed") && !screen.contains("GPU 0 is slowed"));
}

/// A message is not in the way of what is typed or asked.
#[test]
fn a_message_waits_while_something_is_typed_or_asked() {
    let mut desk = Desk::new();
    desk.keys("j");
    desk.finish([2]);
    for keys in ["/", "Esc K"] {
        desk.keys(keys);
        assert!(!desk.screen().contains("job-2 finished"), "{keys}");
    }
    desk.keys("n");
    assert!(desk.screen().contains("job-2 finished"));
}

/// The list narrows while the filter is typed; `Enter` keeps it, `Esc`
/// clears it, also later.
#[test]
fn a_filter_narrows_while_it_is_typed() {
    let mut desk = Desk::new();
    desk.keys("/ p y");
    let screen = desk.screen();
    assert!(screen.contains("python3") && !screen.contains("worker"));
    desk.keys("Down");
    assert_eq!(desk.selected(), Some(4242), "the arrows go along the list");
    desk.keys("Enter s");
    assert_eq!(desk.ui().processes.filter.text(), "py");
    assert!(desk.screen().contains("filter \"py\""));
    desk.keys("Esc");
    assert!(desk.screen().contains("worker"));
    desk.keys("/ x Esc");
    assert!(desk.ui().processes.filter.is_empty());
    desk.keys("/");
    desk.event(&Event::Paste("work\ner".to_owned()));
    assert_eq!(desk.ui().processes.filter.text(), "worker");
    // A click ends the typing and does what it says.
    desk.click("s sort");
    assert_eq!(desk.ui().mode, Mode::Normal);
    assert!(desk.screen().contains("filter \"worker\""));
    // The filter of the runs is another.
    desk.keys("6");
    assert!(desk.ui().filter().is_empty());
}

/// `K` ends the process its row shows, `F9` kills it: once it is asked,
/// `y` or `Enter` sends it one time.
#[test]
fn a_signal_is_asked_for_and_sent_once() {
    let order = |target: ProcessKey, signal| vec![Command::StopProcess { target, signal }];
    for (ask, answer, signal) in [
        ("K", "y", Signal::Sigterm),
        ("F9", "Enter", Signal::Sigkill),
    ] {
        let mut desk = Desk::new();
        desk.keys(ask);
        assert_eq!(desk.answer(), Some(NOTHING_SELECTED));
        desk.keys("Esc j j");
        desk.keys(ask);
        let screen = desk.screen();
        assert!(screen.contains("worker-1") && screen.contains("4243"));
        assert_eq!(desk.commands(), []);
        desk.keys(answer);
        desk.keys(answer);
        let target = processes_view(2).rows[1].key.clone();
        assert_eq!(desk.commands(), order(target, signal));
        assert_eq!(desk.ui().mode, Mode::Normal);
    }
}

/// Only an answer leaves a question: other keys, clicks beside it and new
/// readings, which may list the processes in another order, change nothing
/// about it.
#[test]
fn a_question_waits_for_its_answer() {
    let mut desk = Desk::new();
    desk.keys("j K");
    let asked = desk.ui().mode.clone();
    desk.keys("x j 3 Tab");
    desk.mouse(MouseEventKind::Down(MouseButton::Left), (30, 0));
    desk.mouse(MouseEventKind::ScrollDown, (80, 40));
    desk.processes().rows.reverse();
    desk.read();
    assert_eq!(desk.ui().mode, asked);
    assert_eq!(desk.tab(), Tab::Overview);
    for answer in ["n", "Esc"] {
        desk.keys(answer);
        assert_eq!(desk.ui().mode, Mode::Normal);
        assert!(desk.answer().is_none() && desk.commands().is_empty());
        desk.keys("K");
    }
    // The buttons answer too.
    desk.click("n/Esc");
    assert_eq!(desk.ui().mode, Mode::Normal);
    desk.keys("K");
    desk.click("y/Enter");
    assert_eq!(desk.commands().len(), 1);
}

#[test]
fn a_question_stays_open_while_the_manager_takes_no_command() {
    let mut desk = Desk::new();
    desk.keys("j K");
    desk.busy = true;
    desk.keys("y");
    assert!(matches!(desk.ui().mode, Mode::Asking(_)));
    let told = "command queue busy: the signal was not sent; try again";
    assert_eq!(desk.answer(), Some(told));
    desk.busy = false;
    desk.keys("y");
    assert_eq!(desk.commands().len(), 1);
}

/// A click made on the screen before a question opened does not answer it,
/// and one on a question that is gone does not reach what lay under it.
#[test]
fn a_click_counts_for_the_screen_it_was_made_on() {
    let mut desk = Desk::new();
    desk.keys("j");
    let before = desk.screen();
    desk.keys("K");
    let place = before.place_of("worker-3").unwrap();
    let click = Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: place.0,
        row: place.1,
        modifiers: KeyModifiers::NONE,
    });
    let seen = Seen {
        model: Some(&desk.model),
        scene: &before.scene,
        now: Duration::ZERO,
        send: &|_| true,
    };
    desk.controller.handle(&click, &seen);
    assert_eq!(desk.selected(), Some(4242));
    assert!(matches!(desk.ui().mode, Mode::Asking(_)));
}

#[test]
fn a_read_only_run_refuses_instead_of_asking() {
    let mut desk = Desk::new();
    desk.model.settings.stopping = Stopping::Never;
    desk.keys("j K");
    assert_eq!(desk.ui().mode, Mode::Normal);
    let told = "not ended: read-only: no process may be ended";
    assert_eq!(desk.answer(), Some(told));
}

/// The last word on a command counts, and goes by itself. It takes no `Esc`
/// from what is on the screen.
#[test]
fn what_became_of_a_command_is_told() {
    let mut desk = Desk::new();
    let about = About::Stop(process_key(4242, 90_100));
    let told = |severity, text: &str| CommandResult {
        about: about.clone(),
        severity,
        text: text.to_owned(),
    };
    let sent = told(Severity::Info, "signal sent");
    desk.controller.on_result(&sent, desk.now);
    let gone = told(Severity::Info, "exit observed");
    desk.controller.on_result(&gone, desk.now);
    assert_eq!(desk.answer(), Some("exit observed"));
    assert!(desk.controller.is_timed());
    desk.keys("z Esc");
    assert!(desk.answer().is_none() && !desk.ui().zoomed);
    desk.controller.on_result(&sent, desk.now);
    desk.controller.tick(Duration::from_secs(60));
    assert!(desk.answer().is_none() && !desk.controller.is_timed());
}

/// `z` leaves the Overview to the processes until `z`, `Esc` or another
/// view.
#[test]
fn z_shows_the_processes_alone() {
    let mut desk = Desk::new();
    for back in ["z", "Esc", "2 1"] {
        desk.keys("z");
        let screen = desk.screen();
        assert!(!screen.contains("Memory") && screen.contains("z back"));
        desk.keys(back);
        assert!(desk.screen().contains("Memory"), "{back}");
    }
    assert_eq!(desk.commands(), []);
}

#[test]
fn the_cpu_panel_opens_by_its_key_or_a_click() {
    let mut desk = Desk::new();
    desk.click_on(&Hit::Cpu);
    assert!(desk.ui().cpu_open);
    desk.keys("c");
    assert!(!desk.ui().cpu_open);
}

/// `0` covers the screen with the live view, whose keys lead out of it and
/// touch nothing under it. A view whose readings have to come stays
/// covered until they are there.
#[test]
fn the_live_view_comes_and_goes_and_shields_what_is_under_it() {
    let mut desk = Desk::new();
    desk.keys("j");
    let before = desk.screen().text();
    desk.keys("0 j K i s");
    assert!(desk.ui().shown.live);
    assert_eq!(desk.ui().mode, Mode::Normal);
    assert_eq!(desk.commands(), []);
    for back in ["0", "Esc"] {
        desk.keys(back);
        assert_eq!(desk.screen().text(), before, "{back}");
        desk.keys("0");
    }
    desk.keys("4 0");
    let live = desk.screen().text();
    desk.slow = true;
    desk.keys("0");
    let leaving = desk.screen();
    assert!(!leaving.contains("switch GPU") && leaving.scene.tab.is_none());
    assert_eq!(live.contains("0  back"), !leaving.contains("0  back"));
    desk.slow = false;
    desk.settle();
    assert_eq!(desk.tab(), Tab::GpuHistory);
    assert!(desk.screen().contains("GPU utilization"));
}

/// Quick presses of `+` and `-` add up, and each shows with the next frame,
/// whenever the Manager comes to answer.
#[test]
fn quick_presses_of_the_interval_keys_add_up() {
    let mut desk = Desk::new();
    desk.slow = true;
    desk.keys("+ + -");
    let set = |ms| Command::Set(Setting::Interval(ms));
    assert_eq!(desk.commands(), [set(500), set(250), set(500)]);
    assert!(desk.screen().contains("interval 500 ms"));
    // Readings from before the change do not take it back, but one that is
    // never made does not stay either.
    desk.read();
    assert_eq!(desk.ui().settings.interval_ms, 500);
    desk.now = Duration::from_secs(3);
    desk.read();
    assert_eq!(desk.ui().settings.interval_ms, 1000);
    desk.slow = false;
    desk.keys("+ + + + +");
    assert_eq!(
        desk.commands(),
        [500, 250, 200, 100].map(set),
        "and not beyond the end"
    );
    let told = "everything is already read as often as it can be";
    assert_eq!(desk.answer(), Some(told));
}

/// A shared RAM's processes scroll by their own keys and under the wheel.
#[test]
fn the_memory_legend_scrolls_by_itself() {
    let mut desk = Desk::new();
    let memory = Arc::make_mut(desk.model.modules.memory.as_mut().unwrap());
    let bytes = 2_u64 << 30;
    memory.gpu_resident = Some(test_fixtures::ok(
        40.0 * test_fixtures::GIB,
        dgxtop_core::metric::Unit::Bytes,
    ));
    memory.gpu_processes = (0..12)
        .map(|slot| dgxtop_core::view::ProcessShare {
            slot,
            name: format!("a-rather-long-name-{slot}"),
            bytes,
        })
        .collect();
    let legend = desk.screen().area_of(&Hit::MemoryProcesses).unwrap();
    assert!(desk.screen().contains("▼"));
    desk.keys("l Right h");
    assert_eq!(desk.ui().memory_scroll, 1);
    let over = (legend.x + 1, legend.y);
    desk.mouse(MouseEventKind::ScrollDown, over);
    assert_eq!(desk.ui().memory_scroll, 2);
    assert_eq!(desk.selected(), None, "the process table stays");
}

/// A panel folds at once and the folds are kept; the first ones come from
/// the configuration, and a key folds the panel of the tab shown.
#[test]
fn panels_fold_at_once_and_are_kept() {
    let folded = |panels: &[&'static str]| Command::Set(Setting::Folded(panels.to_vec()));
    let mut desk = Desk::new();
    desk.model.settings.folded = Vec::new();
    desk.read();
    desk.keys("i");
    assert!(desk.screen().contains("▸ Disk I/O"));
    desk.keys("n");
    assert_eq!(
        desk.commands(),
        [folded(&["disk"]), folded(&["disk", "network"])]
    );
    desk.click("▸ Disk I/O");
    desk.keys("o o");
    assert_eq!(desk.commands(), [folded(&["network"]), folded(&[])]);

    let mut desk = Desk::new();
    desk.model.settings.folded = vec!["disk", "history.gpu_power"];
    desk.read();
    assert!(desk.screen().contains("▸ Disk I/O"), "folded at the start");
    desk.keys("4 u");
    assert!(desk.screen().contains("▸ GPU utilization"));
    let all = ["disk", "history.gpu_power", "history.gpu_utilization"];
    assert_eq!(desk.commands(), [folded(&all)]);
    // The saved ones no longer come back over the owner's.
    desk.read();
    assert!(desk.screen().contains("▸ GPU utilization"));
    desk.keys("o");
    assert_eq!(desk.commands(), [folded(&["disk"])], "of this tab alone");
}

/// The GPU view shows another GPU by the arrows or a click, and turns the
/// pages of its sections.
#[test]
fn the_gpu_view_switches_the_gpu_and_turns_its_pages() {
    let mut desk = Desk::on(Tab::Gpu);
    desk.size = (120, 30);
    assert!(desk.screen().row(1).contains("GPU 0"));
    desk.keys("l");
    assert_eq!(desk.ui().gpu, Some("gpu:GPU-1".into()));
    assert!(desk.screen().contains(" GPU 1 · NVIDIA GB10 ─"));
    desk.keys("Right");
    assert_eq!(desk.ui().gpu, Some("gpu:GPU-0".into()), "round");
    desk.click("GPU 1 · GB10");
    assert_eq!(desk.ui().gpu, Some("gpu:GPU-1".into()));
    assert!(desk.screen().contains("page 1 of"));
    desk.keys("Down");
    assert!(desk.screen().contains("page 2 of"));
    desk.keys("End End k");
    let screen = desk.screen();
    assert_eq!(screen.scene.pages.below, 1, "{}", screen.text());
    desk.keys("g");
    assert!(desk.screen().contains("page 1 of"));
}

/// The chart pages share a bar size and scroll by bands; `←`/`→` pick the
/// GPU, as on the GPU view, and where there is none to pick they say what
/// goes through the time (D-183).
#[test]
fn the_chart_pages_zoom_scroll_and_pick_the_gpu() {
    let mut desk = Desk::on(Tab::OverviewHistory);
    desk.size = (120, 20);
    let first = desk.ui().history.charts.bar;
    desk.keys("Z");
    assert_eq!(
        desk.ui().history.charts.bar,
        first.step_of_the_machine(true)
    );
    desk.keys("z z Z");
    assert_eq!(desk.ui().history.charts.bar, first);
    desk.keys("l Left");
    assert_eq!(desk.ui().history.charts.bar, first);
    assert_eq!(desk.answer(), Some(NOTHING_BESIDE));
    desk.click_on(&Hit::Bar(BarSize::OneHour));
    assert_eq!(desk.model.session.charts.bar.token(), "1h");
    desk.keys("Down Down Up");
    assert_eq!(desk.ui().page(), 1);
    desk.keys("PgDn PgDn PgDn PgDn PgDn PgDn PgDn PgDn ^U");
    let screen = desk.screen();
    assert_eq!(screen.scene.pages.below, 1, "{}", screen.text());
    desk.keys("4");
    assert_eq!(desk.ui().page(), 0, "every tab has a page of its own");
    assert_eq!(desk.ui().history.charts.bar.token(), "1h");
    let picked = |desk: &Desk| (desk.ui().history.one_gpu, desk.ui().gpu.clone());
    let one = |gpu: &str| (true, Some(gpu.into()));
    assert_eq!(picked(&desk), (false, None), "all GPUs");
    desk.keys("Right");
    assert_eq!(picked(&desk), one("gpu:GPU-0"));
    desk.keys("l");
    assert_eq!(picked(&desk), one("gpu:GPU-1"));
    desk.keys("Right");
    assert_eq!(picked(&desk), (false, Some("gpu:GPU-1".into())), "round");
    desk.keys("Left");
    assert_eq!(picked(&desk), one("gpu:GPU-1"));
    desk.size = (150, 44);
    desk.click("GPU Overview");
    assert!(!desk.ui().history.one_gpu);
    desk.click("GPU 1 · GB10");
    assert_eq!(picked(&desk), one("gpu:GPU-1"));
    desk.size = (100, 12);
    desk.keys("Down");
    assert_eq!((desk.tab(), desk.ui().page()), (Tab::GpuHistory, 1));
    desk.size = (150, 44);
    desk.keys("2");
    assert!(
        desk.screen().contains(" GPU 1 · NVIDIA GB10 ─"),
        "the same GPU"
    );
}

/// `Shift` with an arrow picks the time wherever there is one to pick, the
/// arrow alone what stands beside (D-190).
#[test]
fn shift_and_an_arrow_pick_the_time_of_a_history() {
    for tab in [Tab::OverviewHistory, Tab::GpuHistory] {
        let mut desk = Desk::on(tab);
        let bar = |desk: &Desk| desk.ui().history.charts.bar;
        let first = bar(&desk);
        desk.keys("S-Right");
        assert_eq!(bar(&desk), first.step_of_the_machine(true));
        desk.keys("S-Left S-Left");
        assert_eq!(bar(&desk), first.step_of_the_machine(false));
        desk.keys("L");
        assert_eq!(bar(&desk), first);
        assert!(!desk.ui().history.one_gpu, "no GPU was picked");
        assert_eq!(desk.answer(), None);
    }
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.keys("Enter");
    let first = desk.ui().history.run_charts.bar;
    desk.keys("S-Right");
    assert_eq!(desk.ui().history.run_charts.bar, first.step(true));
    desk.keys("S-Left");
    assert_eq!(desk.ui().history.run_charts.bar, first);
    // Where nothing has a time the keys of the time do nothing.
    let mut desk = Desk::on(Tab::Gpu);
    let before = desk.screen().text();
    desk.keys("S-Right");
    assert_eq!(desk.screen().text(), before);
}

/// `[`/`]` go back and on by half of what the charts show, on both chart
/// pages alike; other bars keep the time in the middle, a click looks closer
/// where it is made, and `Esc` returns to the present.
#[test]
fn the_chart_pages_look_back_in_time() {
    let mut desk = Desk::on(Tab::OverviewHistory);
    let axis = desk.model.modules.history.as_ref().unwrap().axis;
    let half_s = axis.span_s() / 2;
    let until = |desk: &Desk| desk.model.session.charts.until_s;
    desk.keys("]");
    assert_eq!(until(&desk), None, "nothing is known of later");
    desk.keys("[ [ [ ]");
    assert_eq!(until(&desk), Some(axis.recorded.1 - 2 * half_s));
    desk.keys("4 z Z");
    assert_eq!(until(&desk), Some(axis.recorded.1 - 2 * half_s));
    desk.mouse(MouseEventKind::ScrollRight, (5, 5));
    desk.mouse(MouseEventKind::ScrollRight, (5, 5));
    assert_eq!(until(&desk), None);

    let screen = desk.screen();
    let plots = screen.scene.hits.iter();
    let mut plots = plots.filter(|(_, hit)| matches!(hit, Hit::Chart(_)));
    let (plot, _) = plots.next().unwrap();
    let place = (plot.right() - 10, plot.y);
    desk.mouse(MouseEventKind::Down(MouseButton::Left), place);
    let closer = desk.model.session.charts;
    assert_eq!(closer.bar, BarSize::FifteenSeconds);
    let middle_s = closer.until_s.unwrap() - half_s / 4;
    assert_eq!(middle_s, axis.end_s() - 19 * 60, "that column's");
    desk.keys("Esc");
    assert_eq!(until(&desk), None);
    assert_eq!(desk.tab(), Tab::GpuHistory);
}

/// A run opens as a whole; `Esc` goes to its end before it closes the run.
#[test]
fn an_opened_run_looks_back_in_time() {
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.keys("Enter [");
    let whole = desk.model.session.run;
    assert_eq!(whole, Stretch::default(), "all of it shows");
    let run = desk.runs().opened.as_mut().unwrap();
    run.axis.recorded.0 -= 86_400;
    desk.keys("[");
    assert!(desk.model.session.run.until_s.is_some());
    desk.keys("Esc");
    assert_eq!(desk.model.session.run.until_s, None);
    assert_eq!(desk.opened(), Some(42));
    desk.keys("[ Enter");
    assert_eq!(desk.opened(), None);
    assert_eq!(desk.model.session.run.until_s, None, "read as a whole");
    desk.keys("Enter");
    assert_eq!(desk.model.session.run.until_s, None);
}

/// The cursor of the run list is on a run, wherever new readings move it;
/// the next one takes the place of one that went.
#[test]
fn the_run_cursor_follows_its_run() {
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.many_runs(100);
    assert_eq!(desk.run(), Some(1000), "read before it is opened");
    desk.keys("G");
    assert_eq!(desk.run(), Some(1099));
    desk.keys("< PgDn k");
    let rows = desk.screen().scene.runs().count();
    let expected = 1000 + i32::try_from(rows).unwrap() - 2;
    assert_eq!(desk.run(), Some(expected));
    let row = desk.ui().history.row;
    desk.runs().runs.remove(0);
    desk.read();
    assert_eq!(desk.run(), Some(expected));
    assert_eq!(desk.ui().history.row, row - 1);
    desk.runs().runs.remove(row - 1);
    desk.read();
    assert_eq!(desk.run(), Some(expected + 1));
    assert_eq!(desk.model.session.selected_process, desk.ui().history.run);
}

/// An opened run turns the pages of its charts, steps its own bar size,
/// shows and copies its whole command, and no key leads to another run.
#[test]
fn an_opened_run_has_keys_of_its_own() {
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.size = (150, 30);
    desk.click("ComfyUI/main");
    assert_eq!(desk.opened(), Some(42), "a second click");
    desk.keys("Down");
    assert!(desk.screen().contains("page 2 of"));
    assert_eq!(desk.run(), Some(42));
    desk.keys("Z");
    assert_eq!(desk.ui().history.run_charts.bar, BarSize::Auto.step(true));
    desk.size = (120, 30);
    assert!(!desk.screen().contains("--preview-method"));
    desk.keys("e");
    assert!(desk.screen().contains("--preview-method auto"));
    desk.keys("y");
    let copied = desk.controller.take_clipboard().unwrap();
    assert!(copied.ends_with("--preview-method auto"), "{copied}");
    assert_eq!(desk.answer(), Some("command line copied to the clipboard"));
    assert_eq!(desk.controller.take_clipboard(), None);
    desk.keys("1 3 6");
    assert_eq!(desk.opened(), Some(42), "it stays open");
    desk.runs().opened = None;
    desk.keys("y");
    assert_eq!(desk.answer(), Some("no command line to copy"));
    desk.keys("Esc");
    assert_eq!(desk.opened(), None);
}

/// `Space` marks a run and goes on, `a` all that ended; `d` asks and takes
/// them. The running ones stay.
#[test]
fn marked_runs_are_deleted_together() {
    let (ended, running) = (process_key(42, 9_000), process_key(41, 100));
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.keys("Space Space");
    assert_eq!(desk.ui().history.marked, [ended.clone(), running].into());
    assert_eq!(desk.run(), Some(41), "at the end of the list");
    desk.keys("Space d");
    assert!(desk.screen().contains("Delete"), "{}", desk.screen().text());
    desk.keys("y");
    assert_eq!(desk.commands(), [Command::DeleteRuns(vec![ended.clone()])]);
    assert_eq!(desk.ui().history.marked, [ended].into(), "until it is gone");
    let told = |severity| CommandResult {
        about: About::Deletion,
        severity,
        text: "told".to_owned(),
    };
    desk.controller.on_result(&told(Severity::Error), desk.now);
    assert_eq!(desk.ui().history.marked.len(), 1, "refused, it stays");
    desk.keys("Esc d y");
    assert!(desk.commands().is_empty(), "the cursor is on a running one");
    let refused = "nothing to delete: a running run stays until it ends";
    assert_eq!(desk.answer(), Some(refused));
    desk.keys("Esc k d y");
    desk.controller.on_result(&told(Severity::Info), desk.now);
    assert_eq!(desk.commands().len(), 1);
    assert!(desk.ui().history.marked.is_empty());
}

/// With every ended run marked, those beyond the list go too (D-128), as
/// long as nothing changed the choice.
#[test]
fn every_ended_run_the_filter_keeps_goes_at_once() {
    let every = |filter: &str| Command::DeleteAllRuns {
        filter: filter.to_owned(),
    };
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.runs().more_runs = 700;
    desk.keys("/ c o m Enter a d");
    assert!(desk.screen().contains("701"), "{}", desk.screen().text());
    desk.keys("Enter");
    assert_eq!(desk.commands(), [every("com")]);
    // `a` again takes the marks away; one mark more is a choice of runs.
    desk.keys("a");
    assert!(desk.ui().history.marked.is_empty());
    desk.keys("a Down Space d y");
    assert!(matches!(&desk.commands()[..], [Command::DeleteRuns(_)]));
    desk.keys("Esc a / Esc d y");
    assert!(matches!(&desk.commands()[..], [Command::DeleteRuns(_)]));
}

/// An opened run is deleted alone, whatever is marked, and the list comes
/// back.
#[test]
fn an_opened_run_is_deleted_alone() {
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.keys("a Down Space Up Enter d y");
    let opened = process_key(42, 9_000);
    assert_eq!(desk.commands(), [Command::DeleteRuns(vec![opened])]);
    assert_eq!((desk.tab(), desk.opened()), (Tab::ProcessHistory, None));
}

/// `/` filters the runs by what the Manager keeps, from the first one on,
/// also from an opened run.
#[test]
fn the_runs_are_filtered_by_the_manager() {
    let mut desk = Desk::on(Tab::ProcessHistory);
    desk.many_runs(40);
    desk.keys("G Enter / c o m");
    assert_eq!(desk.opened(), None);
    assert_eq!(desk.model.session.filter, "com");
    assert_eq!(desk.run(), Some(1000));
    desk.keys("Esc");
    assert_eq!(desk.model.session.filter, "");
}

/// The arrows change the setting under the cursor up to the end of its
/// values, `Space` goes round them, and a click sets the value it hits. All
/// of it shows with the next frame.
#[test]
fn a_setting_changes_by_keys_and_by_clicks() {
    let mut desk = Desk::on(Tab::Settings);
    desk.slow = true;
    let set = Command::Set;
    desk.keys("Right l Left");
    let themes = [Theme::Cyan, Theme::Green, Theme::Cyan].map(Setting::Theme);
    assert_eq!(desk.commands(), themes.map(set));
    desk.keys("h Left");
    assert_eq!(desk.commands(), [set(Setting::Theme(Theme::Dark))]);
    desk.keys("Down Space Enter Space");
    let motions = [Motion::Calm, Motion::Off, Motion::Full].map(Setting::Motion);
    assert_eq!(desk.commands(), motions.map(set));

    let hidden = Setting::Panel(OverviewPanel::Disk, false);
    desk.click_on(&Hit::Set(hidden.clone()));
    assert_eq!(desk.commands(), [set(hidden)]);
    assert!(!desk.ui().settings.shows(OverviewPanel::Disk));
    // The first click on a row chooses it, the next one changes it.
    desk.click_on(&Hit::Setting(3));
    assert_eq!((desk.ui().setting, desk.commands()), (3, Vec::new()));
    desk.click_on(&Hit::Setting(3));
    assert_eq!(desk.commands(), [set(Setting::GpuEnabled(false))]);

    desk.busy = true;
    desk.keys("Space");
    assert!(!desk.ui().settings.gpu_enabled, "it was not sent");
    let told = "command queue busy: the setting was not sent; try again";
    assert_eq!(desk.answer(), Some(told));
}

/// What the Manager refuses to change goes back as soon as it says so.
#[test]
fn a_refused_change_goes_back() {
    let mut desk = Desk::on(Tab::Settings);
    desk.slow = true;
    desk.model.settings.stopping = Stopping::Never;
    desk.read();
    let ask = Setting::Stopping(Stopping::Ask);
    desk.click_on(&Hit::Set(ask));
    assert_eq!(desk.ui().settings.stopping, Stopping::Ask);
    let refused = CommandResult {
        about: About::Setting,
        severity: Severity::Warning,
        text: "still read-only: this run was started that way".into(),
    };
    desk.controller.on_result(&refused, desk.now);
    desk.read();
    assert_eq!(desk.ui().settings.stopping, Stopping::Never);
    assert_eq!(desk.answer(), Some(refused.text.as_str()));
}

/// On a screen too small for the panels no key acts on what is not seen.
#[test]
fn a_screen_too_small_shields_the_panels() {
    let mut desk = Desk::new();
    desk.keys("j");
    desk.size = (60, 12);
    desk.keys("K F9 j i s");
    assert_eq!(desk.selected(), Some(4242));
    assert!(desk.commands().is_empty() && desk.answer().is_none());
    assert_eq!(desk.ui().mode, Mode::Normal);
}

/// A process without a value for what the table is sorted by comes last in
/// either order.
#[test]
fn an_unread_process_is_neither_the_first_nor_the_last_by_value() {
    let mut desk = Desk::new();
    desk.processes().rows[0].cpu_percent = None;
    desk.keys("s s G");
    let last = desk.selected();
    desk.keys("r G");
    assert_eq!(desk.selected(), last);
}

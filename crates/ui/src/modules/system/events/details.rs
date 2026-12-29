//! What is known of one trouble, each side of it under a title of its own:
//! what it was and where, which parts the traces speak for, the machine and
//! its power before it, what the system wrote and what to look up. What only
//! a program would read is left to the export and to `y` (D-182).

use dgxtop_core::event::clues::{Clue, suspects};
use dgxtop_core::event::folds::Fold;
use dgxtop_core::event::power::Trace as Samples;
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::trace::{Trace, Versions};
use dgxtop_core::event::{EventsView, Logged, span_words, times_words};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::{before, day_of, kind_color, subject_of, timestamp, utc_ns};
use crate::format::{
    clean, display_width, format_local_clock, format_local_datetime, format_local_second,
    format_local_short,
};
use crate::modules::Show;
use crate::modules::history::axis::Tick;
use crate::modules::system::flow::Part;
use crate::modules::system::power;
use crate::modules::system::programs;
use crate::modules::system::sections::Section;
use crate::modules::system::words::Told;
use crate::scene::Hit;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::Choice;

/// The system's lines that are shown.
const MOST_LINES: usize = 24;
/// The latest times a trouble came that are listed.
const MOST_TIMES: usize = 40;
/// Callers and waiting programs that are named.
const MOST_CALLERS: usize = 4;
const MOST_WAITING: usize = 6;

/// One trouble of a row, in panels of so many `columns`.
pub(super) struct Details<'a> {
    row: &'a Fold,
    /// Which of the row's troubles it is, 0 the latest.
    place: usize,
    problem: &'a Problem,
    logged: &'a Logged,
    view: &'a EventsView,
    offset_s: i32,
    columns: u16,
    is_open: bool,
    show: &'a Show<'a>,
    theme: &'a ThemePalette,
}

impl<'a> Details<'a> {
    pub(super) fn of(row: &'a Fold, show: &'a Show<'a>, columns: u16) -> Option<Self> {
        let view = &*show.model.events;
        let place = show.ui.system.occurrence_in(row, view);
        let problem = view.member(row, place)?;
        Some(Self {
            row,
            place,
            problem,
            logged: view.latest(problem)?,
            view,
            offset_s: show.model.utc_offset_s,
            columns,
            is_open: show.ui.system.is_open,
            show,
            theme: show.theme,
        })
    }

    /// The clock under the machine's last minutes.
    pub(super) fn ticks(&self) -> Vec<Tick> {
        let record = self.logged.event.record.as_ref();
        record.map_or_default(|record| before::ticks(record, self.columns, self.offset_s))
    }

    /// All there is to tell, what matters most first.
    pub(super) fn parts(&self) -> Vec<Part> {
        let event = &self.logged.event;
        let record = event.record.as_ref();
        let (moved, held) =
            record.map_or_default(|record| before::parts(record, self.columns, self.theme));
        let power = self.samples();
        let power = power.map_or_default(|it| power::words(it, self.columns, self.show));
        let first = [
            Some(Part::Words(self.head())),
            self.suspects().map(Part::Words),
        ];
        let then = [
            self.programs().map(Part::Words),
            held,
            self.lines().map(Part::Words),
            self.each_time().map(Part::Words),
            self.other_stops().map(Part::Words),
            self.references().map(Part::Words),
        ];
        let first = first.into_iter().flatten().chain(power).chain(moved);
        first.chain(then.into_iter().flatten()).collect()
    }

    fn section(&self, title: Vec<Span<'static>>) -> Section {
        Section::new(title, self.columns)
    }

    fn titled(&self, title: &'static str, subject: Subject) -> Section {
        self.section(vec![Span::styled(title, self.theme.subject_title(subject))])
    }

    fn told(&self, text: &str) -> Told {
        Told::new(text, self.theme.text_style(), self.theme)
    }

    /// What it was, when and where.
    fn head(&self) -> Section {
        let (theme, kind, event) = (self.theme, self.problem.kind, &self.logged.event);
        let color = Style::new().fg(kind_color(kind, theme));
        let mut title = vec![Span::styled(
            kind.title(),
            color.add_modifier(Modifier::BOLD),
        )];
        title.extend(subject_of(kind, &self.problem.subject, 0, theme));
        title.push(theme.aside(format!(" #{}", self.logged.number)));
        let keys = [
            self.is_open.then_some("Enter back"),
            (self.row.count() > 1).then_some("[/] others"),
            self.samples().map(|_| "p samples"),
            Some("t timeline"),
            Some("y copy"),
        ];
        let keys: Vec<&str> = keys.into_iter().flatten().collect();
        let mut head = self.section(title).keys(&keys);
        if self.row.count() > 1 {
            let place = format!("{} of {}", self.place + 1, self.row.count());
            head.choices(&place, self.occurrences(), theme);
        }
        head.told(Vec::new(), &self.told(&event.summary));
        let meaning = Told::new(kind.meaning(), theme.label_style(), theme);
        head.told(Vec::new(), &meaning);
        for (name, value) in self.facts() {
            head.fact(name, &self.told(&value), theme);
        }
        head
    }

    /// When each trouble of the row came, the latest first.
    fn occurrences(&self) -> Vec<Choice> {
        let members = self.view.members(self.row).enumerate();
        let choices = members.map(|(place, problem)| Choice {
            text: format_local_short(utc_ns(problem.first_ms), self.offset_s),
            chosen: place == self.place,
            color: None,
            badge: None,
            hit: Hit::Occurrence(problem.number),
        });
        choices.collect()
    }

    /// When and where it was, and what changed.
    fn facts(&self) -> Vec<(&'static str, String)> {
        let event = &self.logged.event;
        let mut facts = vec![("when", self.when())];
        if let Some(change) = &event.limit_change {
            let at = |ms| timestamp(ms, self.offset_s);
            facts.extend([
                (
                    "before",
                    format!("{} W at {}", change.before_w, at(change.previous_ms)),
                ),
                (
                    "after",
                    format!("{} W at {}", change.after_w, at(change.observed_ms)),
                ),
                ("source", change.source.clone()),
                ("device", change.id.clone()),
            ]);
        }
        if let Some(trace) = &event.trace {
            facts.extend([
                ("where", trace.place()),
                ("called by", trace.callers(MOST_CALLERS)),
                ("program", program(trace)),
                ("waiting", waiting(trace)),
            ]);
        }
        facts
    }

    /// `2026-12-26 16:32:55 – 16:44:53 · 212 times`
    fn when(&self) -> String {
        let problem = self.problem;
        let day = |ms| day_of(ms, self.offset_s);
        let mut when = format_local_datetime(utc_ns(problem.first_ms), self.offset_s);
        if problem.last_ms != problem.first_ms {
            let last = utc_ns(problem.last_ms);
            let last = if day(problem.last_ms) == day(problem.first_ms) {
                format_local_second(last, self.offset_s)
            } else {
                format_local_datetime(last, self.offset_s)
            };
            when = format!("{when} – {last}");
        }
        if problem.times > 1 {
            when = format!("{when} · {}", times_words(problem.times));
        }
        when
    }

    /// The parts the traces speak for, how much each, and the traces.
    fn suspects(&self) -> Option<Section> {
        let theme = self.theme;
        let clues = &self.logged.event.clues;
        if clues.is_empty() {
            return None;
        }
        let suspects = suspects(clues);
        // What was seen may blame no part at all.
        let title = if suspects.is_empty() {
            Span::styled("Before it", theme.title_style())
        } else {
            let color = Style::new().fg(theme.warning);
            Span::styled("Suspects", color.add_modifier(Modifier::BOLD))
        };
        let mut section = self.section(vec![title]);
        let whole: i32 = suspects.iter().map(|(_, weight)| *weight).sum();
        for (part, weight) in &suspects {
            let share = f64::from(*weight) / f64::from(whole);
            let color = theme.subject_color(Subject::of_suspect(*part));
            let name = Span::styled(part.words(), Style::new().fg(color));
            section.share(name, (share, color), format!("{:.0}%", share * 100.0));
        }
        section.part();
        for clue in clues {
            let speaks = |sign: bool| clue.weighs.iter().any(|(_, by)| (*by > 0) == sign);
            let (mark, color) = match (speaks(true), speaks(false)) {
                (true, _) => ("+ ", theme.warning),
                (false, true) => ("− ", theme.success),
                (false, false) => ("· ", theme.text_muted),
            };
            let mark = Span::styled(mark, Style::new().fg(color).add_modifier(Modifier::BOLD));
            section.told(vec![mark], &self.told(&clue_text(clue)));
        }
        Some(section)
    }

    /// The last seconds of its power, where they were recorded.
    fn samples(&self) -> Option<&'a Samples> {
        let samples = self.logged.event.power.as_deref()?;
        (!samples.frames.is_empty()).then_some(samples)
    }

    /// Who worked when it happened.
    fn programs(&self) -> Option<Section> {
        let record = self.logged.event.record.as_ref()?;
        let mut section = self.titled("Busiest programs at the end", Subject::Software);
        programs::tell(&mut section, &record.programs, self.theme);
        (!section.is_empty()).then_some(section)
    }

    /// What the system wrote that tells of it, equal lines in a row once.
    fn lines(&self) -> Option<Section> {
        let (theme, event) = (self.theme, &self.logged.event);
        let telling = event.telling_lines(self.logged.kind);
        let (told, all) = (telling.len(), event.lines.len());
        let mut lines: Vec<(String, u64)> = Vec::new();
        for line in telling {
            let line = clean(line).trim().to_owned();
            match lines.last_mut() {
                Some((last, times)) if *last == line => *times += 1,
                _ => lines.push((line, 1)),
            }
        }
        if lines.is_empty() {
            return None;
        }
        let title = theme.subject_title(Subject::Kernel);
        let mut title = vec![Span::styled("What the system wrote", title)];
        if told < all {
            title.push(theme.aside(format!(" · {told} of {all} lines, y copies all")));
        }
        let mut section = self.section(title);
        for (line, times) in lines.into_iter().take(MOST_LINES) {
            let lead = (times > 1).then(|| {
                let style = Style::new().fg(theme.warning).add_modifier(Modifier::BOLD);
                Span::styled(format!("×{times} "), style)
            });
            section.told(lead.into_iter().collect(), &self.told(&line));
        }
        Some(section)
    }

    /// When it came, and how often each time, where that was several times.
    fn each_time(&self) -> Option<Section> {
        let theme = self.theme;
        let events: Vec<&Logged> = self.view.events_of(self.problem).collect();
        if events.len() < 2 {
            return None;
        }
        let color = kind_color(self.problem.kind, theme);
        let style = Style::new().fg(color);
        let title = Span::styled("Each time it came", style.add_modifier(Modifier::BOLD));
        let mut section = self.section(vec![title]);
        let most = events
            .iter()
            .map(|it| it.event.times)
            .max()
            .unwrap_or(1)
            .max(1);
        for logged in events.iter().take(MOST_TIMES) {
            let share = f64::from(logged.event.times) / f64::from(most);
            let time = Span::styled(self.span_of(logged), theme.label_style());
            section.share(time, (share, color), format!("×{}", logged.event.times));
        }
        let more = events.len().saturating_sub(MOST_TIMES);
        if more > 0 {
            section.row(vec![theme.aside(format!("{more} more before these"))]);
        }
        Some(section)
    }

    /// `12-29 15:33 – 21:32`, or `12-24 21:54 – 12-25 01:14`
    fn span_of(&self, logged: &Logged) -> String {
        let event = &logged.event;
        let (first, last) = (event.at_ms, event.last_ms.max(event.at_ms));
        let day = |ms| day_of(ms, self.offset_s);
        let short = |ms| format_local_short(utc_ns(ms), self.offset_s);
        if last.div_euclid(60_000) == first.div_euclid(60_000) {
            short(first)
        } else if day(first) == day(last) {
            let until = format_local_clock(utc_ns(last), self.offset_s);
            format!("{} – {until}", short(first))
        } else {
            format!("{} – {}", short(first), short(last))
        }
    }

    /// What this stop has in common with the others.
    fn other_stops(&self) -> Option<Section> {
        let mut section = self.titled("Beside the other stops", Subject::Network);
        let mut lines = self.view.comparison.compared(self.logged);
        // What could not be compared says nothing of the cause.
        lines.retain(|line| line.is_known);
        let names = lines.iter().map(|line| display_width(&line.what));
        let columns = names.max().unwrap_or(0) + 2;
        for line in &lines {
            section.fact_after(columns, &line.what, &self.told(&line.told), self.theme);
        }
        (!section.is_empty()).then_some(section)
    }

    /// What somebody needs who looks for the cause.
    fn references(&self) -> Option<Section> {
        let (kind, event) = (self.logged.kind, &self.logged.event);
        let mut section = self.titled("Look it up", Subject::Driver);
        for (name, value) in [
            ("versions", versions(&event.versions)),
            ("search for", event.search(kind).unwrap_or_default()),
            (
                "report to",
                event.tracker(kind).unwrap_or_default().to_owned(),
            ),
        ] {
            section.fact(name, &self.told(&value), self.theme);
        }
        (!section.is_empty()).then_some(section)
    }
}

/// `blender 4242 · keeps CPU 15 busy · 10 min`
fn program(trace: &Trace) -> String {
    if trace.program.is_empty() {
        return String::new();
    }
    let pid = trace.pid.map(|pid| format!(" {pid}"));
    let does = trace
        .cpu
        .map_or_else(|| "waits".to_owned(), |cpu| format!("keeps CPU {cpu} busy"));
    let told = format!("{}{} · {does}", trace.program, pid.unwrap_or_default());
    match i64::try_from(trace.seconds) {
        Ok(seconds) if seconds > 0 => format!("{told} · {}", span_words(seconds)),
        _ => told,
    }
}

/// `chrome ×63, nvidia-smi ×20, 3 more`: those told of most first.
fn waiting(trace: &Trace) -> String {
    let mut waiting: Vec<_> = trace.waiting.iter().collect();
    waiting.sort_by_key(|(_, times)| std::cmp::Reverse(**times));
    let more = waiting.len().saturating_sub(MOST_WAITING);
    let named = waiting.into_iter().take(MOST_WAITING);
    let named = named.map(|(name, times)| match times {
        1 => name.clone(),
        times => format!("{name} ×{times}"),
    });
    let more = (more > 0).then(|| format!("{more} more"));
    named.chain(more).collect::<Vec<_>>().join(", ")
}

/// `NVIDIA 620.85.02 (open) · kernel 6.12.122+deb13-amd64`
fn versions(versions: &Versions) -> String {
    let driver = versions.driver().map(|driver| format!("NVIDIA {driver}"));
    let kernel = Some(versions.kernel.as_str()).filter(|kernel| !kernel.is_empty());
    let kernel = kernel.map(|kernel| format!("kernel {kernel}"));
    let known = driver.into_iter().chain(kernel);
    known.collect::<Vec<_>>().join(" · ")
}

/// `it was hot → cooling → less the software`
fn clue_text(clue: &Clue) -> String {
    let parts = |speaks_for: bool| {
        let parts = clue.weighs.iter();
        let parts = parts.filter(|(_, weight)| (*weight > 0) == speaks_for);
        let words: Vec<_> = parts.map(|(part, _)| part.words()).collect();
        words.join(", ")
    };
    let (likely, unlikely) = (parts(true), parts(false));
    let mut told = clean(&clue.seen);
    if !likely.is_empty() {
        told = format!("{told} → {likely}");
    }
    if !unlikely.is_empty() {
        told = format!("{told} → less the {unlikely}");
    }
    told
}

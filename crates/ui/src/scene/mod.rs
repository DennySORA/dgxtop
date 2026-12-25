//! What a view draws on.
//!
//! A [`Canvas`] takes a view apart while it is drawn. Text and lines go
//! straight into the cells. Everything that moves is noted in the [`Scene`]
//! instead: a bar's fill, a chart's columns, the light behind the selected
//! row, a key that lights up when it is pressed, a message sliding in. The
//! stage paints those over the cells, frame by frame. No view knows about
//! motion.
//!
//! The scene also keeps what a click does where it lands; every key named on
//! the screen is a button. A key is answered from the scene the owner saw
//! when they pressed it.

mod paint;

use crossterm::event::KeyCode;
use dgxtop_core::commands::Setting;
use dgxtop_core::identity::{EntityId, ProcessKey};
use dgxtop_core::tiers::BarSize;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Widget};

use crate::color::Rgb;
use crate::views::Tab;

#[cfg(test)]
pub(crate) use paint::BAR;
pub(crate) use paint::{Surface, paint_part};

/// One number of a part and its color: where a segment of a bar ends, in
/// cells, or a layer of a column, in eighths of a row.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Mark {
    pub end: f32,
    pub color: Rgb,
}

impl Mark {
    /// `at` (0 to 1) of the way from this mark to `to`. Something that is
    /// not there yet, or no longer, has no color of its own to come from.
    pub(crate) fn toward(self, to: Self, at: f32) -> Self {
        let color = if self.end <= 0.0 {
            to.color
        } else if to.end <= 0.0 {
            self.color
        } else {
            self.color.mix(to.color, at)
        };
        Self {
            end: self.end + (to.end - self.end) * at,
            color,
        }
    }
}

/// How the marks of a part become cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Paint {
    /// Segments side by side over a track. A lit bar grows brighter toward
    /// its tip.
    Bar { track: Rgb, lit: bool },
    /// Columns of `layers` marks each, stacked from the foot. With a
    /// `ground` they fade toward it below their top.
    Chart { layers: usize, ground: Option<Rgb> },
}

/// A part of a view that moves when its numbers change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Part {
    pub area: Rect,
    pub paint: Paint,
    /// Its marks in the scene.
    pub first: usize,
    pub count: usize,
}

impl Part {
    pub(crate) const fn marks(&self) -> std::ops::Range<usize> {
        self.first..self.first + self.count
    }

    /// Whether `other` is this part a moment later: the same kind of thing
    /// in the same place.
    pub(crate) fn succeeds(&self, other: &Self) -> bool {
        self.area == other.area && self.paint == other.paint && self.count == other.count
    }
}

/// A light behind text that glides to its new place: the tab shown, the
/// selected row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Light {
    /// What it marks; the light of the same thing keeps gliding.
    pub of: &'static str,
    pub area: Rect,
    /// Its color at the left and at the right end.
    pub fill: (Rgb, Rgb),
    /// The color text takes on it; `None` leaves every text its own.
    pub ink: Option<Rgb>,
}

/// A key named on the screen: it lights up when it is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyCap {
    pub area: Rect,
    pub key: KeyCode,
    pub light: Rgb,
}

/// How something stands above the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Above {
    /// A message at the right edge.
    Toast,
    /// A question that dims the view behind it toward this color.
    Question(Rgb),
}

/// Something above the view, drawn apart from it.
#[derive(Debug, Clone)]
pub(crate) struct Layer {
    /// What it is; the same thing keeps its place while its text changes.
    pub of: String,
    pub above: Above,
    /// Its cells, at their place on the screen.
    pub cells: Buffer,
}

impl Layer {
    pub(crate) const fn area(&self) -> Rect {
        self.cells.area
    }
}

/// What falls from a sky.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meteors {
    Never,
    /// One now and then.
    Rare,
    /// A shower whose trails glow in `hue`, once for each `number`.
    Shower {
        number: u64,
        hue: Rgb,
    },
}

/// A blank stretch of a view, given to the northern lights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sky {
    pub area: Rect,
    /// The most rows the lights rise over.
    pub reach: u16,
    /// How hard the GPUs work, 0 to 1: the lights brighten and quicken.
    pub load: f32,
    pub ground: Rgb,
    /// Their colors, from calm to busy.
    pub hues: [Rgb; 3],
    pub meteors: Meteors,
}

/// The brand's letters, which the light drifts across.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Brand {
    pub area: Rect,
    pub hues: [Rgb; 3],
}

/// A percentage in large digits, which turn into the next ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Figure {
    /// What it counts; the same figure keeps turning.
    pub of: String,
    /// It stands in the middle of this area, as high as the area.
    pub area: Rect,
    /// The digits; none for a value that is not read.
    pub digits: String,
    pub color: Rgb,
}

/// Columns of a [`Wheel`].
pub(crate) const WHEEL_WIDTH: u16 = 2;

/// A small fan that turns as fast as a real one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Wheel {
    pub x: u16,
    pub y: u16,
    /// The turns a minute of the real one.
    pub rpm: f32,
    pub color: Rgb,
}

/// What a click does where it lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hit {
    /// What this key does.
    Key(KeyCode),
    /// Shows this tab.
    Tab(Tab),
    /// Selects this process.
    Process(ProcessKey),
    /// Picks this GPU; on the Overview it shows in the GPU view.
    Gpu(EntityId),
    /// Lets a bar of the history cover so much.
    Bar(BarSize),
    /// Selects this run, or opens the selected one.
    Run(ProcessKey),
    /// Opens this run, which just finished.
    Finished(ProcessKey),
    /// Opens the CPU panel, or closes it.
    Cpu,
    /// Nothing, but the wheel scrolls the memory panel's GPU processes.
    MemoryProcesses,
    /// Unfolds this panel.
    Unfold(&'static str),
    /// Selects this row of the settings, or changes the selected one.
    Setting(usize),
    /// Sets this.
    Set(Setting),
    /// Lets this message go.
    Notice(u64),
}

/// How many pages lie above and below what a view shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pages {
    pub above: usize,
    pub below: usize,
}

/// The fewest rows a sky is worth.
const LOWEST_SKY: u16 = 3;
/// The upper half of a cell; the lower half is its background.
pub(crate) const HALF: &str = "▀";
/// A star of the sky.
pub(crate) const STAR: &str = "·";

/// Everything on a screen that is not plain cells.
#[derive(Debug, Default)]
pub(crate) struct Scene {
    /// The tab it shows; none for the live view and for a notice alone.
    pub tab: Option<Tab>,
    pub parts: Vec<Part>,
    pub marks: Vec<Mark>,
    pub lights: Vec<Light>,
    pub figures: Vec<Figure>,
    pub wheels: Vec<Wheel>,
    pub keys: Vec<KeyCap>,
    pub layers: Vec<Layer>,
    pub sky: Option<Sky>,
    pub brand: Option<Brand>,
    /// The cells that flash with every new reading.
    pub pulse: Option<Rect>,
    /// What can be clicked, the topmost last.
    pub hits: Vec<(Rect, Hit)>,
    pub pages: Pages,
    /// A question stands above the view.
    pub covered: bool,
}

impl Scene {
    /// Empties it and keeps its room.
    pub(crate) fn clear(&mut self) {
        self.tab = None;
        self.parts.clear();
        self.marks.clear();
        self.lights.clear();
        self.figures.clear();
        self.wheels.clear();
        self.keys.clear();
        self.layers.clear();
        self.sky = None;
        self.brand = None;
        self.pulse = None;
        self.hits.clear();
        self.pages = Pages::default();
        self.covered = false;
    }

    /// What a click at this cell does.
    pub(crate) fn hit(&self, column: u16, row: u16) -> Option<&Hit> {
        let at = Position::new(column, row);
        let hit = self.hits.iter().rev().find(|(area, _)| area.contains(at));
        hit.map(|(_, hit)| hit)
    }

    /// The processes with a row in sight.
    pub(crate) fn processes(&self) -> impl Iterator<Item = &ProcessKey> {
        self.hits.iter().filter_map(|(_, hit)| match hit {
            Hit::Process(key) => Some(key),
            _ => None,
        })
    }

    /// The runs with a row in sight.
    pub(crate) fn runs(&self) -> impl Iterator<Item = &ProcessKey> {
        self.hits.iter().filter_map(|(_, hit)| match hit {
            Hit::Run(key) => Some(key),
            _ => None,
        })
    }

    /// The run it says has finished.
    pub(crate) fn finished(&self) -> Option<&ProcessKey> {
        self.hits.iter().find_map(|(_, hit)| match hit {
            Hit::Finished(key) => Some(key),
            _ => None,
        })
    }
}

/// How much a scene held at some moment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SceneMark {
    parts: usize,
    marks: usize,
    lights: usize,
    figures: usize,
    wheels: usize,
    keys: usize,
    layers: usize,
    hits: usize,
}

/// The surface a view draws on.
#[derive(Debug)]
pub(crate) struct Canvas<'a> {
    cells: &'a mut Buffer,
    scene: &'a mut Scene,
}

impl<'a> Canvas<'a> {
    pub(crate) const fn new(cells: &'a mut Buffer, scene: &'a mut Scene) -> Self {
        Self { cells, scene }
    }

    /// The whole screen, or the layer above it.
    pub(crate) const fn area(&self) -> Rect {
        self.cells.area
    }

    pub(crate) const fn buffer_mut(&mut self) -> &mut Buffer {
        self.cells
    }

    pub(crate) fn render_widget(&mut self, widget: impl Widget, area: Rect) {
        widget.render(area, self.cells);
    }

    /// Writes `text` from the left of `row`, as far as it fits.
    pub(crate) fn write(&mut self, row: Rect, text: &str, style: Style) {
        if !row.is_empty() {
            let room = usize::from(row.width);
            self.cells.set_stringn(row.x, row.y, text, room, style);
        }
    }

    /// Writes `line` from the left of `row`, as far as it fits.
    pub(crate) fn line(&mut self, row: Rect, line: &Line<'_>) {
        if !row.is_empty() {
            self.cells.set_line(row.x, row.y, line, row.width);
        }
    }

    /// Adds a moving part; what lies outside the screen is left out.
    pub(crate) fn part(&mut self, area: Rect, paint: Paint, marks: impl IntoIterator<Item = Mark>) {
        if area.is_empty() || area != self.on_screen(area) {
            return;
        }
        let first = self.scene.marks.len();
        self.scene.marks.extend(marks);
        self.scene.parts.push(Part {
            area,
            paint,
            first,
            count: self.scene.marks.len() - first,
        });
    }

    /// Adds a light behind what `light.area` shows.
    pub(crate) fn light(&mut self, light: Light) {
        let area = self.on_screen(light.area);
        if !area.is_empty() {
            self.scene.lights.push(Light { area, ..light });
        }
    }

    /// Adds a number in large digits.
    pub(crate) fn figure(&mut self, figure: Figure) {
        if !figure.area.is_empty() && figure.area == self.on_screen(figure.area) {
            self.scene.figures.push(figure);
        }
    }

    /// Adds a fan that turns.
    pub(crate) fn wheel(&mut self, wheel: Wheel) {
        self.scene.wheels.push(wheel);
    }

    /// Says what a click on `area` does.
    pub(crate) fn hit(&mut self, area: Rect, hit: Hit) {
        let area = self.on_screen(area);
        if !area.is_empty() {
            self.scene.hits.push((area, hit));
        }
    }

    /// Says that this is `tab`, whose keys work now.
    pub(crate) const fn shows(&mut self, tab: Tab) {
        self.scene.tab = Some(tab);
    }

    /// Lets nothing drawn so far take a click: a question stands above it.
    pub(crate) fn cover(&mut self) {
        self.scene.hits.clear();
        self.scene.keys.clear();
        self.scene.covered = true;
    }

    /// Says how many pages lie above and below the one shown.
    pub(crate) const fn pages(&mut self, above: usize, below: usize) {
        self.scene.pages = Pages { above, below };
    }

    /// Lets `area` light up when `key` is pressed.
    pub(crate) fn key(&mut self, area: Rect, key: KeyCode, light: Rgb) {
        self.scene.keys.push(KeyCap { area, key, light });
    }

    /// Puts something above the view: `draw` draws it on a canvas that ends
    /// where `area` does.
    pub(crate) fn layer(
        &mut self,
        of: impl Into<String>,
        above: Above,
        area: Rect,
        draw: impl FnOnce(&mut Canvas<'_>),
    ) {
        let area = self.on_screen(area);
        if area.is_empty() {
            return;
        }
        let mut cells = Buffer::empty(area);
        draw(&mut Canvas::new(&mut cells, self.scene));
        self.scene.layers.push(Layer {
            of: of.into(),
            above,
            cells,
        });
    }

    /// Gives a blank stretch to the northern lights, unless it is too low
    /// for them; a screen has one.
    pub(crate) fn sky(&mut self, sky: Sky) {
        let area = self.on_screen(sky.area);
        if area.height >= LOWEST_SKY {
            self.scene.sky = Some(Sky { area, ..sky });
        }
    }

    pub(crate) const fn brand(&mut self, brand: Brand) {
        self.scene.brand = Some(brand);
    }

    /// Lets `area` flash with every new reading.
    pub(crate) const fn pulse(&mut self, area: Rect) {
        self.scene.pulse = Some(area);
    }

    /// What the scene holds now, to [take back](Self::take_back) what is
    /// drawn from here on.
    pub(crate) const fn mark(&self) -> SceneMark {
        SceneMark {
            parts: self.scene.parts.len(),
            marks: self.scene.marks.len(),
            lights: self.scene.lights.len(),
            figures: self.scene.figures.len(),
            wheels: self.scene.wheels.len(),
            keys: self.scene.keys.len(),
            layers: self.scene.layers.len(),
            hits: self.scene.hits.len(),
        }
    }

    /// Clears `area` and forgets everything that was added since `mark`.
    pub(crate) fn take_back(&mut self, mark: &SceneMark, area: Rect) {
        self.scene.parts.truncate(mark.parts);
        self.scene.marks.truncate(mark.marks);
        self.scene.lights.truncate(mark.lights);
        self.scene.figures.truncate(mark.figures);
        self.scene.wheels.truncate(mark.wheels);
        self.scene.keys.truncate(mark.keys);
        self.scene.layers.truncate(mark.layers);
        self.scene.hits.truncate(mark.hits);
        Clear.render(area, self.cells);
    }

    fn on_screen(&self, area: Rect) -> Rect {
        area.intersection(self.cells.area)
    }
}

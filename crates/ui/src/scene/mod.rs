//! What a view draws on.
//!
//! A [`Canvas`] takes a view apart while it is drawn. Text and lines go
//! straight into the cells. Everything that moves is noted in the [`Scene`]
//! instead: a bar's fill, a chart's columns, the light behind the selected
//! row, a key that lights up when it is pressed, a message sliding in. The
//! stage paints those over the cells, frame by frame. No view knows about
//! motion.

mod paint;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;

use crate::color::Rgb;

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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyCap {
    pub area: Rect,
    pub name: String,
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
    pub area: Rect,
    /// Its cells, from its own corner.
    pub cells: Buffer,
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
    /// Whether a meteor falls now and then.
    pub meteors: bool,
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

/// The upper half of a cell; the lower half is its background.
pub(crate) const HALF: &str = "▀";
/// A star of the sky.
pub(crate) const STAR: &str = "·";

/// Everything on a screen that is not plain cells.
#[derive(Debug, Default)]
pub(crate) struct Scene {
    pub parts: Vec<Part>,
    pub marks: Vec<Mark>,
    pub lights: Vec<Light>,
    pub figures: Vec<Figure>,
    pub keys: Vec<KeyCap>,
    pub layers: Vec<Layer>,
    pub sky: Option<Sky>,
    pub brand: Option<Brand>,
    /// The cells that flash with every new reading.
    pub pulse: Option<Rect>,
}

impl Scene {
    /// Empties it and keeps its room.
    pub(crate) fn clear(&mut self) {
        self.parts.clear();
        self.marks.clear();
        self.lights.clear();
        self.figures.clear();
        self.keys.clear();
        self.layers.clear();
        self.sky = None;
        self.brand = None;
        self.pulse = None;
    }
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

    /// The whole screen.
    pub(crate) const fn area(&self) -> Rect {
        self.cells.area
    }

    pub(crate) const fn buffer_mut(&mut self) -> &mut Buffer {
        self.cells
    }

    pub(crate) fn render_widget(&mut self, widget: impl Widget, area: Rect) {
        widget.render(area, self.cells);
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

    /// Says that `area` names the key `name`.
    pub(crate) fn key(&mut self, area: Rect, name: &str, light: Rgb) {
        self.scene.keys.push(KeyCap {
            area,
            name: name.to_owned(),
            light,
        });
    }

    /// Puts something above the view: `draw` fills its cells, which begin
    /// at its own corner.
    pub(crate) fn layer(
        &mut self,
        of: impl Into<String>,
        above: Above,
        area: Rect,
        draw: impl FnOnce(&mut Buffer),
    ) {
        let area = self.on_screen(area);
        if area.is_empty() {
            return;
        }
        let mut cells = Buffer::empty(Rect::new(0, 0, area.width, area.height));
        draw(&mut cells);
        self.scene.layers.push(Layer {
            of: of.into(),
            above,
            area,
            cells,
        });
    }

    /// Gives a blank stretch to the northern lights; a screen has one.
    pub(crate) fn sky(&mut self, sky: Sky) {
        let area = self.on_screen(sky.area);
        if !area.is_empty() {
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

    fn on_screen(&self, area: Rect) -> Rect {
        area.intersection(self.cells.area)
    }
}

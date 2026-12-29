//! What the position editor shows and how it reacts, without a window: everything goes in as coordinates and keys, and
//! comes out as an image and an [`Action`].

use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, PixmapPaint, Point, Rect,
    SpreadMode, Stroke, Transform,
};

use crate::config::{Color, Config, Provider};
use crate::events::SegmentKey;
use crate::overlay::Monitor;
use crate::position::{Position, Target, Vertical};
use crate::render::{Area, Look, Renderer, crop, paint, rounded_rect};
use crate::subtitle::Line;

const WINDOW: Color = Color([24, 26, 31, 255]);
const TEXT: Color = Color([236, 238, 242, 255]);
const DIMMED: Color = Color([160, 167, 180, 255]);
const DISABLED: Color = Color([112, 118, 130, 255]);
const BUTTON: Color = Color([48, 52, 62, 255]);
const BUTTON_HOT: Color = Color([64, 70, 83, 255]);
const ACCENT: Color = Color([72, 128, 255, 255]);
const ACCENT_HOT: Color = Color([104, 151, 255, 255]);
const PROBLEM: Color = Color([255, 138, 128, 255]);
const GUIDE: Color = Color([255, 255, 255, 26]);
const FRAME: Color = Color([255, 255, 255, 60]);

/// Logical pixels.
const PADDING: f32 = 20.0;
const HEADER: f32 = 72.0;
const FOOTER: f32 = 98.0;
/// How near to the middle a dragged subtitle jumps to it.
const SNAP: f32 = 7.0;
/// How far the pointer moves before a click becomes a drag.
const SLACK: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Redraw,
    Save,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    /// To the middle from side to side.
    Center,
    Reset,
    /// The other sample text.
    Sample,
    Save,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Reset,
    Cancel,
    Save,
}

impl Button {
    /// From left to right.
    const ALL: [Self; 3] = [Self::Reset, Self::Cancel, Self::Save];

    fn text(self) -> &'static str {
        match self {
            Self::Reset => "Reset",
            Self::Cancel => "Cancel",
            Self::Save => "Save",
        }
    }
}

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hover {
    Nothing,
    Subtitle,
    Button,
}

/// The pointer holds the subtitle.
struct Grab {
    /// From the subtitle's corner to the pointer.
    offset: (f32, f32),
    start: (f32, f32),
    is_moving: bool,
}

pub struct View {
    target: Target,
    /// The real thing that the canvas stands for.
    frame: Monitor,
    max_width: f32,
    max_height: f32,
    look: Look,
    samples: [Line; 2],
    sample: usize,
    renderer: Renderer,

    default: Position,
    saved: Position,
    position: Position,

    /// Of the window, in physical pixels, and how many of them a logical pixel has.
    size: (u32, u32),
    scale: f32,
    canvas: Canvas,
    /// Everything that stays the same while the subtitle moves.
    backdrop: Option<Pixmap>,
    /// The subtitle in the size of the canvas.
    subtitle: Option<Pixmap>,

    pointer: Option<(f32, f32)>,
    grab: Option<Grab>,
    pressed: Option<Button>,
    /// Bigger steps with the keyboard, no jumps with the pointer.
    shift: bool,
    problem: Option<String>,
}

impl View {
    pub fn new(target: Target, config: &Config, frame: Monitor, renderer: Renderer) -> Self {
        let (o, c) = (&config.overlay, &config.camera);
        let (max_width, max_height, original, translation) = match target {
            Target::Screen => (
                o.max_width,
                o.max_height,
                o.show_original,
                o.show_translation,
            ),
            Target::Camera => (
                c.max_width,
                c.max_height,
                c.show_original,
                c.show_translation,
            ),
        };
        let has_translation = config.translate.provider != Provider::None || !original;
        let sample = |source: &str, translation: &str| Line {
            key: SegmentKey { id: 0, rev: 0 },
            source: source.into(),
            translation: has_translation.then(|| translation.into()),
            is_final: true,
        };
        let position = target.position(config);
        Self {
            target,
            frame,
            max_width,
            max_height,
            look: Look {
                original,
                translation,
                ..Look::default()
            },
            samples: [
                sample("안녕하세요, 여러분!", "Hello, everyone!"),
                sample(
                    "말이 길어지면 자막이 이렇게 넓어지고, 한 줄에 다 들어가지 않으면 다음 줄로 이어집니다. 그래도 화면 밖으로 나가지 않습니다.",
                    "Longer sentences make the subtitle wider and then taller, but it always stays inside the picture.",
                ),
            ],
            sample: 0,
            renderer,
            default: target.default_position(config),
            saved: position,
            position,
            size: (0, 0),
            scale: 1.0,
            canvas: Canvas::NONE,
            backdrop: None,
            subtitle: None,
            pointer: None,
            grab: None,
            pressed: None,
            shift: false,
            problem: None,
        }
    }

    pub fn position(&self) -> Position {
        self.position
    }

    pub fn is_changed(&self) -> bool {
        self.position != self.saved
    }

    /// Says why the position was not saved, and stays open.
    pub fn set_problem(&mut self, problem: String) {
        self.problem = Some(problem);
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        if (self.size, self.scale) == ((width, height), scale) {
            return;
        }
        (self.size, self.scale) = ((width, height), scale);
        self.grab = None;
        self.canvas = self.fit_canvas();
        self.backdrop = None;
        self.subtitle = self.draw_subtitle();
    }

    /// As large as the window allows, in the shape of the real frame.
    fn fit_canvas(&self) -> Canvas {
        let px = |logical: f32| logical * self.scale;
        let room = (
            self.size.0 as f32 - 2.0 * px(PADDING),
            self.size.1 as f32 - px(HEADER) - px(FOOTER),
        );
        let frame = (self.frame.width as f32, self.frame.height as f32);
        let zoom = (room.0 / frame.0).min(room.1 / frame.1);
        let (width, height) = ((frame.0 * zoom).floor(), (frame.1 * zoom).floor());
        if width < 1.0 || height < 1.0 {
            return Canvas::NONE;
        }
        Canvas {
            left: (px(PADDING) + (room.0 - width) / 2.0).round(),
            top: (px(HEADER) + (room.1 - height) / 2.0).round(),
            width,
            height,
        }
    }

    /// Canvas pixels per pixel of the real frame.
    fn zoom(&self) -> f32 {
        self.canvas.width / self.frame.width as f32
    }

    fn draw_subtitle(&mut self) -> Option<Pixmap> {
        let area = Area {
            width: (self.canvas.width * self.max_width) as u32,
            max_height: (self.canvas.height * self.max_height) as u32,
            scale: self.frame.scale * self.zoom(),
        };
        let line = &self.samples[self.sample];
        crop(&self.renderer.render([line].into_iter(), area, self.look)?)
    }

    /// What the subtitle leaves free of the canvas.
    fn room(&self) -> (f32, f32) {
        let size = self
            .subtitle
            .as_ref()
            .map_or((0, 0), |s| (s.width(), s.height()));
        (
            (self.canvas.width - size.0 as f32).max(0.0),
            (self.canvas.height - size.1 as f32).max(0.0),
        )
    }

    /// The corner of the subtitle on the canvas.
    fn corner(&self) -> (f32, f32) {
        let room = self.room();
        let top = match self.position.y {
            Vertical::At(y) => room.1 * y,
            Vertical::Margin(margin) => (margin * self.frame.scale * self.zoom()).min(room.1),
        };
        (room.0 * self.position.x, top)
    }

    /// The subtitle in the window.
    fn subtitle_rect(&self) -> Option<Rect> {
        let subtitle = self.subtitle.as_ref()?;
        let (left, top) = self.corner();
        Rect::from_xywh(
            self.canvas.left + left,
            self.canvas.top + top,
            subtitle.width() as f32,
            subtitle.height() as f32,
        )
    }

    fn move_corner(&mut self, left: f32, top: f32) {
        let room = self.room();
        // A subtitle as large as the canvas cannot be moved.
        let share = |at: f32, room: f32| (room >= 1.0).then(|| (at / room).clamp(0.0, 1.0));
        if let Some(x) = share(left, room.0) {
            self.position.x = x;
        }
        if let Some(y) = share(top, room.1) {
            self.position.y = Vertical::At(y);
        }
        self.problem = None;
    }

    pub fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    pub fn hover(&self) -> Hover {
        let Some((x, y)) = self.pointer else {
            return Hover::Nothing;
        };
        if self.grab.is_some() || contains(self.subtitle_rect(), x, y) {
            Hover::Subtitle
        } else if self.button_at(x, y).is_some_and(|b| self.is_enabled(b)) {
            Hover::Button
        } else {
            Hover::Nothing
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.grab.is_some()
    }

    pub fn pointer_moved(&mut self, x: f32, y: f32) -> Action {
        let hot = |v: &Self| v.pointer.and_then(|(x, y)| v.button_at(x, y));
        let was_hot = hot(self);
        self.pointer = Some((x, y));
        let slack = SLACK * self.scale;
        let Some(grab) = &mut self.grab else {
            let is_same = was_hot == hot(self);
            return if is_same {
                Action::Nothing
            } else {
                Action::Redraw
            };
        };
        let moved = (x - grab.start.0).abs().max((y - grab.start.1).abs());
        if !grab.is_moving && moved < slack {
            return Action::Nothing;
        }
        grab.is_moving = true;
        let offset = grab.offset;
        let room = self.room();
        let snap = |at: f32, room: f32| {
            let is_near = (at - room / 2.0).abs() < SNAP * self.scale;
            if is_near && !self.shift {
                room / 2.0
            } else {
                at
            }
        };
        let left = snap(x - offset.0 - self.canvas.left, room.0);
        let top = snap(y - offset.1 - self.canvas.top, room.1);
        self.move_corner(left, top);
        Action::Redraw
    }

    pub fn pointer_left(&mut self) -> Action {
        if self.grab.is_some() {
            return Action::Nothing; // systems report where it is as long as the button is down
        }
        self.pointer = None;
        Action::Redraw
    }

    pub fn pointer_pressed(&mut self) -> Action {
        let Some((x, y)) = self.pointer else {
            return Action::Nothing;
        };
        self.pressed = self.button_at(x, y);
        if let Some(rect) = self.subtitle_rect()
            && contains(Some(rect), x, y)
        {
            self.grab = Some(Grab {
                offset: (x - rect.left(), y - rect.top()),
                start: (x, y),
                is_moving: false,
            });
        }
        Action::Redraw
    }

    pub fn pointer_released(&mut self) -> Action {
        self.grab = None;
        let over = self.pointer.and_then(|(x, y)| self.button_at(x, y));
        match self.pressed.take().filter(|b| over == Some(*b)) {
            Some(Button::Reset) => self.key(Key::Reset),
            Some(Button::Cancel) => Action::Cancel,
            Some(Button::Save) => self.key(Key::Save),
            None => Action::Redraw,
        }
    }

    /// The window lost the focus: nothing is held any longer.
    pub fn let_go(&mut self) -> Action {
        self.grab = None;
        self.pressed = None;
        self.shift = false;
        Action::Redraw
    }

    pub fn key(&mut self, key: Key) -> Action {
        // In pixels of the real frame.
        let step = if self.shift { 10.0 } else { 1.0 } * self.zoom();
        let (left, top) = self.corner();
        match key {
            Key::Left => self.nudge(left - step, top, true),
            Key::Right => self.nudge(left + step, top, true),
            Key::Up => self.nudge(left, top - step, false),
            Key::Down => self.nudge(left, top + step, false),
            Key::Center => {
                self.position.x = 0.5;
                self.problem = None;
            }
            Key::Reset => {
                self.position = self.default;
                self.problem = None;
            }
            Key::Sample => {
                self.sample = (self.sample + 1) % self.samples.len();
                self.grab = None;
                self.subtitle = self.draw_subtitle();
            }
            // Nothing to save: neither write nor close, as this may be the Enter that started the program.
            Key::Save if !self.is_changed() => return Action::Nothing,
            Key::Save => return Action::Save,
            Key::Cancel => return Action::Cancel,
        }
        Action::Redraw
    }

    /// Moves in one direction, and leaves the other exactly as it is.
    fn nudge(&mut self, left: f32, top: f32, is_sideways: bool) {
        let old = self.position;
        self.move_corner(left, top);
        if is_sideways {
            self.position.y = old.y;
        } else {
            self.position.x = old.x;
        }
    }

    fn is_enabled(&self, button: Button) -> bool {
        match button {
            Button::Reset => self.position != self.default,
            Button::Cancel => true,
            Button::Save => self.is_changed(),
        }
    }

    fn button_rect(&self, button: Button) -> Option<Rect> {
        let px = |logical: f32| logical * self.scale;
        let (width, height, gap) = (px(92.0), px(34.0), px(10.0));
        let from_right = Button::ALL.iter().rev().position(|b| *b == button)? as f32;
        let right = self.size.0 as f32 - px(PADDING) - from_right * (width + gap);
        let bottom = self.size.1 as f32 - px(PADDING);
        Rect::from_ltrb(right - width, bottom - height, right, bottom)
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Button> {
        let mut buttons = Button::ALL.into_iter();
        buttons.find(|b| contains(self.button_rect(*b), x, y))
    }

    /// The whole window. None: it has no size.
    pub fn draw(&mut self) -> Option<Pixmap> {
        if self.backdrop.is_none() {
            self.backdrop = self.draw_backdrop();
        }
        let mut image = self.backdrop.clone()?;
        let px = |logical: f32| logical * self.scale;
        let at = Transform::identity();

        // Lines through the middle where the subtitle is exactly there.
        let thin = Stroke {
            width: px(1.0).max(1.0),
            ..Stroke::default()
        };
        let canvas = self.canvas;
        let middle = |a: f32, b: f32| ((a + b) / 2.0).round();
        let (x, y) = (
            middle(canvas.left, canvas.right()),
            middle(canvas.top, canvas.bottom()),
        );
        for (is_there, from, to) in [
            (
                self.position.x == 0.5,
                (x, canvas.top),
                (x, canvas.bottom()),
            ),
            (
                self.position.y == Vertical::At(0.5),
                (canvas.left, y),
                (canvas.right(), y),
            ),
        ] {
            if is_there && let Some(line) = line(from, to) {
                image.stroke_path(&line, &paint(ACCENT), &thin, at, None);
            }
        }

        if let (Some(subtitle), Some(rect)) = (&self.subtitle, self.subtitle_rect()) {
            let (left, top) = (rect.left().round() as i32, rect.top().round() as i32);
            image.draw_pixmap(
                left,
                top,
                subtitle.as_ref(),
                &PixmapPaint::default(),
                at,
                None,
            );
            if let Some(outline) = rounded_rect(
                Rect::from_xywh(left as f32, top as f32, rect.width(), rect.height())?,
                px(4.0),
            ) {
                let mut outline_stroke = thin.clone();
                if self.hover() == Hover::Subtitle {
                    outline_stroke.width *= 2.0;
                }
                image.stroke_path(&outline, &paint(ACCENT_HOT), &outline_stroke, at, None);
            }
        }

        let hint = "Drag the subtitle to where you want it.";
        let (text, color) = match &self.problem {
            Some(problem) => (problem.as_str(), PROBLEM),
            None => (hint, DIMMED),
        };
        if let Some(label) = self.renderer.label(text, px(13.0), 400, color) {
            draw_at(&mut image, &label, px(PADDING), px(41.0));
        }

        let buttons_left = self.button_rect(Button::Reset)?.left();
        let y = match self.position.y {
            Vertical::At(y) => format!("{y:.4}"),
            Vertical::Margin(_) => format!("\"{}\"", crate::config::MARGIN_TOP),
        };
        let numbers = format!("position_x = {:.4}    position_y = {y}", self.position.x);
        if let Some(label) = self.renderer.label(&numbers, px(13.0), 400, TEXT)
            && px(PADDING) + label.width() as f32 + px(10.0) < buttons_left
        {
            let top = self.size.1 as f32 - px(PADDING) - px(17.0) - label.height() as f32 / 2.0;
            draw_at(&mut image, &label, px(PADDING), top);
        }

        for button in Button::ALL {
            self.draw_button(&mut image, button)?;
        }
        Some(image)
    }

    fn draw_button(&mut self, image: &mut Pixmap, button: Button) -> Option<()> {
        let rect = self.button_rect(button)?;
        let is_enabled = self.is_enabled(button);
        let is_hot = is_enabled
            && self
                .pointer
                .is_some_and(|(x, y)| contains(Some(rect), x, y));
        let is_accented = button == Button::Save && is_enabled;
        let fill = match (is_accented, is_hot) {
            (true, false) => ACCENT,
            (true, true) => ACCENT_HOT,
            (false, false) => BUTTON,
            (false, true) => BUTTON_HOT,
        };
        let at = Transform::identity();
        let shape = rounded_rect(rect, 7.0 * self.scale)?;
        image.fill_path(&shape, &paint(fill), FillRule::Winding, at, None);
        let color = if is_enabled { TEXT } else { DISABLED };
        let size = 14.0 * self.scale;
        let label = self.renderer.label(button.text(), size, 600, color)?;
        let left = rect.left() + (rect.width() - label.width() as f32) / 2.0;
        let top = rect.top() + (rect.height() - label.height() as f32) / 2.0;
        draw_at(image, &label, left, top);
        Some(())
    }

    fn draw_backdrop(&mut self) -> Option<Pixmap> {
        let mut image = Pixmap::new(self.size.0, self.size.1)?;
        let Color([r, g, b, _]) = WINDOW;
        image.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
        let scale = self.scale;
        let px = |logical: f32| logical * scale;

        let what = match self.target {
            Target::Screen => "Subtitles on the screen",
            Target::Camera => "Subtitles in the camera picture",
        };
        let title = format!("{what} ({} × {})", self.frame.width, self.frame.height);
        if let Some(label) = self.renderer.label(&title, px(18.0), 600, TEXT) {
            draw_at(&mut image, &label, px(PADDING), px(14.0));
        }

        // As many hints as fit, the important ones first.
        let mut left = px(PADDING);
        for hint in [
            "Enter: save",
            "Esc: cancel",
            "Arrows: 1 px, with Shift 10 px",
            "R: reset",
            "C: center",
            "T: longer or shorter text",
            "Shift while dragging: no snapping",
        ] {
            let Some(label) = self.renderer.label(hint, px(12.0), 400, DIMMED) else {
                continue;
            };
            if left + label.width() as f32 > self.size.0 as f32 - px(PADDING) {
                break;
            }
            let top = self.size.1 as f32 - px(FOOTER) + px(12.0);
            draw_at(&mut image, &label, left, top);
            left += label.width() as f32 + px(18.0);
        }

        if self.canvas != Canvas::NONE {
            draw_scene(&mut image, self.canvas, self.target, scale)?;
        }
        Some(image)
    }
}

/// The preview's place in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Canvas {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Canvas {
    /// There is no room for one.
    const NONE: Self = Self {
        left: 0.0,
        top: 0.0,
        width: 1.0,
        height: 1.0,
    };

    fn right(self) -> f32 {
        self.left + self.width
    }

    fn bottom(self) -> f32 {
        self.top + self.height
    }
}

fn contains(rect: Option<Rect>, x: f32, y: f32) -> bool {
    rect.is_some_and(|r| (r.left()..r.right()).contains(&x) && (r.top()..r.bottom()).contains(&y))
}

fn draw_at(image: &mut Pixmap, what: &Pixmap, left: f32, top: f32) {
    let (left, top) = (left.round() as i32, top.round() as i32);
    let (paint, at) = (PixmapPaint::default(), Transform::identity());
    image.draw_pixmap(left, top, what.as_ref(), &paint, at, None);
}

fn line(from: (f32, f32), to: (f32, f32)) -> Option<tiny_skia::Path> {
    let mut path = PathBuilder::new();
    path.move_to(from.0, from.1);
    path.line_to(to.0, to.1);
    path.finish()
}

/// Something to place the subtitle against: a desktop with two windows, or somebody in front of a camera. With lines at
/// the thirds.
fn draw_scene(image: &mut Pixmap, canvas: Canvas, target: Target, scale: f32) -> Option<()> {
    let at = Transform::identity();
    let (from, to) = match target {
        Target::Screen => ([46, 66, 104], [26, 32, 52]),
        Target::Camera => ([98, 104, 112], [58, 62, 70]),
    };
    let stop = |place, [r, g, b]: [u8; 3]| {
        GradientStop::new(place, tiny_skia::Color::from_rgba8(r, g, b, 255))
    };
    let shader = LinearGradient::new(
        Point::from_xy(canvas.left, canvas.top),
        Point::from_xy(canvas.right(), canvas.bottom()),
        vec![stop(0.0, from), stop(1.0, to)],
        SpreadMode::Pad,
        at,
    )?;
    let gradient = Paint {
        shader,
        ..Paint::default()
    };
    let whole = Rect::from_ltrb(canvas.left, canvas.top, canvas.right(), canvas.bottom())?;
    image.fill_rect(whole, &gradient, at, None);

    let (width, height) = (canvas.width, canvas.height);
    // In shares of the canvas.
    let part = |left: f32, top: f32, right: f32, bottom: f32| {
        Rect::from_ltrb(
            canvas.left + left * width,
            canvas.top + top * height,
            canvas.left + right * width,
            canvas.top + bottom * height,
        )
    };
    let mut shape = |rect: Rect, radius: f32, color: Color| {
        if let Some(path) = rounded_rect(rect, radius) {
            image.fill_path(&path, &paint(color), FillRule::Winding, at, None);
        }
    };
    match target {
        Target::Screen => {
            let (pane, bar) = (Color([255, 255, 255, 20]), Color([255, 255, 255, 28]));
            for (left, top, right, bottom) in [(0.07, 0.14, 0.58, 0.80), (0.63, 0.24, 0.93, 0.80)] {
                shape(part(left, top, right, bottom)?, 6.0 * scale, pane);
                shape(part(left, top, right, top + 0.05)?, 6.0 * scale, bar);
            }
            shape(part(0.0, 0.95, 1.0, 1.0)?, 0.0, bar);
        }
        Target::Camera => {
            // In shares of the height, so that the head is round in every format.
            let (center, unit) = (canvas.left + width / 2.0, height);
            let person = Color([32, 35, 42, 255]);
            let head = 0.13 * unit;
            let top = canvas.top + 0.24 * unit;
            shape(
                Rect::from_xywh(center - head, top, 2.0 * head, 2.3 * head)?,
                head,
                person,
            );
            // Cut off at the lower edge.
            let shoulders = (0.30 * unit).min(width / 2.0);
            let (left, right) = (center - shoulders, center + shoulders);
            let (top, bottom) = (canvas.top + 0.60 * unit, canvas.bottom());
            let mut body = PathBuilder::new();
            body.move_to(left, bottom);
            body.quad_to(left, top, center, top);
            body.quad_to(right, top, right, bottom);
            body.close();
            image.fill_path(&body.finish()?, &paint(person), FillRule::Winding, at, None);
        }
    }

    let thin = Stroke {
        width: scale.max(1.0),
        ..Stroke::default()
    };
    for i in 1..3 {
        let x = (canvas.left + width * i as f32 / 3.0).round();
        let y = (canvas.top + height * i as f32 / 3.0).round();
        for (from, to) in [
            ((x, canvas.top), (x, canvas.bottom())),
            ((canvas.left, y), (canvas.right(), y)),
        ] {
            image.stroke_path(&line(from, to)?, &paint(GUIDE), &thin, at, None);
        }
    }
    let border = PathBuilder::from_rect(whole);
    image.stroke_path(&border, &paint(FRAME), &thin, at, None);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Monitor = Monitor {
        width: 1920,
        height: 1080,
        scale: 1.0,
    };

    fn view_of(target: Target, text: &str, frame: Monitor) -> View {
        let config = Config::parse(text).unwrap();
        let renderer = Renderer::new(config.style.clone(), "ko").unwrap();
        let mut view = View::new(target, &config, frame, renderer);
        view.resize(960, 700, 1.0);
        view
    }

    fn view(target: Target) -> View {
        view_of(target, "", HD)
    }

    fn center(rect: Rect) -> (f32, f32) {
        (
            (rect.left() + rect.right()) / 2.0,
            (rect.top() + rect.bottom()) / 2.0,
        )
    }

    /// Presses in the middle of the subtitle, moves by this much and lets go.
    fn drag(view: &mut View, by: (f32, f32)) {
        let (x, y) = center(view.subtitle_rect().unwrap());
        view.pointer_moved(x, y);
        view.pointer_pressed();
        assert!(view.is_dragging());
        view.pointer_moved(x + by.0 / 2.0, y + by.1 / 2.0);
        assert_eq!(view.pointer_moved(x + by.0, y + by.1), Action::Redraw);
        view.pointer_released();
        assert!(!view.is_dragging());
    }

    fn click(view: &mut View, button: Button) -> Action {
        let (x, y) = center(view.button_rect(button).unwrap());
        view.pointer_moved(x, y);
        view.pointer_pressed();
        view.pointer_released()
    }

    #[test]
    fn the_canvas_has_the_shape_of_the_frame_in_any_window() {
        for frame in [
            HD,
            Monitor {
                width: 1080,
                height: 1920,
                scale: 2.0,
            },
        ] {
            let mut view = view_of(Target::Screen, "", frame);
            for (width, height, scale) in [(960, 700, 1.0), (2400, 900, 2.0), (500, 1400, 1.0)] {
                view.resize(width, height, scale);
                let canvas = view.canvas;
                let shape = canvas.width / canvas.height;
                let expected = frame.width as f32 / frame.height as f32;
                assert!((shape / expected - 1.0).abs() < 0.02, "{shape} {expected}");
                assert!(canvas.left >= 0.0 && canvas.right() <= width as f32);
                assert!(canvas.top >= HEADER * scale);
                assert!(canvas.bottom() <= height as f32 - FOOTER * scale + 1.0);
                let image = view.draw().unwrap();
                assert_eq!((image.width(), image.height()), (width, height));
            }
            // Too small for anything, and minimized.
            for (width, height) in [(30, 20), (200, 171), (0, 0), (1, 1)] {
                view.resize(width, height, 1.0);
                assert_eq!(view.draw().is_some(), width > 0);
                view.key(Key::Left);
                view.pointer_moved(0.0, 0.0);
                view.pointer_pressed();
                view.pointer_released();
            }
        }
    }

    #[test]
    fn the_preview_is_where_the_real_one_will_be() {
        for (target, text) in [
            (Target::Screen, ""),
            (Target::Camera, ""),
            (
                Target::Screen,
                "[overlay]\nposition_x = 0.2\nposition_y = 0.9",
            ),
            (Target::Camera, "[camera]\nposition_x = 1.0"),
        ] {
            let config = Config::parse(text).unwrap();
            let view = view_of(target, text, HD);
            let mut renderer = Renderer::new(config.style.clone(), "ko").unwrap();
            let area = Area {
                width: (1920.0 * view.max_width) as u32,
                max_height: (1080.0 * view.max_height) as u32,
                scale: 1.0,
            };
            let lines = [&view.samples[0]];
            let image = renderer.render(lines.into_iter(), area, view.look);
            let real = crop(&image.unwrap()).unwrap();
            let size = (real.width(), real.height());
            let real = target.position(&config).origin((1920, 1080), size, 1.0);
            let (shown, zoom) = (view.corner(), view.zoom());
            assert!((shown.0 / zoom - real.0 as f32).abs() < 4.0, "{target:?}");
            assert!((shown.1 / zoom - real.1 as f32).abs() < 4.0, "{target:?}");
        }
    }

    #[test]
    fn dragging_moves_the_subtitle_and_what_is_drawn() {
        let mut view = view(Target::Camera);
        let before = view.subtitle_rect().unwrap();
        let first = view.draw().unwrap();
        drag(&mut view, (-150.0, -120.0));
        let after = view.subtitle_rect().unwrap();
        assert!((before.left() - after.left() - 150.0).abs() < 0.5);
        assert!((before.top() - after.top() - 120.0).abs() < 0.5);
        assert!(view.is_changed());
        let second = view.draw().unwrap();
        // The box is dark where there was none, and gone from where it was.
        let pixel = |image: &Pixmap, rect: Rect| {
            let y = center(rect).1 as u32;
            image.pixel(rect.left() as u32 + 8, y).unwrap()
        };
        assert_ne!(pixel(&first, after), pixel(&second, after));
        assert_ne!(pixel(&first, before), pixel(&second, before));

        // Out of the window: it stops at the edge.
        drag(&mut view, (-5000.0, 5000.0));
        assert_eq!(view.position().x, 0.0);
        assert_eq!(view.position().y, Vertical::At(1.0));
    }

    #[test]
    fn clicks_do_not_move_anything() {
        let mut view = view(Target::Screen);
        let (x, y) = center(view.subtitle_rect().unwrap());
        view.pointer_moved(x, y);
        assert_eq!(view.hover(), Hover::Subtitle);
        view.pointer_pressed();
        assert_eq!(view.pointer_moved(x + 1.0, y - 1.0), Action::Nothing);
        view.pointer_released();
        // Beside the subtitle, dragging does nothing.
        view.pointer_moved(view.canvas.left + 5.0, view.canvas.bottom() - 5.0);
        view.pointer_pressed();
        view.pointer_moved(x, y);
        view.pointer_released();
        assert!(!view.is_changed());
    }

    #[test]
    fn the_middle_attracts_unless_shift_is_held() {
        let text = "[camera]\nposition_x = 0.3\nposition_y = 0.2";
        let mut view = view_of(Target::Camera, text, HD);
        let to_middle = view.room().0 * 0.2;
        drag(&mut view, (to_middle - 4.0, 0.0));
        assert_eq!(view.position().x, 0.5);
        let mut view = view_of(Target::Camera, text, HD);
        view.set_shift(true);
        drag(&mut view, (to_middle - 4.0, 0.0));
        let x = view.position().x;
        assert!(x != 0.5 && (x - 0.5).abs() < 0.02, "{x}");
    }

    #[test]
    fn arrow_keys_move_by_real_pixels() {
        let mut view = view(Target::Screen);
        let real = |v: &View| (v.corner().0 / v.zoom(), v.corner().1 / v.zoom());
        let start = real(&view);
        view.key(Key::Right);
        // The margin stays a margin as long as the height does not change.
        assert_eq!(view.position().y, Vertical::Margin(24.0));
        view.key(Key::Down);
        view.set_shift(true);
        view.key(Key::Right);
        view.key(Key::Down);
        let end = real(&view);
        assert!((end.0 - start.0 - 11.0).abs() < 0.1, "{start:?} {end:?}");
        assert!((end.1 - start.1 - 11.0).abs() < 0.1, "{start:?} {end:?}");
        for _ in 0..500 {
            view.key(Key::Up);
            view.key(Key::Left);
        }
        assert_eq!(view.corner(), (0.0, 0.0));
        view.key(Key::Center);
        assert_eq!(view.position().x, 0.5);
    }

    #[test]
    fn saving_needs_a_change_and_reset_goes_back_to_the_default() {
        let text = "[overlay]\nposition_x = 0.1\nposition_y = 0.1\nmargin_top = 40.0";
        let mut view = view_of(Target::Screen, text, HD);
        assert_eq!(view.key(Key::Save), Action::Nothing);
        assert_eq!(click(&mut view, Button::Save), Action::Nothing);
        assert_eq!(click(&mut view, Button::Reset), Action::Redraw);
        let default = Position {
            x: 0.5,
            y: Vertical::Margin(40.0),
        };
        assert_eq!(view.position(), default);
        assert_eq!(click(&mut view, Button::Save), Action::Save);
        assert_eq!(view.key(Key::Save), Action::Save);
        assert_eq!(click(&mut view, Button::Cancel), Action::Cancel);
        assert_eq!(view.key(Key::Cancel), Action::Cancel);
        // Pressed on a button and released elsewhere, or the other way around.
        let (x, y) = center(view.button_rect(Button::Save).unwrap());
        view.pointer_moved(x, y);
        view.pointer_pressed();
        view.pointer_moved(x, y - 200.0);
        assert_eq!(view.pointer_released(), Action::Redraw);
        view.pointer_pressed();
        view.pointer_moved(x, y);
        assert_eq!(view.pointer_released(), Action::Redraw);
    }

    #[test]
    fn the_other_text_is_wider_and_problems_are_shown() {
        let mut view = view(Target::Camera);
        let short = view.subtitle_rect().unwrap();
        view.key(Key::Sample);
        assert!(view.subtitle_rect().unwrap().width() > short.width() * 1.5);
        assert!(!view.is_changed());
        let before = view.draw().unwrap();
        view.set_problem("cannot save".into());
        assert_ne!(view.draw().unwrap(), before);
    }

    #[test]
    fn shows_only_what_the_settings_show() {
        let height = |text: &str| {
            let view = view_of(Target::Screen, text, HD);
            view.subtitle_rect().unwrap().height()
        };
        let translate = "[translate]\nprovider = \"deepl\"\n";
        let (one, two) = (height(""), height(translate));
        assert!(two > one * 1.4);
        let only = height("[overlay]\nshow_original = false");
        assert!(only < two && only > 0.0);
    }

    /// Writes `target/editor-*.png` to look at: `cargo test preview -- --ignored`
    #[test]
    #[ignore = "writes a picture for people"]
    fn preview() {
        for (target, name, scale) in [
            (Target::Screen, "screen", 1.0),
            (Target::Camera, "camera", 1.5),
        ] {
            let text = "[translate]\nprovider = \"deepl\"";
            let mut view = view_of(target, text, HD);
            view.resize((960.0 * scale) as u32, (700.0 * scale) as u32, scale);
            drag(&mut view, (40.0, -60.0));
            let path = format!("{}/target/editor-{name}.png", env!("CARGO_MANIFEST_DIR"));
            view.draw().unwrap().save_png(path).unwrap();
        }
    }
}

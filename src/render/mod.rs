//! Draws subtitle lines into a premultiplied RGBA image on the CPU. Only called when the text changes.

use anyhow::{Result, ensure};
use cosmic_text::{
    Attrs, Buffer, Command, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight,
    Wrap, fontdb,
};
use tiny_skia::{
    FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, PremultipliedColorU8, Rect,
    Stroke, Transform,
};

use crate::config::{Color, StyleConfig};
use crate::subtitle::Line;

/// The room for an image, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub width: u32,
    pub max_height: u32,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

/// What to draw of the lines, and where in the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The place of the box in the width of the area, as in [`Position`](crate::position::Position). An image that is put
    /// at the same share of its frame's width has its box there, too.
    pub align: f32,
    pub original: bool,
    pub translation: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            align: 0.5,
            original: true,
            translation: true,
        }
    }
}

pub struct Renderer {
    fonts: FontSystem,
    glyphs: SwashCache,
    style: StyleConfig,
}

/// A laid out row of text. Positions are relative to its top left corner.
struct Row {
    /// All outlines of the row; None if it has only pictures.
    outline: Option<Path>,
    pictures: Vec<(i32, i32, Pixmap)>,
    width: f32,
    height: f32,
    color: Color,
}

/// The rows of a sentence.
struct Block {
    source: Vec<Row>,
    translation: Vec<Row>,
}

impl Block {
    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.source.iter().chain(&self.translation)
    }

    fn height(&self) -> f32 {
        self.rows().map(|r| r.height).sum()
    }

    /// Drops rows from the start of the longer text until the rest fits. At least one row of each stays.
    fn shrink_to(&mut self, height: f32) {
        while self.height() > height {
            let longer = if self.source.len() >= self.translation.len() {
                &mut self.source
            } else {
                &mut self.translation
            };
            if longer.len() <= 1 {
                break;
            }
            longer.remove(0);
        }
    }
}

impl Renderer {
    /// Reads the list of installed fonts, which takes a moment. `locale` picks the shapes of shared Han characters.
    pub fn new(style: StyleConfig, locale: &str) -> Result<Self> {
        let mut db = fontdb::Database::new();
        // Replaced by fontconfig's choice on Linux.
        db.set_sans_serif_family(if cfg!(windows) {
            "Segoe UI"
        } else if cfg!(target_os = "macos") {
            "Helvetica Neue"
        } else {
            "Noto Sans"
        });
        db.load_system_fonts();
        ensure!(
            !db.is_empty(),
            "no fonts found: install some, for example Noto Sans and Noto Sans CJK"
        );
        if !style.font_family.is_empty() {
            let known = db
                .faces()
                .flat_map(|f| &f.families)
                .any(|(name, _)| name.eq_ignore_ascii_case(&style.font_family));
            if !known {
                log::warn!(
                    "style.font_family {:?} is not installed, using another font",
                    style.font_family
                );
            }
        }
        Ok(Self {
            fonts: FontSystem::new_with_locale_and_db(locale.into(), db),
            glyphs: SwashCache::new(),
            style,
        })
    }

    /// Draws the lines, oldest first, in an image of the area's width and just the height it takes. When there is not
    /// enough room, the oldest go first. None: nothing to show.
    pub fn render<'a>(
        &mut self,
        lines: impl DoubleEndedIterator<Item = &'a Line>,
        area: Area,
        look: Look,
    ) -> Option<Pixmap> {
        let style = self.style.clone();
        let px = |logical: f32| logical * area.scale;
        let padding = px(style.padding);
        // Pictures in buffers with an integer scale need sizes that are multiples of it.
        let multiple = if area.scale.fract() == 0.0 {
            area.scale.max(1.0) as u32
        } else {
            1
        };
        let width = area.width / multiple * multiple;
        let text_width = width as f32 - 2.0 * padding;
        let text_height = area.max_height as f32 - 2.0 * padding;
        if text_width < 1.0 {
            return None;
        }

        let mut blocks: Vec<Block> = Vec::new();
        let mut used = 0.0;
        for line in lines.rev() {
            let mut layout = |text: &str, size: f32, color| {
                self.layout(
                    text,
                    px(size),
                    px(size) * style.line_height,
                    text_width,
                    color,
                )
            };
            let source = Some(line.source.as_str()).filter(|_| look.original);
            let translation = line.translation.as_deref().filter(|_| look.translation);
            let mut block = Block {
                source: source.map_or(Vec::new(), |t| layout(t, style.font_size, style.text_color)),
                translation: translation.map_or(Vec::new(), |t| {
                    layout(t, style.translation_font_size, style.translation_color)
                }),
            };
            if block.rows().next().is_none() {
                continue; // such as one whose translation is not there yet
            }
            if blocks.is_empty() {
                block.shrink_to(text_height);
            } else if used + block.height() > text_height {
                break;
            }
            used += block.height();
            blocks.push(block);
        }
        blocks.reverse();

        let rows = || blocks.iter().flat_map(Block::rows);
        let widest = rows().map(|r| r.width).fold(0.0, f32::max);
        if widest <= 0.0 {
            return None;
        }
        let height = ((used + 2.0 * padding).ceil() as u32)
            .max(1)
            .next_multiple_of(multiple);
        let mut image = Pixmap::new(width, height)?;

        let box_width = (widest + 2.0 * padding).min(width as f32);
        let box_left = (width as f32 - box_width) * look.align.clamp(0.0, 1.0);
        if let Some(background) = rounded_rect(
            Rect::from_xywh(box_left, 0.0, box_width, used + 2.0 * padding)?,
            px(style.corner_radius),
        ) {
            image.fill_path(
                &background,
                &paint(style.background_color),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }

        let stroke = Stroke {
            // Half of it lies under the letter.
            width: px(style.stroke_width) * 2.0,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        let mut top = padding;
        for row in rows() {
            let left = (box_left + (box_width - row.width) / 2.0).round();
            let at = Transform::from_translate(left, top.round());
            if let Some(outline) = &row.outline {
                if style.shadow_offset > 0.0 && style.shadow_color.0[3] > 0 {
                    let by = px(style.shadow_offset);
                    let shadow = paint(style.shadow_color);
                    image.fill_path(
                        outline,
                        &shadow,
                        FillRule::Winding,
                        at.post_translate(by, by),
                        None,
                    );
                }
                if stroke.width > 0.0 && style.stroke_color.0[3] > 0 {
                    image.stroke_path(outline, &paint(style.stroke_color), &stroke, at, None);
                }
                image.fill_path(outline, &paint(row.color), FillRule::Winding, at, None);
            }
            for (x, y, picture) in &row.pictures {
                image.draw_pixmap(*x, *y, picture.as_ref(), &PixmapPaint::default(), at, None);
            }
            top += row.height;
        }
        Some(image)
    }

    /// A single row of text for windows of our own, cut to its size, in the system font. None: nothing to see.
    pub fn label(&mut self, text: &str, size: f32, weight: u16, color: Color) -> Option<Pixmap> {
        let plain = StyleConfig {
            font_weight: weight,
            ..StyleConfig::default()
        };
        let style = std::mem::replace(&mut self.style, plain);
        let rows = self.layout(text, size, size * 1.3, 1e5, color);
        self.style = style;
        let row = rows.into_iter().next()?;
        let mut image = Pixmap::new(row.width.ceil() as u32 + 2, row.height.ceil() as u32)?;
        if let Some(outline) = &row.outline {
            let at = Transform::from_translate(1.0, 0.0);
            image.fill_path(outline, &paint(row.color), FillRule::Winding, at, None);
        }
        Some(image)
    }

    fn layout(
        &mut self,
        text: &str,
        size: f32,
        line_height: f32,
        width: f32,
        color: Color,
    ) -> Vec<Row> {
        let family = match self.style.font_family.as_str() {
            "" => Family::SansSerif,
            name => Family::Name(name),
        };
        let attrs = Attrs::new()
            .family(family)
            .weight(Weight(self.style.font_weight));
        let mut buffer = Buffer::new_empty(Metrics::new(size, line_height));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(width), None);
        buffer.set_text(&keep_words(text), &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);

        let mut rows = Vec::new();
        for run in buffer.layout_runs() {
            let start = run.glyphs.iter().map(|g| g.x).fold(f32::INFINITY, f32::min);
            let end = run.glyphs.iter().map(|g| g.x + g.w).fold(0.0, f32::max);
            if start >= end {
                continue;
            }
            let baseline = run.line_y - run.line_top;
            let mut outline = PathBuilder::new();
            let mut pictures = Vec::new();
            for glyph in run.glyphs {
                let x = glyph.x - start + glyph.font_size * glyph.x_offset;
                let y = baseline + glyph.y - glyph.font_size * glyph.y_offset;
                let key = glyph.physical((0.0, 0.0), 1.0).cache_key;
                let commands = self
                    .glyphs
                    .get_outline_commands_uncached(&mut self.fonts, key);
                match commands {
                    Some(commands) if !commands.is_empty() => {
                        add_outline(&mut outline, &commands, x, y);
                    }
                    // Spaces have neither; color emoji are pictures.
                    _ => {
                        let image = self.glyphs.get_image_uncached(&mut self.fonts, key);
                        if let Some(image) = image.filter(|i| i.content == SwashContent::Color)
                            && let Some(picture) =
                                picture(&image.data, image.placement.width, image.placement.height)
                        {
                            pictures.push((
                                x.round() as i32 + image.placement.left,
                                y.round() as i32 - image.placement.top,
                                picture,
                            ));
                        }
                    }
                }
            }
            let outline = outline.finish();
            if outline.is_none() && pictures.is_empty() {
                continue; // only spaces
            }
            rows.push(Row {
                outline,
                pictures,
                width: end - start,
                height: run.line_height,
                color,
            });
        }
        rows
    }
}

/// Unicode allows a line break between any two Hangul syllables; subtitles read better broken at spaces only.
fn keep_words(text: &str) -> String {
    const WORD_JOINER: char = '\u{2060}';
    let hangul = |c: char| matches!(c, '\u{AC00}'..='\u{D7A3}' | '\u{1100}'..='\u{11FF}');
    let mut out = String::with_capacity(text.len());
    let mut last = ' ';
    for c in text.chars() {
        if hangul(last) && hangul(c) {
            out.push(WORD_JOINER);
        }
        out.push(c);
        last = c;
    }
    out
}

fn add_outline(path: &mut PathBuilder, commands: &[Command], x: f32, y: f32) {
    // Font coordinates point up.
    for command in commands {
        match command {
            Command::MoveTo(p) => path.move_to(x + p.x, y - p.y),
            Command::LineTo(p) => path.line_to(x + p.x, y - p.y),
            Command::QuadTo(c, p) => path.quad_to(x + c.x, y - c.y, x + p.x, y - p.y),
            Command::CurveTo(c, d, p) => {
                path.cubic_to(x + c.x, y - c.y, x + d.x, y - d.y, x + p.x, y - p.y);
            }
            Command::Close => path.close(),
        }
    }
}

fn picture(rgba: &[u8], width: u32, height: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(width, height)?;
    for (out, p) in pixmap.pixels_mut().iter_mut().zip(rgba.chunks_exact(4)) {
        let color = tiny_skia::ColorU8::from_rgba(p[0], p[1], p[2], p[3]);
        *out = color.premultiply();
    }
    Some(pixmap)
}

pub(crate) fn paint(Color([r, g, b, a]): Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

pub(crate) fn rounded_rect(rect: Rect, radius: f32) -> Option<Path> {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(rect));
    }
    // Control points of a quarter circle.
    let k = r * 0.447_715_3;
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut p = PathBuilder::new();
    p.move_to(left + r, top);
    p.line_to(right - r, top);
    p.cubic_to(right - k, top, right, top + k, right, top + r);
    p.line_to(right, bottom - r);
    p.cubic_to(right, bottom - k, right - k, bottom, right - r, bottom);
    p.line_to(left + r, bottom);
    p.cubic_to(left + k, bottom, left, bottom - k, left, bottom - r);
    p.line_to(left, top + r);
    p.cubic_to(left, top + k, left + k, top, left + r, top);
    p.close();
    p.finish()
}

/// The image without empty columns on either side. None: all are empty.
pub fn crop(image: &Pixmap) -> Option<Pixmap> {
    let width = image.width() as usize;
    let (mut first, mut last) = (width, 0);
    for row in image.pixels().chunks_exact(width) {
        let is_used = |p: &PremultipliedColorU8| p.alpha() > 0;
        if let Some(x) = row.iter().position(is_used) {
            first = first.min(x);
            last = last.max(row.iter().rposition(is_used).unwrap_or(x));
        }
    }
    if first > last {
        return None;
    }
    let columns = first..last + 1;
    let mut out = Pixmap::new(columns.len() as u32, image.height())?;
    let from = image.pixels().chunks_exact(width);
    for (out, from) in out.pixels_mut().chunks_exact_mut(columns.len()).zip(from) {
        out.copy_from_slice(&from[columns.clone()]);
    }
    Some(out)
}

/// The premultiplied pixels of the image as blue, green, red and alpha, faded to `opacity`.
fn bgra(image: &Pixmap, opacity: f32) -> impl Iterator<Item = [u8; 4]> {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    let scale = move |v: u8| ((u32::from(v) * alpha + 127) / 255) as u8;
    image.pixels().iter().map(move |p: &PremultipliedColorU8| {
        [
            scale(p.blue()),
            scale(p.green()),
            scale(p.red()),
            scale(p.alpha()),
        ]
    })
}

/// Copies the image to `out` as premultiplied BGRA bytes, the layout Windows and Wayland want, faded to `opacity`.
pub fn copy_bgra(image: &Pixmap, opacity: f32, out: &mut [u8]) {
    for (pixel, out) in bgra(image, opacity).zip(out.chunks_exact_mut(4)) {
        out.copy_from_slice(&pixel);
    }
}

/// Copies the image to `out` as premultiplied `0xAARRGGBB` numbers, faded to `opacity`.
pub fn copy_argb(image: &Pixmap, opacity: f32, out: &mut [u32]) {
    for (pixel, out) in bgra(image, opacity).zip(out) {
        *out = u32::from_le_bytes(pixel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::SegmentKey;

    const AREA: Area = Area {
        width: 1000,
        max_height: 600,
        scale: 1.0,
    };

    const LOOK: Look = Look {
        align: 0.5,
        original: true,
        translation: true,
    };

    fn line(source: &str, translation: Option<&str>) -> Line {
        Line {
            key: SegmentKey { id: 0, rev: 0 },
            source: source.into(),
            translation: translation.map(Into::into),
            is_final: true,
        }
    }

    fn renderer() -> Renderer {
        Renderer::new(StyleConfig::default(), "ko").unwrap()
    }

    fn rows(r: &mut Renderer, text: &str, width: f32) -> usize {
        let white = Color([255; 4]);
        r.layout(text, 30.0, 39.0, width, white).len()
    }

    #[test]
    fn transparent_outside_translucent_box_opaque_text() {
        let image = renderer()
            .render([line("Hello, world", None)].iter(), AREA, LOOK)
            .unwrap();
        assert_eq!(image.width(), 1000);
        assert!((60..90).contains(&image.height()), "{}", image.height());
        let alpha = |x, y| image.pixel(x, y).unwrap().alpha();
        assert_eq!(alpha(0, image.height() / 2), 0);
        assert_eq!(alpha(999, image.height() / 2), 0);
        assert_eq!(alpha(500, 4), StyleConfig::default().background_color.0[3]);
        assert!(image.pixels().iter().any(|p| p.red() == 255));
        // The box is centered and its corners are round.
        let filled = |y: u32| (0..1000).filter(|&x| alpha(x, y) > 0).collect::<Vec<_>>();
        let (corner, middle) = (filled(0), filled(image.height() / 2));
        assert!(corner.len() + 16 < middle.len());
        let (first, last) = (middle[0], *middle.last().unwrap());
        assert!(first.abs_diff(999 - last) <= 2, "{first} {last}");
    }

    #[test]
    fn nothing_to_show() {
        let mut r = renderer();
        assert!(r.render([].iter(), AREA, LOOK).is_none());
        assert!(r.render([line(" ", None)].iter(), AREA, LOOK).is_none());
        let tiny = Area { width: 8, ..AREA };
        assert!(r.render([line("a", None)].iter(), tiny, LOOK).is_none());
    }

    #[test]
    fn translation_adds_a_row_in_its_color() {
        let mut r = renderer();
        let single = r.render([line("Hello", None)].iter(), AREA, LOOK).unwrap();
        let pair = r
            .render([line("Hello", Some("Hola"))].iter(), AREA, LOOK)
            .unwrap();
        assert!(pair.height() > single.height() + 25);
        let [red, green, blue, _] = StyleConfig::default().translation_color.0;
        let has = |image: &Pixmap| {
            let mut pixels = image.pixels().iter();
            pixels.any(|p| (p.red(), p.green(), p.blue()) == (red, green, blue))
        };
        assert!(has(&pair) && !has(&single));
    }

    #[test]
    fn languages_can_be_left_out() {
        let mut r = renderer();
        let both = [line("Hello", Some("Hola"))];
        let mut draw = |lines: &[Line], original, translation| {
            let look = Look {
                original,
                translation,
                ..LOOK
            };
            r.render(lines.iter(), AREA, look)
        };
        let original = draw(&both, true, false).unwrap();
        assert_eq!(original, draw(&[line("Hello", None)], true, true).unwrap());
        let translation = draw(&both, false, true).unwrap();
        assert!(translation.height() < original.height() + 5);
        assert_ne!(translation, original);
        // Without its translation, a line takes no room, and nothing is shown for it.
        let waiting = [line("Hello", Some("Hola")), line("More", None)];
        assert_eq!(draw(&waiting, false, true).unwrap(), translation);
        assert!(draw(&waiting[1..], false, true).is_none());
    }

    #[test]
    fn short_lines_reach_both_sides() {
        let mut r = renderer();
        let lines = [line("Hi", None)];
        let mut draw = |align| {
            r.render(lines.iter(), AREA, Look { align, ..LOOK })
                .unwrap()
        };
        let used = |image: &Pixmap, x| {
            let y = image.height() / 2;
            image.pixel(x, y).unwrap().alpha() > 0
        };
        let (left, middle, right) = (draw(0.0), draw(0.5), draw(1.0));
        assert!(used(&left, 0) && !used(&left, 500));
        assert!(!used(&middle, 0) && used(&middle, 500) && !used(&middle, 999));
        assert!(!used(&right, 500) && used(&right, 999));
        // The box and its text are the same everywhere.
        let boxes = [&left, &middle, &right].map(|image| crop(image).unwrap());
        assert_eq!(
            (boxes[0].width(), boxes[0].height()),
            (boxes[2].width(), left.height())
        );
        assert!(boxes[0].width().abs_diff(boxes[1].width()) <= 1);
        assert!(crop(&Pixmap::new(3, 3).unwrap()).is_none());
    }

    #[test]
    fn labels_fit_their_text() {
        let mut r = renderer();
        let white = Color([255; 4]);
        let label = r.label("Save", 20.0, 600, white).unwrap();
        assert!((30..80).contains(&label.width()), "{}", label.width());
        assert!(label.pixels().iter().any(|p| p.alpha() == 255));
        assert!(r.label(" ", 20.0, 600, white).is_none());
    }

    #[test]
    fn long_text_wraps_and_stays_inside() {
        let mut r = renderer();
        let text = "The quick brown fox jumps over the lazy dog. ".repeat(4);
        assert!(rows(&mut r, &text, 600.0) >= 3);
        // One word wider than the line breaks inside.
        assert!(rows(&mut r, &"가".repeat(60), 600.0) >= 3);
        let image = r.render([line(&text, None)].iter(), AREA, LOOK).unwrap();
        let edge = |x| (0..image.height()).any(|y| image.pixel(x, y).unwrap().alpha() > 0);
        assert!(!edge(0) || image.width() == AREA.width);
    }

    #[test]
    fn korean_breaks_at_spaces() {
        assert_eq!(keep_words("가나 다a라"), "가\u{2060}나 다a라");
        let mut r = renderer();
        // Fits one and a half of these words per row: two rows if kept whole, and no more ink for the joiners.
        let word = "안녕하세요여러분";
        let white = Color([255; 4]);
        let single = r.layout(word, 30.0, 39.0, 2000.0, white);
        assert_eq!(single.len(), 1);
        let width = single[0].width;
        let two = r.layout(&format!("{word} {word}"), 30.0, 39.0, width * 1.5, white);
        assert_eq!(two.len(), 2);
        for row in &two {
            assert!((row.width - width).abs() < 12.0, "{} {width}", row.width);
        }
    }

    #[test]
    fn korean_japanese_and_english_have_glyphs() {
        let mut r = renderer();
        for text in ["한국어 자막", "日本語の字幕", "English"] {
            for row in r.layout(text, 30.0, 39.0, 1000.0, Color([255; 4])) {
                assert!(row.outline.is_some(), "{text}");
            }
        }
        let mut missing = 0;
        let mut buffer = Buffer::new_empty(Metrics::new(30.0, 39.0));
        let attrs = Attrs::new().family(Family::SansSerif);
        let text = keep_words("한국어 自然な字幕 English");
        buffer.set_text(&text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut r.fonts, false);
        for run in buffer.layout_runs() {
            missing += run.glyphs.iter().filter(|g| g.glyph_id == 0).count();
        }
        assert_eq!(missing, 0, "are Korean and Japanese fonts installed?");
    }

    #[test]
    fn too_little_room_drops_the_oldest() {
        let mut r = renderer();
        let lines = [line("one", Some("uno")), line("two", Some("dos"))];
        let all = r.render(lines.iter(), AREA, LOOK).unwrap().height();
        let low = Area {
            max_height: all - 10,
            ..AREA
        };
        let newest = r.render(lines[1..].iter(), AREA, LOOK).unwrap();
        assert_eq!(r.render(lines.iter(), low, LOOK).unwrap(), newest);
        // A single sentence that is too long keeps its end.
        let long = [line(&"word ".repeat(200), Some("short"))];
        let image = r.render(long.iter(), low, LOOK).unwrap();
        assert!(image.height() <= low.max_height);
    }

    #[test]
    fn scale_enlarges_and_keeps_multiples() {
        let mut r = renderer();
        let lines = [line("Hello", None)];
        let one = r.render(lines.iter(), AREA, LOOK).unwrap();
        let area = Area {
            width: 1999,
            max_height: 1200,
            scale: 2.0,
        };
        let two = r.render(lines.iter(), area, LOOK).unwrap();
        assert_eq!((two.width(), two.height() % 2), (1998, 0));
        assert!(two.height().abs_diff(one.height() * 2) <= 3);
    }

    #[test]
    fn bgra_is_premultiplied_and_fades() {
        let mut image = Pixmap::new(1, 1).unwrap();
        image.pixels_mut()[0] = PremultipliedColorU8::from_rgba(100, 50, 20, 200).unwrap();
        let mut out = [0; 4];
        copy_bgra(&image, 1.0, &mut out);
        assert_eq!(out, [20, 50, 100, 200]);
        copy_bgra(&image, 0.5, &mut out);
        assert_eq!(out, [10, 25, 50, 100]);
        copy_bgra(&image, 0.0, &mut out);
        assert_eq!(out, [0; 4]);
        let mut out = [0];
        copy_argb(&image, 1.0, &mut out);
        assert_eq!(out, [0xC8_64_32_14]);
        copy_argb(&image, 0.5, &mut out);
        assert_eq!(out, [0x64_32_19_0A]);
    }

    /// Writes `target/render-preview.png` to look at: `cargo test preview -- --ignored`
    #[test]
    #[ignore = "writes a picture for people"]
    fn preview() {
        let lines = [
            line(
                "안녕하세요 여러분, 오늘 방송도 재미있게 봐 주세요. 채팅으로 편하게 말씀해 주시면 하나씩 읽어 드릴게요.",
                Some(
                    "Hello everyone, please enjoy today's stream. Say anything in chat and I'll read it out. 🎉",
                ),
            ),
            line("次のゲームを始めましょう!", Some("다음 게임을 시작합시다!")),
        ];
        let image = renderer().render(lines.iter(), AREA, LOOK).unwrap();
        let mut page = Pixmap::new(image.width(), image.height() + 40).unwrap();
        page.fill(tiny_skia::Color::from_rgba8(90, 140, 190, 255));
        let (paint, at) = (PixmapPaint::default(), Transform::identity());
        page.draw_pixmap(0, 20, image.as_ref(), &paint, at, None);
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/target/render-preview.png");
        page.save_png(path).unwrap();
    }
}

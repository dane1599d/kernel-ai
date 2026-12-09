//! `uikit`'s display list drawn with `gfx2d` (ADR 0005 sections 4-5): what
//! comphost puts in a window's buffer. Tokens become a `look` palette's colours,
//! logical px become buffer px at `scale / 120`, rounded only at edges, and text
//! goes through `gfx2d`'s shaper and atlas. [`Measured`] gives `uikit` the same
//! fonts' advances, so the layout and the pixels agree.
//!
//! Icons are `gfx2d`'s Kai glyphs, by name, tinted by their token; a name the
//! set does not have is a 1 px frame in its token. Images are drawn as
//! themselves by [`Painter::paint_with`], from the pictures an [`image::Images`]
//! gives for each `Op::Image`'s source (see [`image`]); with none, or for a
//! source it has no picture for, an image is a `raised` box.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod image;

#[cfg(test)]
mod tests;

use gfx2d::text::Text;
use gfx2d::{Canvas, Rect};
use look::Palette;
use uikit::geom::Rect as Logical;
use uikit::layout::Measure;
use uikit::list::{DisplayList, Op};
use uikit::style::{Token, TypeStyle};

/// `surface.preferred_scale`'s unit: 120 is 1x.
pub const SCALE_ONE: u32 = 120;
/// The alpha byte of an opaque pixel, built from its channel, not a colour.
const OPAQUE: u32 = 0xFF << 24;

/// The appearance `text` (`kai-appearance 1`, as `desktop` sends it) and the
/// theme it resolves to among the shipped themes: what a client paints in. The
/// same code as `desktop`'s own, so both end in one theme.
pub fn resolve_look(
    text: &str,
) -> Result<(look::appearance::Appearance, look::theme::Theme), alloc::string::String> {
    use look::appearance::{Appearance, Shipped};
    let appearance = Appearance::decode(text, &Shipped).map_err(|why| why.0)?;
    let theme = appearance.resolve(&Shipped).map_err(|why| why.0)?;
    Ok((appearance, theme))
}

/// The theme layouts are measured in: the one the windows are painted in
/// (`in_use`), or the default before the desktop has said. A measure from any
/// other theme lays windows out in a type other than the one drawn.
pub fn measure_theme(in_use: Option<&look::theme::Theme>) -> look::theme::Theme {
    match in_use {
        Some(theme) => theme.clone(),
        None => look::theme::Theme::from_palette(&look::DARK, false),
    }
}

/// `gfx2d`'s measure as `uikit`'s, in logical px.
pub struct Measured<'a>(pub &'a Text);

impl Measure for Measured<'_> {
    fn measure(&self, style: TypeStyle, text: &str) -> (f32, f32) {
        self.0.measure(look_style(style), text)
    }
}

pub fn look_token(t: Token) -> look::Token {
    match t {
        Token::Desk => look::Token::Desk,
        Token::Window => look::Token::Window,
        Token::Raised => look::Token::Raised,
        Token::Line => look::Token::Line,
        Token::LineStrong => look::Token::LineStrong,
        Token::Text => look::Token::Text,
        Token::Muted => look::Token::Muted,
        Token::Dim => look::Token::Dim,
        Token::Error => look::Token::Error,
        Token::Ok => look::Token::Ok,
        Token::Accent => look::Token::Accent,
        Token::Focus => look::Token::Focus,
    }
}

pub fn look_style(s: TypeStyle) -> look::TypeStyle {
    match s {
        TypeStyle::Small => look::TypeStyle::Small,
        TypeStyle::Body => look::TypeStyle::Body,
        TypeStyle::Label => look::TypeStyle::Label,
        TypeStyle::Heading => look::TypeStyle::Heading,
        TypeStyle::Display => look::TypeStyle::Display,
        TypeStyle::Mono => look::TypeStyle::Mono,
        TypeStyle::MonoTitle => look::TypeStyle::MonoTitle,
    }
}

/// Logical px to buffer px at one scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(pub f32);

impl Scale {
    pub fn of(scale: u32) -> Self {
        Self(scale.max(1) as f32 / SCALE_ONE as f32)
    }

    fn px(self, v: i32) -> i32 {
        libm::roundf(v as f32 * self.0) as i32
    }

    /// Both edges rounded, so neighbours share their edge.
    pub fn rect(self, r: Logical) -> Rect {
        let (x0, y0) = (self.px(r.x), self.px(r.y));
        Rect::new(x0, y0, self.px(r.x + r.w) - x0, self.px(r.y + r.h) - y0)
    }

    fn len(self, v: i32) -> i32 {
        if v <= 0 { 0 } else { self.px(v).max(1) }
    }
}

/// `radius` as far as `r` has room for it: half its shorter side, and none when
/// `r` is empty. A squeezed widget's rect can be less than empty, and
/// `clamp(0, negative)` panics.
fn corner(r: Rect, radius: i32) -> i32 {
    radius.min(r.w.min(r.h) / 2).max(0)
}

/// The rows of `r` that `clip` reaches, counted from the top of `r`: only these
/// are drawn, so a rect far taller than the window costs only the rows shown.
fn rows(r: Rect, clip: Rect) -> core::ops::Range<i32> {
    let seen = r.intersect(&clip);
    if seen.is_empty() {
        return 0..0;
    }
    let top = seen.y - r.y;
    top..top + seen.h
}

/// Row `y` of `r` with corners of radius `radius` px (from [`corner`]): how far
/// its ends are inset and, in a corner, the coverage (0-255) of the pixel just
/// inside.
fn inset_of(r: Rect, radius: i32, y: i32) -> (i32, Option<u32>) {
    let from_edge = y.min(r.h - 1 - y);
    if from_edge >= radius {
        return (0, None);
    }
    let rf = radius as f32;
    let dy = rf - from_edge as f32 - 0.5;
    let inset = rf - libm::sqrtf((rf * rf - dy * dy).max(0.0));
    let whole = libm::floorf(inset);
    (whole as i32, Some((255.0 * (1.0 - (inset - whole))) as u32))
}

/// One row from `x0` to `x1`, its end pixels at coverage `edge` when the row
/// is inset by a corner.
fn span(
    c: &mut Canvas<'_>,
    y: i32,
    (x0, x1): (i32, i32),
    edge: Option<u32>,
    color: u32,
    clip: Rect,
) {
    let Some(edge) = edge else {
        c.fill(Rect::new(x0, y, x1 - x0, 1).intersect(&clip), color);
        return;
    };
    c.fill(Rect::new(x0 + 1, y, x1 - x0 - 2, 1).intersect(&clip), color);
    for x in [x0, x1 - 1] {
        c.fill_alpha(Rect::new(x, y, 1, 1).intersect(&clip), color, edge);
    }
}

/// `r` filled in `color`, its corners rounded and antialiased, as far as `clip`.
fn fill(c: &mut Canvas<'_>, r: Rect, radius: i32, color: u32, clip: Rect) {
    let radius = corner(r, radius);
    for y in rows(r, clip) {
        let (inset, edge) = inset_of(r, radius, y);
        let ends = (r.x + inset, r.right() - inset);
        span(c, r.y + y, ends, edge, color, clip);
    }
}

/// A `width` px outline just inside `r`, its corners rounded.
fn stroke(c: &mut Canvas<'_>, r: Rect, width: i32, radius: i32, color: u32, clip: Rect) {
    let inner = r.grow(-width);
    let inner_radius = corner(inner, radius - width);
    let radius = corner(r, radius);
    for y in rows(r, clip) {
        let row = r.y + y;
        let (inset, edge) = inset_of(r, radius, y);
        let (x0, x1) = (r.x + inset, r.right() - inset);
        let at = row - inner.y;
        if inner.is_empty() || at < 0 || at >= inner.h {
            span(c, row, (x0, x1), edge, color, clip);
            continue;
        }
        let ii = inset_of(inner, inner_radius, at).0;
        // Each side on its own: the outer end antialiased, the inner end hard.
        let hard = i32::from(edge.is_some());
        let (left, right) = ((x0 + hard, inner.x + ii), (inner.right() - ii, x1 - hard));
        for (a, b) in [left, right] {
            c.fill(Rect::new(a, row, b - a, 1).intersect(&clip), color);
        }
        if let Some(edge) = edge {
            for x in [x0, x1 - 1] {
                c.fill_alpha(Rect::new(x, row, 1, 1).intersect(&clip), color, edge);
            }
        }
    }
}

/// Kai glyph `name` centred in `r` at the largest square that fits, in
/// `color`, as far as `clip`; a name with no glyph is a 1 px frame.
fn icon(c: &mut Canvas<'_>, r: Rect, name: &str, color: u32, clip: Rect) {
    let Some(glyph) = gfx2d::icons::Icon::from_name(name) else {
        let r = r.intersect(&clip);
        if !r.is_empty() {
            c.frame(r, color);
        }
        return;
    };
    let px = r.w.min(r.h);
    if px <= 0 || r.intersect(&clip).is_empty() {
        return;
    }
    let (x, y) = (r.x + (r.w - px) / 2, r.y + (r.h - px) / 2);
    gfx2d::icons::render(glyph, px).draw(c, x, y, color & !OPAQUE, clip);
}

/// The baseline's offset from the top of a line box `line` px tall for text of
/// `size` px: the font's ascent and descent centred in the line. Inter's and
/// JetBrains Mono's ascents and descents, as fractions of the em.
fn baseline(style: TypeStyle, size: f32, line: f32) -> f32 {
    let (ascent, descent) = match style {
        TypeStyle::Mono | TypeStyle::MonoTitle => (1.02, 0.3),
        _ => (0.969, 0.242),
    };
    (line - (ascent + descent) * size) / 2.0 + ascent * size
}

/// What one frame draws with.
pub struct Painter<'a> {
    pub palette: &'a Palette,
    pub text: &'a mut Text,
    pub scale: Scale,
}

impl Painter<'_> {
    fn color(&self, t: Token) -> u32 {
        self.palette.get(look_token(t)) | OPAQUE
    }

    /// Draws `list` into `c`, as far as `damage` (buffer px) reaches: the
    /// window's background first, then each group in its clip.
    pub fn paint(&mut self, c: &mut Canvas<'_>, list: &DisplayList, damage: Rect) {
        self.paint_with(c, list, damage, &image::NoImages);
    }

    /// [`Painter::paint`], with `images` asked for each `Op::Image`.
    pub fn paint_with(
        &mut self,
        c: &mut Canvas<'_>,
        list: &DisplayList,
        damage: Rect,
        images: &dyn image::Images,
    ) {
        let area = damage.intersect(&c.bounds());
        c.fill(area, self.color(Token::Window));
        for g in &list.groups {
            let mut clips = alloc::vec![area.intersect(&self.scale.rect(g.clip))];
            if clips[0].is_empty() {
                continue;
            }
            for op in &g.ops {
                let clip = *clips.last().unwrap_or(&area);
                match op {
                    Op::PushClip(r) => clips.push(clip.intersect(&self.scale.rect(*r))),
                    Op::PopClip => {
                        if clips.len() > 1 {
                            clips.pop();
                        }
                    }
                    _ => self.op(c, op, clip, images),
                }
            }
        }
    }

    fn op(&mut self, c: &mut Canvas<'_>, op: &Op, clip: Rect, images: &dyn image::Images) {
        let s = self.scale;
        match op {
            Op::Fill {
                rect,
                token,
                radius,
            } => fill(c, s.rect(*rect), s.len(*radius), self.color(*token), clip),
            Op::Stroke {
                rect,
                token,
                width,
                radius,
            } => stroke(
                c,
                s.rect(*rect),
                s.len(*width),
                s.len(*radius),
                self.color(*token),
                clip,
            ),
            Op::Text {
                x,
                y,
                style,
                token,
                text,
            } => {
                let t = self.text.style(look_style(*style));
                let top = *y as f32 * s.0;
                let base = top + baseline(*style, t.size, t.line) * s.0;
                let color = self.palette.get(look_token(*token));
                self.text.draw(
                    c,
                    clip,
                    *x as f32 * s.0,
                    libm::roundf(base) as i32,
                    look_style(*style),
                    s.0,
                    color,
                    text,
                );
            }
            Op::Icon { rect, name, token } => {
                icon(c, s.rect(*rect), name, self.color(*token), clip)
            }
            Op::Image { rect, source } => {
                let r = s.rect(*rect);
                let drawn = images
                    .image(source)
                    .is_some_and(|img| image::draw(c, r, clip, &img).is_ok());
                if !drawn {
                    c.fill(r.intersect(&clip), self.color(Token::Raised));
                }
            }
            Op::PushClip(_) | Op::PopClip => {}
        }
    }
}

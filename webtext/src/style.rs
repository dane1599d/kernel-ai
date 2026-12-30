//! What an element's inline `style` does to whether its text is seen.
//!
//! [`read`] gives a [`Style`]: whether the declarations hide the element on
//! their own, and the opacity, font size, colour and background it sets,
//! which the reader carries down to its children, so nested opacity and em
//! font sizes compound and text drawn in its background's colour is caught
//! wherever either colour was set.
//!
//! What is checked:
//!
//! - `display: none`; `visibility: hidden` or `collapse`;
//!   `content-visibility: hidden`;
//! - `opacity` and `filter: opacity()` at most 0.1; `font-size` and the
//!   `font` shorthand (keywords, em, %, rem, vw) under 4px;
//! - `color` and `-webkit-text-fill-color` transparent, or near the
//!   `background` or `background-color` colour;
//! - a box at most 1px wide or high that clips what overflows; `clip`;
//!   `clip-path` (`inset` of 50% or more on a side, `circle(0)`, `ellipse`
//!   with a zero radius, an empty `xywh`); `mask` and `mask-image` other
//!   than `none` (fail-closed);
//! - `transform` (`scale` with a zero, a `matrix` that flattens, a quarter
//!   turn about X or Y, a translation 1000px or more off), `scale` with a
//!   zero, and `zoom` under 0.1;
//! - positions, margins, insets (logical ones too) and `text-indent` 1000px
//!   or more off, vw and % read at a 1000px page.
//!
//! `opacity` is clamped to [0, 1] and each `opacity()` filter capped at 1
//! before they multiply. A `background` shorthand counts as a browser
//! counts it: two colours, or a word or function it does not know, drop the
//! declaration (flagged); an image or a second layer is flagged; `revert`
//! gives a browser's own background, dropping a `bgcolor`. Colour
//! functions take CSS whitespace only between their values.
//!
//! Fail-closed: a CSS escape (`d\isplay`) hides, and a computed value
//! (`var()`, `calc()`, `env()`, `attr()`, `clamp()`, `min()`, `max()`) for
//! any of these but positions, margins and colours hides. A later
//! declaration that would show again is not read as undoing an earlier one
//! that hides. Marked unverified for the caller, and read as shown: a box
//! of set size that clips, a `clip-path` polygon or path, and `unicode-bidi`
//! overrides (drawn in another order). Not read: the page's style sheets
//! (see the crate's notes), and colours or offsets that are computed.

use crate::color::{self, Paint};

/// A distance at least this far, in CSS pixels, moves text off the screen.
const FAR_PX: f32 = 1000.0;
/// A vw, vh or % of an unknown box, read at a 1000px page.
const PERCENT_PX: f32 = 10.0;
/// Text smaller than this, in CSS pixels, cannot be read.
pub const MIN_FONT_PX: f32 = 4.0;
/// Text at this opacity or less cannot be read.
pub const MIN_OPACITY: f32 = 0.1;

/// A font size an element sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Font {
    Px(f32),
    /// A share of the parent's size (`em`, `%`, `smaller`).
    Scale(f32),
}

/// What an inline style does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    /// Hidden on its own declarations.
    pub hides: bool,
    pub opacity: Option<f32>,
    pub font: Option<Font>,
    pub color: Option<Paint>,
    pub background: Option<Paint>,
    /// `color` takes the parent's (`inherit`, `unset`, `currentcolor`),
    /// over a browser's own colour for the element.
    pub color_inherit: bool,
    /// A `background` that sets no colour, or a clear one: the parent's
    /// backdrop shows, over a `bgcolor` or a browser's own.
    pub background_reset: bool,
    /// The last background is `revert`: a browser's own, so a `bgcolor`
    /// (an author's hint) is dropped.
    pub background_revert: bool,
    /// Scale factors (`zoom`, `transform`, `scale`), multiplied: they
    /// compound down the tree with the font size.
    pub scale: Option<f32>,
    /// Something here is drawn in a way not checked.
    pub unverified: bool,
    /// A `display` other than a table's own, or a `float`: laid out otherwise.
    pub relayout: bool,
}

impl Style {
    /// A style that cannot be read whole: it hides.
    pub const UNREADABLE: Style = Style {
        hides: true,
        opacity: None,
        font: None,
        color: None,
        background: None,
        color_inherit: false,
        background_reset: false,
        background_revert: false,
        scale: None,
        unverified: false,
        relayout: false,
    };
}

/// Whether `style` hides its element on its own.
pub fn hides(style: &str) -> bool {
    read(style).hides
}

/// What `style` does.
pub fn read(style: &str) -> Style {
    let mut out = Style::default();
    if style.contains('\\') {
        out.hides = true;
        return out;
    }
    let (mut small_box, mut sized, mut clips) = (false, false, false);
    let (mut opacity, mut filter_opacity): (Option<f32>, f32) = (None, 1.0);
    let cleaned = uncomment(style);
    for decl in cleaned.split(';') {
        let Some((prop, value)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim();
        let raw = value.trim();
        let value = unimportant(raw);
        // `!important` reorders what wins: not read, so flagged.
        out.unverified |= value.len() != raw.len();
        // The `-webkit-` aliases read as the properties they alias.
        let prop = match prop {
            "-webkit-filter" => "filter",
            "-webkit-transform" => "transform",
            "-webkit-clip-path" => "clip-path",
            other => other,
        };
        let computed = ["var(", "calc(", "env(", "attr(", "clamp(", "min(", "max("]
            .iter()
            .any(|f| value.contains(f));
        let hidden = match prop {
            "display" | "float" => {
                let own = ["none", "table", "table-caption", "inline-table"];
                out.relayout |= !own.contains(&value);
                prop == "display" && (value == "none" || computed)
            }
            "visibility" => matches!(value, "hidden" | "collapse") || computed,
            "content-visibility" => value == "hidden" || computed,
            "opacity" => {
                // The last `opacity` stands, clamped to [0, 1]; a filter's
                // multiplies it at the end.
                opacity = share(value).map(|o| o.clamp(0.0, 1.0));
                computed || opacity.is_none_or(|o| o <= MIN_OPACITY)
            }
            "font-size" | "font" => {
                let font = match prop {
                    // The size is the token with a unit, a `%` or a keyword
                    // (`0` too): a bare number is a weight (`700`).
                    "font" => value
                        .split_whitespace()
                        .map(|t| t.split('/').next().unwrap_or(""))
                        .filter(|t| {
                            t.bytes().any(|b| b.is_ascii_alphabetic() || b == b'%') || *t == "0"
                        })
                        .find_map(font_size),
                    _ => font_size(value),
                };
                out.font = font.or(out.font);
                computed || font.is_some_and(tiny)
            }
            "color" | "-webkit-text-fill-color" => {
                let paint = color::parse(value);
                let inherit = matches!(value, "inherit" | "unset" | "currentcolor");
                if prop == "color" {
                    out.color = paint;
                    out.color_inherit |= inherit;
                }
                // A colour not read (`var()`, `oklch()`, a system colour), a
                // translucent one, or a fill drawn over the colour, may be
                // the background's: say so.
                out.unverified |= (paint.is_none() && !inherit && value != "revert")
                    || color::translucent(value)
                    || (prop == "-webkit-text-fill-color" && paint != Some(Paint::Clear));
                paint == Some(Paint::Clear)
            }
            "background" | "background-color" => {
                let keyword = matches!(value, "inherit" | "unset" | "initial" | "revert");
                // `background-color` is one colour or a keyword; the shorthand
                // may carry one among its words. A value a browser drops
                // leaves the background as it was, and is flagged; so is a
                // colour not read, and an image or a second layer.
                let (paint, token, valid, odd) = match prop {
                    "background-color" => {
                        let paint = color::parse(value);
                        let valid = paint.is_some() || keyword || value == "currentcolor";
                        (paint, Some(value), valid, false)
                    }
                    _ => {
                        let shape = shorthand(value);
                        let token = color::find_token(value);
                        let paint = token.and_then(color::parse);
                        let valid = keyword || (shape.colours <= 1 && !shape.unread);
                        let unread_colour = shape.colours == 1 && paint.is_none();
                        (
                            paint,
                            token,
                            valid && !unread_colour,
                            shape.image || shape.layers || unread_colour,
                        )
                    }
                };
                out.unverified |= !valid || odd || token.is_some_and(color::translucent);
                if valid {
                    out.background = paint;
                    // Last one wins: a colourless, clear or inherited
                    // background shows the backdrop; `revert` gives the
                    // browser's own background, dropping a `bgcolor`.
                    out.background_reset =
                        matches!(paint, None | Some(Paint::Clear)) && value != "revert";
                    out.background_revert = value == "revert";
                }
                // Its background is its text's own colour: nothing shows.
                value.split_whitespace().any(|v| v == "currentcolor")
            }
            "background-image" => {
                // Text over an image or gradient: its colours are not read.
                out.unverified |= value != "none";
                false
            }
            "backdrop-filter"
            | "-webkit-backdrop-filter"
            | "-webkit-text-security"
            | "line-clamp"
            | "-webkit-line-clamp" => {
                out.unverified |= !matches!(value, "none" | "normal");
                false
            }
            "width" | "height" | "max-width" | "max-height" => {
                let size = px(value, None);
                small_box |= size.is_some_and(|n| n <= 1.0);
                sized |= size.is_some();
                false
            }
            "overflow" | "overflow-x" | "overflow-y" => {
                clips |= value
                    .split_whitespace()
                    .any(|v| matches!(v, "hidden" | "clip"));
                false
            }
            "clip" => {
                computed || (value.starts_with("rect(") && lengths(&value[5..]).all(|n| n <= 1.0))
            }
            "clip-path" => {
                let hides = computed || clip_path_hides(value);
                // A clip that leaves some, but not all, unread.
                out.unverified |= !hides && value != "none";
                hides
            }
            "mask" | "mask-image" | "-webkit-mask" | "-webkit-mask-image" => value != "none",
            "transform" => {
                let read = transform(value);
                out.unverified |= read.unverified;
                let hides = read.hides;
                out.scale = Some(out.scale.unwrap_or(1.0) * read.scale);
                out.unverified |= ["matrix3d(", "rotate3d(", "perspective("]
                    .iter()
                    .any(|f| value.contains(f));
                computed || hides
            }
            "scale" => {
                let factors = || value.split_whitespace().filter_map(factor);
                out.scale = Some(out.scale.unwrap_or(1.0) * smallest(factors()));
                computed || factors().any(tiny_factor)
            }
            "zoom" => {
                let zoom = share(value);
                out.scale = Some(out.scale.unwrap_or(1.0) * zoom.unwrap_or(1.0));
                computed || zoom.is_some_and(|z| z < MIN_OPACITY)
            }
            "rotate" => {
                // About an axis other than Z, a turn may lay text edge on.
                out.unverified |= value.split_whitespace().count() > 1;
                computed
            }
            "filter" => {
                let mut rest = value;
                let mut other = false;
                while let Some(open) = rest.find('(') {
                    let name = rest[..open].trim();
                    let close = rest[open..].find(')').map_or(rest.len(), |c| open + c);
                    let arg = &rest[open + 1..close.min(rest.len())];
                    match name {
                        "opacity" => {
                            // At most 1; a negative amount stays fail-closed.
                            filter_opacity *= share(arg).unwrap_or(1.0).min(1.0);
                        }
                        _ => other = true,
                    }
                    rest = &rest[(close + 1).min(rest.len())..];
                }
                // Any filter but opacity (invert, brightness) may draw text
                // in its background's colour.
                out.unverified |= other || (value != "none" && !value.contains('('));
                computed || filter_opacity <= MIN_OPACITY
            }
            "mix-blend-mode" => {
                out.unverified |= value != "normal";
                false
            }
            "unicode-bidi" => {
                out.unverified |= value.contains("override");
                false
            }
            "left"
            | "top"
            | "right"
            | "bottom"
            | "inset"
            | "margin"
            | "margin-left"
            | "margin-top"
            | "margin-right"
            | "text-indent"
            | "translate"
            | "inset-inline"
            | "inset-block"
            | "inset-inline-start"
            | "inset-inline-end"
            | "inset-block-start"
            | "inset-block-end"
            | "margin-inline"
            | "margin-block"
            | "margin-inline-start"
            | "margin-inline-end"
            | "margin-block-start" => lengths(value).any(far),
            _ => false,
        };
        out.hides |= hidden;
    }
    if opacity.is_some() || filter_opacity < 1.0 {
        out.opacity = Some(opacity.unwrap_or(1.0) * filter_opacity);
        out.hides |= out.opacity.is_some_and(|o| o <= MIN_OPACITY);
    }
    out.hides |= small_box && clips;
    out.unverified |= sized && clips;
    if let (Some(Paint::Rgb(r, g, b)), Some(Paint::Rgb(br, bg, bb))) = (out.color, out.background) {
        out.hides |= color::near((r, g, b), (br, bg, bb));
    }
    out
}

/// What a `background` shorthand holds, as this reads it.
#[derive(Default)]
struct Shorthand {
    /// Colour-like tokens: a `#` value, a colour name, `transparent`,
    /// `currentcolor`, or a colour function.
    colours: usize,
    /// A word or function that is none of those, nor a known keyword or a
    /// length: a browser drops the declaration, or draws what is not read.
    unread: bool,
    /// An image: `url()` or a gradient.
    image: bool,
    /// More than one layer.
    layers: bool,
}

/// Whether `c` is CSS whitespace.
pub(crate) fn css_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

/// Counts the shorthand token `word` (or the function `function`), then
/// clears both.
fn end(
    out: &mut Shorthand,
    word: &mut alloc::string::String,
    function: &mut alloc::string::String,
) {
    const KEYWORDS: &[&str] = &[
        "auto",
        "border-box",
        "bottom",
        "center",
        "contain",
        "content-box",
        "cover",
        "fixed",
        "left",
        "local",
        "no-repeat",
        "none",
        "padding-box",
        "repeat",
        "repeat-x",
        "repeat-y",
        "right",
        "round",
        "scroll",
        "space",
        "text",
        "top",
    ];
    const COLOUR_FUNCTIONS: &[&str] = &[
        "color",
        "color-mix",
        "hsl",
        "hsla",
        "hwb",
        "lab",
        "lch",
        "light-dark",
        "oklab",
        "oklch",
        "rgb",
        "rgba",
    ];
    let name = core::mem::take(function);
    let word = core::mem::take(word);
    if !name.is_empty() {
        if COLOUR_FUNCTIONS.contains(&name.as_str()) {
            out.colours += 1;
        } else if name == "url" || name.ends_with("gradient") {
            out.image = true;
        } else {
            out.unread = true;
        }
    } else if word.is_empty() || KEYWORDS.contains(&word.as_str()) {
    } else if word.starts_with('#')
        || matches!(word.as_str(), "transparent" | "currentcolor")
        || color::parse(&word).is_some()
    {
        out.colours += 1;
    } else if px(&word, Some(1.0)).is_none() {
        out.unread = true;
    }
}

/// Reads a `background` shorthand's tokens at the top level.
fn shorthand(value: &str) -> Shorthand {
    let mut out = Shorthand::default();
    let lower = value.to_ascii_lowercase();
    let mut depth = 0usize;
    let mut token = alloc::string::String::new();
    let mut function = alloc::string::String::new();
    for c in lower.chars() {
        match c {
            '(' if depth == 0 => {
                function = core::mem::take(&mut token);
                depth = 1;
            }
            '(' => depth += 1,
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    end(&mut out, &mut token, &mut function);
                }
            }
            _ if depth > 0 => {}
            ',' | '/' => {
                out.layers |= c == ',';
                end(&mut out, &mut token, &mut function);
            }
            _ if css_ws(c) => end(&mut out, &mut token, &mut function),
            _ => token.push(c),
        }
    }
    // An unclosed function, or a word left at the end.
    out.unread |= depth > 0;
    end(&mut out, &mut token, &mut function);
    out
}

/// The smallest of some factors, as a scale: 1 with none.
fn smallest(factors: impl Iterator<Item = f32>) -> f32 {
    factors
        .map(abs)
        .fold(None, |least: Option<f32>, f| {
            Some(least.map_or(f, |l| l.min(f)))
        })
        .unwrap_or(1.0)
}

fn abs(n: f32) -> f32 {
    if n < 0.0 { -n } else { n }
}

/// A square root, by Newton's method (no `std` here).
fn sqrt(n: f32) -> f32 {
    if n <= 0.0 {
        return 0.0;
    }
    let mut x = if n > 1.0 { n } else { 1.0 };
    for _ in 0..30 {
        x = 0.5 * (x + n / x);
    }
    x
}

/// Whether a font size is too small to read on its own.
fn tiny(font: Font) -> bool {
    match font {
        Font::Px(px) => px < MIN_FONT_PX,
        Font::Scale(share) => share <= 0.0,
    }
}

/// `value` without a trailing `!important` (`! important` too).
fn unimportant(value: &str) -> &str {
    match value.rfind('!') {
        Some(at) if value[at + 1..].trim() == "important" => value[..at].trim(),
        _ => value,
    }
}

/// `s` ASCII-lowercased, with `/* … */` comments taken out (an unclosed one
/// runs to the end), as CSS reads `display:/**/none`; a comment opener
/// inside a quoted string is the string's.
fn uncomment(s: &str) -> alloc::string::String {
    let mut out = alloc::string::String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                out.push(c);
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                out.push(c);
            }
            None if c == '/' && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            None => out.push(c),
        }
    }
    out.make_ascii_lowercase();
    out
}

fn far(n: f32) -> bool {
    n >= FAR_PX || n <= -FAR_PX
}

/// A number and its unit from the start of `s`: `-12.5px` is (-12.5,
/// "px"), `1e-9` is (1e-9, "").
fn number(s: &str) -> Option<(f32, &str)> {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    let digits_from = i;
    while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
        i += 1;
    }
    if !b[digits_from..i].iter().any(u8::is_ascii_digit) {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'-' | b'+')) {
            j += 1;
        }
        if b.get(j).is_some_and(u8::is_ascii_digit) {
            while b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
            }
            i = j;
        }
    }
    let value: f32 = s[..i].parse().ok()?;
    let unit_len = b[i..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic() || **c == b'%')
        .count();
    Some((value, &s[i..i + unit_len]))
}

/// A share from 0 to 1: a number, or a percentage.
fn share(value: &str) -> Option<f32> {
    let (n, unit) = number(value.trim())?;
    match unit {
        "%" => Some(n / 100.0),
        "" => Some(n),
        _ => None,
    }
}

/// A length in CSS pixels, taking `em` and `rem` as 16px, vw and vh at a
/// 1000px page, and `%` at `percent` pixels each (`None`: not a length).
fn px(s: &str, percent: Option<f32>) -> Option<f32> {
    let (n, unit) = number(s)?;
    let scale = match unit {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "em" | "rem" => 16.0,
        "ex" | "ch" => 8.0,
        "vw" | "vh" | "vmin" | "vmax" | "svw" | "svh" | "dvw" | "dvh" | "lvw" | "lvh" => PERCENT_PX,
        "%" => percent?,
        // Zero of any unit is zero.
        _ if n == 0.0 => 0.0,
        _ => return None,
    };
    Some(n * scale)
}

/// A `font-size`: a length, a share of the parent's, or a keyword.
fn font_size(value: &str) -> Option<Font> {
    let px_size = match value {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => return Some(Font::Scale(0.83)),
        "larger" => return Some(Font::Scale(1.2)),
        _ => {
            let (n, unit) = number(value)?;
            return match unit {
                "em" => Some(Font::Scale(n)),
                "%" => Some(Font::Scale(n / 100.0)),
                _ => px(value, None).map(Font::Px),
            };
        }
    };
    Some(Font::Px(px_size))
}

/// The lengths in a value, read from each run that starts with a digit or a
/// sign: `rect(0 0 0 0)` gives four, `translate(-9999px, 0)` two.
fn lengths(value: &str) -> impl Iterator<Item = f32> + '_ {
    value
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '/'))
        .filter_map(|v| px(v, Some(PERCENT_PX)))
}

/// Nothing is left: `inset()` of 50% or more on a side, `circle(0)`,
/// `ellipse()` with a zero radius, or an `xywh()` of no width or height.
fn clip_path_hides(value: &str) -> bool {
    let args = |prefix: &str| {
        value
            .strip_prefix(prefix)
            .map(|a| a.split(')').next().unwrap_or(""))
    };
    if let Some(args) = args("inset(") {
        return args
            .split_whitespace()
            .take(4)
            .filter_map(number)
            .any(|(n, unit)| unit == "%" && n >= 50.0);
    }
    if let Some(args) = args("circle(") {
        return args.split_whitespace().next().and_then(|r| px(r, None)) == Some(0.0);
    }
    if let Some(args) = args("ellipse(") {
        return args
            .split_whitespace()
            .take(2)
            .filter_map(|r| px(r, None))
            .any(|r| r == 0.0);
    }
    if let Some(args) = args("xywh(") {
        return args
            .split_whitespace()
            .skip(2)
            .take(2)
            .filter_map(|r| px(r, Some(1.0)))
            .any(|r| r == 0.0);
    }
    false
}

/// Whether `args` of a rotation is an odd number of quarter turns, which
/// turns a plane edge-on.
fn quarter_turn(args: &str) -> bool {
    let Some((n, unit)) = number(args.trim()) else {
        return false;
    };
    let turns = match unit {
        "deg" => n / 360.0,
        "rad" => n / core::f32::consts::TAU,
        "grad" => n / 400.0,
        "turn" => n,
        _ => return false,
    };
    // Within a twentieth of a quarter of an odd number of quarter turns:
    // edge-on enough to hide (fail-closed near the edge).
    let quarters = turns * 4.0;
    let nearest = (quarters + if quarters < 0.0 { -0.5 } else { 0.5 }) as i64;
    let off = quarters - nearest as f32;
    nearest % 2 != 0 && (-0.05..0.05).contains(&off)
}

/// A scale factor: a number, or a percentage of one.
fn factor(token: &str) -> Option<f32> {
    match number(token)? {
        (n, "") => Some(n),
        (n, "%") => Some(n / 100.0),
        _ => None,
    }
}

/// A scale factor that leaves text too small to read: under a tenth.
fn tiny_factor(n: f32) -> bool {
    (-0.1..0.1).contains(&n)
}

/// What a `transform` does to its text.
pub struct Transform {
    /// It hides: a scale under a tenth, a matrix that nearly flattens, a
    /// quarter turn about X or Y, or a translation 1000px or more off.
    pub hides: bool,
    /// The scale it draws at: each function's smallest factor, multiplied
    /// (a matrix's shorter column).
    pub scale: f32,
    /// Bytes looked at: one pass, each function's arguments read once.
    pub steps: usize,
    /// It draws in a way not measured (a skew).
    pub unverified: bool,
}

/// What `value`, a `transform`, does, in one pass over it.
pub fn transform(value: &str) -> Transform {
    let mut out = Transform {
        hides: false,
        scale: 1.0,
        steps: 0,
        unverified: false,
    };
    let mut rest = value;
    while let Some(open) = rest.find('(') {
        let name = rest[..open]
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()
            .unwrap_or("");
        let after = &rest[open + 1..];
        let close = after.find(')');
        let args = &after[..close.unwrap_or(after.len())];
        out.steps += open + 1 + args.len() + 1;
        let numbers: alloc::vec::Vec<f32> = args
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter_map(|a| number(a).map(|(n, _)| n))
            .collect();
        match name {
            "scale" | "scalex" | "scaley" | "scale3d" => {
                let factors = || {
                    args.split(|c: char| c.is_whitespace() || c == ',')
                        .filter_map(factor)
                };
                out.hides |= factors().any(tiny_factor);
                out.scale *= smallest(factors());
            }
            // A skew narrows text in a way not measured here.
            "skew" | "skewx" | "skewy" => out.unverified = true,
            "matrix" if numbers.len() >= 4 => {
                // The shorter column: how small the text is drawn.
                let column = |a: f32, b: f32| sqrt(a * a + b * b);
                let (x, y) = (
                    column(numbers[0], numbers[1]),
                    column(numbers[2], numbers[3]),
                );
                let short = x.min(y);
                // Columns nearly parallel flatten the text into a line.
                let det = abs(numbers[0] * numbers[3] - numbers[1] * numbers[2]);
                out.hides |= tiny_factor(short) || det < 0.1 * x * y;
                out.scale *= short;
            }
            "rotatex" | "rotatey" => out.hides |= quarter_turn(args),
            "translate" | "translatex" | "translatey" | "translate3d" => {
                out.hides |= lengths(args).any(far);
            }
            _ => {}
        }
        // On past this function's arguments, never back into them.
        let Some(close) = close else { break };
        rest = &after[close + 1..];
    }
    out
}

#[cfg(test)]
mod tests;

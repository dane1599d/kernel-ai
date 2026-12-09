//! How an element's text is drawn ([`Look`]): colours, opacity and font
//! size, compounded down the tree from what each element sets ([`Own`]).
//!
//! What a tag sets is read once ([`own`]), its style and colour attributes
//! charged to the read's work by their bytes, and a reopened formatting
//! element reuses it.

use crate::color::{self, Paint};
use crate::style::{self, Font, MIN_FONT_PX, MIN_OPACITY, Style};
use crate::tokenize::Tag;

/// How an element's text is drawn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Look {
    pub(super) fg: (u8, u8, u8),
    pub(super) bg: (u8, u8, u8),
    pub(super) opacity: f32,
    pub(super) font_px: f32,
    /// Scale factors (`zoom`, `transform`, `scale`) compounded: text is
    /// drawn at `font_px * scale`.
    pub(super) scale: f32,
}

/// Black 16px text on white, as a browser draws a page with no styles.
pub(super) const PAGE_LOOK: Look = Look {
    fg: (0, 0, 0),
    bg: (255, 255, 255),
    opacity: 1.0,
    font_px: 16.0,
    scale: 1.0,
};

/// A browser's own colours: link text, `mark`, and `button`.
const LINK_FG: (u8, u8, u8) = (0, 0, 0xEE);
const MARK_BG: (u8, u8, u8) = (255, 255, 0);
const BUTTON_BG: (u8, u8, u8) = (0xEF, 0xEF, 0xEF);
/// A field's own colours: black text on white (`textarea`, `select`).
const FIELD: ((u8, u8, u8), (u8, u8, u8)) = ((0, 0, 0), (255, 255, 255));

/// The elements a browser maps `bgcolor` on.
const BGCOLOR: &[&str] = &[
    "body", "marquee", "table", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// The elements whose `background` attribute draws an image over their
/// colour.
const BACKGROUND: &[&str] = &[
    "body", "col", "colgroup", "table", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// Whether `value` holds a character Chromium trims from a legacy colour
/// and the standard does not, so which colour a browser reads is not known:
/// U+000B, U+1680, U+2000-U+200A, U+2028, U+205F and U+3000.
pub(super) fn odd_space(value: &str) -> bool {
    value.chars().any(|c| {
        matches!(
            u32::from(c),
            0x0B | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x205F | 0x3000
        )
    })
}

/// A marquee's `width` or `height` as a browser reads it: the leading
/// number, a `%` of an unknown box read as it is.
fn marquee_size(value: &str) -> Option<f32> {
    let value = value.trim_matches(|c: char| c.is_ascii_whitespace());
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    value[..end].parse::<f32>().ok()
}

/// What a tag sets on its own.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Own {
    pub(super) style: Style,
    /// Its attributes hide it: `hidden`, `aria-hidden="true"`, `popover`,
    /// a hiding style (or one too long to read whole), attributes cut.
    pub(super) hidden: bool,
    /// Its text colour and background from attributes (`<font color>`,
    /// `<body text>`, `bgcolor`), read as a browser reads legacy colours.
    fg: Option<Paint>,
    bg: Option<Paint>,
    /// Bytes read for it: the work it cost.
    pub(super) bytes: u64,
}

/// What `tag` sets, read once.
pub(super) fn own(tag: &Tag) -> Own {
    let mut bytes = 0;
    let style = match tag.attr("style") {
        Some(a) if a.cut => Style::UNREADABLE,
        Some(a) => {
            bytes += a.value.len() as u64;
            style::read(&a.value)
        }
        None => Style::default(),
    };
    // Chromium trims more whitespace from a legacy colour than the
    // standard: which is read is not known. A value cut (past the cap, or
    // with a reference this does not know) is not the one a browser reads:
    // its element hides.
    let (mut odd, mut cut) = (false, false);
    let mut legacy = |name: &str| {
        let a = tag.attr(name)?;
        bytes += a.value.len() as u64;
        odd |= odd_space(&a.value);
        cut |= a.cut;
        if a.cut {
            return None;
        }
        color::legacy(&a.value)
    };
    let fg = match &*tag.name {
        "font" => legacy("color"),
        "body" => legacy("text"),
        _ => None,
    };
    let bg = if BGCOLOR.contains(&&*tag.name) {
        legacy("bgcolor")
    } else {
        None
    };
    let name = &*tag.name;
    // An image over the colour (`background`), or a marquee's box: a size
    // of 1px or less clips its text away, and any other is not read.
    let background = BACKGROUND.contains(&name)
        && tag.attr("background").is_some_and(|a| {
            !a.value
                .trim_matches(|c: char| c.is_ascii_whitespace())
                .is_empty()
        });
    let mut marquee_hides = false;
    let mut marquee_sized = false;
    if name == "marquee" {
        for size in ["width", "height"].iter().filter_map(|a| tag.attr(a)) {
            marquee_sized |= !size.value.trim().is_empty();
            marquee_hides |= size.cut || marquee_size(&size.value).is_some_and(|n| n <= 1.0);
        }
    }
    let hidden = tag.attrs_cut
        || cut
        || marquee_hides
        || tag.attr("hidden").is_some()
        || tag.attr("popover").is_some()
        || tag
            .attr("aria-hidden")
            .is_some_and(|a| a.value.trim().eq_ignore_ascii_case("true"))
        || style.hides;
    let mut style = style;
    style.unverified |= odd || background || (marquee_sized && !marquee_hides);
    Own {
        style,
        hidden,
        fg,
        bg,
        bytes: bytes + 1,
    }
}

impl Look {
    /// Text drawn so cannot be read.
    pub(super) fn unreadable(&self) -> bool {
        self.opacity <= MIN_OPACITY
            || self.font_px * self.scale < MIN_FONT_PX
            || color::near(self.fg, self.bg)
    }

    /// The look inside element `tag`, which sets `own`; `link` is the
    /// body's `link` colour, if it set one.
    pub(super) fn inside(mut self, tag: &Tag, own: &Own, link: Option<(u8, u8, u8)>) -> Look {
        let style = &own.style;
        if let Some(opacity) = style.opacity {
            self.opacity *= opacity.clamp(0.0, 1.0);
        }
        match style.font {
            Some(Font::Px(px)) => self.font_px = px,
            Some(Font::Scale(share)) => self.font_px *= share,
            None => {}
        }
        if let Some(scale) = style.scale {
            self.scale *= if scale < 0.0 { -scale } else { scale };
        }
        let backdrop = self.bg;
        // A browser's own colours, under what the page sets; `inherit` on
        // the text colour keeps the parent's.
        let own_fg = match &*tag.name {
            "a" if tag.attr("href").is_some() => Some(link.unwrap_or(LINK_FG)),
            "mark" => {
                self.bg = MARK_BG;
                Some((0, 0, 0))
            }
            "button" => {
                self.bg = BUTTON_BG;
                Some((0, 0, 0))
            }
            "textarea" | "select" => {
                self.bg = FIELD.1;
                Some(FIELD.0)
            }
            _ => None,
        };
        if let Some(fg) = own_fg.filter(|_| !style.color_inherit) {
            self.fg = fg;
        }
        if let Some(Paint::Rgb(r, g, b)) = style.color.or(own.fg) {
            self.fg = (r, g, b);
        }
        // `bgcolor` is an author's hint: a `background: revert` drops it.
        if let Some(Paint::Rgb(r, g, b)) = own.bg.filter(|_| !style.background_revert) {
            self.bg = (r, g, b);
        }
        match style.background {
            Some(Paint::Rgb(r, g, b)) => self.bg = (r, g, b),
            // No colour, or a clear one: the backdrop shows.
            _ if style.background_reset => self.bg = backdrop,
            _ => {}
        }
        self
    }
}

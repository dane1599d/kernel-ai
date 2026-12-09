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
    // standard (U+3000, U+2000-U+200A, U+205F, U+1680): which is read is
    // not known.
    let mut odd_space = false;
    let mut legacy = |name: &str| {
        let a = tag.attr(name)?;
        bytes += a.value.len() as u64;
        odd_space |= a
            .value
            .chars()
            .any(|c| matches!(u32::from(c), 0x3000 | 0x2000..=0x200A | 0x205F | 0x1680));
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
    let hidden = tag.attrs_cut
        || tag.attr("hidden").is_some()
        || tag.attr("popover").is_some()
        || tag
            .attr("aria-hidden")
            .is_some_and(|a| a.value.trim().eq_ignore_ascii_case("true"))
        || style.hides;
    let mut style = style;
    style.unverified |= odd_space;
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
        if let Some(Paint::Rgb(r, g, b)) = own.bg {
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

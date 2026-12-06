//! kaipdf, PDF's host half (P6 plan M-3): a wrapper over hayro 0.9 that applies
//! spike G13's findings (`spikes/p6-pdf` on `spike/hayro-pdf`, run 45728927723).
//!
//! - **Memory.** hayro's peak was 27-48 MiB for ordinary pages but 272 MiB
//!   for a page of 2,000 alpha curves and 224 MiB for an 8000 x 8000 image.
//!   [`Limits`] refuses a page whose bitmap would pass the ceiling before
//!   anything is allocated, and each page renders with caches of its own that
//!   are dropped with it, so no page keeps another's glyphs, outlines or
//!   images alive. A page that panics is [`Error::Page`], not a crash.
//! - **Fonts.** hayro's embedded standard-14 substitutes are not compiled in:
//!   the caller's [`Fonts`] gives the standard 14, and Noto-like CJK
//!   collections for the fonts a PDF does not embed.
//! - **Passwords.** A file that needs one is [`Error::NeedsPassword`], with
//!   the words a person reads ("needs a password"); [`Document::open_with`]
//!   takes the password they give.
//!
//! Pages render to RGBA on white (so the pixels are opaque and straight, not
//! premultiplied).

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::font::{FontQuery, StandardFont};
use hayro::hayro_interpret::hayro_cmap::CidFamily;
use hayro::hayro_syntax::LoadPdfError;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

pub use hayro::hayro_interpret::font::StandardFont as Standard;

/// A font file: any TTF/OTF, or a CFF program; `index` is the face in a TTC
/// (0 otherwise).
#[derive(Clone)]
pub struct FontFile {
    pub data: Arc<Vec<u8>>,
    pub index: u32,
}

/// Which CJK collection a font the PDF does not embed is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cjk {
    Japanese,
    Korean,
    SimplifiedChinese,
    TraditionalChinese,
}

/// The fonts the caller has. The standard 14 are required of a PDF viewer, so
/// without them text in a file that does not embed its fonts fails to draw.
pub trait Fonts: Send + Sync {
    /// One of the standard 14.
    fn standard(&self, font: StandardFont) -> Option<FontFile>;
    /// A CJK collection's font, for text in a font the PDF does not embed;
    /// `None` falls back to the standard fonts, which have no such glyphs.
    fn cjk(&self, _collection: Cjk) -> Option<FontFile> {
        None
    }
}

/// How much one page may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of the page's bitmap (4 a pixel).
    pub max_bytes: usize,
}

impl Default for Limits {
    /// 128 MiB of bitmap: A4 at 150 dpi is 8 MiB, and G13's peak over the
    /// bitmap was about the same again (the pdf.js files stayed under 50 MiB
    /// in all).
    fn default() -> Self {
        Self {
            max_bytes: 128 << 20,
        }
    }
}

/// Why a PDF or a page did not open or render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file needs a password, and none (or a wrong one) was given.
    NeedsPassword,
    /// The file is not a PDF this can read, with a reason in words.
    Unreadable(String),
    /// Page `n` (from 1) does not exist.
    NoSuchPage(usize),
    /// The page at this scale needs a bitmap past the ceiling.
    TooBig { bytes: u64, max: usize },
    /// Page `n` (from 1) made the renderer panic.
    Page(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsPassword => write!(f, "this PDF needs a password"),
            Self::Unreadable(why) => write!(f, "this PDF cannot be read: {why}"),
            Self::NoSuchPage(n) => write!(f, "this PDF has no page {n}"),
            Self::TooBig { bytes, max } => write!(
                f,
                "this page would take {} MiB at this size, past the {} MiB it may",
                bytes >> 20,
                max >> 20
            ),
            Self::Page(n) => write!(f, "page {n} could not be drawn"),
        }
    }
}

impl std::error::Error for Error {}

/// One rendered page: opaque RGBA, 4 bytes a pixel, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// An open PDF.
pub struct Document {
    pdf: Pdf,
    settings: InterpreterSettings,
}

impl Document {
    /// Opens `bytes` with no password (an empty user password is the one
    /// many encrypted files have).
    pub fn open(bytes: Vec<u8>, fonts: Arc<dyn Fonts>) -> Result<Self, Error> {
        Self::open_with(bytes, "", fonts)
    }

    /// Opens `bytes` with the password a person gave.
    pub fn open_with(bytes: Vec<u8>, password: &str, fonts: Arc<dyn Fonts>) -> Result<Self, Error> {
        let pdf = Pdf::new_with_password(bytes, password).map_err(|e| match e {
            LoadPdfError::Decryption(hayro::hayro_syntax::DecryptionError::PasswordProtected) => {
                Error::NeedsPassword
            }
            other => Error::Unreadable(format!("{other:?}")),
        })?;
        Ok(Self {
            pdf,
            settings: settings(fonts),
        })
    }

    /// How many pages it has.
    pub fn pages(&self) -> usize {
        self.pdf.pages().len()
    }

    /// Page `n`'s size (from 1) in points (1/72 in), as it shows (rotated).
    pub fn page_size(&self, n: usize) -> Result<(f32, f32), Error> {
        let pages = self.pdf.pages();
        let page = n.checked_sub(1).and_then(|i| pages.get(i));
        Ok(page.ok_or(Error::NoSuchPage(n))?.render_dimensions())
    }

    /// Page `n` (from 1) at `dpi`, on white. The bitmap is checked against
    /// `limits` first; the caches are this page's own.
    pub fn render(&self, n: usize, dpi: f32, limits: Limits) -> Result<Rgba, Error> {
        let (width, height) = self.page_size(n)?;
        let scale = dpi / 72.0;
        // hayro sizes the bitmap in u16s, truncating.
        let (w, h) = ((width * scale) as u64, (height * scale) as u64);
        let bytes = w.saturating_mul(h).saturating_mul(4);
        if w == 0 || h == 0 || w > u64::from(u16::MAX) || h > u64::from(u16::MAX) {
            return Err(Error::TooBig {
                bytes: bytes.max(u64::from(u16::MAX) * 4),
                max: limits.max_bytes,
            });
        }
        if bytes > limits.max_bytes as u64 {
            return Err(Error::TooBig {
                bytes,
                max: limits.max_bytes,
            });
        }
        let pages = self.pdf.pages();
        let page = &pages[n - 1];
        let pixmap = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let rendered = catch_unwind(AssertUnwindSafe(|| {
            // Dropped with the page: nothing carries over to the next.
            let cache = RenderCache::new();
            render(
                page,
                &cache,
                &self.settings,
                &RenderSettings::default(),
                &pixmap,
            )
        }))
        .map_err(|_| Error::Page(n))?;
        Ok(Rgba {
            width: u32::from(rendered.width()),
            height: u32::from(rendered.height()),
            // On opaque white, premultiplied and straight are the same.
            pixels: rendered.data_as_u8_slice().to_vec(),
        })
    }
}

fn settings(fonts: Arc<dyn Fonts>) -> InterpreterSettings {
    InterpreterSettings {
        font_resolver: Arc::new(move |query| {
            let file = match query {
                FontQuery::Standard(font) => fonts.standard(*font),
                FontQuery::Fallback(f) => {
                    let cjk = f
                        .character_collection
                        .as_ref()
                        .and_then(|cc| match cc.family {
                            CidFamily::AdobeJapan1 => Some(Cjk::Japanese),
                            CidFamily::AdobeKorea1 => Some(Cjk::Korean),
                            CidFamily::AdobeGB1 => Some(Cjk::SimplifiedChinese),
                            CidFamily::AdobeCNS1 => Some(Cjk::TraditionalChinese),
                            _ => None,
                        });
                    cjk.and_then(|c| fonts.cjk(c))
                        .or_else(|| fonts.standard(f.pick_standard_font()))
                }
            };
            file.map(|f| {
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = f.data;
                (data, f.index)
            })
        }),
        ..Default::default()
    }
}

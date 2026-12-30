//! What a picture for an `Op::Image` is and where one comes from. Nothing draws
//! one yet: [`crate::Painter`] gives every image its placeholder.

/// How a picture sits in its rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The whole picture, as large as fits.
    Contain,
    /// The rectangle full, as small as does it; the overhang is cut.
    Cover,
}

/// A picture to draw.
#[derive(Clone, Copy, Debug)]
pub struct Img<'a> {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom, straight alpha.
    pub rgba: &'a [u8],
    pub fit: Fit,
}

/// What a source of pictures is asked for each `Op::Image`.
pub trait Images {
    /// The picture named by an `Op::Image`'s `source`, if there is one yet.
    fn image(&self, source: &str) -> Option<Img<'_>>;
}

/// No pictures at all: every image is its placeholder.
pub struct NoImages;

impl Images for NoImages {
    fn image(&self, _: &str) -> Option<Img<'_>> {
        None
    }
}

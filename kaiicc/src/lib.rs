//! kaiicc, an ICC colour-profile reader with a transform to sRGB.
//!
//! The caller hands over the raw profile bytes: PNG's `iCCP` inflated, or
//! JPEG's APP2 chunks joined. Nothing here inflates or joins.
//!
//! - `Profile::parse` reads the 128-byte header (size, class, colour space,
//!   PCS, version, `acsp`) and the tag table, and refuses a table whose tags
//!   lie outside the profile, repeat a signature or overlap one another (two
//!   tags with the very same offset and size share their data, which is
//!   allowed: `rTRC`, `gTRC` and `bTRC` often do). It also reads `wtpt` and
//!   `chad` when they are there.
//! - `Profile::curve` reads a tone curve tag: `curv` (identity, a gamma, or a
//!   table read with linear interpolation) or `para` (function types 0 to 4).
//! - `Profile::to_srgb` builds a `Transform` from a matrix-and-curve RGB
//!   profile (`rXYZ`, `gXYZ`, `bXYZ` and the three `TRC`s) or a gray one
//!   (`kTRC`), and `Transform::apply` runs it over an RGBA8 buffer. Alpha is
//!   left as it is. A gray profile reads the red channel and writes the same
//!   value to all three.
//!
//! The transform: each channel goes through a 256-entry lookup to linear light
//! (16 bits), a 3x3 matrix in 16.16 fixed point takes it through the profile
//! connection space (D50 XYZ, where the colorants already are) to linear sRGB,
//! and a 4097-entry table with linear interpolation does the sRGB encode.
//! Per pixel the matrix path is integer arithmetic only; its floating point
//! (the curves, the matrix, the table) is done once, when the transform is
//! built, with a small `ln` and `exp` of its own since `core` has none. (The
//! lookup-table path below does a few `f32` operations a pixel: the curve
//! tables, the PCS decode and the 3x3, with integer CLUT lerps; none needs a
//! library.) Rendering intent for a matrix profile is relative colorimetric:
//! the profile's white point and `chad` are read but not applied, and
//! out-of-gamut colours are clipped. The colorants are taken as
//! the PCS has them (D50): a v2 profile whose colorants are not adapted to D50
//! gets a colour cast, as it does in lcms and skcms. A malformed `wtpt` or
//! `chad` does not stop a profile from being read; `Profile::white_point` and
//! `Profile::chad` report it.
//!
//! A gray profile is read by its `kTRC` whenever it has one, even if it also has
//! a table; its table is read only when there is no `kTRC`.
//!
//! An RGB profile that has `A2B0`, `A2B1` or `A2B2` but not the matrix tags, or
//! whose PCS is Lab, is read by its lookup table (`lut.rs`: `lut8`, `lut16` and
//! `mAB`, with a trilinear CLUT) to the PCS and on to sRGB. The table is
//! `A2B0` (perceptual) if there is one, else `A2B1`, else `A2B2`; to sRGB it is
//! the same colorimetric step, with one correction: a version 4 `A2B0` or
//! `A2B2` puts device black at the perceptual reference medium's black (XYZ
//! 0.0034 or so), which is scaled back to 0 per component before the sRGB
//! step, as lcms does, so black stays black. A profile that has the matrix
//! tags and an XYZ PCS is still read by its matrix, though ICC 8.10 puts a table
//! first: the matrix is the colorimetric intent exactly, needs no black
//! correction, and has no ceiling to refuse it on. A LUT profile's faults are
//! `Lut(..)` ([`LutFault`]), `TagShort` and `TooBig(Clut)`; CMYK stays
//! `Unsupported(Cmyk)`. Elements of an `mAB` may share bytes.
//!
//! What is refused, by name:
//! - `Unsupported(Cmyk)`, `Unsupported(Space(..))` for any other colour space,
//!   `Unsupported(Class(..))` for a link, abstract or named-colour profile,
//!   `Unsupported(Pcs(..))` for an RGB matrix profile whose PCS is not XYZ,
//!   `Unsupported(CurveType(..))` and `Unsupported(Para(..))` for a curve it
//!   cannot read.
//! - A file that lies: `NotIcc`, `Truncated`, `Size`, `Version`, `Header`,
//!   `TagRange`, `TagOverlap`, `TagDuplicate`, `TagShort`, `TagType`,
//!   `Divide` (a `para` that divides by zero), `Matrix` (colorants in a plane,
//!   or a component outside -2 to 2), `Missing`, and the
//!   ceilings (`TooBig`).
//!
//! The declared size bounds the profile: bytes after it are ignored, and a tag
//! that reaches past it is a `TagRange` even if the buffer holds more.
//!
//! Every ceiling is checked before anything is allocated, and what is
//! allocated (the tag list) follows `Limits::max_tags`, not the file. A LUT
//! transform then costs its CLUT (2 bytes an entry, at most `Limits::max_clut`
//! entries), 12 KiB of input cells and up to two sets of three curve tables
//! (24 KiB a set) beyond that, all made after every offset, size and ceiling
//! has been checked; until then a few small vectors of curve views are all a
//! LUT tag makes. A curve
//! of any length costs a fixed 256 reads. No input makes a panic, an
//! out-of-range read or a NaN.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod curve;
mod lut;
mod mathf;
mod profile;
mod transform;

pub use curve::Curve;
pub use lut::LutFault;
pub use profile::{Class, Header, Profile, Sig, Space, Xyz};
pub use transform::Transform;

/// Ceilings on what a profile may ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of profile.
    pub max_input: usize,
    /// Entries in the tag table.
    pub max_tags: usize,
    /// Entries in one `curv` table.
    pub max_curve: usize,
    /// Entries (all outputs counted, so 3 a grid point) in a LUT profile's CLUT.
    pub max_clut: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_input: 16 << 20,
            max_tags: 256,
            max_curve: 65536,
            max_clut: 4 << 20,
        }
    }
}

/// Which ceiling was hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    Input,
    Tags,
    Curve,
    /// A LUT profile's CLUT.
    Clut,
}

/// What is valid but not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// A CMYK profile.
    Cmyk,
    /// Some other colour space.
    Space(Space),
    /// A link, abstract or named-colour profile.
    Class(Class),
    /// A matrix profile whose PCS is not XYZ.
    Pcs(Space),
    /// A tone curve of some other type.
    CurveType(Sig),
    /// A `para` function type above 4.
    Para(u16),
}

/// Why a set of colorants cannot make a transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixFault {
    /// The three colorants lie in a plane. Not needed for safety (the colorants
    /// are multiplied by, never inverted); such a profile cannot be right.
    Singular,
    /// A colorant component is outside -2 to 2.
    Range,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Fewer bytes than a header and a tag count, a declared size past the
    /// buffer, or a tag table past the declared size.
    Truncated,
    /// No `acsp` where the header has it.
    NotIcc,
    /// A declared size smaller than the header and tag count.
    Size,
    /// A major version other than 2 and 4.
    Version(u8),
    /// A class or PCS that no profile has.
    Header,
    TooBig(Ceiling),
    /// A tag whose offset and size are not inside the profile after the table.
    TagRange(Sig),
    /// A tag that overlaps another without being the same span.
    TagOverlap(Sig),
    /// A signature twice in the table.
    TagDuplicate(Sig),
    /// A tag shorter than its type needs.
    TagShort(Sig),
    /// A tag whose type is not the one its signature calls for.
    TagType(Sig),
    /// A tag the transform needs and the profile lacks.
    Missing(Sig),
    /// A `para` curve that divides by zero.
    Divide(Sig),
    Matrix(MatrixFault),
    /// A lookup-table (`A2B0`, `A2B1`, `A2B2`) profile that breaks its type.
    Lut(LutFault),
    Unsupported(Unsupported),
    /// A buffer that is not a whole number of RGBA pixels.
    Buffer,
}

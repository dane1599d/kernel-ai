//! kailang, language tags and matching (P6 plan §6.6 L-6: Kai answers in the
//! person's language; `Accept-Language` for webnet later).
//!
//! - [`LanguageTag`]: an RFC 5646 (BCP 47) tag, parsed (language, extlangs,
//!   script, region, variants, extensions, private use; the grandfathered tags
//!   from a list written by hand) and given its canonical case: language in
//!   lower case, script in title case, region in upper case, everything else in
//!   lower case.
//! - [`matching`]: RFC 4647 lookup and basic filtering over [`Range`]s, and the
//!   fallback chain of a tag (`zh-Hant-TW`, `zh-Hant`, `zh`).
//! - [`AcceptLanguage`]: an HTTP `Accept-Language` list (RFC 9110 §12.5.4) read
//!   with its `q` weights, or built from a person's tags, under a cap.
//!
//! **Validation is structural only.** A tag is checked against RFC 5646's
//! grammar (section 2.1) and its rules for repeated variants and extension
//! singletons, nothing more. There is no IANA language subtag registry here,
//! which would be a download: `en-QQ` and `xx` pass, deprecated subtags are not
//! replaced by their preferred values, extlang prefixes and variant prefixes are
//! not checked, and the grandfathered tags keep their own form (`i-klingon`
//! stays `i-klingon`, not `tlh`). Registry checks are a later row.
//!
//! **Hostile input** is an [`Error`], never a panic: a tag over [`MAX_TAG_LEN`]
//! bytes or [`MAX_SUBTAGS`] subtags, a subtag over [`MAX_SUBTAG_LEN`]
//! characters, an empty subtag, a character outside ASCII letters, digits and
//! `-`, a repeated variant or extension singleton, and, in a header, one over
//! [`MAX_HEADER_LEN`] bytes, more than [`MAX_RANGES`] ranges, or a `q` value
//! outside RFC 9110's grammar (`1.0000`, `-1`, `1.001`, `0.0001`).
//!
//! `no_std` with `alloc`; no dependencies.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod accept;
pub mod matching;
mod tag;

pub use accept::{AcceptLanguage, Preference};
pub use matching::{Range, RangeText};
pub use tag::{Extension, Kind, LanguageTag};

use core::fmt;

/// The longest tag or range, in bytes. RFC 5646 §4.4.2 asks for at least 35.
pub const MAX_TAG_LEN: usize = 64;
/// The most subtags a tag or range may have.
pub const MAX_SUBTAGS: usize = 16;
/// The longest subtag, in characters (RFC 5646 §2.1).
pub const MAX_SUBTAG_LEN: usize = 8;
/// The longest `Accept-Language` header read, in bytes.
pub const MAX_HEADER_LEN: usize = 1024;
/// The most language ranges one `Accept-Language` header may carry.
pub const MAX_RANGES: usize = 32;

/// Why a tag, a range or a header was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Nothing, where a tag or a range was.
    Empty,
    /// More than [`MAX_TAG_LEN`] bytes.
    TooLong,
    /// More than [`MAX_SUBTAGS`] subtags.
    TooManySubtags,
    /// Two `-` in a row, or one at either end (`en--US`, `en-`).
    EmptySubtag,
    /// A byte outside ASCII.
    NonAscii,
    /// An ASCII character that is no letter, digit or `-`.
    BadCharacter,
    /// A subtag of more than [`MAX_SUBTAG_LEN`] characters.
    SubtagTooLong,
    /// A first subtag that is no language (one character, a digit, a mix).
    InvalidLanguage,
    /// More than three extended language subtags.
    TooManyExtlangs,
    /// A variant given twice.
    DuplicateVariant,
    /// An extension singleton given twice.
    DuplicateExtension,
    /// An extension singleton with no subtag after it.
    EmptyExtension,
    /// `x` with no subtag after it.
    EmptyPrivateUse,
    /// A subtag where the grammar has none: out of order, or of no kind.
    UnexpectedSubtag,
    /// A language range that is neither `*` nor a basic range.
    BadRange,
    /// A header over [`MAX_HEADER_LEN`] bytes.
    HeaderTooLong,
    /// More than [`MAX_RANGES`] ranges in a header.
    TooManyRanges,
    /// A weight that is not `;q=` and an RFC 9110 qvalue.
    BadQuality,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "nothing where a language tag was",
            Self::TooLong => "the tag is too long",
            Self::TooManySubtags => "the tag has too many subtags",
            Self::EmptySubtag => "the tag has an empty subtag",
            Self::NonAscii => "the tag has a character outside ASCII",
            Self::BadCharacter => "the tag has a character that is no letter, digit or hyphen",
            Self::SubtagTooLong => "a subtag is longer than 8 characters",
            Self::InvalidLanguage => "the first subtag is no language",
            Self::TooManyExtlangs => "more than three extended language subtags",
            Self::DuplicateVariant => "a variant is given twice",
            Self::DuplicateExtension => "an extension singleton is given twice",
            Self::EmptyExtension => "an extension has no subtag",
            Self::EmptyPrivateUse => "private use has no subtag",
            Self::UnexpectedSubtag => "a subtag is out of place or of no kind",
            Self::BadRange => "not a language range",
            Self::HeaderTooLong => "the header is too long",
            Self::TooManyRanges => "the header has too many language ranges",
            Self::BadQuality => "a weight is not a valid q value",
        })
    }
}

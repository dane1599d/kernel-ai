//! srcset and sizes (HTML Standard 4.8.4.3). See [`parse_srcset`], [`Sizes`]
//! and [`select`].
//!
//! Where this differs from the standard, and why:
//!
//! * Caps: a srcset over [`MAX_SRCSET`] bytes is [`Error::TooLong`] and one with
//!   more than [`MAX_CANDIDATES`] candidates is [`Error::TooMany`], so the work
//!   and the memory follow a bound, not the page. The caller falls back to the
//!   `src` attribute.
//! * Descriptors are valid only when strictly written: `w` after digits, `x`
//!   after a finite number that is not negative (`1e400x` is not one), `h` is
//!   accepted and ignored (and refused without a `w`).
//! * When any candidate has a `w` descriptor, the ones with `x` or no
//!   descriptor are left out (the standard calls such a mix invalid).
//! * `sizes`: `calc()`, `min()`, `max()`, `clamp()` and units other than `px`,
//!   `em`, `vw` are [`Size::Unsupported`]; an entry that is chosen and is
//!   unsupported (or not above zero) gives the fallback `100vw`.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod media;
mod srcset;

pub use media::{Cond, Env, Len, Size, Sizes};
pub use srcset::{Candidate, Selected, parse_srcset, select};

/// The longest srcset read.
pub const MAX_SRCSET: usize = 1 << 20;
/// Most candidates in one srcset.
pub const MAX_CANDIDATES: usize = 1024;
/// The longest sizes read.
pub const MAX_SIZES: usize = 8 * 1024;
/// Most entries in a sizes list.
pub const MAX_ENTRIES: usize = 64;
/// Deepest nesting of parentheses in a media condition.
pub const MAX_DEPTH: usize = 16;

/// Why an attribute was not parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Over the attribute's byte cap.
    TooLong,
    /// More candidates or entries than the cap.
    TooMany,
}

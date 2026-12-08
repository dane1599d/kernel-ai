//! Tar and .tar.gz archives for Files, beside zip (plan P6 6.3 M-7): an
//! archive is listed and extracted behind kaizip's rules, read whole and
//! checked before a byte is extracted.
//!
//! - **Formats.** POSIX ustar (its prefix field joined to the name), pax
//!   extended headers (`path`, `linkpath`, `size` and `mtime` read; global
//!   headers taken unless they set a name or size), and GNU long names
//!   (`L`, `K`). A .tar.gz (told by its magic) is one gzip member, inflated
//!   through miniz_oxide as it is read, its CRC-32 and size checked.
//! - **Escapes.** Every name passes kaizip's [`kaizip::names::check`]: no
//!   absolute path, no `..` or `.`, no `\` or `:`, no control character, no
//!   empty part, at most [`Limits::max_depth`] deep. Names must be UTF-8.
//! - **Links and devices.** Hard and symbolic links, character and block
//!   devices, FIFOs, sparse files, GNU dumps and volume entries are refused
//!   by name ([`Error::Special`]), never made or followed.
//! - **Bombs and caps.** [`Limits`] caps the entries, each file, all files
//!   together, how far a .tar.gz inflates past a floor (checked as it
//!   inflates), and each pax header. A long name is at most kaizip's
//!   [`kaizip::names::MAX_NAME`].
//! - **Damage.** Every header's checksum is checked. A size or time that is
//!   negative, base-256 (for a size) or not octal; a pax size that is not the
//!   header's; a chain of long names or pax headers; a truncated block; data
//!   after the end; and a duplicate name are each refused by name.
//!
//! Whole archives are refused, never partly opened. [`Archive::entries`] is
//! the list and [`Archive::plan`] the extraction plan; [`Archive::extract`]
//! carries it out to kaizip's [`Unpack`](kaizip::Unpack), walking the archive
//! again with the same checks. Every failure is a named [`Error`], never a
//! panic.

#![forbid(unsafe_code)]

mod header;
mod limits;
mod read;
mod source;

pub use kaizip::{Kind, Tree, Unpack};
pub use limits::{Error, Limits};
pub use read::{Archive, Entry, Step};

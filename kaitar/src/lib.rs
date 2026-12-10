//! Tar and .tar.gz archives for Files, beside zip (plan P6 6.3 M-7): an
//! archive is listed and extracted behind kaizip's rules, read whole and
//! checked before a byte is extracted.
//!
//! - **Formats.** POSIX ustar (its prefix field joined to the name; any
//!   version after `ustar\0`, and GNU's `ustar ` with any), pax extended
//!   headers (`x`, and Solaris's `X`: `path`, `linkpath`, `size` and `mtime`
//!   read; a `size` overrides the ustar header's, as POSIX has it, so a file
//!   of 8 GiB or more can be read, and the data, its padding and the next
//!   header follow it; global `g` headers taken, their `mtime` applied to the
//!   entries after them, but one that sets a name, link or size is refused,
//!   so a global size is never applied), and GNU long names (`L`, `K`) in
//!   whatever header they come. A volume label (`V`) is skipped. Times are
//!   whole seconds, rounded down. A .tar.gz (told by its magic) is one gzip
//!   member, inflated through miniz_oxide as it is read, its CRC-32 and size
//!   checked; up to 64 KiB of NULs may follow it.
//! - **The end.** Two zero blocks end an archive, and the rest of the 10 KiB
//!   record they end is ignored, as tar does. One zero block and then nothing
//!   is taken too. An archive that ends with no zero block is
//!   [`Error::Truncated`]; after one zero block, or past the record after
//!   two, anything but zeros is refused, so no entry can hide past the end.
//! - **Escapes.** Leading `./` parts are dropped and the root entry (`./`)
//!   skipped, as `tar -C dir -cf x.tar .` writes them; then every name passes
//!   kaizip's [`kaizip::names::check`]: no absolute path, no `..` or `.`, no
//!   `\` or `:`, no control character, no empty part, at most
//!   [`Limits::max_depth`] deep. Names must be UTF-8.
//! - **Links and devices.** Hard and symbolic links, character and block
//!   devices, FIFOs, sparse files, GNU dumps and multi-volume parts are
//!   refused by name ([`Error::Special`]), never made or followed.
//! - **Bombs and caps.** [`Limits`] caps the entries (the folders their names
//!   imply, the root, labels and global headers all counted), each file (by
//!   its pax size when it has one), all files together, how far a .tar.gz
//!   inflates past a floor (checked as it inflates), and each pax header. A
//!   long name is at most kaizip's [`kaizip::names::MAX_NAME`].
//! - **Damage.** Every header's checksum is checked. A size or time that is
//!   negative, base-256 (for a size) or not octal; a pax size that is empty
//!   or not plain decimal digits, or past `u64::MAX`; a chain of long names
//!   or pax headers; a truncated block; data after the end; and a duplicate
//!   name are each refused by name.
//! - **Duplicates** are names equal byte for byte, as kaizip's are: names
//!   that differ only in case or in Unicode normalization (`é` as one code
//!   point or two) are both taken. On a folder that folds case or
//!   normalizes names (APFS, NTFS), the second lands on the first, so Files'
//!   [`Unpack`](kaizip::Unpack) must refuse to write over a file it made.
//!
//! Whole archives are refused, never partly opened. [`Archive::entries`] is
//! the list and [`Archive::plan`] the extraction plan; [`Archive::extract`]
//! carries it out to kaizip's [`Unpack`](kaizip::Unpack), walking the archive
//! again with the same checks. Every failure is a named [`Error`], never a
//! panic.
//!
//! **Writing.** [`Maker`] writes a .tar from entries given one at a time
//! (folder, file, symbolic link, with mode, time and size), and with a
//! [`GzipWriter`] under it a .tar.gz, both streamed in a fixed amount of
//! memory for the data (the names are held, up to [`Limits::max_entries`]). It holds the reader's rules and [`Limits`], so what it writes is
//! what [`Archive::open`] takes; see [`Maker`] for the format.

#![forbid(unsafe_code)]

mod gzwrite;
mod header;
mod limits;
mod make;
mod mkhead;
mod read;
mod source;

pub use gzwrite::GzipWriter;
pub use kaizip::{Kind, Tree, Unpack};
pub use limits::{Error, Limits};
pub use make::Maker;
pub use read::{Archive, Entry, Step};

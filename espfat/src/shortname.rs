//! 8.3 names and long-name entries for a name being made: the pure half of
//! creating files (nothing here touches a volume).
//!
//! A long name is UTF-16 units, as FAT stores it, so a lone surrogate can be
//! given and refused. [`clean`] checks it as Windows does: 1 to 255 units
//! after leading spaces and trailing spaces and dots are dropped, none of
//! `" * / : < > ? \ |` or a control character, no lone surrogate. [`plan`] then
//! gives what a directory needs:
//!
//! - **The 8.3 name** ([`basis`], the FAT specification's algorithm): spaces
//!   and leading dots dropped, ASCII upper-cased, the dots but the last
//!   dropped, a character an 8.3 name may not hold (`+ , ; = [ ]`, and every
//!   one that is not ASCII, as there is no code page here) turned to `_`, at
//!   most 8 and 3 characters kept. Anything dropped, replaced or cut sets
//!   [`Basis::lossy`]. A lossy name, or one whose basis is already in use,
//!   takes a tail `~1` to `~999999` that the caller's set of names in use
//!   decides ([`pick`], [`with_tail`]); the base is cut to leave room for it.
//! - **Whether it needs long entries** ([`fits_short`]): not when the name is
//!   its own 8.3 form, in capitals, or all lower case in its base, its
//!   extension or both, which NT's case bits say ([`Plan::case`]); a name
//!   in mixed case (`Readme.txt`) or that is not an 8.3 form takes entries
//!   and the plain basis (`README.TXT`) when it is not lossy.
//! - **The long-name entries** ([`long_entries`]): in the order they lie on the
//!   disk (the last part first, its ordinal marked `0x40`), 13 units a part,
//!   a 0 after the last unit and `0xFFFF` after that, each with the checksum
//!   of the 8.3 name.
//!
//! Not done: code pages (a non-ASCII character is `_` in the 8.3 name, and
//! the long name keeps it), and Windows's refusal of device names (`CON`,
//! `NUL`, ...).

use crate::dir::{ATTR_LFN, LFN_AT, LFN_PARTS, LFN_UNITS, checksum};
use alloc::vec::Vec;
use core::fmt;

/// The longest long name, in UTF-16 units.
pub const MAX_UNITS: usize = 255;
/// The last numeric tail.
pub const MAX_TAIL: u32 = 999_999;

/// NT's case bits, in the directory entry's byte 12.
pub const CASE_BASE: u8 = 0x08;
pub const CASE_EXT: u8 = 0x10;

/// Why a name was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    /// Nothing is left of it once spaces and dots are dropped.
    Empty,
    /// More than 255 units.
    TooLong,
    /// A character a name may not hold (the unit).
    Illegal(u16),
    /// A surrogate with no partner.
    LoneSurrogate,
    /// The name is already in use as it is.
    InUse,
    /// Every tail from `~1` to `~999999` is in use.
    NoTail,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameError::Empty => f.write_str("the name is empty"),
            NameError::TooLong => f.write_str("the name is over 255 characters"),
            NameError::Illegal(u) => write!(f, "the name has a character it may not: U+{u:04X}"),
            NameError::LoneSurrogate => f.write_str("the name has half of a surrogate pair"),
            NameError::InUse => f.write_str("the name is in use"),
            NameError::NoTail => f.write_str("every numeric tail is in use"),
        }
    }
}

/// `long` as a name is stored: leading spaces and trailing spaces and dots
/// dropped, and checked.
pub fn clean(long: &[u16]) -> Result<&[u16], NameError> {
    let start = long.iter().take_while(|&&u| u == 0x20).count();
    let long = &long[start..];
    let end = long.len()
        - long
            .iter()
            .rev()
            .take_while(|&&u| u == 0x20 || u == 0x2E)
            .count();
    let name = &long[..end];
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > MAX_UNITS {
        return Err(NameError::TooLong);
    }
    let mut i = 0;
    while i < name.len() {
        let u = name[i];
        match u {
            0..=0x1F | 0x22 | 0x2A | 0x2F | 0x3A | 0x3C | 0x3E | 0x3F | 0x5C | 0x7C => {
                return Err(NameError::Illegal(u));
            }
            0xD800..=0xDBFF if matches!(name.get(i + 1), Some(0xDC00..=0xDFFF)) => i += 1,
            0xD800..=0xDFFF => return Err(NameError::LoneSurrogate),
            _ => {}
        }
        i += 1;
    }
    Ok(name)
}

/// Whether an ASCII byte may stand in an 8.3 name (other than the dot).
fn short_ok(b: u8) -> bool {
    matches!(b,
        b'A'..=b'Z' | b'0'..=b'9' | b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'(' | b')'
        | b'-' | b'@' | b'^' | b'_' | b'`' | b'{' | b'}' | b'~')
}

/// An 8.3 name made from a long one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Basis {
    /// Eight characters of base and three of extension, space padded.
    pub name: [u8; 11],
    /// Anything was dropped, replaced or cut: the basis is not the name.
    pub lossy: bool,
}

/// The basis 8.3 name of `name`, which [`clean`] gave.
pub fn basis(name: &[u16]) -> Basis {
    let mut lossy = false;
    // A character (a surrogate pair is one) at a time, `char`s being 4 bytes.
    let mut kept: Vec<char> = Vec::with_capacity(name.len());
    for c in char::decode_utf16(name.iter().copied()) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        // Spaces go, and so do the dots before the first other character.
        let leading = kept.is_empty() && c == '.';
        lossy |= c == ' ' || leading;
        if c != ' ' && !leading {
            kept.push(c);
        }
    }
    let (base, ext) = match kept.iter().rposition(|&c| c == '.') {
        Some(at) => (&kept[..at], &kept[at + 1..]),
        None => (&kept[..], &kept[..0]),
    };
    let mut out = [b' '; 11];
    for (part, at, room) in [(base, 0, 8), (ext, 8, 3)] {
        let mut n = 0;
        for &c in part {
            // The dots inside the base are dropped.
            if c == '.' {
                lossy = true;
                continue;
            }
            if n == room {
                lossy = true;
                break;
            }
            let upper = if c.is_ascii() {
                c.to_ascii_uppercase() as u8
            } else {
                0
            };
            // Capitals are not a loss; a replaced character is.
            out[at + n] = if short_ok(upper) {
                upper
            } else {
                lossy = true;
                b'_'
            };
            n += 1;
        }
    }
    Basis { name: out, lossy }
}

/// The 8.3 name `basis` with tail `~n` (1 to 999999): the base cut to leave
/// room for it, the extension kept.
pub fn with_tail(basis: &[u8; 11], n: u32) -> [u8; 11] {
    let mut digits = [0u8; 7];
    let mut len = 0;
    let mut rest = n.clamp(1, MAX_TAIL);
    while rest > 0 {
        digits[len] = b'0' + (rest % 10) as u8;
        rest /= 10;
        len += 1;
    }
    let base = basis[..8].iter().take_while(|&&b| b != b' ').count();
    let keep = base.min(8 - 1 - len);
    let mut out = *basis;
    out[keep..8].fill(b' ');
    out[keep] = b'~';
    for i in 0..len {
        out[keep + 1 + i] = digits[len - 1 - i];
    }
    out
}

/// The first of `basis`'s tails `in_use` does not name, `~1` upward.
pub fn pick(
    basis: &[u8; 11],
    mut in_use: impl FnMut(&[u8; 11]) -> bool,
) -> Result<[u8; 11], NameError> {
    (1..=MAX_TAIL)
        .map(|n| with_tail(basis, n))
        .find(|name| !in_use(name))
        .ok_or(NameError::NoTail)
}

/// `name` as an 8.3 entry says it, if it is one: the 11 bytes (capitals) and
/// the NT case bits that give its lower case back. `None` for a name that
/// needs long entries (too long, a space, a second dot, a character 8.3
/// forbids, or mixed case in the base or the extension).
pub fn fits_short(name: &[u16]) -> Option<([u8; 11], u8)> {
    let dot = name.iter().rposition(|&u| u == 0x2E);
    let (base, ext) = match dot {
        Some(0) => return None,
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (name, &name[..0]),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || (dot.is_some() && ext.is_empty()) {
        return None;
    }
    let mut out = [b' '; 11];
    let mut case = 0;
    for (part, at, bit) in [(base, 0, CASE_BASE), (ext, 8, CASE_EXT)] {
        let (mut lower, mut upper) = (false, false);
        for (i, &u) in part.iter().enumerate() {
            let b = u8::try_from(u).ok().filter(u8::is_ascii)?;
            lower |= b.is_ascii_lowercase();
            upper |= b.is_ascii_uppercase();
            let b = b.to_ascii_uppercase();
            if !short_ok(b) {
                return None;
            }
            out[at + i] = b;
        }
        if lower && upper {
            return None;
        }
        if lower {
            case |= bit;
        }
    }
    Some((out, case))
}

/// The long-name entries of `name` (which [`clean`] gave) for the 8.3 entry
/// `short`, in the order they lie on the disk: last part first.
pub fn long_entries(name: &[u16], short: &[u8; 11]) -> Vec<[u8; 32]> {
    let sum = checksum(short);
    let parts = name.len().div_ceil(LFN_UNITS).min(LFN_PARTS);
    let mut out = Vec::with_capacity(parts);
    for part in (1..=parts).rev() {
        let mut e = [0u8; 32];
        e[0] = part as u8 | if part == parts { 0x40 } else { 0 };
        e[11] = ATTR_LFN;
        e[13] = sum;
        for (i, &at) in LFN_AT.iter().enumerate() {
            let unit = match (part - 1) * LFN_UNITS + i {
                n if n < name.len() => name[n],
                n if n == name.len() => 0,
                _ => 0xFFFF,
            };
            e[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        out.push(e);
    }
    out
}

/// What making a file needs of its directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The 8.3 name.
    pub short: [u8; 11],
    /// NT's case bits for byte 12 of the 8.3 entry ([`CASE_BASE`], [`CASE_EXT`]).
    pub case: u8,
    /// The long-name entries before it, in disk order; none when the 8.3 name
    /// (with its case bits) says it all.
    pub entries: Vec<[u8; 32]>,
}

/// Everything a name needs, against `in_use` (whether an 8.3 name is taken in
/// the directory, in capitals and padded as it is stored). A name that is
/// its own 8.3 form is used if it is free ([`NameError::InUse`] if not); any
/// other takes its basis if that is not lossy and free, and a tail if not.
pub fn plan(long: &[u16], mut in_use: impl FnMut(&[u8; 11]) -> bool) -> Result<Plan, NameError> {
    let name = clean(long)?;
    if let Some((short, case)) = fits_short(name) {
        return match in_use(&short) {
            true => Err(NameError::InUse),
            false => Ok(Plan {
                short,
                case,
                entries: Vec::new(),
            }),
        };
    }
    let b = basis(name);
    let short = match !b.lossy && !in_use(&b.name) {
        true => b.name,
        false => pick(&b.name, in_use)?,
    };
    Ok(Plan {
        short,
        case: 0,
        entries: long_entries(name, &short),
    })
}

#[cfg(test)]
#[path = "shortname_tests.rs"]
mod tests;

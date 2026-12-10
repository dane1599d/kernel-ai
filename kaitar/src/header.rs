//! One 512-byte tar header (POSIX ustar, GNU), its number fields, and pax
//! extended header records.

use crate::Error;

pub(crate) const BLOCK: usize = 512;

/// A header's format, from its magic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    /// POSIX ustar (`ustar\0` `00`), which pax extends: the prefix field is
    /// the front of the name.
    Ustar,
    /// GNU (`ustar ` ` \0`): the prefix field holds other things.
    Gnu,
}

/// A header, checked: its checksum, magic and size.
#[derive(Debug, Clone)]
pub(crate) struct Header {
    /// The name as the header has it (ustar: prefix, `/`, name), as bytes.
    pub(crate) name: Vec<u8>,
    pub(crate) size: u64,
    pub(crate) mtime: i64,
    pub(crate) kind: u8,
}

/// Whether `block` is all zeros (the end of the archive).
pub(crate) fn is_zero(block: &[u8; BLOCK]) -> bool {
    block.iter().all(|&b| b == 0)
}

/// A NUL-terminated field's bytes.
fn text(field: &[u8]) -> &[u8] {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    &field[..end]
}

/// Why a number field cannot be read.
pub(crate) enum Bad {
    Negative,
    Base256,
    NotOctal,
}

impl Bad {
    pub(crate) fn why(&self) -> &'static str {
        match self {
            Bad::Negative => "it is negative",
            Bad::Base256 => "it is in base-256, which only sizes past 8 GiB need",
            Bad::NotOctal => "it is not an octal number",
        }
    }
}

/// An octal field: leading spaces, octal digits, then NULs or spaces to its
/// end; all NULs or spaces is 0. A base-256 field (high bit set) is refused
/// with why (negative when its sign bit is set too).
pub(crate) fn octal(field: &[u8]) -> Result<u64, Bad> {
    if let Some(&first) = field.first()
        && first & 0x80 != 0
    {
        return Err(if first & 0x40 != 0 {
            Bad::Negative
        } else {
            Bad::Base256
        });
    }
    let field = &field[field.iter().take_while(|&&b| b == b' ').count()..];
    let digits = field
        .iter()
        .take_while(|b| (b'0'..=b'7').contains(b))
        .count();
    if field[digits..].iter().any(|&b| b != 0 && b != b' ') {
        return Err(if field[digits..].first() == Some(&b'-') {
            Bad::Negative
        } else {
            Bad::NotOctal
        });
    }
    let mut value: u64 = 0;
    for &d in &field[..digits] {
        value = value
            .checked_mul(8)
            .and_then(|v| v.checked_add(u64::from(d - b'0')))
            .ok_or(Bad::NotOctal)?;
    }
    Ok(value)
}

/// An mtime field: octal, or base-256 two's complement (a time before 1970
/// or far ahead), clamped to `i64`.
fn mtime(field: &[u8]) -> Result<i64, Bad> {
    match field.first() {
        Some(&first) if first & 0x80 != 0 => {
            let negative = first & 0x40 != 0;
            let mut value: i128 = if negative { -1 } else { 0 };
            value = (value << 6) | i128::from(first & 0x3F);
            for &b in &field[1..] {
                value = (value << 8) | i128::from(b);
            }
            Ok(value.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
        }
        _ => octal(field).map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
    }
}

impl Header {
    /// `block`, a header that is not all zeros: refused unless its checksum
    /// is right (summed as unsigned or, as old writers did, signed bytes) and
    /// its magic is ustar's or GNU's. `at` is where it starts in the tar.
    pub(crate) fn parse(block: &[u8; BLOCK], at: u64) -> Result<Header, Error> {
        let stored = octal(&block[148..156]).map_err(|_| Error::Checksum { at })?;
        let (mut unsigned, mut signed) = (0u64, 0i64);
        for (i, &b) in block.iter().enumerate() {
            let b = if (148..156).contains(&i) { b' ' } else { b };
            unsigned += u64::from(b);
            signed += i64::from(b as i8);
        }
        if stored != unsigned && i64::try_from(stored).ok() != Some(signed) {
            return Err(Error::Checksum { at });
        }
        // The version is not checked: writers put `00`, ` \0`, `0\0` (Ant)
        // and others there.
        let format = match &block[257..263] {
            b"ustar\0" => Format::Ustar,
            b"ustar " => Format::Gnu,
            _ => return Err(Error::NotTar("a header is not ustar, pax or GNU")),
        };
        let mut name = Vec::new();
        let prefix = text(&block[345..500]);
        if format == Format::Ustar && !prefix.is_empty() {
            name.extend_from_slice(prefix);
            name.push(b'/');
        }
        name.extend_from_slice(text(&block[..100]));
        let shown = || kaizip::names::shown(&name);
        let number = |field, why: Bad| Error::Number {
            name: shown(),
            field,
            why: why.why(),
        };
        let size = octal(&block[124..136]).map_err(|b| number("size", b))?;
        let mtime = mtime(&block[136..148]).map_err(|b| number("time", b))?;
        Ok(Header {
            size,
            mtime,
            kind: block[156],
            name,
        })
    }
}

/// What a pax extended header says that is read here.
#[derive(Debug, Default, Clone)]
pub(crate) struct Pax {
    pub(crate) path: Option<String>,
    pub(crate) linkpath: Option<String>,
    pub(crate) size: Option<u64>,
    pub(crate) mtime: Option<i64>,
}

/// The records of a pax extended header (`"%d %s=%s\n"`, the length counting
/// the whole record). A later record overrides an earlier one; an empty value
/// unsets, but for a size (`decimal`). GNU's sparse records are refused (a
/// sparse file is not read).
pub(crate) fn pax(mut data: &[u8]) -> Result<Pax, Error> {
    let bad = |why| Error::Pax { why };
    let mut pax = Pax::default();
    while !data.is_empty() {
        let digits = data.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 19 || data.get(digits) != Some(&b' ') {
            return Err(bad("a record has no length"));
        }
        let len: usize = core::str::from_utf8(&data[..digits])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(bad("a record has no length"))?;
        if len <= digits + 1 || len > data.len() || data[len - 1] != b'\n' {
            return Err(bad("a record's length is wrong"));
        }
        let record = &data[digits + 1..len - 1];
        data = &data[len..];
        let eq = record
            .iter()
            .position(|&b| b == b'=')
            .ok_or(bad("a record has no ="))?;
        let (key, value) = (&record[..eq], &record[eq + 1..]);
        if key.is_empty() {
            return Err(bad("a record has no key"));
        }
        let utf8 =
            |v: &[u8]| String::from_utf8(v.to_vec()).map_err(|_| bad("a record is not UTF-8"));
        match key {
            b"path" => pax.path = (!value.is_empty()).then(|| utf8(value)).transpose()?,
            b"linkpath" => pax.linkpath = (!value.is_empty()).then(|| utf8(value)).transpose()?,
            b"size" => pax.size = Some(decimal(value)?),
            b"mtime" => pax.mtime = (!value.is_empty()).then(|| seconds(value)).transpose()?,
            k if k.starts_with(b"GNU.sparse.") => return Err(bad("it is a sparse file")),
            _ => {}
        }
    }
    Ok(pax)
}

/// A pax `size`: decimal digits only (no sign or space), at most `u64::MAX`.
/// Empty is refused too: POSIX has it unset the size, back to the header's,
/// while Python's tarfile and libarchive read it as 0, and where an entry's
/// data ends must not depend on the reader.
fn decimal(v: &[u8]) -> Result<u64, Error> {
    let bad = Error::Pax {
        why: "a size is not a number",
    };
    if v.is_empty() || v.len() > 20 || !v.iter().all(u8::is_ascii_digit) {
        return Err(bad);
    }
    core::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(bad)
}

/// A pax `mtime`: decimal seconds, maybe negative, maybe with a fraction
/// (dropped).
fn seconds(v: &[u8]) -> Result<i64, Error> {
    let bad = Error::Pax {
        why: "a time is not a number",
    };
    let (neg, v) = match v.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, v),
    };
    let whole = v.split(|&b| b == b'.').next().unwrap_or(v);
    let frac = &v[whole.len()..];
    let frac_ok = frac.is_empty() || (frac.len() > 1 && frac[1..].iter().all(u8::is_ascii_digit));
    if whole.is_empty() || whole.len() > 18 || !whole.iter().all(u8::is_ascii_digit) || !frac_ok {
        return Err(bad);
    }
    let n: i64 = core::str::from_utf8(whole)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(bad)?;
    // Whole seconds, rounded down: -1.5 is -2.
    let below = neg && frac.iter().skip(1).any(|&d| d != b'0');
    Ok(if neg { -n - i64::from(below) } else { n })
}

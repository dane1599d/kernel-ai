//! The header and the tag table.

use crate::{Ceiling, Curve, Error, Limits};
use alloc::vec::Vec;

/// A four-byte signature.
pub type Sig = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// `scnr`
    Input,
    /// `mntr`
    Display,
    /// `prtr`
    Output,
    /// `link`
    Link,
    /// `abst`
    Abstract,
    /// `spac`
    ColorSpace,
    /// `nmcl`
    Named,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Rgb,
    Gray,
    Cmyk,
    Lab,
    Xyz,
    Other(Sig),
}

impl Space {
    fn from_sig(s: Sig) -> Space {
        match &s {
            b"RGB " => Space::Rgb,
            b"GRAY" => Space::Gray,
            b"CMYK" => Space::Cmyk,
            b"Lab " => Space::Lab,
            b"XYZ " => Space::Xyz,
            _ => Space::Other(s),
        }
    }
}

/// An XYZ number, each part an s15Fixed16 as stored (divide by 65536).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Xyz {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The declared size.
    pub size: u32,
    pub major: u8,
    pub minor: u8,
    pub class: Class,
    pub space: Space,
    pub pcs: Space,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    sig: Sig,
    offset: usize,
    size: usize,
}

/// A profile whose header and tag table have been checked.
#[derive(Clone, Debug)]
pub struct Profile<'a> {
    /// The profile, cut at its declared size.
    pub(crate) bytes: &'a [u8],
    pub(crate) header: Header,
    tags: Vec<Entry>,
    pub(crate) limits: Limits,
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn sig(b: &[u8], at: usize) -> Sig {
    [b[at], b[at + 1], b[at + 2], b[at + 3]]
}

fn read_xyz(s: Sig, d: &[u8]) -> Result<Xyz, Error> {
    if d.len() < 4 {
        return Err(Error::TagShort(s));
    }
    if &d[..4] != b"XYZ " {
        return Err(Error::TagType(s));
    }
    if d.len() < 20 {
        return Err(Error::TagShort(s));
    }
    Ok(Xyz {
        x: be32(d, 8) as i32,
        y: be32(d, 12) as i32,
        z: be32(d, 16) as i32,
    })
}

fn read_chad(s: Sig, d: &[u8]) -> Result<[i32; 9], Error> {
    if d.len() < 4 {
        return Err(Error::TagShort(s));
    }
    if &d[..4] != b"sf32" {
        return Err(Error::TagType(s));
    }
    if d.len() < 8 + 36 {
        return Err(Error::TagShort(s));
    }
    let mut m = [0; 9];
    for (i, v) in m.iter_mut().enumerate() {
        *v = be32(d, 8 + 4 * i) as i32;
    }
    Ok(m)
}

impl<'a> Profile<'a> {
    /// Checks the header and the tag table of `bytes`. Allocates one small entry per tag, at most `max_tags`.
    pub fn parse(bytes: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        if bytes.len() > limits.max_input {
            return Err(Error::TooBig(Ceiling::Input));
        }
        if bytes.len() < 132 {
            return Err(Error::Truncated);
        }
        if &bytes[36..40] != b"acsp" {
            return Err(Error::NotIcc);
        }
        let size = be32(bytes, 0);
        if size as usize > bytes.len() {
            return Err(Error::Truncated);
        }
        if size < 132 {
            return Err(Error::Size);
        }
        // Whatever follows the declared size is not the profile's.
        let bytes = &bytes[..size as usize];
        let size_us = bytes.len();
        let major = bytes[8];
        if major != 2 && major != 4 {
            return Err(Error::Version(major));
        }
        let class = match &sig(bytes, 12) {
            b"scnr" => Class::Input,
            b"mntr" => Class::Display,
            b"prtr" => Class::Output,
            b"link" => Class::Link,
            b"abst" => Class::Abstract,
            b"spac" => Class::ColorSpace,
            b"nmcl" => Class::Named,
            _ => return Err(Error::Header),
        };
        let space = Space::from_sig(sig(bytes, 16));
        let pcs = Space::from_sig(sig(bytes, 20));
        if class != Class::Link && !matches!(pcs, Space::Xyz | Space::Lab) {
            return Err(Error::Header);
        }
        let header = Header {
            size,
            major,
            minor: bytes[9] >> 4,
            class,
            space,
            pcs,
        };

        let n = be32(bytes, 128) as usize;
        if n > limits.max_tags {
            return Err(Error::TooBig(Ceiling::Tags));
        }
        let table_end = n
            .checked_mul(12)
            .and_then(|t| t.checked_add(132))
            .filter(|&t| t <= size_us)
            .ok_or(Error::Truncated)?;
        let mut tags = Vec::with_capacity(n);
        for i in 0..n {
            let at = 132 + 12 * i;
            let s = sig(bytes, at);
            let offset = be32(bytes, at + 4) as usize;
            let len = be32(bytes, at + 8) as usize;
            let end = offset.checked_add(len).ok_or(Error::TagRange(s))?;
            if offset < table_end || end > size_us {
                return Err(Error::TagRange(s));
            }
            tags.push(Entry {
                sig: s,
                offset,
                size: len,
            });
        }
        // A signature once.
        let mut sigs: Vec<Sig> = tags.iter().map(|e| e.sig).collect();
        sigs.sort_unstable();
        if let Some(w) = sigs.windows(2).find(|w| w[0] == w[1]) {
            return Err(Error::TagDuplicate(w[0]));
        }
        drop(sigs);
        // Spans may be shared whole, never partly.
        let mut spans: Vec<(usize, usize, Sig)> =
            tags.iter().map(|e| (e.offset, e.size, e.sig)).collect();
        spans.sort_unstable();
        let (mut last, mut last_end) = (None, 0usize);
        for &(o, s, g) in &spans {
            if last == Some((o, s)) {
                continue;
            }
            if o < last_end {
                return Err(Error::TagOverlap(g));
            }
            last = Some((o, s));
            last_end = o + s;
        }
        drop(spans);

        let p = Profile {
            bytes,
            header,
            tags,
            limits: *limits,
        };
        Ok(p)
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The tag signatures, in table order.
    pub fn tags(&self) -> impl Iterator<Item = Sig> + '_ {
        self.tags.iter().map(|e| e.sig)
    }

    /// A tag's bytes, type signature first.
    pub fn tag(&self, s: Sig) -> Option<&'a [u8]> {
        let e = self.tags.iter().find(|e| e.sig == s)?;
        Some(&self.bytes[e.offset..e.offset + e.size])
    }

    /// The media white point (`wtpt`), as stored: `Ok(None)` when there is
    /// none, an error when it is there and malformed. The transform does not
    /// use it, so a bad one never stops a profile from being read.
    pub fn white_point(&self) -> Result<Option<Xyz>, Error> {
        match self.tag(*b"wtpt") {
            Some(d) => read_xyz(*b"wtpt", d).map(Some),
            None => Ok(None),
        }
    }

    /// The chromatic adaptation matrix (`chad`), row by row, s15Fixed16 as
    /// stored, with the same `Ok(None)` and error as `white_point`. Read, not
    /// applied: the colorants are already in the PCS.
    pub fn chad(&self) -> Result<Option<[i32; 9]>, Error> {
        match self.tag(*b"chad") {
            Some(d) => read_chad(*b"chad", d).map(Some),
            None => Ok(None),
        }
    }

    /// A colorant tag (`rXYZ` and the like).
    pub fn xyz(&self, s: Sig) -> Result<Xyz, Error> {
        read_xyz(s, self.tag(s).ok_or(Error::Missing(s))?)
    }

    /// A tone curve tag (`rTRC`, `kTRC`, ...).
    pub fn curve(&self, s: Sig) -> Result<Curve<'a>, Error> {
        Curve::parse(s, self.tag(s).ok_or(Error::Missing(s))?, &self.limits)
    }
}

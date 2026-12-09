//! The TIFF structure: header, IFDs, entries, and the tags that are read.

use crate::fields::{micro_degrees, milli, parse_offset};
use crate::{Ceiling, DateTime, Error, Exif, Gps, Limits, Orientation, Rational};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Ifd0,
    Exif,
    Gps,
    Thumb,
}

/// One 12-byte entry.
struct Entry<'a> {
    tag: u16,
    ty: u16,
    count: u32,
    field: &'a [u8],
}

struct Walk<'a> {
    b: &'a [u8],
    le: bool,
    lim: &'a Limits,
    out: Exif,
    seen: Vec<usize>,
    queue: VecDeque<(usize, Kind, u8)>,
    thumb: (Option<u32>, Option<u32>),
    offset_fallback: Option<i16>,
    gps: GpsRaw,
    /// Whether this IFD's Exif and GPS pointers have been followed.
    followed: (bool, bool),
    /// Which tags have been read once (see `fill!`).
    tried: u32,
}

#[derive(Default)]
struct GpsRaw {
    lat_ref: Option<u8>,
    lat: Option<[Rational; 3]>,
    lon_ref: Option<u8>,
    lon: Option<[Rational; 3]>,
    alt_ref: Option<u8>,
    alt: Option<Rational>,
}

fn type_size(ty: u16) -> Option<u64> {
    match ty {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

/// Reads a tag's value once, whether or not it could be used: a second copy of
/// a tag is not looked at. A value that cannot be used counts as skipped.
macro_rules! fill {
    ($w:ident, $bit:literal, $slot:expr, $v:expr) => {
        if $w.tried & (1 << $bit) == 0 {
            $w.tried |= 1 << $bit;
            match $v {
                Some(v) => $slot = Some(v),
                None => $w.out.skipped += 1,
            }
        }
    };
}

/// Parses an Exif block (a TIFF header on). The thumbnail range is of `block`.
pub fn parse_tiff(block: &[u8], limits: &Limits) -> Result<Exif, Error> {
    if block.len() > limits.max_block {
        return Err(Error::TooBig(Ceiling::Block));
    }
    let le = match block.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err(Error::Header),
    };
    let mut w = Walk {
        b: block,
        le,
        lim: limits,
        out: Exif::default(),
        seen: Vec::new(),
        queue: VecDeque::new(),
        thumb: (None, None),
        offset_fallback: None,
        gps: GpsRaw::default(),
        followed: (false, false),
        tried: 0,
    };
    if w.u16(2) != Some(42) {
        return Err(Error::Header);
    }
    let first = w.u32(4).ok_or(Error::Header)? as usize;
    if first < 8 {
        return Err(Error::Offset);
    }
    w.queue.push_back((first, Kind::Ifd0, 0));
    // IFDs come off a queue, so nesting never costs stack.
    while let Some((at, kind, depth)) = w.queue.pop_front() {
        if w.seen.contains(&at) {
            w.out.skipped += 1;
            continue;
        }
        if w.seen.len() >= limits.max_ifds {
            return Err(Error::TooBig(Ceiling::Ifds));
        }
        if depth > limits.max_depth {
            return Err(Error::TooBig(Ceiling::Depth));
        }
        w.seen.push(at);
        w.ifd(at, kind, depth)?;
    }
    w.finish();
    Ok(w.out)
}

impl<'a> Walk<'a> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.b.get(at..at.checked_add(2)?)?;
        let v = [b[0], b[1]];
        Some(if self.le {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.b.get(at..at.checked_add(4)?)?;
        let v = [b[0], b[1], b[2], b[3]];
        Some(if self.le {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        })
    }

    /// Reads one IFD; only IFD0's faults are the file's.
    fn ifd(&mut self, at: usize, kind: Kind, depth: u8) -> Result<(), Error> {
        // An optional IFD that is not there (a pointer of 0 or 1 is common
        // damage) is skipped, not the file's fault.
        if kind != Kind::Ifd0 && at < 8 {
            return self.fault(kind);
        }
        let Some(count) = self.u16(at) else {
            return self.fault(kind);
        };
        let count = usize::from(count);
        // IFD0's count is held to the ceiling first; another IFD's only if its
        // table lies in the block.
        if kind == Kind::Ifd0 && count > self.lim.max_entries {
            return Err(Error::TooBig(Ceiling::Entries));
        }
        let table = at + 2;
        let end = table + 12 * count;
        if end > self.b.len() {
            return self.fault(kind);
        }
        if count > self.lim.max_entries {
            return Err(Error::TooBig(Ceiling::Entries));
        }
        self.followed = (false, false);
        for k in 0..count {
            let e = table + 12 * k;
            let entry = Entry {
                tag: self.u16(e).unwrap_or(0),
                ty: self.u16(e + 2).unwrap_or(0),
                count: self.u32(e + 4).unwrap_or(0),
                field: &self.b[e + 8..e + 12],
            };
            self.entry(kind, depth, &entry);
        }
        // IFD0's next is IFD1, which holds the thumbnail.
        if kind == Kind::Ifd0 {
            match self.u32(end) {
                Some(next) if next != 0 => {
                    self.queue
                        .push_back((next as usize, Kind::Thumb, depth.saturating_add(1)))
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn fault(&mut self, kind: Kind) -> Result<(), Error> {
        if kind == Kind::Ifd0 {
            return Err(Error::Offset);
        }
        self.out.skipped += 1;
        Ok(())
    }

    /// The entry's values: in its field if four bytes or fewer, else where
    /// the field points. `None` for an unknown type, a size that overflows or
    /// a place outside the block.
    fn data(&self, e: &Entry<'a>) -> Option<&'a [u8]> {
        let size = type_size(e.ty)?.checked_mul(u64::from(e.count))?;
        if size <= 4 {
            return e.field.get(..size as usize);
        }
        let v = [e.field[0], e.field[1], e.field[2], e.field[3]];
        let start = u64::from(if self.le {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        });
        let end = start.checked_add(size)?;
        if end > self.b.len() as u64 {
            return None;
        }
        self.b.get(start as usize..end as usize)
    }

    /// The first value of a SHORT or LONG entry.
    fn number(&self, e: &Entry<'a>) -> Option<u32> {
        let d = self.data(e)?;
        match e.ty {
            3 => Some(u32::from(self.u16_in(d)?)),
            4 => self.u32_in(d),
            _ => None,
        }
    }

    fn u16_in(&self, d: &[u8]) -> Option<u16> {
        let v = [*d.first()?, *d.get(1)?];
        Some(if self.le {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        })
    }

    fn u32_in(&self, d: &[u8]) -> Option<u32> {
        let v = [*d.first()?, *d.get(1)?, *d.get(2)?, *d.get(3)?];
        Some(if self.le {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        })
    }

    /// RATIONAL values `n` of them, from the first.
    fn rationals<const N: usize>(&self, e: &Entry<'a>) -> Option<[Rational; N]> {
        let d = self.data(e)?;
        if e.ty != 5 || (e.count as usize) < N {
            return None;
        }
        let mut out = [Rational { num: 0, den: 0 }; N];
        for (k, r) in out.iter_mut().enumerate() {
            *r = Rational {
                num: self.u32_in(d.get(8 * k..)?)?,
                den: self.u32_in(d.get(8 * k + 4..)?)?,
            };
        }
        Some(out)
    }

    /// ASCII: up to the first NUL (or all of it), no control bytes, UTF-8,
    /// within `max_text`, trimmed.
    fn text(&self, e: &Entry<'a>) -> Option<&'a str> {
        if e.ty != 2 || e.count as usize > self.lim.max_text {
            return None;
        }
        let d = self.data(e)?;
        let text = &d[..d.iter().position(|&c| c == 0).unwrap_or(d.len())];
        if text.iter().any(|&c| c < 0x20 || c == 0x7f) {
            return None;
        }
        let text = core::str::from_utf8(text).ok()?.trim();
        (!text.is_empty()).then_some(text)
    }

    /// Text for display (a make, a model): the characters that draw nothing
    /// or reorder what is around them (bidi overrides and isolates, zero-width
    /// and joiner characters, the byte-order mark, line and paragraph
    /// separators, C1 controls) are dropped, then it is trimmed; empty is none.
    fn shown_text(&self, e: &Entry<'a>) -> Option<String> {
        let t: String = self
            .text(e)?
            .chars()
            .filter(|&c| !c.is_control() && !textsafe::draws_nothing(c))
            .collect();
        let t = t.trim();
        (!t.is_empty()).then(|| String::from(t))
    }

    /// One ASCII letter (a reference), such as `N`.
    fn letter(&self, e: &Entry<'a>) -> Option<u8> {
        let d = self.data(e)?;
        (e.ty == 2 && !d.is_empty() && d[0].is_ascii_uppercase()).then(|| d[0])
    }

    fn entry(&mut self, kind: Kind, depth: u8, e: &Entry<'a>) {
        match (kind, e.tag) {
            // A pointer is followed once per IFD, so the queue stays small.
            (Kind::Ifd0 | Kind::Exif, 0x8769) => match self.number(e) {
                Some(at) if e.ty == 4 && !self.followed.0 => {
                    self.followed.0 = true;
                    let next = depth.saturating_add(1);
                    self.queue.push_back((at as usize, Kind::Exif, next));
                }
                _ => self.out.skipped += 1,
            },
            (Kind::Ifd0 | Kind::Exif, 0x8825) if self.lim.gps => match self.number(e) {
                Some(at) if e.ty == 4 && !self.followed.1 => {
                    self.followed.1 = true;
                    let next = depth.saturating_add(1);
                    self.queue.push_back((at as usize, Kind::Gps, next));
                }
                _ => self.out.skipped += 1,
            },
            (Kind::Ifd0, 0x0112) => {
                let v = self
                    .number(e)
                    .filter(|_| e.ty == 3)
                    .and_then(|c| Orientation::from_code(c as u16));
                fill!(self, 0, self.out.orientation, v);
            }
            (Kind::Ifd0, 0x010f) => fill!(self, 1, self.out.make, self.shown_text(e)),
            (Kind::Ifd0, 0x0110) => fill!(self, 2, self.out.model, self.shown_text(e)),
            (Kind::Ifd0, 0x0132) => {
                let v = self.text(e).and_then(DateTime::parse);
                fill!(self, 3, self.out.date_time, v);
            }
            (Kind::Exif, 0x9003) => {
                let v = self.text(e).and_then(DateTime::parse);
                fill!(self, 4, self.out.date_time_original, v);
            }
            (Kind::Exif, 0x9011) => {
                let v = self.text(e).and_then(parse_offset);
                fill!(self, 5, self.out.offset_minutes, v);
            }
            (Kind::Exif, 0x9010) => {
                let v = self.text(e).and_then(parse_offset);
                fill!(self, 6, self.offset_fallback, v);
            }
            (Kind::Exif, 0xa002) => fill!(self, 7, self.out.pixel_x, self.number(e)),
            (Kind::Exif, 0xa003) => fill!(self, 8, self.out.pixel_y, self.number(e)),
            (Kind::Exif, 0x829a) => fill!(
                self,
                9,
                self.out.exposure.time,
                self.rationals::<1>(e).map(|r| r[0])
            ),
            (Kind::Exif, 0x829d) => {
                fill!(
                    self,
                    10,
                    self.out.exposure.f_number,
                    self.rationals::<1>(e).map(|r| r[0])
                )
            }
            (Kind::Exif, 0x920a) => {
                fill!(
                    self,
                    11,
                    self.out.exposure.focal_length,
                    self.rationals::<1>(e).map(|r| r[0])
                )
            }
            (Kind::Exif, 0x8827) => {
                let v = self.number(e).filter(|_| e.ty == 3);
                fill!(self, 12, self.out.exposure.iso, v);
            }
            (Kind::Gps, 1) => fill!(self, 13, self.gps.lat_ref, self.letter(e)),
            (Kind::Gps, 2) => fill!(self, 14, self.gps.lat, self.rationals::<3>(e)),
            (Kind::Gps, 3) => fill!(self, 15, self.gps.lon_ref, self.letter(e)),
            (Kind::Gps, 4) => fill!(self, 16, self.gps.lon, self.rationals::<3>(e)),
            (Kind::Gps, 5) => {
                let v = self
                    .data(e)
                    .and_then(|d| d.first().copied())
                    .filter(|b| e.ty == 1 && *b <= 3);
                fill!(self, 17, self.gps.alt_ref, v);
            }
            (Kind::Gps, 6) => fill!(self, 18, self.gps.alt, self.rationals::<1>(e).map(|r| r[0])),
            (Kind::Thumb, 0x0201) => fill!(self, 19, self.thumb.0, self.number(e)),
            (Kind::Thumb, 0x0202) => fill!(self, 20, self.thumb.1, self.number(e)),
            _ => {}
        }
    }

    /// What the passes over the IFDs leave to be joined up.
    fn finish(&mut self) {
        if self.out.offset_minutes.is_none() {
            self.out.offset_minutes = self.offset_fallback;
        }
        if let (Some(start), Some(len)) = self.thumb {
            let end = u64::from(start) + u64::from(len);
            if len > 0 && end <= self.b.len() as u64 {
                self.out.thumbnail = Some(start as usize..end as usize);
            } else {
                self.out.skipped += 1;
            }
        }
        let g = &self.gps;
        let place =
            |v: Option<[Rational; 3]>, r: Option<u8>, max: u32, neg: u8, pos: u8| match (v, r) {
                (Some(v), Some(r)) if r == neg || r == pos => {
                    let n = i32::try_from(micro_degrees(v, max)?).ok()?;
                    Some(if r == neg { -n } else { n })
                }
                _ => None,
            };
        let gps = Gps {
            latitude_micro: place(g.lat, g.lat_ref, 90, b'S', b'N'),
            longitude_micro: place(g.lon, g.lon_ref, 180, b'W', b'E'),
            altitude_milli: g.alt.and_then(milli).map(|m| {
                if matches!(g.alt_ref, Some(1 | 3)) {
                    -m
                } else {
                    m
                }
            }),
        };
        if gps != Gps::default() {
            self.out.gps = Some(gps);
        }
    }
}

//! WAVE: RIFF (little-endian), RIFX (big-endian) and RF64 (64-bit sizes), PCM at
//! 8, 16, 24 and 32 bits, IEEE float at 32 and 64, `WAVE_FORMAT_EXTENSIBLE`
//! with its channel mask, and `LIST`/`INFO` tags.
//!
//! PCM is bit-exact: 8-bit WAVE is unsigned and is returned signed (minus 128),
//! the rest are read as they are, and [`Audio::bits`] is the container's depth.
//! An extensible file whose valid depth is below its container's (20 bits in 24)
//! keeps its samples as stored, left-justified, as the format has them. Float
//! is returned as 32-bit integers, `round(clamp(x, -1, 1) * 2^31)` (a NaN is 0),
//! so a value with at most 24 significant bits is exact.
//!
//! The file is checked before a sample is made: the form's size against the
//! file, every chunk against the form, `fmt `'s block alignment against its
//! channels and depth, the data against whole frames and [`Limits`], and, in
//! RF64, `ds64`'s sizes against the chunks. Strict on purpose: a size that
//! lies is refused, not repaired. A byte rate is informational and not checked.

use crate::chunk::{Walk, half, quad, text, word};
use crate::{Audio, Error, Format, Limits, keep_tag, make_room};

const MAX32: u32 = u32::MAX;

/// What `ds64` says (RF64 only).
struct Ds64 {
    data: u64,
    samples: u64,
    /// Chunks other than `data` whose 32-bit size is 0xFFFFFFFF.
    table: Vec<([u8; 4], u64)>,
}

struct Fmt {
    tag: u16,
    channels: u16,
    rate: u32,
    bits: u16,
    mask: Option<u32>,
}

fn bad(why: &str) -> Error {
    Error::Bad(why.into())
}

/// The standard base GUID of `WAVE_FORMAT_EXTENSIBLE` subformats, its first
/// field (the format tag) aside: data2 0, data3 0x0010, data4 below.
const GUID_TAIL: [u8; 8] = [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71];

fn parse_ds64(body: &[u8], len: usize) -> Result<Ds64, Error> {
    if body.len() < 28 {
        return Err(bad("the ds64 chunk is shorter than 28 bytes"));
    }
    let riff = quad(body, 0, false);
    if riff.saturating_add(8) > len as u64 {
        return Err(Error::Truncated);
    }
    let count = word(body, 24, false) as usize;
    // count x 12 cannot overflow a usize on 64 bits; it must fit the chunk.
    if (body.len() - 28) / 12 < count {
        return Err(bad("the ds64 table runs past its chunk"));
    }
    let table = (0..count)
        .map(|i| {
            let at = 28 + i * 12;
            (
                [body[at], body[at + 1], body[at + 2], body[at + 3]],
                quad(body, at + 4, false),
            )
        })
        .collect();
    Ok(Ds64 {
        data: quad(body, 8, false),
        samples: quad(body, 16, false),
        table,
    })
}

fn parse_fmt(body: &[u8], big: bool, limits: &Limits) -> Result<Fmt, Error> {
    if body.len() < 16 {
        return Err(bad("the fmt chunk is shorter than 16 bytes"));
    }
    let mut tag = half(body, 0, big);
    let channels = half(body, 2, big);
    let rate = word(body, 4, big);
    let align = half(body, 12, big);
    let bits = half(body, 14, big);
    let mut mask = None;
    if tag == 0xFFFE {
        if body.len() < 40 || half(body, 16, big) < 22 {
            return Err(bad("an extensible fmt chunk is shorter than 40 bytes"));
        }
        let valid = half(body, 18, big);
        let m = word(body, 20, big);
        // The subformat GUID: data1 is the format tag, then the fixed tail.
        let (d1, d2, d3) = (
            word(body, 24, big),
            half(body, 28, big),
            half(body, 30, big),
        );
        if d2 != 0 || d3 != 0x0010 || body[32..40] != GUID_TAIL {
            return Err(bad(
                "unsupported: a subformat that is not a WAVE format tag",
            ));
        }
        tag = u16::try_from(d1).map_err(|_| bad("unsupported: subformat tag"))?;
        if valid == 0 || valid > bits {
            return Err(bad("the valid bits are 0 or past the container's"));
        }
        if m != 0 {
            if m.count_ones() != u32::from(channels) {
                return Err(bad("the channel mask names another number of channels"));
            }
            mask = Some(m);
        }
    }
    match (tag, bits) {
        (1, 8 | 16 | 24 | 32) | (3, 32 | 64) => {}
        (1 | 3, _) => {
            return Err(bad(&format!(
                "unsupported: {bits}-bit {}",
                if tag == 1 { "PCM" } else { "float" }
            )));
        }
        _ => return Err(bad(&format!("unsupported: format tag {tag}"))),
    }
    if channels == 0 {
        return Err(bad("0 channels"));
    }
    if channels > limits.max_channels {
        return Err(Error::TooBig("channels"));
    }
    if rate == 0 {
        return Err(bad("a sample rate of 0"));
    }
    if rate > limits.max_rate {
        return Err(Error::TooBig("sample rate"));
    }
    let frame = u32::from(channels) * u32::from(bits) / 8;
    if u32::from(align) != frame {
        return Err(Error::Bad(format!(
            "block align {align}, but {channels} channels of {bits} bits are {frame} bytes"
        )));
    }
    Ok(Fmt {
        tag,
        channels,
        rate,
        bits,
        mask,
    })
}

/// `LIST` chunks of type `INFO`: tags, and the software as the vendor.
fn info(
    body: &[u8],
    big: bool,
    tags: &mut Vec<crate::Tag>,
    vendor: &mut Option<String>,
    limits: &Limits,
) -> Result<(), Error> {
    if body.len() < 4 || &body[..4] != b"INFO" {
        return Ok(());
    }
    let mut w = Walk::new(body, 4, body.len(), big);
    while let Some((id, size)) = w.header()? {
        let b = w.body(u64::from(size))?;
        // Past the ceiling nothing more is kept, so nothing is made of it.
        if tags.len() >= limits.max_tags && &id != b"ISFT" {
            continue;
        }
        let Some(value) = text(b, limits.max_tag_bytes) else {
            continue;
        };
        let other;
        let key = match &id {
            b"INAM" => "TITLE",
            b"IART" => "ARTIST",
            b"IPRD" => "ALBUM",
            b"ICMT" => "COMMENT",
            b"ICRD" => "DATE",
            b"IGNR" => "GENRE",
            b"ITRK" | b"IPRT" => "TRACKNUMBER",
            b"ICOP" => "COPYRIGHT",
            b"ISFT" => {
                vendor.get_or_insert(value);
                continue;
            }
            raw => {
                other = String::from_utf8_lossy(raw);
                &*other
            }
        };
        keep_tag(tags, key, &value, limits);
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    if bytes.len() < 12 {
        return Err(Error::Truncated);
    }
    if &bytes[8..12] != b"WAVE" {
        return Err(Error::Unsupported);
    }
    let (big, rf64) = (&bytes[..4] == b"RIFX", &bytes[..4] == b"RF64");
    let size = word(bytes, 4, big);
    let mut ds64 = None;
    let form_end = if rf64 {
        if size != MAX32 {
            return Err(bad("an RF64 file's RIFF size is not 0xFFFFFFFF"));
        }
        if bytes.len() < 20 || &bytes[12..16] != b"ds64" {
            return Err(bad("an RF64 file's first chunk is not ds64"));
        }
        let len = word(bytes, 16, false) as usize;
        let body = bytes.get(20..20 + len).ok_or(Error::Truncated)?;
        let d = parse_ds64(body, bytes.len())?;
        let end = quad(body, 0, false) + 8;
        ds64 = Some(d);
        end as usize
    } else {
        let end = u64::from(size) + 8;
        if end > bytes.len() as u64 {
            return Err(Error::Truncated);
        }
        end as usize
    };
    if form_end < 12 {
        return Err(bad("the form's size is smaller than its header"));
    }

    let (mut fmt, mut data) = (None, None);
    let (mut tags, mut vendor) = (Vec::new(), None);
    let mut w = Walk::new(bytes, 12, form_end, big);
    let mut first = true;
    while let Some((id, size32)) = w.header()? {
        let mut size = u64::from(size32);
        if let Some(d) = &ds64 {
            let given = if &id == b"data" {
                Some(d.data)
            } else {
                d.table.iter().find(|(i, _)| *i == id).map(|(_, s)| *s)
            };
            if size32 == MAX32 {
                size = given.ok_or_else(|| bad("a 0xFFFFFFFF size that ds64 does not give"))?;
            } else if let Some(g) = given
                && &id == b"data"
                && g != size
            {
                return Err(bad("ds64 and the data chunk give different sizes"));
            }
        }
        let body = w.body(size)?;
        match &id {
            b"ds64" if ds64.is_some() => {
                if !first {
                    return Err(bad("a second ds64 chunk"));
                }
            }
            b"fmt " => {
                if fmt.replace(parse_fmt(body, big, limits)?).is_some() {
                    return Err(bad("two fmt chunks"));
                }
            }
            b"data" => {
                if data.replace(body).is_some() {
                    return Err(bad("two data chunks"));
                }
            }
            b"LIST" => info(body, big, &mut tags, &mut vendor, limits)?,
            _ => {}
        }
        first = false;
    }
    let fmt = fmt.ok_or_else(|| bad("no fmt chunk"))?;
    let data = data.ok_or_else(|| bad("no data chunk"))?;

    let width = usize::from(fmt.bits / 8);
    let channels = usize::from(fmt.channels);
    let frame = width * channels;
    if data.len() % frame != 0 {
        return Err(bad("the data is not a whole number of frames"));
    }
    let frames = (data.len() / frame) as u64;
    if let Some(d) = &ds64
        && d.samples != frames
    {
        return Err(Error::Bad(format!(
            "ds64 counts {} frames, the data holds {frames}",
            d.samples
        )));
    }
    let total = frames * channels as u64;
    if total > limits.max_samples {
        return Err(Error::TooBig("total samples"));
    }
    let mut samples = Vec::new();
    make_room(&mut samples, total as usize, limits)?;
    let float = fmt.tag == 3;
    for s in data.chunks_exact(width) {
        samples.push(match (float, width) {
            (false, 1) => i32::from(s[0]) - 128,
            (false, 2) => i32::from(if big {
                i16::from_be_bytes([s[0], s[1]])
            } else {
                i16::from_le_bytes([s[0], s[1]])
            }),
            (false, 3) => {
                if big {
                    i32::from_be_bytes([s[0], s[1], s[2], 0]) >> 8
                } else {
                    i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8
                }
            }
            (false, _) => {
                let w = [s[0], s[1], s[2], s[3]];
                if big {
                    i32::from_be_bytes(w)
                } else {
                    i32::from_le_bytes(w)
                }
            }
            (true, 4) => {
                let w = [s[0], s[1], s[2], s[3]];
                let v = if big {
                    f32::from_be_bytes(w)
                } else {
                    f32::from_le_bytes(w)
                };
                crate::float_to_i32(f64::from(v))
            }
            (true, _) => {
                let mut w = [0u8; 8];
                w.copy_from_slice(s);
                let v = if big {
                    f64::from_be_bytes(w)
                } else {
                    f64::from_le_bytes(w)
                };
                crate::float_to_i32(v)
            }
        });
    }
    Ok(Audio {
        format: Format::Wav,
        channels: fmt.channels,
        rate: fmt.rate,
        bits: if float { 32 } else { fmt.bits as u8 },
        samples,
        vendor,
        tags,
        channel_mask: fmt.mask,
    })
}

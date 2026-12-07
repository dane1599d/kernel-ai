//! Ogg Vorbis and Opus: pages (capture, version, sequence, CRC), the comment
//! packet they carry, and its `METADATA_BLOCK_PICTURE` comments.

use crate::b64::decode_base64;
use crate::block::picture;
use crate::{Ceiling, Covers, Data, Error, Limits, Refusal, Refused, Source};
use alloc::vec::Vec;

/// Ogg's CRC-32: polynomial 0x04C11DB7, no reflection, start 0, no final xor.
const TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            r = if r & 0x8000_0000 != 0 {
                (r << 1) ^ 0x04C1_1DB7
            } else {
                r << 1
            };
            k += 1;
        }
        t[i] = r;
        i += 1;
    }
    t
};

fn crc(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c = (c << 8) ^ TABLE[usize::from((c >> 24) as u8 ^ b)];
    }
    c
}

struct Page<'a> {
    flags: u8,
    serial: u32,
    seq: u32,
    lacing: &'a [u8],
    body: &'a [u8],
    /// Where the next page would begin.
    end: usize,
}

/// The page at `at`, its CRC checked.
fn page(file: &[u8], at: usize) -> Result<Page<'_>, Error> {
    let h = file.get(at..).filter(|r| r.len() >= 27);
    let h = h.ok_or(Error::Truncated)?;
    if &h[..4] != b"OggS" || h[4] != 0 {
        return Err(Error::Page);
    }
    let table = 27 + usize::from(h[26]);
    let lacing = h.get(27..table).ok_or(Error::Truncated)?;
    let size: usize = lacing.iter().map(|&s| usize::from(s)).sum();
    let body = h.get(table..table + size).ok_or(Error::Truncated)?;
    let stored = u32::from_le_bytes([h[22], h[23], h[24], h[25]]);
    let sum = crc(crc(crc(crc(0, &h[..22]), &[0; 4]), &h[26..table]), body);
    if sum != stored {
        return Err(Error::Crc);
    }
    Ok(Page {
        flags: h[5],
        serial: u32::from_le_bytes([h[14], h[15], h[16], h[17]]),
        seq: u32::from_le_bytes([h[18], h[19], h[20], h[21]]),
        lacing,
        body,
        end: at + table + size,
    })
}

/// The first logical stream's second packet (its comment header) and the
/// codec: whole packets are put together from lacing values (255 means the
/// packet goes on, in the next page if need be), under `max_block` and
/// `max_pages`, and no page is skipped, repeated or stray.
fn comment_packet(file: &[u8], l: &Limits) -> Result<(Vec<u8>, Source), Error> {
    let (mut at, mut serial, mut seq) = (0usize, None, 0u32);
    let (mut open, mut idx, mut source) = (false, 0u8, Source::OggVorbis);
    let mut seen_bos = false;
    let mut buf = Vec::new();
    for pages in 0.. {
        if pages == l.max_pages {
            return Err(Error::TooBig(Ceiling::Pages));
        }
        if at == file.len() {
            // Streams began and none was Vorbis or Opus.
            return Err(if serial.is_none() && seen_bos {
                Error::Unsupported
            } else {
                Error::Truncated
            });
        }
        let p = page(file, at)?;
        at = p.end;
        match serial {
            // Streams begin together, each on a page of its own: the first
            // that is Vorbis or Opus is the one (a Skeleton, `fishead`, may
            // come first); the pages of the others are skipped.
            None if p.flags & 2 == 0 => {
                return Err(if seen_bos {
                    Error::Unsupported
                } else {
                    Error::Sequence
                });
            }
            None if !(p.body.starts_with(b"\x01vorbis") || p.body.starts_with(b"OpusHead")) => {
                seen_bos = true;
                continue;
            }
            None if p.seq != 0 => return Err(Error::Sequence),
            None => serial = Some(p.serial),
            Some(s) if s != p.serial => continue,
            Some(_) => {
                seq = seq.wrapping_add(1);
                if p.seq != seq {
                    return Err(Error::Sequence);
                }
            }
        }
        if (p.flags & 1 != 0) != open {
            return Err(Error::Sequence);
        }
        let mut off = 0;
        for &s in p.lacing {
            let seg = &p.body[off..off + usize::from(s)];
            off += usize::from(s);
            if idx == 0 {
                // Only the codec's name is wanted of the first packet.
                let room = 8usize.saturating_sub(buf.len()).min(seg.len());
                buf.extend_from_slice(&seg[..room]);
            } else {
                if buf.len() + seg.len() > l.max_block {
                    return Err(Error::TooBig(Ceiling::Block));
                }
                buf.extend_from_slice(seg);
            }
            open = s == 255;
            if open {
                continue;
            }
            if idx == 1 {
                let (name, kept) = match source {
                    Source::OggOpus => (&b"OpusTags"[..], 8),
                    _ => (&b"\x03vorbis"[..], 7),
                };
                if !buf.starts_with(name) {
                    return Err(Error::Malformed);
                }
                buf.drain(..kept);
                return Ok((buf, source));
            }
            source = if buf.starts_with(b"\x01vorbis") {
                Source::OggVorbis
            } else if buf.starts_with(b"OpusHead") {
                Source::OggOpus
            } else {
                return Err(Error::Unsupported);
            };
            buf.clear();
            idx = 1;
        }
    }
    unreachable!()
}

fn u32le(b: &[u8], at: usize) -> Result<u32, Error> {
    let r = b.get(at..at.wrapping_add(4)).ok_or(Error::Truncated)?;
    Ok(u32::from_le_bytes([r[0], r[1], r[2], r[3]]))
}

const KEY: &[u8] = b"METADATA_BLOCK_PICTURE=";

/// The pictures in a Vorbis comment block (vendor string, then a count and
/// that many length-prefixed comments, little-endian): each
/// `METADATA_BLOCK_PICTURE` comment is base64 of a PICTURE block. A length
/// that runs past the block is [`Error::Truncated`]. `candidates` counts the
/// pictures met so far in the file, across blocks.
pub(crate) fn comments(
    packet: &[u8],
    source: Source,
    candidates: &mut usize,
    out: &mut Covers,
    l: &Limits,
) -> Result<(), Error> {
    let skip = |at: usize, n: u32| {
        let n = usize::try_from(n).map_err(|_| Error::Truncated)?;
        at.checked_add(n)
            .filter(|e| *e <= packet.len())
            .ok_or(Error::Truncated)
    };
    let mut at = skip(4, u32le(packet, 0)?)?;
    let count = u32le(packet, at)?;
    at += 4;
    let walk = count.min(u32::try_from(l.max_comments).unwrap_or(u32::MAX));
    out.skipped = out.skipped.saturating_add(count - walk);
    for _ in 0..walk {
        let n = u32le(packet, at)?;
        let end = skip(at + 4, n)?;
        let c = &packet[at + 4..end];
        at = end;
        if c.len() < KEY.len() || !c[..KEY.len()].eq_ignore_ascii_case(KEY) {
            continue;
        }
        let index = *candidates;
        *candidates += 1;
        if index >= l.max_pictures {
            out.dropped = out.dropped.saturating_add(1);
            continue;
        }
        let v = &c[KEY.len()..];
        match one(v, source, l) {
            Ok(p) => out.pictures.push(p),
            Err(why) => out.refused.push(Refused { index, why }),
        }
    }
    Ok(())
}

/// One comment's value to a picture, its bytes decoded.
fn one(value: &[u8], source: Source, l: &Limits) -> Result<crate::Picture, Refusal> {
    if value.len() > l.max_base64 || value.len() / 4 * 3 > l.max_block {
        return Err(Refusal::TooBig);
    }
    let mut block = decode_base64(value, l.max_block).ok_or(Refusal::Base64)?;
    let mut p = picture(&block, 0, source, l)?;
    if let Data::Range(r) = p.data {
        block.truncate(r.end);
        block.drain(..r.start);
        p.data = Data::Bytes(block);
    }
    Ok(p)
}

/// The pictures of an Ogg Vorbis or Opus file: the `METADATA_BLOCK_PICTURE`
/// comments of the first logical stream's comment header, decoded. The pages
/// up to the end of that header are read, each with its CRC and sequence
/// checked; the rest of the file is not looked at. [`Error::Unsupported`] for
/// another codec.
pub fn read_ogg(file: &[u8], l: &Limits) -> Result<Covers, Error> {
    if file.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let (packet, source) = comment_packet(file, l)?;
    let mut out = Covers::default();
    comments(&packet, source, &mut 0, &mut out, l)?;
    Ok(out)
}

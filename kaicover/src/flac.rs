//! FLAC: `fLaC`, then metadata blocks of a type and a 24-bit length.

use crate::block::picture;
use crate::ogg::comments;
use crate::{Ceiling, Covers, Error, Limits, Source};

/// The pictures of a FLAC file: its PICTURE blocks (type 6) and any
/// `METADATA_BLOCK_PICTURE` in its Vorbis comment block (type 4), as ranges of
/// `file` or, from a comment, decoded bytes. A block that runs past the end of
/// the file is [`Error::Truncated`]; one past `max_block` is skipped, as a
/// refused picture if it is a picture.
pub fn read_flac(file: &[u8], l: &Limits) -> Result<Covers, Error> {
    if file.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    if !file.starts_with(b"fLaC") {
        return Err(Error::Unsupported);
    }
    let mut out = Covers::default();
    let mut at = 4usize;
    let mut candidates = 0usize;
    for walked in 0.. {
        if walked == l.max_blocks {
            return Err(Error::TooBig(Ceiling::Blocks));
        }
        let h = file.get(at..at + 4).ok_or(Error::Truncated)?;
        let (last, ty) = (h[0] & 0x80 != 0, h[0] & 0x7f);
        let len = usize::from(h[1]) << 16 | usize::from(h[2]) << 8 | usize::from(h[3]);
        let start = at + 4;
        if ty == 127 {
            return Err(Error::Malformed);
        }
        let end = start.checked_add(len).filter(|e| *e <= file.len());
        let end = end.ok_or(Error::Truncated)?;
        let block = &file[start..end];
        match ty {
            6 => {
                if candidates < l.max_pictures {
                    let r = if len > l.max_block {
                        Err(crate::Refusal::TooBig)
                    } else {
                        picture(block, start, Source::Flac, l)
                    };
                    match r {
                        Ok(p) => out.pictures.push(p),
                        Err(why) => out.refused.push(crate::Refused {
                            index: candidates,
                            why,
                        }),
                    }
                } else {
                    out.dropped = out.dropped.saturating_add(1);
                }
                candidates += 1;
            }
            4 if len <= l.max_block => {
                comments(block, Source::Flac, &mut candidates, &mut out, l)?;
            }
            4 => out.skipped = out.skipped.saturating_add(1),
            _ => {}
        }
        if last {
            return Ok(out);
        }
        at = end;
    }
    unreachable!()
}

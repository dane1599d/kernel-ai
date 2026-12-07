//! A FLAC PICTURE block (also what a `METADATA_BLOCK_PICTURE` comment holds
//! once decoded), and what a picture's bytes are.

use crate::text::clean_text;
use crate::{Claim, Data, Kind, Limits, Picture, Refusal, Source};
use alloc::string::String;
use core::ops::Range;

/// The picture types a picture may sniff as.
pub(crate) fn image_type(bytes: &[u8], l: &Limits) -> Option<&'static str> {
    // `nosniff`: no scriptable type is wanted, and none is looked for.
    let v = kaisniff::sniff(bytes, None, true, &l.sniff).essence();
    [
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/bmp",
    ]
    .into_iter()
    .find(|t| *t == v)
}

/// Whether what was claimed is what the bytes are (`image/jpg` is JPEG, case
/// and a `;` parameter do not count).
pub(crate) fn claim(claimed: &str, sniffed: &str) -> Claim {
    let essence = claimed.split(';').next().unwrap_or("").trim();
    if essence.is_empty() {
        return Claim::Unclaimed;
    }
    let same = |t: &str| essence.eq_ignore_ascii_case(t);
    if same(sniffed) || (sniffed == "image/jpeg" && same("image/jpg")) {
        Claim::Agrees
    } else {
        Claim::Disagrees
    }
}

/// A cursor over a block, every read checked.
struct Cur<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cur<'a> {
    fn u32(&mut self) -> Result<u32, Refusal> {
        let r = self.b.get(self.at..self.at.wrapping_add(4));
        let r = r.ok_or(Refusal::Length)?;
        self.at += 4;
        Ok(u32::from_be_bytes([r[0], r[1], r[2], r[3]]))
    }

    /// The next `n` bytes (a length from the file) as a range of the block.
    fn take(&mut self, n: u32) -> Result<Range<usize>, Refusal> {
        let n = usize::try_from(n).map_err(|_| Refusal::Length)?;
        let end = self.at.checked_add(n).ok_or(Refusal::Length)?;
        if end > self.b.len() {
            return Err(Refusal::Length);
        }
        let r = self.at..end;
        self.at = end;
        Ok(r)
    }
}

/// Reads the picture in `block`, which is at `base` in whatever the caller
/// will slice: the bytes are a range of that, `base` added.
pub(crate) fn picture(
    block: &[u8],
    base: usize,
    source: Source,
    l: &Limits,
) -> Result<Picture, Refusal> {
    let mut c = Cur { b: block, at: 0 };
    let kind = Kind::from_number(c.u32()?);
    let n = c.u32()?;
    let mime = c.take(n)?;
    if &block[mime.clone()] == b"-->" {
        return Err(Refusal::Link);
    }
    let mime = &block[mime];
    if mime.len() > l.max_text || !mime.iter().all(|b| (0x20..0x7f).contains(b)) {
        return Err(Refusal::Mime);
    }
    let claimed = String::from_utf8_lossy(mime).into_owned();
    let n = c.u32()?;
    let description = clean_text(&block[c.take(n)?], l.max_text);
    let (width, height, depth, colors) = (c.u32()?, c.u32()?, c.u32()?, c.u32()?);
    let n = c.u32()?;
    if usize::try_from(n).map_or(true, |n| n > l.max_picture) {
        return Err(Refusal::TooBig);
    }
    let data = c.take(n)?;
    let mime = image_type(&block[data.clone()], l).ok_or(Refusal::NotAnImage)?;
    let data = Data::Range(base + data.start..base + data.end);
    Ok(Picture {
        source,
        kind,
        claim: claim(&claimed, mime),
        claimed,
        mime,
        description,
        width,
        height,
        depth,
        colors,
        data,
    })
}

//! WebP through `image-webp` 0.2: the header gives the canvas and, for an
//! animation, the frame count, so the whole decode (every frame, as RGBA) is
//! checked against the ceilings before any of it is made. `image-webp`
//! composes an animation's frames itself; its working set (an animation's
//! canvas and a frame's buffer, a still's planes) is worked out from the
//! header and charged to the budget before it decodes. Its own memory limit
//! covers only metadata, which is never read here.

use crate::{
    Budget, Ceiling, Error, Format, Frame, Image, Info, Limits, check_size, rgba_bytes, to_rgba,
};
use image_webp::{DecodingError, WebPDecoder};
use std::io::Cursor;

fn bad(e: DecodingError) -> Error {
    match e {
        DecodingError::MemoryLimitExceeded => Error::TooBig(Ceiling::Bytes),
        e => Error::Bad(Format::Webp, e.to_string()),
    }
}

fn open(bytes: &[u8]) -> Result<WebPDecoder<Cursor<&[u8]>>, Error> {
    WebPDecoder::new(Cursor::new(bytes)).map_err(bad)
}

fn frames_of(decoder: &WebPDecoder<Cursor<&[u8]>>) -> u32 {
    if decoder.is_animated() {
        decoder.num_frames()
    } else {
        1
    }
}

pub(crate) fn probe(bytes: &[u8], _: &Limits) -> Result<Info, Error> {
    let decoder = open(bytes)?;
    let (width, height) = decoder.dimensions();
    Ok(Info {
        format: Format::Webp,
        width,
        height,
        frames: Some(frames_of(&decoder)),
    })
}

/// Whether the first image chunk of a still is lossless (`VP8L`), by walking
/// the RIFF chunks; `None` when none is found.
fn lossless(bytes: &[u8]) -> Option<bool> {
    let mut at = 12usize;
    while let Some(head) = bytes.get(at..at.checked_add(8)?) {
        let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        match &head[..4] {
            b"VP8L" => return Some(true),
            b"VP8 " => return Some(false),
            _ => {
                at = at
                    .checked_add(8)?
                    .checked_add(size)?
                    .checked_add(size & 1)?
            }
        }
    }
    None
}

/// Counts what `image-webp` holds that the output does not: an animation's
/// canvas and one frame's buffer (two canvases at most); a still's lossless
/// pixels (4 B each) when it has no alpha to decode into, and a lossy one's
/// planes (1.5 B each, and 1 B more for alpha).
fn reserve_working_set(
    bytes: &[u8],
    decoder: &WebPDecoder<Cursor<&[u8]>>,
    width: u32,
    height: u32,
    budget: &mut Budget,
) -> Result<(), Error> {
    let px = u64::from(width) * u64::from(height);
    let extra = if decoder.is_animated() {
        px * 8
    } else {
        match lossless(bytes) {
            Some(true) if decoder.has_alpha() => 0,
            Some(true) => px * 4,
            _ => px * 3 / 2 + if decoder.has_alpha() { px } else { 0 },
        }
    };
    budget.reserve(extra)
}

pub(crate) fn decode(bytes: &[u8], budget: &mut Budget) -> Result<Image, Error> {
    let mut decoder = open(bytes)?;
    let (width, height) = decoder.dimensions();
    check_size(budget.limits, width, height)?;
    let count = frames_of(&decoder);
    if count == 0 {
        return Err(Error::Bad(
            Format::Webp,
            String::from("an animation with no frames"),
        ));
    }
    if count > budget.limits.max_frames {
        return Err(Error::TooBig(Ceiling::Frames));
    }
    let size = rgba_bytes(width, height);
    // Every frame, before the first is made.
    let all = size
        .checked_mul(u64::from(count))
        .ok_or(Error::TooBig(Ceiling::Bytes))?;
    if all > budget.left() {
        return Err(Error::TooBig(Ceiling::Bytes));
    }
    reserve_working_set(bytes, &decoder, width, height, budget)?;
    let raw_len = decoder
        .output_buffer_size()
        .ok_or(Error::TooBig(Ceiling::Bytes))?;
    let channels = if decoder.has_alpha() { 4 } else { 3 };
    let mut raw = budget.buffer(raw_len as u64)?;
    decoder.set_memory_limit(usize::try_from(budget.left()).unwrap_or(usize::MAX));
    let mut frames = Vec::with_capacity(count as usize);
    for _ in 0..count {
        budget.frame()?;
        let delay_ms = if decoder.is_animated() {
            decoder.read_frame(&mut raw).map_err(bad)?
        } else {
            decoder.read_image(&mut raw).map_err(bad)?;
            0
        };
        let mut rgba = budget.buffer(size)?;
        to_rgba(&raw, channels, &mut rgba);
        frames.push(Frame { rgba, delay_ms });
    }
    if frames.len() == 1 {
        frames[0].delay_ms = 0;
    }
    Ok(Image {
        format: Format::Webp,
        width,
        height,
        frames,
        loops: None,
    })
}

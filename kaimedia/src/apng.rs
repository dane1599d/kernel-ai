//! Animated PNG: `acTL` and `fcTL` through `png`, each frame composed onto the
//! whole canvas. `png` checks the sequence numbers (`fcTL` and `fdAT`, from 0,
//! each one more than the last), that a frame lies inside the canvas, and that
//! the dispose and blend ops are known, and refuses the file otherwise.
//!
//! What is counted in the budget: the raw frame `png` decodes into (as big as
//! the canvas), the working canvas, one canvas per frame returned, and, the
//! first time a frame disposes to "previous", the saved copy of the canvas.
//! The claimed frame count is checked against `Limits::max_frames` before
//! any frame is decoded; frames past the claimed count are not read.

use crate::{Budget, Ceiling, Error, Format, Frame, Image, rgba_bytes};
use png::{BlendOp, DisposeOp, FrameControl, Reader};
use std::io::Cursor;

/// A delay of `num / den` seconds in milliseconds, rounded. The spec has a
/// zero `den` mean 100 (hundredths of a second).
pub(crate) fn delay_ms(num: u16, den: u16) -> u32 {
    let den = if den == 0 { 100 } else { u64::from(den) };
    // At most 65_535_000: well inside a u32.
    ((u64::from(num) * 1000 + den / 2) / den) as u32
}

fn pixel(src: &[u8]) -> [u8; 4] {
    match *src {
        [g] => [g, g, g, 255],
        [g, a] => [g, g, g, a],
        [r, g, b] => [r, g, b, 255],
        [r, g, b, a] => [r, g, b, a],
        _ => [0; 4],
    }
}

/// `src` over `dst`, neither premultiplied, as the spec has it, in 8 bits.
fn over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let (sa, da) = (u32::from(src[3]), u32::from(dst[3]));
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    // The result's alpha, times 255.
    let oa = sa * 255 + da * (255 - sa);
    let mix = |s: u8, d: u8| {
        ((u32::from(s) * sa * 255 + u32::from(d) * da * (255 - sa) + oa / 2) / oa) as u8
    };
    [
        mix(src[0], dst[0]),
        mix(src[1], dst[1]),
        mix(src[2], dst[2]),
        ((oa + 127) / 255) as u8,
    ]
}

fn bad(why: &str) -> Error {
    Error::Bad(Format::Png, String::from(why))
}

/// The canvas rows `fc` covers, as (byte offset, byte length).
fn rows(fc: &FrameControl, width: u32) -> impl Iterator<Item = (usize, usize)> {
    let len = fc.width as usize * 4;
    let (x, y, w) = (fc.x_offset as usize, fc.y_offset as usize, width as usize);
    (0..fc.height as usize).map(move |r| (((y + r) * w + x) * 4, len))
}

pub(crate) fn decode(
    mut reader: Reader<Cursor<&[u8]>>,
    budget: &mut Budget,
    channels: usize,
) -> Result<Image, Error> {
    let (width, height) = (reader.info().width, reader.info().height);
    let anim = *reader
        .info()
        .animation_control()
        .ok_or_else(|| bad("no acTL"))?;
    if anim.num_frames > budget.limits.max_frames {
        return Err(Error::TooBig(Ceiling::Frames));
    }
    let size = rgba_bytes(width, height);
    let raw_size = reader
        .output_buffer_size()
        .ok_or(Error::TooBig(Ceiling::Bytes))?;
    let mut raw = budget.buffer(raw_size as u64)?;
    let mut canvas = budget.buffer(size)?;
    let mut saved: Option<Vec<u8>> = None;
    let mut frames = Vec::new();
    for index in 0..anim.num_frames {
        // A default image that is no frame of the animation (no `fcTL` before
        // its `IDAT`) is skipped to reach the first frame.
        if index == 0 && reader.info().frame_control().is_none() {
            reader.next_frame_info().map_err(crate::png::bad)?;
        }
        budget.frame()?;
        let out = reader.next_frame(&mut raw).map_err(crate::png::bad)?;
        let fc = *reader
            .info()
            .frame_control()
            .ok_or_else(|| bad("a frame without its fcTL"))?;
        if (out.width, out.height) != (fc.width, fc.height) {
            return Err(bad("a frame is not the size its fcTL says"));
        }
        // The first frame has nothing before it to go back to.
        let dispose = match (index, fc.dispose_op) {
            (0, DisposeOp::Previous) => DisposeOp::Background,
            (_, op) => op,
        };
        if dispose == DisposeOp::Previous {
            match saved.as_mut() {
                Some(copy) => copy.copy_from_slice(&canvas),
                None => {
                    let mut copy = budget.buffer(size)?;
                    copy.copy_from_slice(&canvas);
                    saved = Some(copy);
                }
            }
        }
        // `png` puts an interlaced frame's rows a canvas row apart, whatever
        // the frame's width.
        let line = if reader.info().interlaced {
            width as usize * channels
        } else {
            out.line_size
        };
        for (r, (at, len)) in rows(&fc, width).enumerate() {
            let src = raw[r * line..][..fc.width as usize * channels].chunks_exact(channels);
            for (src, dst) in src.zip(canvas[at..at + len].as_chunks_mut::<4>().0) {
                let p = pixel(src);
                *dst = match fc.blend_op {
                    BlendOp::Source => p,
                    BlendOp::Over => over(p, *dst),
                };
            }
        }
        let mut rgba = budget.buffer(size)?;
        rgba.copy_from_slice(&canvas);
        frames.push(Frame {
            rgba,
            delay_ms: delay_ms(fc.delay_num, fc.delay_den),
        });
        match dispose {
            DisposeOp::None => {}
            DisposeOp::Background => {
                for (at, len) in rows(&fc, width) {
                    canvas[at..at + len].fill(0);
                }
            }
            DisposeOp::Previous => {
                if let Some(copy) = &saved {
                    canvas.copy_from_slice(copy);
                }
            }
        }
    }
    // One frame is a still.
    let still = frames.len() == 1;
    if still {
        frames[0].delay_ms = 0;
    }
    Ok(Image {
        format: Format::Png,
        width,
        height,
        frames,
        loops: (!still).then_some(anim.num_plays),
    })
}

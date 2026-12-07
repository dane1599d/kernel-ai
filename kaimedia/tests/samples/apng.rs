//! Animated PNGs for the tests: made with `png`'s encoder, then taken apart
//! and put back together chunk by chunk when a test needs a lie in one field.

use png::{BlendOp, DisposeOp};

/// One frame to encode: where it goes, how long it shows, how it is blended
/// and disposed, and its RGBA8 pixels (`w` x `h`).
#[derive(Clone)]
pub struct Fr {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub delay: (u16, u16),
    pub dispose: DisposeOp,
    pub blend: BlendOp,
    pub rgba: Vec<u8>,
}

impl Fr {
    /// A frame of `w` x `h` at (`x`, `y`), shown 1/10 s, undisposed and
    /// copied (source), whose pixel (i, j) is `f(i, j)`.
    pub fn at(x: u32, y: u32, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Fr {
        let mut rgba = Vec::new();
        for j in 0..h {
            for i in 0..w {
                rgba.extend_from_slice(&f(i, j));
            }
        }
        Fr {
            x,
            y,
            w,
            h,
            delay: (1, 10),
            dispose: DisposeOp::None,
            blend: BlendOp::Source,
            rgba,
        }
    }

    pub fn ops(mut self, dispose: DisposeOp, blend: BlendOp) -> Fr {
        self.dispose = dispose;
        self.blend = blend;
        self
    }

    pub fn delay(mut self, num: u16, den: u16) -> Fr {
        self.delay = (num, den);
        self
    }
}

/// A `w` x `h` canvas animated through `frames`, played `plays` times (0 for
/// ever). With `default`, that image (the whole canvas) is the PNG's default
/// image and no frame of the animation; without, the first frame is both and
/// must be the whole canvas.
pub fn apng(w: u32, h: u32, plays: u32, default: Option<&[u8]>, frames: &[Fr]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(frames.len() as u32, plays).unwrap();
        encoder.set_sep_def_img(default.is_some()).unwrap();
        let mut writer = encoder.write_header().unwrap();
        if let Some(rgba) = default {
            writer.write_image_data(rgba).unwrap();
        }
        for f in frames {
            writer.set_frame_dimension(f.w, f.h).unwrap();
            writer.set_frame_position(f.x, f.y).unwrap();
            writer.set_frame_delay(f.delay.0, f.delay.1).unwrap();
            writer.set_dispose_op(f.dispose).unwrap();
            writer.set_blend_op(f.blend).unwrap();
            writer.write_image_data(&f.rgba).unwrap();
        }
        writer.finish().unwrap();
    }
    out
}

pub type Chunk = ([u8; 4], Vec<u8>);

/// The chunks of a PNG, in order.
pub fn chunks(bytes: &[u8]) -> Vec<Chunk> {
    let mut at = 8;
    let mut out = Vec::new();
    while at + 12 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let name = bytes[at + 4..at + 8].try_into().unwrap();
        out.push((name, bytes[at + 8..at + 8 + len].to_vec()));
        at += 12 + len;
    }
    out
}

/// A PNG of `chunks`, each with its CRC.
pub fn join(chunks: &[Chunk]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in chunks {
        super::png_chunk(&mut out, name, body);
    }
    out
}

/// `bytes` with the `n`th chunk named `name` (from 0) changed by `edit`.
pub fn edited(bytes: &[u8], name: &[u8; 4], n: usize, edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut all = chunks(bytes);
    let at = all
        .iter()
        .enumerate()
        .filter(|(_, c)| &c.0 == name)
        .nth(n)
        .map(|(i, _)| i)
        .expect("a chunk to edit");
    edit(&mut all[at].1);
    join(&all)
}

/// `bytes` with the `n`th chunk named `name` taken out.
pub fn without(bytes: &[u8], name: &[u8; 4], n: usize) -> Vec<u8> {
    let mut all = chunks(bytes);
    let at = all
        .iter()
        .enumerate()
        .filter(|(_, c)| &c.0 == name)
        .nth(n)
        .map(|(i, _)| i)
        .expect("a chunk to take out");
    all.remove(at);
    join(&all)
}

/// `fcTL`'s fields, as byte offsets in its body.
pub const SEQ: usize = 0;
pub const WIDTH: usize = 4;
pub const HEIGHT: usize = 8;
pub const X: usize = 12;
pub const Y: usize = 16;
pub const DELAY_NUM: usize = 20;
pub const DELAY_DEN: usize = 22;

pub fn put32(body: &mut [u8], at: usize, v: u32) {
    body[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

pub fn put16(body: &mut [u8], at: usize, v: u16) {
    body[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

//! WAVE and AIFF writers for the tests: chunks, forms, `fmt `, 80-bit rates.
#![allow(dead_code)]

fn w32(v: u32, big: bool) -> [u8; 4] {
    if big {
        v.to_be_bytes()
    } else {
        v.to_le_bytes()
    }
}
fn w16(v: u16, big: bool) -> [u8; 2] {
    if big {
        v.to_be_bytes()
    } else {
        v.to_le_bytes()
    }
}

/// `id`, size, body, and a pad byte if the body is odd.
pub fn chunk(id: &[u8; 4], body: &[u8], big: bool) -> Vec<u8> {
    let mut v = id.to_vec();
    v.extend_from_slice(&w32(body.len() as u32, big));
    v.extend_from_slice(body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

/// `kind` (RIFF, RIFX, FORM), the size of what follows, `ty`, the chunks.
pub fn form(kind: &[u8; 4], ty: &[u8; 4], chunks: &[Vec<u8>], big: bool) -> Vec<u8> {
    let body: Vec<u8> = ty.iter().copied().chain(chunks.concat()).collect();
    let mut v = kind.to_vec();
    v.extend_from_slice(&w32(body.len() as u32, big));
    v.extend(body);
    v
}

#[derive(Clone)]
pub struct Fmt {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub bits: u16,
    /// Overrides the block align (the right one by default).
    pub align: Option<u16>,
    /// WAVE_FORMAT_EXTENSIBLE: valid bits, mask, the subformat's tag.
    pub ext: Option<(u16, u32, u16)>,
}

impl Fmt {
    pub fn pcm(rate: u32, bits: u16, channels: u16) -> Fmt {
        Fmt {
            tag: 1,
            channels,
            rate,
            bits,
            align: None,
            ext: None,
        }
    }
    pub fn float(rate: u32, bits: u16, channels: u16) -> Fmt {
        Fmt {
            tag: 3,
            ..Fmt::pcm(rate, bits, channels)
        }
    }
    pub fn body(&self, big: bool) -> Vec<u8> {
        let align = self
            .align
            .unwrap_or((u32::from(self.channels) * u32::from(self.bits) / 8) as u16);
        let mut v = Vec::new();
        let tag = if self.ext.is_some() { 0xFFFE } else { self.tag };
        v.extend_from_slice(&w16(tag, big));
        v.extend_from_slice(&w16(self.channels, big));
        v.extend_from_slice(&w32(self.rate, big));
        v.extend_from_slice(&w32(self.rate.wrapping_mul(u32::from(align)), big));
        v.extend_from_slice(&w16(align, big));
        v.extend_from_slice(&w16(self.bits, big));
        if let Some((valid, mask, sub)) = self.ext {
            v.extend_from_slice(&w16(22, big));
            v.extend_from_slice(&w16(valid, big));
            v.extend_from_slice(&w32(mask, big));
            v.extend_from_slice(&w32(u32::from(sub), big));
            v.extend_from_slice(&w16(0, big));
            v.extend_from_slice(&w16(0x0010, big));
            v.extend_from_slice(&[0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
        }
        v
    }
}

/// Samples as WAVE stores them: 8-bit unsigned, the rest two's complement.
pub fn pcm_bytes(samples: &[i32], bits: u16, big: bool) -> Vec<u8> {
    let mut v = Vec::new();
    for s in samples {
        match bits {
            8 => v.push((*s + 128) as u8),
            16 => v.extend_from_slice(&w16(*s as i16 as u16, big)),
            24 => {
                let b = s.to_be_bytes();
                if big {
                    v.extend_from_slice(&b[1..]);
                } else {
                    v.extend_from_slice(&[b[3], b[2], b[1]]);
                }
            }
            _ => v.extend_from_slice(&w32(*s as u32, big)),
        }
    }
    v
}

pub fn f32_bytes(samples: &[f32], big: bool) -> Vec<u8> {
    samples.iter().flat_map(|s| w32(s.to_bits(), big)).collect()
}

pub fn f64_bytes(samples: &[f64], big: bool) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|s| {
            if big {
                s.to_bits().to_be_bytes()
            } else {
                s.to_bits().to_le_bytes()
            }
        })
        .collect()
}

/// A WAVE (RIFF, or RIFX if `big`) with the chunks in the order given.
pub fn wave(chunks: &[Vec<u8>], big: bool) -> Vec<u8> {
    form(if big { b"RIFX" } else { b"RIFF" }, b"WAVE", chunks, big)
}

/// A plain one: `fmt ` then `data`.
pub fn wave_of(f: &Fmt, data: &[u8], big: bool) -> Vec<u8> {
    wave(
        &[chunk(b"fmt ", &f.body(big), big), chunk(b"data", data, big)],
        big,
    )
}

/// `LIST` of type `INFO`.
pub fn info(items: &[(&[u8; 4], &str)], big: bool) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, text) in items {
        let mut t = text.as_bytes().to_vec();
        t.push(0);
        body.extend(chunk(id, &t, big));
    }
    chunk(b"LIST", &body, big)
}

/// An RF64 file: `ds64` first, then the chunks. `sizes` are what the data
/// chunk's 32-bit size field holds (0xFFFFFFFF in a real one).
pub struct Rf64 {
    pub riff: Option<u64>,
    pub data: Option<u64>,
    pub samples: Option<u64>,
    pub table: Vec<([u8; 4], u64)>,
    pub data_field: u32,
}

pub fn rf64(f: &Fmt, data: &[u8], r: &Rf64) -> Vec<u8> {
    let frames = data.len() as u64 / u64::from(f.channels * f.bits / 8).max(1);
    let mut d = Vec::new();
    d.extend_from_slice(&0u64.to_le_bytes()); // riff size, patched below
    d.extend_from_slice(&r.data.unwrap_or(data.len() as u64).to_le_bytes());
    d.extend_from_slice(&r.samples.unwrap_or(frames).to_le_bytes());
    d.extend_from_slice(&(r.table.len() as u32).to_le_bytes());
    for (id, s) in &r.table {
        d.extend_from_slice(id);
        d.extend_from_slice(&s.to_le_bytes());
    }
    let mut data_chunk = b"data".to_vec();
    data_chunk.extend_from_slice(&r.data_field.to_le_bytes());
    data_chunk.extend_from_slice(data);
    if data.len() % 2 == 1 {
        data_chunk.push(0);
    }
    let rest: Vec<u8> = chunk(b"ds64", &d, false)
        .into_iter()
        .chain(chunk(b"fmt ", &f.body(false), false))
        .chain(data_chunk)
        .collect();
    let riff = r.riff.unwrap_or(4 + rest.len() as u64);
    // Patch the riff size into ds64's body (20 + 12 + ... : "RF64" size "WAVE" ds64 size = 20).
    let mut v = b"RF64".to_vec();
    v.extend_from_slice(&u32::MAX.to_le_bytes());
    v.extend_from_slice(b"WAVE");
    v.extend(rest);
    v[20..28].copy_from_slice(&riff.to_le_bytes());
    v
}

/// IEEE 754 extended (80-bit) for a non-negative `f64`.
pub fn ext80(x: f64) -> [u8; 10] {
    let mut b = [0u8; 10];
    if x == 0.0 {
        return b;
    }
    let bits = x.to_bits();
    let (sign, e, m) = (
        (bits >> 63) as u16,
        ((bits >> 52) & 0x7FF) as i32,
        bits & ((1 << 52) - 1),
    );
    let (exp, mant) = if e == 0x7FF {
        (
            0x7FFF,
            if m == 0 {
                1u64 << 63
            } else {
                (1u64 << 63) | (m << 11)
            },
        )
    } else {
        ((e - 1023 + 16383) as u16, (1u64 << 63) | (m << 11))
    };
    b[..2].copy_from_slice(&((sign << 15) | exp).to_be_bytes());
    b[2..].copy_from_slice(&mant.to_be_bytes());
    b
}

/// A `COMM` body: AIFF's 18 bytes, AIFC's 22 plus a name.
pub fn comm(
    channels: u16,
    frames: u32,
    size: u16,
    rate: [u8; 10],
    aifc: Option<&[u8; 4]>,
) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&channels.to_be_bytes());
    v.extend_from_slice(&frames.to_be_bytes());
    v.extend_from_slice(&size.to_be_bytes());
    v.extend_from_slice(&rate);
    if let Some(c) = aifc {
        v.extend_from_slice(c);
        v.extend_from_slice(&[0, 0]); // an empty pstring, padded to even
    }
    v
}

pub fn ssnd(offset: u32, data: &[u8]) -> Vec<u8> {
    let mut v = offset.to_be_bytes().to_vec();
    v.extend_from_slice(&0u32.to_be_bytes());
    v.extend(std::iter::repeat_n(0xEE, offset as usize));
    v.extend_from_slice(data);
    v
}

/// AIFF samples: `bytes` wide each, left-justified in `size` bits.
pub fn aiff_bytes(samples: &[i32], size: u16, little: bool) -> Vec<u8> {
    let width = usize::from(size).div_ceil(8);
    let mut v = Vec::new();
    for s in samples {
        let left = ((*s as i64) << (32 - u32::from(size))) as i32;
        let b = left.to_be_bytes();
        if little {
            v.extend(b[..width].iter().rev());
        } else {
            v.extend_from_slice(&b[..width]);
        }
    }
    v
}

pub fn aiff(chunks: &[Vec<u8>], aifc: bool) -> Vec<u8> {
    form(b"FORM", if aifc { b"AIFC" } else { b"AIFF" }, chunks, true)
}

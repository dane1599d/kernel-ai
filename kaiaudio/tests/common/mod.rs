//! Clips the tests make themselves: a small FLAC writer (constant, verbatim and
//! fixed-predictor subframes, every channel assignment, Rice-coded residuals in
//! one partition) and an Ogg page writer for hand-built headers.
#![allow(dead_code)]

pub mod vorbis;
pub mod wav;

pub struct Bits {
    pub out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    pub fn new() -> Self {
        Bits {
            out: Vec::new(),
            acc: 0,
            n: 0,
        }
    }
    /// The low `bits` bits of `v`, most significant first.
    pub fn put(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }
    pub fn signed(&mut self, v: i64, bits: u32) {
        self.put(v as u64 & ((1u64 << bits) - 1), bits);
    }
    pub fn align(&mut self) {
        while self.n != 0 {
            self.put(0, 1);
        }
    }
}

pub fn crc8(data: &[u8]) -> u8 {
    let mut c = 0u8;
    for &b in data {
        c ^= b;
        for _ in 0..8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ 0x07
            } else {
                c << 1
            };
        }
    }
    c
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut c = 0u16;
    for &b in data {
        c ^= u16::from(b) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x8005
            } else {
                c << 1
            };
        }
    }
    c
}

#[derive(Clone, Copy, Debug)]
pub enum Sub {
    Constant,
    Verbatim,
    Fixed(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Assign {
    Independent,
    LeftSide,
    SideRight,
    MidSide,
}

pub struct Flac {
    pub rate: u32,
    pub bits: u32,
    pub channels: usize,
    pub block: usize,
    /// What STREAMINFO says the total is (0 = unknown).
    pub declared: u64,
    pub tags: Vec<(String, String)>,
    pub assign: Assign,
    /// The subframe kinds, taken in turn per frame and channel.
    pub subs: Vec<Sub>,
    /// Added to the last residual of each fixed subframe, to overshoot.
    pub bump: i64,
}

impl Flac {
    pub fn new(rate: u32, bits: u32, channels: usize) -> Self {
        Flac {
            rate,
            bits,
            channels,
            block: 1152,
            declared: u64::MAX,
            tags: Vec::new(),
            assign: Assign::Independent,
            subs: vec![Sub::Verbatim],
            bump: 0,
        }
    }

    /// `pcm` is interleaved.
    pub fn encode(&self, pcm: &[i32]) -> Vec<u8> {
        let frames = pcm.len() / self.channels;
        let mut out = b"fLaC".to_vec();
        let has_tags = !self.tags.is_empty();
        let mut info = Bits::new();
        info.put(self.block as u64, 16);
        info.put(self.block as u64, 16);
        info.put(0, 24);
        info.put(0, 24);
        info.put(u64::from(self.rate), 20);
        info.put(self.channels as u64 - 1, 3);
        info.put(u64::from(self.bits) - 1, 5);
        let total = if self.declared == u64::MAX {
            frames as u64
        } else {
            self.declared
        };
        info.put(total, 36);
        info.out.extend_from_slice(&[0; 16]);
        out.push(if has_tags { 0 } else { 0x80 });
        out.extend_from_slice(&[0, 0, 34]);
        out.extend_from_slice(&info.out);
        if has_tags {
            let mut v = Vec::new();
            let vendor = b"kaiaudio-test";
            v.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
            v.extend_from_slice(vendor);
            v.extend_from_slice(&(self.tags.len() as u32).to_le_bytes());
            for (k, val) in &self.tags {
                let s = format!("{k}={val}");
                v.extend_from_slice(&(s.len() as u32).to_le_bytes());
                v.extend_from_slice(s.as_bytes());
            }
            out.push(0x80 | 4);
            out.extend_from_slice(&(v.len() as u32).to_be_bytes()[1..]);
            out.extend_from_slice(&v);
        }
        let mut turn = 0;
        for (number, start) in (0..frames).step_by(self.block).enumerate() {
            let n = self.block.min(frames - start);
            out.extend_from_slice(&self.frame(pcm, start, n, number as u32, &mut turn));
        }
        out
    }

    fn frame(&self, pcm: &[i32], start: usize, n: usize, number: u32, turn: &mut usize) -> Vec<u8> {
        let ch = self.channels;
        let col = |c: usize| -> Vec<i64> {
            (0..n)
                .map(|i| i64::from(pcm[(start + i) * ch + c]))
                .collect()
        };
        let (cols, code, widths): (Vec<Vec<i64>>, u64, Vec<u32>) = match (ch, self.assign) {
            (2, Assign::LeftSide) => {
                let (l, r) = (col(0), col(1));
                let side = l.iter().zip(&r).map(|(a, b)| a - b).collect();
                (vec![l, side], 8, vec![self.bits, self.bits + 1])
            }
            (2, Assign::SideRight) => {
                let (l, r) = (col(0), col(1));
                let side = l.iter().zip(&r).map(|(a, b)| a - b).collect();
                (vec![side, r], 9, vec![self.bits + 1, self.bits])
            }
            (2, Assign::MidSide) => {
                let (l, r) = (col(0), col(1));
                let mid = l.iter().zip(&r).map(|(a, b)| (a + b) >> 1).collect();
                let side = l.iter().zip(&r).map(|(a, b)| a - b).collect();
                (vec![mid, side], 10, vec![self.bits, self.bits + 1])
            }
            _ => (
                (0..ch).map(col).collect(),
                ch as u64 - 1,
                vec![self.bits; ch],
            ),
        };
        let mut head = Bits::new();
        head.put(0xFFF8, 16);
        head.put(7, 4); // block size: 16 bits at the end of the header
        head.put(0, 4); // rate: STREAMINFO's
        head.put(code, 4);
        head.put(
            match self.bits {
                8 => 1,
                12 => 2,
                16 => 4,
                20 => 5,
                24 => 6,
                other => panic!("the writer has no depth code for {other} bits"),
            },
            3,
        );
        head.put(0, 1);
        // The frame number, UTF-8 coded.
        match number {
            0..=0x7F => head.put(u64::from(number), 8),
            0x80..=0x7FF => {
                head.put(0xC0 | u64::from(number >> 6), 8);
                head.put(0x80 | u64::from(number & 0x3F), 8);
            }
            _ => {
                head.put(0xE0 | u64::from(number >> 12), 8);
                head.put(0x80 | u64::from((number >> 6) & 0x3F), 8);
                head.put(0x80 | u64::from(number & 0x3F), 8);
            }
        }
        head.put(n as u64 - 1, 16);
        let crc = crc8(&head.out);
        head.put(u64::from(crc), 8);
        let mut body = Bits::new();
        body.out = head.out;
        for (c, width) in cols.iter().zip(&widths) {
            let sub = self.subs[*turn % self.subs.len()];
            *turn += 1;
            subframe(&mut body, c, *width, sub, self.bump);
        }
        body.align();
        let crc = crc16(&body.out);
        body.out.extend_from_slice(&crc.to_be_bytes());
        body.out
    }
}

fn subframe(b: &mut Bits, s: &[i64], width: u32, sub: Sub, bump: i64) {
    b.put(0, 1);
    match sub {
        Sub::Constant => {
            // Only honest when the column is constant; otherwise verbatim.
            if s.iter().all(|&v| v == s[0]) {
                b.put(0, 6);
                b.put(0, 1);
                b.signed(s[0], width);
            } else {
                subframe_verbatim(b, s, width);
            }
        }
        Sub::Verbatim => subframe_verbatim(b, s, width),
        Sub::Fixed(order) if order >= s.len() => subframe_verbatim(b, s, width),
        Sub::Fixed(order) => {
            b.put(8 + order as u64, 6);
            b.put(0, 1);
            for &v in &s[..order] {
                b.signed(v, width);
            }
            let coef: &[i64] = match order {
                0 => &[],
                1 => &[1],
                2 => &[2, -1],
                3 => &[3, -3, 1],
                _ => &[4, -6, 4, -1],
            };
            let mut res: Vec<i64> = (order..s.len())
                .map(|i| {
                    s[i] - coef
                        .iter()
                        .enumerate()
                        .map(|(k, c)| c * s[i - 1 - k])
                        .sum::<i64>()
                })
                .collect();
            if let Some(last) = res.last_mut() {
                *last += bump;
            }
            b.put(0, 2); // Rice, 4-bit parameter
            b.put(0, 4); // one partition
            let fold = |r: i64| ((r << 1) ^ (r >> 63)) as u64;
            // The parameter with the fewest bits.
            let cost = |k: u32| {
                res.iter()
                    .map(|&r| (fold(r) >> k) + 1 + u64::from(k))
                    .sum::<u64>()
            };
            let k = (0..=14).min_by_key(|&k| cost(k)).unwrap();
            b.put(u64::from(k), 4);
            for &r in &res {
                let u = fold(r);
                for _ in 0..(u >> k) {
                    b.put(0, 1);
                }
                b.put(1, 1);
                b.put(u & ((1 << k) - 1), k);
            }
        }
    }
}

fn subframe_verbatim(b: &mut Bits, s: &[i64], width: u32) {
    // The leading padding bit was written by the caller.
    b.put(1, 6);
    b.put(0, 1);
    for &v in s {
        b.signed(v, width);
    }
}

/// A deterministic test signal in `bits`-bit range, `frames` x `channels`,
/// interleaved: tones, noise, and the extremes at the start.
pub fn signal(frames: usize, channels: usize, bits: u32) -> Vec<i32> {
    let max = (1i64 << (bits - 1)) - 1;
    let min = -(1i64 << (bits - 1));
    let mut seed = 0x1234_5678_9ABC_DEF0u64;
    let mut out = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        for c in 0..channels {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = ((seed >> 33) as i64 % 2001) - 1000;
            let t = (i as f64) * (0.01 + 0.007 * c as f64);
            let tone = (t.sin() * 0.6 + (t * 7.3).sin() * 0.2) * max as f64;
            let mut v = (tone as i64 + noise * (max / 40_000).max(1)).clamp(min, max);
            if i < 4 {
                v = [max, min, max, min][(i + c) % 4];
            }
            out.push(v as i32);
        }
    }
    out
}

// ---- Ogg ----

pub fn ogg_crc(data: &[u8]) -> u32 {
    let mut c = 0u32;
    for &b in data {
        c ^= u32::from(b) << 24;
        for _ in 0..8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ 0x04C1_1DB7
            } else {
                c << 1
            };
        }
    }
    c
}

/// One Ogg page holding one whole packet (under 255 x 255 bytes).
pub fn page(kind: u8, granule: i64, serial: u32, seq: u32, packet: &[u8]) -> Vec<u8> {
    let mut lacing = vec![255u8; packet.len() / 255];
    lacing.push((packet.len() % 255) as u8);
    let mut p = b"OggS".to_vec();
    p.push(0);
    p.push(kind);
    p.extend_from_slice(&granule.to_le_bytes());
    p.extend_from_slice(&serial.to_le_bytes());
    p.extend_from_slice(&seq.to_le_bytes());
    p.extend_from_slice(&[0; 4]);
    p.push(lacing.len() as u8);
    p.extend_from_slice(&lacing);
    p.extend_from_slice(packet);
    let crc = ogg_crc(&p);
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}

pub fn vorbis_ident(channels: u8, rate: u32, b0: u8, b1: u8) -> Vec<u8> {
    let mut p = vec![1];
    p.extend_from_slice(b"vorbis");
    p.extend_from_slice(&0u32.to_le_bytes());
    p.push(channels);
    p.extend_from_slice(&rate.to_le_bytes());
    p.extend_from_slice(&[0; 12]);
    p.push(b0 | (b1 << 4));
    p.push(1);
    p
}

pub fn vorbis_comment(vendor_len: u32, vendor: &[u8], count: u32, rest: &[u8]) -> Vec<u8> {
    let mut p = vec![3];
    p.extend_from_slice(b"vorbis");
    p.extend_from_slice(&vendor_len.to_le_bytes());
    p.extend_from_slice(vendor);
    p.extend_from_slice(&count.to_le_bytes());
    p.extend_from_slice(rest);
    p.push(1);
    p
}

/// An Ogg file of header packets, one per page, the last marked end of stream
/// when `end` is set.
pub fn ogg_of(packets: &[Vec<u8>], end: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, p) in packets.iter().enumerate() {
        let mut kind = if i == 0 { 2 } else { 0 };
        if end && i + 1 == packets.len() {
            kind |= 4;
        }
        out.extend_from_slice(&page(kind, 0, 7, i as u32, p));
    }
    out
}

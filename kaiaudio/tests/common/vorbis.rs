//! A small Vorbis stream the tests build themselves: a setup header from plain
//! structs (so a test can change one field) and audio packets that follow the
//! decoder's bit order, enough to decode and to be mutated.

use super::{ogg_crc, page};

pub struct VBits {
    pub out: Vec<u8>,
    n: usize,
}

impl VBits {
    pub fn new() -> Self {
        VBits {
            out: Vec::new(),
            n: 0,
        }
    }
    /// The low `bits` bits of `v`, least significant first.
    pub fn put(&mut self, v: u64, bits: u32) {
        for i in 0..bits {
            if self.n.is_multiple_of(8) {
                self.out.push(0);
            }
            *self.out.last_mut().unwrap() |= (((v >> i) & 1) as u8) << (self.n % 8);
            self.n += 1;
        }
    }
    /// A Huffman code, first bit first.
    pub fn code(&mut self, code: u64, len: u32) {
        for i in (0..len).rev() {
            self.put((code >> i) & 1, 1);
        }
    }
}

fn ilog(v: u64) -> u32 {
    64 - v.leading_zeros()
}

#[derive(Clone)]
pub struct Book {
    pub dims: u32,
    /// A codeword length per entry; 0 is an unused entry.
    pub lengths: Vec<u32>,
    /// Instead of `lengths`: ordered, starting at length 1, these run counts.
    pub runs: Option<Vec<u32>>,
    /// `(lookup type, bits per value, values)`.
    pub lookup: Option<(u32, u32, Vec<u32>)>,
}

#[derive(Clone)]
pub struct Class {
    pub dims: u32,
    pub sub: u32,
    pub master: u32,
    /// One more than the book, 0 for none; `1 << sub` of them.
    pub books: Vec<u32>,
}

#[derive(Clone)]
pub enum Floor {
    Zero {
        order: u32,
        rate: u32,
        bark: u32,
        amp_bits: u32,
        offset: u32,
        books: Vec<u32>,
    },
    One {
        classes: Vec<Class>,
        parts: Vec<u32>,
        mult: u32,
        rangebits: u32,
        xs: Vec<u32>,
    },
}

#[derive(Clone)]
pub struct Residue {
    pub kind: u32,
    pub begin: u32,
    pub end: u32,
    pub part: u32,
    pub classbook: u32,
    pub cascade: Vec<u32>,
    /// Per class, the book of each set bit of its cascade (bits 0 to 6).
    pub books: Vec<Vec<u32>>,
}

#[derive(Clone)]
pub struct Mapping {
    pub submaps: u32,
    pub coupling: Vec<(u32, u32)>,
    pub mux: Vec<u32>,
    pub floors: Vec<u32>,
    pub residues: Vec<u32>,
}

/// Which floor and residue the base stream uses.
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    /// 0: floor 1 with no partitions; 1: floor 1 with a partition; 2: floor 0.
    pub floor: u8,
    /// The residue type, 0, 1 or 2.
    pub residue: u32,
}

impl Kind {
    pub const PLAIN: Kind = Kind {
        floor: 0,
        residue: 1,
    };
    pub const ALL: [Kind; 5] = [
        Kind {
            floor: 0,
            residue: 1,
        },
        Kind {
            floor: 1,
            residue: 1,
        },
        Kind {
            floor: 2,
            residue: 1,
        },
        Kind {
            floor: 0,
            residue: 0,
        },
        Kind {
            floor: 0,
            residue: 2,
        },
    ];
}

#[derive(Clone)]
pub struct Setup {
    pub kind: Kind,
    pub books: Vec<Book>,
    pub floors: Vec<Floor>,
    pub residues: Vec<Residue>,
    pub mappings: Vec<Mapping>,
    /// `(long block, mapping)`.
    pub modes: Vec<(bool, u32)>,
}

impl Setup {
    /// Mono or stereo (coupled): floor 1 with no partitions, one residue of
    /// four-sample partitions in two classes, a short and a long mode.
    pub fn base(channels: u8) -> Self {
        Self::of(channels, Kind::PLAIN)
    }

    pub fn of(channels: u8, kind: Kind) -> Self {
        let coupling = if channels == 2 { vec![(0, 1)] } else { vec![] };
        let mut books = vec![
            Book {
                dims: 1,
                lengths: vec![1, 1],
                runs: None,
                lookup: None,
            },
            Book {
                dims: 2,
                lengths: vec![2; 4],
                runs: None,
                lookup: Some((1, 2, vec![0, 1])),
            },
        ];
        let floor = match kind.floor {
            1 => {
                // Book 2 picks a partition's subclasses, book 3 gives its Ys.
                for _ in 0..2 {
                    books.push(Book {
                        dims: 1,
                        lengths: vec![2; 4],
                        runs: None,
                        lookup: None,
                    });
                }
                let class = Class {
                    dims: 2,
                    sub: 1,
                    master: 2,
                    books: vec![4, 0],
                };
                Floor::One {
                    classes: vec![class],
                    parts: vec![0],
                    mult: 0,
                    rangebits: 8,
                    xs: vec![64, 128],
                }
            }
            2 => Floor::Zero {
                order: 4,
                rate: 44_100,
                bark: 32,
                amp_bits: 6,
                offset: 10,
                books: vec![1],
            },
            _ => Floor::One {
                classes: vec![],
                parts: vec![],
                mult: 0,
                rangebits: 8,
                xs: vec![],
            },
        };
        Setup {
            kind,
            books,
            floors: vec![floor],
            residues: vec![Residue {
                kind: kind.residue,
                begin: 0,
                end: 16,
                part: 4,
                classbook: 0,
                cascade: vec![0, 1],
                books: vec![vec![], vec![1]],
            }],
            mappings: vec![Mapping {
                submaps: 1,
                coupling,
                mux: vec![],
                floors: vec![0],
                residues: vec![0],
            }],
            modes: vec![(false, 0), (true, 0)],
        }
    }

    pub fn bytes(&self, channels: u8) -> Vec<u8> {
        let mut b = VBits::new();
        b.put(5, 8);
        for c in b"vorbis" {
            b.put(u64::from(*c), 8);
        }
        b.put(self.books.len() as u64 - 1, 8);
        for book in &self.books {
            book_bits(&mut b, book);
        }
        b.put(0, 6); // one time transform
        b.put(0, 16);
        b.put(self.floors.len() as u64 - 1, 6);
        for f in &self.floors {
            floor_bits(&mut b, f);
        }
        b.put(self.residues.len() as u64 - 1, 6);
        for r in &self.residues {
            residue_bits(&mut b, r);
        }
        b.put(self.mappings.len() as u64 - 1, 6);
        for m in &self.mappings {
            mapping_bits(&mut b, m, channels);
        }
        b.put(self.modes.len() as u64 - 1, 6);
        for &(long, mapping) in &self.modes {
            b.put(u64::from(long), 1);
            b.put(0, 16);
            b.put(0, 16);
            b.put(u64::from(mapping), 8);
        }
        b.put(1, 1);
        b.out
    }
}

fn book_bits(b: &mut VBits, k: &Book) {
    let entries = k
        .runs
        .as_ref()
        .map_or(k.lengths.len() as u64, |_| k.lengths.len() as u64);
    b.put(0x564342, 24);
    b.put(u64::from(k.dims), 16);
    b.put(entries, 24);
    if let Some(runs) = &k.runs {
        b.put(1, 1);
        b.put(0, 5);
        let mut seen = 0u64;
        for &n in runs {
            b.put(u64::from(n), ilog(entries - seen));
            seen += u64::from(n);
        }
    } else {
        b.put(0, 1);
        let sparse = k.lengths.contains(&0);
        b.put(u64::from(sparse), 1);
        for &l in &k.lengths {
            if sparse {
                b.put(u64::from(l != 0), 1);
            }
            if l != 0 {
                b.put(u64::from(l - 1), 5);
            }
        }
    }
    match &k.lookup {
        None => b.put(0, 4),
        Some((kind, bits, values)) => {
            b.put(u64::from(*kind), 4);
            b.put(0x8000_0000 | (768 << 21) | (1 << 20), 32); // -1.0
            b.put((768 << 21) | (1 << 20), 32); // 1.0
            b.put(u64::from(bits - 1), 4);
            b.put(0, 1);
            for &v in values {
                b.put(u64::from(v), *bits);
            }
        }
    }
}

fn floor_bits(b: &mut VBits, f: &Floor) {
    match f {
        Floor::Zero {
            order,
            rate,
            bark,
            amp_bits,
            offset,
            books,
        } => {
            b.put(0, 16);
            b.put(u64::from(*order), 8);
            b.put(u64::from(*rate), 16);
            b.put(u64::from(*bark), 16);
            b.put(u64::from(*amp_bits), 6);
            b.put(u64::from(*offset), 8);
            b.put(books.len() as u64 - 1, 4);
            for &k in books {
                b.put(u64::from(k), 8);
            }
        }
        Floor::One {
            classes,
            parts,
            mult,
            rangebits,
            xs,
        } => {
            b.put(1, 16);
            b.put(parts.len() as u64, 5);
            for &p in parts {
                b.put(u64::from(p), 4);
            }
            for c in classes {
                b.put(u64::from(c.dims - 1), 3);
                b.put(u64::from(c.sub), 2);
                if c.sub != 0 {
                    b.put(u64::from(c.master), 8);
                }
                for &k in &c.books {
                    b.put(u64::from(k), 8);
                }
            }
            b.put(u64::from(*mult), 2);
            b.put(u64::from(*rangebits), 4);
            for &x in xs {
                b.put(u64::from(x), *rangebits);
            }
        }
    }
}

fn residue_bits(b: &mut VBits, r: &Residue) {
    b.put(u64::from(r.kind), 16);
    b.put(u64::from(r.begin), 24);
    b.put(u64::from(r.end), 24);
    b.put(u64::from(r.part - 1), 24);
    b.put(r.cascade.len() as u64 - 1, 6);
    b.put(u64::from(r.classbook), 8);
    for &c in &r.cascade {
        b.put(u64::from(c & 7), 3);
        b.put(u64::from(c >> 3 != 0), 1);
        if c >> 3 != 0 {
            b.put(u64::from(c >> 3), 5);
        }
    }
    for books in &r.books {
        for &k in books {
            b.put(u64::from(k), 8);
        }
    }
}

fn mapping_bits(b: &mut VBits, m: &Mapping, channels: u8) {
    b.put(0, 16);
    b.put(u64::from(m.submaps > 1), 1);
    if m.submaps > 1 {
        b.put(u64::from(m.submaps - 1), 4);
    }
    b.put(u64::from(!m.coupling.is_empty()), 1);
    if !m.coupling.is_empty() {
        b.put(m.coupling.len() as u64 - 1, 8);
    }
    let width = ilog(u64::from(channels) - 1);
    for &(mag, angle) in &m.coupling {
        b.put(u64::from(mag), width);
        b.put(u64::from(angle), width);
    }
    b.put(0, 2);
    if m.submaps > 1 {
        for &x in &m.mux {
            b.put(u64::from(x), 4);
        }
    }
    for (f, r) in m.floors.iter().zip(&m.residues) {
        b.put(0, 8);
        b.put(u64::from(*f), 8);
        b.put(u64::from(*r), 8);
    }
}

/// One audio packet of the base stream, bits chosen from `seed`.
pub fn audio_packet(
    channels: u8,
    kind: Kind,
    long: bool,
    prev_long: bool,
    next_long: bool,
    seed: &mut u64,
) -> Vec<u8> {
    let mut next = || {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *seed >> 33
    };
    let mut b = VBits::new();
    b.put(0, 1);
    b.put(u64::from(long), 1);
    if long {
        b.put(u64::from(prev_long), 1);
        b.put(u64::from(next_long), 1);
    }
    for _ in 0..channels {
        match kind.floor {
            2 => {
                b.put(1 + next() % 63, 6); // amplitude, never zero
                b.put(0, 1); // the only book
                for _ in 0..2 {
                    b.code(next() % 4, 2); // two vectors of two make the order 4
                }
            }
            1 => {
                b.put(1, 1);
                b.put(next() % 256, 8);
                b.put(next() % 256, 8);
                let cval = next() % 4;
                b.code(cval, 2); // the partition's subclasses
                for j in 0..2 {
                    if (cval >> j) & 1 == 0 {
                        b.code(next() % 4, 2); // a Y
                    }
                }
            }
            _ => {
                b.put(1, 1);
                b.put(next() % 256, 8);
                b.put(next() % 256, 8);
            }
        }
    }
    // Residue: per partition, a class bit per decoded channel (type 2 decodes
    // one interleaved vector), then (for class 1) two two-bit vectors each.
    let decoded = if kind.residue == 2 { 1 } else { channels };
    for _ in 0..4 {
        let classes: Vec<u64> = (0..decoded).map(|_| next() % 2).collect();
        for &c in &classes {
            b.code(c, 1);
        }
        for &c in &classes {
            if c == 1 {
                b.code(next() % 4, 2);
                b.code(next() % 4, 2);
            }
        }
    }
    b.out
}

pub struct Stream {
    pub packets: Vec<Vec<u8>>,
    pub granules: Vec<i64>,
}

/// Ident, comment, setup and audio packets (modes S S L L S S) of the base
/// stream, with the granule of each page and the samples it should decode to.
pub fn base_stream(channels: u8, setup: &Setup) -> (Stream, u64) {
    let mut seed = 42u64;
    let modes = [false, false, true, true, false, true, false, false];
    let mut packets = vec![
        super::vorbis_ident(channels, 44_100, 6, 8),
        super::vorbis_comment(
            3,
            b"kai",
            1,
            &[7, 0, 0, 0, b'A', b'=', b'b', b'c', b'd', b'e', b'f'],
        ),
        setup.bytes(channels),
    ];
    let mut granules = vec![0, 0, 0];
    let mut total = 0u64;
    for (i, &long) in modes.iter().enumerate() {
        let prev = i > 0 && modes[i - 1];
        let next = i + 1 < modes.len() && modes[i + 1];
        packets.push(audio_packet(
            channels, setup.kind, long, prev, next, &mut seed,
        ));
        let n = |l: bool| if l { 256u64 } else { 64 };
        if i > 0 {
            total += n(modes[i - 1]) / 4 + n(long) / 4;
        }
        granules.push(total as i64);
    }
    (Stream { packets, granules }, total)
}

/// A page of several whole packets (each under 255 x 255 bytes).
pub fn page_of(kind: u8, granule: i64, serial: u32, seq: u32, packets: &[&[u8]]) -> Vec<u8> {
    let mut lacing = Vec::new();
    for p in packets {
        lacing.extend(std::iter::repeat_n(255u8, p.len() / 255));
        lacing.push((p.len() % 255) as u8);
    }
    let mut p = b"OggS".to_vec();
    p.push(0);
    p.push(kind);
    p.extend_from_slice(&granule.to_le_bytes());
    p.extend_from_slice(&serial.to_le_bytes());
    p.extend_from_slice(&seq.to_le_bytes());
    p.extend_from_slice(&[0; 4]);
    p.push(lacing.len() as u8);
    p.extend_from_slice(&lacing);
    for q in packets {
        p.extend_from_slice(q);
    }
    let crc = ogg_crc(&p);
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}

/// The packets as pages (one each), CRCs made, the last page ending the stream.
pub fn assemble(s: &Stream) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, p) in s.packets.iter().enumerate() {
        let mut kind = if i == 0 { 2 } else { 0 };
        if i + 1 == s.packets.len() {
            kind |= 4;
        }
        out.extend_from_slice(&page(kind, s.granules[i], 7, i as u32, p));
    }
    out
}

/// `bytes` with each page's CRC made again (after a change to its body).
pub fn recrc(bytes: &mut [u8]) {
    let mut at = 0;
    while at + 27 <= bytes.len() && &bytes[at..at + 4] == b"OggS" {
        let segs = bytes[at + 26] as usize;
        if at + 27 + segs > bytes.len() {
            return;
        }
        let body: usize = bytes[at + 27..at + 27 + segs]
            .iter()
            .map(|&s| s as usize)
            .sum();
        let end = (at + 27 + segs + body).min(bytes.len());
        bytes[at + 22..at + 26].fill(0);
        let crc = ogg_crc(&bytes[at..end]);
        bytes[at + 22..at + 26].copy_from_slice(&crc.to_le_bytes());
        at = end;
    }
}

//! FAT12 and FAT16 image maker for the read-only tests: the boot sector, both
//! FAT copies (12- or 16-bit entries), a fixed-size root, subdirectories, files
//! on chains of the caller's choosing, and long names.

#![allow(dead_code)]

use std::collections::BTreeMap;

use espfat::SECTOR;

#[path = "../common/mod.rs"]
mod common;
#[allow(unused_imports)]
pub use common::{Mem, Node as Fat32Node, Rng, image, pattern};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Fat12,
    Fat16,
}

pub struct Img {
    pub kind: Kind,
    pub spc: u32,
    pub reserved: u32,
    pub fats: u32,
    pub root_entries: u32,
    pub sectors: u32,
    pub fat_sectors: u32,
    pub disk: Mem,
    pub next: u32,
    root_used: usize,
}

/// An entry to make: a file or directory, its 8.3 name and optional long name.
pub struct Node<'a> {
    pub short: &'a str,
    pub long: Option<&'a str>,
    pub body: Body<'a>,
}

pub enum Body<'a> {
    File(&'a [u8]),
    Dir(Vec<Node<'a>>),
}

pub fn file<'a>(short: &'a str, long: Option<&'a str>, bytes: &'a [u8]) -> Node<'a> {
    Node {
        short,
        long,
        body: Body::File(bytes),
    }
}

pub fn dir<'a>(short: &'a str, long: Option<&'a str>, kids: Vec<Node<'a>>) -> Node<'a> {
    Node {
        short,
        long,
        body: Body::Dir(kids),
    }
}

fn name11(name: &str) -> [u8; 11] {
    let mut out = [b' '; 11];
    if name == "." || name == ".." {
        out[..name.len()].copy_from_slice(name.as_bytes());
        return out;
    }
    let (base, ext) = name.split_once('.').unwrap_or((name, ""));
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    out
}

pub fn checksum(short: &[u8; 11]) -> u8 {
    short
        .iter()
        .fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b))
}

pub fn entry(name: [u8; 11], attr: u8, first: u32, size: u32) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[..11].copy_from_slice(&name);
    e[11] = attr;
    e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
    e[28..32].copy_from_slice(&size.to_le_bytes());
    e
}

/// The long-name entries for `long`, last part first, for the 8.3 `short`.
pub fn lfn(long: &str, short: &[u8; 11]) -> Vec<[u8; 32]> {
    const AT: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
    let mut units: Vec<u16> = long.encode_utf16().collect();
    let parts = units.len().div_ceil(13);
    if !units.len().is_multiple_of(13) {
        units.push(0);
    }
    units.resize(parts * 13, 0xFFFF);
    (0..parts)
        .rev()
        .map(|p| {
            let mut e = [0u8; 32];
            e[0] = (p + 1) as u8 | if p + 1 == parts { 0x40 } else { 0 };
            e[11] = 0x0F;
            e[13] = checksum(short);
            for (i, &at) in AT.iter().enumerate() {
                e[at..at + 2].copy_from_slice(&units[p * 13 + i].to_le_bytes());
            }
            e
        })
        .collect()
}

impl Img {
    /// A volume of `sectors` sectors with a FAT sized as the specification sizes it.
    pub fn new(kind: Kind, spc: u32, sectors: u32, root_entries: u32) -> Img {
        let reserved = 1;
        let root_sectors = (root_entries * 32).div_ceil(512);
        let mut fat_sectors = 1;
        loop {
            let data = reserved + 2 * fat_sectors + root_sectors;
            let clusters = (sectors - data) / spc;
            let need = match kind {
                Kind::Fat12 => ((clusters + 2) * 3).div_ceil(2),
                Kind::Fat16 => (clusters + 2) * 2,
            };
            if fat_sectors * 512 >= need {
                break;
            }
            fat_sectors += 1;
        }
        let mut img = Img {
            kind,
            spc,
            reserved,
            fats: 2,
            root_entries,
            sectors,
            fat_sectors,
            disk: Mem {
                sectors: BTreeMap::new(),
                size: u64::from(sectors),
            },
            next: 2,
            root_used: 0,
        };
        img.boot();
        // Entries 0 and 1: the media byte, and the end mark.
        let (e0, e1) = match kind {
            Kind::Fat12 => (0xFF8, 0xFFF),
            Kind::Fat16 => (0xFFF8, 0xFFFF),
        };
        img.set_all(0, e0);
        img.set_all(1, e1);
        img
    }

    pub fn root_sectors(&self) -> u32 {
        (self.root_entries * 32).div_ceil(512)
    }

    pub fn clusters(&self) -> u32 {
        (self.sectors - self.data_start()) / self.spc
    }

    pub fn data_start(&self) -> u32 {
        self.reserved + self.fats * self.fat_sectors + self.root_sectors()
    }

    pub fn root_at(&self) -> u64 {
        u64::from(self.reserved + self.fats * self.fat_sectors) * SECTOR as u64
    }

    pub fn cluster_at(&self, c: u32) -> u64 {
        u64::from(self.data_start() + (c - 2) * self.spc) * SECTOR as u64
    }

    pub fn end_mark(&self) -> u32 {
        match self.kind {
            Kind::Fat12 => 0xFFF,
            Kind::Fat16 => 0xFFFF,
        }
    }

    fn boot(&mut self) {
        let mut b = [0u8; SECTOR];
        b[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = self.spc as u8;
        b[14..16].copy_from_slice(&(self.reserved as u16).to_le_bytes());
        b[16] = self.fats as u8;
        b[17..19].copy_from_slice(&(self.root_entries as u16).to_le_bytes());
        if self.sectors < 0x10000 {
            b[19..21].copy_from_slice(&(self.sectors as u16).to_le_bytes());
        } else {
            b[32..36].copy_from_slice(&self.sectors.to_le_bytes());
        }
        b[21] = 0xF8;
        b[22..24].copy_from_slice(&(self.fat_sectors as u16).to_le_bytes());
        b[54..62].copy_from_slice(match self.kind {
            Kind::Fat12 => b"FAT12   ",
            Kind::Fat16 => b"FAT16   ",
        });
        b[510] = 0x55;
        b[511] = 0xAA;
        self.disk.set(0, b);
    }

    /// The byte offset in the disk of FAT copy `copy`'s byte `off`.
    fn fat_byte(&self, copy: u32, off: u32) -> u64 {
        u64::from(self.reserved + copy * self.fat_sectors) * SECTOR as u64 + u64::from(off)
    }

    pub fn set(&mut self, copy: u32, n: u32, v: u32) {
        match self.kind {
            Kind::Fat16 => {
                let at = self.fat_byte(copy, n * 2);
                self.disk.patch(at, &(v as u16).to_le_bytes());
            }
            Kind::Fat12 => {
                let at = self.fat_byte(copy, n + n / 2);
                let mut two = [0u8; 2];
                for (i, b) in two.iter_mut().enumerate() {
                    let s = self.disk.get((at + i as u64) / 512);
                    *b = s[((at + i as u64) % 512) as usize];
                }
                let mut w = u16::from_le_bytes(two);
                if n.is_multiple_of(2) {
                    w = (w & 0xF000) | (v as u16 & 0xFFF);
                } else {
                    w = (w & 0x000F) | ((v as u16 & 0xFFF) << 4);
                }
                self.disk.patch(at, &w.to_le_bytes());
            }
        }
    }

    pub fn set_all(&mut self, n: u32, v: u32) {
        for copy in 0..self.fats {
            self.set(copy, n, v);
        }
    }

    /// Chains `clusters` in both FATs and writes `bytes` over them. Each
    /// cluster is one run of `spc` sectors, not nec. in order.
    pub fn chain(&mut self, clusters: &[u32], bytes: &[u8]) {
        for (i, &c) in clusters.iter().enumerate() {
            let next = clusters.get(i + 1).copied().unwrap_or(self.end_mark());
            self.set_all(c, next);
        }
        let per = self.spc as usize * SECTOR;
        for (i, ch) in bytes.chunks(per).enumerate() {
            let at = self.cluster_at(clusters[i]);
            self.disk.patch(at, ch);
        }
    }

    /// The next `n` clusters, in order.
    pub fn take(&mut self, n: u32) -> Vec<u32> {
        let v: Vec<u32> = (self.next..self.next + n).collect();
        self.next += n;
        v
    }

    fn entries(&mut self, n: &Node, first: u32, size: u32) -> Vec<[u8; 32]> {
        let short = name11(n.short);
        let mut v = n.long.map(|l| lfn(l, &short)).unwrap_or_default();
        let attr = match n.body {
            Body::File(_) => 0x20,
            Body::Dir(_) => 0x10,
        };
        v.push(entry(short, attr, first, size));
        v
    }

    /// Writes `nodes` as the root, then everything below.
    pub fn fill(&mut self, nodes: &[Node]) {
        let mut raw = Vec::new();
        for n in nodes {
            let (first, size) = self.make(n, 0);
            raw.extend(self.entries(n, first, size).concat());
        }
        assert!(raw.len() <= self.root_entries as usize * 32, "root full");
        self.disk.patch(self.root_at(), &raw);
        self.root_used = raw.len() / 32;
    }

    /// [`fill`](Self::fill) with one more root file, `long` (its short name is
    /// `SCATTER.BIN`), whose clusters are taken out of order: the first, then
    /// the rest in reverse.
    pub fn fill_with_scatter(&mut self, nodes: &[Node], long: &str, bytes: &[u8]) {
        let mut raw = Vec::new();
        for n in nodes {
            let (first, size) = self.make(n, 0);
            raw.extend(self.entries(n, first, size).concat());
        }
        let c = self.take(bytes.len().div_ceil(self.spc as usize * SECTOR) as u32);
        let mut order = vec![c[0]];
        order.extend(c[1..].iter().rev());
        self.chain(&order, bytes);
        let short = name11("SCATTER.BIN");
        raw.extend(lfn(long, &short).concat());
        raw.extend(entry(short, 0x20, c[0], bytes.len() as u32));
        assert!(raw.len() <= self.root_entries as usize * 32, "root full");
        self.disk.patch(self.root_at(), &raw);
    }

    /// The first cluster and the size of `n`, made on the disk.
    fn make(&mut self, n: &Node, parent: u32) -> (u32, u32) {
        match &n.body {
            Body::File(bytes) => {
                if bytes.is_empty() {
                    return (0, 0);
                }
                let c = self.take(bytes.len().div_ceil(self.spc as usize * SECTOR) as u32);
                self.chain(&c, bytes);
                (c[0], bytes.len() as u32)
            }
            Body::Dir(kids) => {
                let c = self.take(1)[0];
                let mut raw = Vec::new();
                raw.extend(entry(name11("."), 0x10, c, 0));
                raw.extend(entry(name11(".."), 0x10, parent, 0));
                let mut made = Vec::new();
                for k in kids {
                    let (first, size) = self.make(k, c);
                    made.push(self.entries(k, first, size).concat());
                }
                raw.extend(made.concat());
                let need = raw.len().div_ceil(self.spc as usize * SECTOR) as u32;
                let mut chain = vec![c];
                if need > 1 {
                    chain.extend(self.take(need - 1));
                }
                self.chain(&chain, &raw);
                (c, 0)
            }
        }
    }
}

/// A volume with `nodes` in it, built in one call.
pub fn build(kind: Kind, spc: u32, sectors: u32, root_entries: u32, nodes: &[Node]) -> Mem {
    let mut img = Img::new(kind, spc, sectors, root_entries);
    img.fill(nodes);
    img.disk
}

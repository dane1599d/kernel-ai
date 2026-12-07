//! A disk built in memory, sector by sector, and boot sectors for the probe.
#![allow(dead_code)]

use std::collections::BTreeMap;

use kaimbr::{Outcome, Table, read_table};

/// One MBR or EBR entry: flag, type, start (as stored), length.
#[derive(Clone, Copy)]
pub struct E(pub u8, pub u8, pub u32, pub u32);

pub const NONE: E = E(0, 0, 0, 0);

pub struct Disk {
    pub ss: usize,
    pub cap: u64,
    pub sectors: BTreeMap<u64, Vec<u8>>,
    pub reads: std::cell::Cell<usize>,
}

impl Disk {
    pub fn new(ss: usize, cap: u64) -> Disk {
        Disk {
            ss,
            cap,
            sectors: BTreeMap::new(),
            reads: 0.into(),
        }
    }

    fn put(&mut self, lba: u64, sig: bool, disk_sig: u32, es: [E; 4]) {
        let mut s = vec![0u8; self.ss];
        s[440..444].copy_from_slice(&disk_sig.to_le_bytes());
        for (i, e) in es.iter().enumerate() {
            let o = 446 + 16 * i;
            s[o] = e.0;
            s[o + 4] = e.1;
            s[o + 8..o + 12].copy_from_slice(&e.2.to_le_bytes());
            s[o + 12..o + 16].copy_from_slice(&e.3.to_le_bytes());
        }
        if sig {
            s[510] = 0x55;
            s[511] = 0xAA;
        }
        self.sectors.insert(lba, s);
    }

    pub fn mbr(&mut self, disk_sig: u32, es: [E; 4]) {
        self.put(0, true, disk_sig, es);
    }

    /// An EBR at `lba`: the logical entry and the link.
    pub fn ebr(&mut self, lba: u64, logical: E, link: E) {
        self.put(lba, true, 0, [logical, link, NONE, NONE]);
    }

    pub fn ebr_unsigned(&mut self, lba: u64, logical: E, link: E) {
        self.put(lba, false, 0, [logical, link, NONE, NONE]);
    }

    pub fn read(&self, lba: u64, buf: &mut [u8]) -> bool {
        self.reads.set(self.reads.get() + 1);
        match self.sectors.get(&lba) {
            Some(s) => buf.copy_from_slice(s),
            None => buf.fill(0),
        }
        lba < self.cap
    }

    pub fn outcome(&self) -> Result<Outcome, kaimbr::Error> {
        read_table(self.ss, self.cap, |l, b| self.read(l, b))
    }

    pub fn table(&self) -> Table {
        match self.outcome().unwrap() {
            Outcome::Mbr(t) => t,
            o => panic!("not an MBR: {o:?}"),
        }
    }
}

pub const ACTIVE: u8 = 0x80;

fn put16(s: &mut [u8], o: usize, v: u16) {
    s[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put32(s: &mut [u8], o: usize, v: u32) {
    s[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn fat_common(ss: usize, spc: u8, reserved: u16, fats: u8) -> Vec<u8> {
    let mut s = vec![0u8; ss];
    s[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    s[3..11].copy_from_slice(b"MSWIN4.1");
    put16(&mut s, 11, ss as u16);
    s[13] = spc;
    put16(&mut s, 14, reserved);
    s[16] = fats;
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

/// A FAT12 boot sector of 2880 sectors (a floppy's), clusters of one.
pub fn fat12(ss: usize) -> Vec<u8> {
    let mut s = fat_common(ss, 1, 1, 2);
    put16(&mut s, 17, 224);
    put16(&mut s, 19, 2880);
    put16(&mut s, 22, 9);
    s
}

/// A FAT16 boot sector of 40000 sectors.
pub fn fat16(ss: usize) -> Vec<u8> {
    let mut s = fat_common(ss, 4, 1, 2);
    put16(&mut s, 17, 512);
    put32(&mut s, 32, 40_000);
    put16(&mut s, 22, 40);
    s
}

/// A FAT32 boot sector of 2 000 000 sectors.
pub fn fat32(ss: usize) -> Vec<u8> {
    let mut s = fat_common(ss, 8, 32, 2);
    put32(&mut s, 32, 2_000_000);
    put32(&mut s, 36, 1950);
    put32(&mut s, 44, 2);
    s
}

pub fn exfat(ss: usize, volume: u64) -> Vec<u8> {
    let mut s = vec![0u8; ss];
    s[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
    s[3..11].copy_from_slice(b"EXFAT   ");
    s[72..80].copy_from_slice(&volume.to_le_bytes());
    s[108] = ss.trailing_zeros() as u8;
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

pub fn ntfs(ss: usize, total: u64) -> Vec<u8> {
    let mut s = vec![0u8; ss];
    s[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    s[3..11].copy_from_slice(b"NTFS    ");
    put16(&mut s, 11, ss as u16);
    s[13] = 8;
    s[40..48].copy_from_slice(&total.to_le_bytes());
    s[510] = 0x55;
    s[511] = 0xAA;
    s
}

/// A deterministic xorshift.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

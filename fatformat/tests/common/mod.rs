//! For the FAT16 tests: a sparse partition of 512- or 4096-byte sectors, the
//! read-back through espfat's `open_read_only` (a 4096-byte image re-described
//! in 512-byte sectors, since espfat mounts no other size), fatgen103's own
//! numbers, and a file put on a fresh volume by hand.

#![allow(dead_code)]

use std::collections::BTreeMap;

use espfat::{Disk, FatKind, IoError as EspIo, Volume};
use fatformat::fat16::Layout;
use fatformat::{BlockDev, IoError};

/// A sparse partition: sectors never written (or written zero) read as zero.
#[derive(Clone)]
pub struct Sparse {
    pub ss: usize,
    pub sectors: u64,
    pub map: BTreeMap<u64, Vec<u8>>,
    /// Every write and flush, in order (`None` is a flush).
    pub log: Vec<Option<(u64, Vec<u8>)>>,
    pub keep_log: bool,
}

impl Sparse {
    pub fn new(ss: usize, sectors: u64) -> Sparse {
        Sparse {
            ss,
            sectors,
            map: BTreeMap::new(),
            log: Vec::new(),
            keep_log: false,
        }
    }

    pub fn get(&self, lba: u64) -> Vec<u8> {
        self.map.get(&lba).cloned().unwrap_or(vec![0; self.ss])
    }

    pub fn store(&mut self, lba: u64, data: &[u8]) {
        match data.iter().all(|&b| b == 0) {
            true => self.map.remove(&lba),
            false => self.map.insert(lba, data.to_vec()),
        };
    }

    pub fn is_zero(&self, lba: u64) -> bool {
        !self.map.contains_key(&lba)
    }
}

impl BlockDev for Sparse {
    fn sector_size(&self) -> usize {
        self.ss
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), IoError> {
        assert_eq!(data.len(), self.ss, "a write is one sector");
        assert!(lba < self.sectors, "a write past the device: {lba}");
        if self.keep_log {
            self.log.push(Some((lba, data.to_vec())));
        }
        self.store(lba, data);
        Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> {
        if self.keep_log {
            self.log.push(None);
        }
        Ok(())
    }
}

impl Disk for Sparse {
    fn read(&mut self, lba: u64, out: &mut [u8; 512]) -> Result<(), EspIo> {
        if lba >= self.sectors || self.ss != 512 {
            return Err(EspIo);
        }
        out.copy_from_slice(&self.get(lba));
        Ok(())
    }
    fn write(&mut self, _: u64, _: &[u8; 512]) -> Result<(), EspIo> {
        panic!("espfat wrote while reading back");
    }
    fn flush(&mut self) -> Result<(), EspIo> {
        Ok(())
    }
}

/// The image as espfat reads it: itself when its sectors are 512 bytes, and a
/// 4096-byte one re-described in 512-byte sectors. Only the BPB's counts of
/// sectors change (each times 8: bytes per sector 512, sectors per cluster,
/// reserved, total, FAT size, hidden); every byte after the boot sector's
/// first 512 is the image's own, at the same byte offset, so the FATs, the
/// root and the clusters espfat reads are the ones the formatter wrote.
pub struct View<'a> {
    img: &'a Sparse,
    k: u64,
    boot: [u8; 512],
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

impl<'a> View<'a> {
    /// The image's bytes as 512-byte sectors, the BPB as it is.
    pub fn raw(img: &'a Sparse) -> View<'a> {
        let mut boot = [0u8; 512];
        boot.copy_from_slice(&img.get(0)[..512]);
        View {
            img,
            k: (img.ss / 512) as u64,
            boot,
        }
    }

    /// The image re-described in 512-byte sectors.
    pub fn new(img: &'a Sparse) -> View<'a> {
        let View { k, mut boot, .. } = View::raw(img);
        if k > 1 {
            let k32 = k as u32;
            boot[11..13].copy_from_slice(&512u16.to_le_bytes());
            boot[13] = (u32::from(boot[13]) * k32) as u8;
            let reserved = u32::from(u16_at(&boot, 14)) * k32;
            boot[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
            let total = match u16_at(&boot, 19) {
                0 => u32_at(&boot, 32),
                n => u32::from(n),
            } * k32;
            match u16::try_from(total) {
                Ok(n) => {
                    boot[19..21].copy_from_slice(&n.to_le_bytes());
                    boot[32..36].fill(0);
                }
                Err(_) => {
                    boot[19..21].fill(0);
                    boot[32..36].copy_from_slice(&total.to_le_bytes());
                }
            }
            let fat = u32::from(u16_at(&boot, 22)) * k32;
            boot[22..24].copy_from_slice(&(fat as u16).to_le_bytes());
            let hidden = u32_at(&boot, 28).wrapping_mul(k32);
            boot[28..32].copy_from_slice(&hidden.to_le_bytes());
        }
        View { img, k, boot }
    }
}

impl Disk for View<'_> {
    fn read(&mut self, lba: u64, out: &mut [u8; 512]) -> Result<(), EspIo> {
        if lba >= self.img.sectors * self.k {
            return Err(EspIo);
        }
        if lba == 0 {
            out.copy_from_slice(&self.boot);
            return Ok(());
        }
        let at = (lba % self.k) as usize * 512;
        out.copy_from_slice(&self.img.get(lba / self.k)[at..at + 512]);
        Ok(())
    }
    fn write(&mut self, _: u64, _: &[u8; 512]) -> Result<(), EspIo> {
        panic!("espfat wrote while reading back");
    }
    fn flush(&mut self) -> Result<(), EspIo> {
        Ok(())
    }
}

/// Reads `img` back with espfat's `open_read_only` and checks that it is the
/// FAT16 volume `l` describes: the type (from the cluster count, as espfat
/// decides it), every count of the BPB, and a root with no files. A 4096-byte
/// image, its bytes as they are, is refused by name, then read through
/// [`View::new`].
pub fn read_back<'a>(img: &'a Sparse, l: &Layout) -> Volume<View<'a>> {
    let k = (img.ss / 512) as u32;
    if k > 1 {
        let native = Volume::open_read_only(View::raw(img), 0, img.sectors * u64::from(k));
        assert!(matches!(
            native,
            Err(espfat::Error::NotFat32("sectors are not 512 bytes"))
        ));
    }
    let mut v = Volume::open_read_only(View::new(img), 0, img.sectors * u64::from(k))
        .expect("espfat reads the volume back");
    let g = v.geometry();
    assert_eq!(g.kind, FatKind::Fat16);
    assert_eq!(
        (g.sectors, g.sectors_per_cluster, g.reserved_sectors, g.fats),
        (l.sectors * k, l.sectors_per_cluster * k, k, 2)
    );
    assert_eq!(g.fat_sectors, l.fat_sectors * k);
    assert_eq!(
        (g.root_entries, g.root_sectors, g.root_cluster),
        (512, 32, 0)
    );
    assert_eq!(g.clusters, l.clusters);
    assert_eq!(v.read_file("nothing", 10), Err(espfat::Error::NotFound));
    assert_eq!(v.read_file("a/b", 10), Err(espfat::Error::NotFound));
    v
}

/// fatgen103's numbers for a FAT16 volume of `sectors` sectors of `ss` bytes,
/// worked out with the specification's own steps (its table in 512-byte units,
/// RsvdSecCnt 1, RootEntCnt 512, NumFATs 2, and its FATSz formula with 256 the
/// entries of a 512-byte sector): (SecPerClus, FATSz, CountofClusters), or
/// `None` where its table has no cluster size.
// The specification's expressions as it writes them, not `div_ceil`.
#[allow(clippy::manual_div_ceil)]
pub fn fatgen16(ss: u64, sectors: u64) -> Option<(u64, u64, u64)> {
    let units = sectors * (ss / 512);
    let spc512 = [
        (8_400u64, 0u64),
        (32_680, 2),
        (262_144, 4),
        (524_288, 8),
        (1_048_576, 16),
        (2_097_152, 32),
        (4_194_304, 64),
        (0xFFFF_FFFF, 0),
    ]
    .iter()
    .find(|(top, _)| units <= *top)?
    .1;
    if spc512 == 0 {
        return None;
    }
    let spc = (spc512 * 512 / ss).max(1);
    let root_dir_sectors = (512 * 32 + (ss - 1)) / ss;
    let tmp1 = sectors - (1 + root_dir_sectors);
    let tmp2 = (ss / 2 * spc) + 2;
    let fat = (tmp1 + (tmp2 - 1)) / tmp2;
    let data = sectors - (1 + 2 * fat + root_dir_sectors);
    Some((spc, fat, data / spc))
}

/// Puts a file named `name` (8.3, padded) on a freshly formatted volume by
/// hand: its entry in the root's first free slot, its contents in `clusters`
/// (any order), chained in both FATs with 16-bit entries ending in 0xFFFF.
pub fn put_file(d: &mut Sparse, l: &Layout, name: &[u8; 11], clusters: &[u32], data: &[u8]) {
    let ss = d.ss;
    let cluster_bytes = l.sectors_per_cluster as usize * ss;
    assert!(data.len() <= clusters.len() * cluster_bytes);
    let root = l.root_start();
    let mut s = d.get(root);
    let at = (0..ss / 32).map(|i| i * 32).find(|&at| s[at] == 0).unwrap();
    s[at..at + 11].copy_from_slice(name);
    s[at + 11] = 0x20;
    s[at + 26..at + 28].copy_from_slice(&(clusters[0] as u16).to_le_bytes());
    s[at + 28..at + 32].copy_from_slice(&(data.len() as u32).to_le_bytes());
    d.store(root, &s);
    for (i, &c) in clusters.iter().enumerate() {
        assert!((2..=l.clusters + 1).contains(&c));
        let next = clusters.get(i + 1).map_or(0xFFFF, |&n| n as u16);
        for copy in 0..2 {
            let off = c as usize * 2;
            let lba = l.fat_start(copy) + (off / ss) as u64;
            assert!(lba < l.fat_start(copy) + u64::from(l.fat_sectors));
            let mut f = d.get(lba);
            f[off % ss..off % ss + 2].copy_from_slice(&next.to_le_bytes());
            d.store(lba, &f);
        }
        let first = l.data_start() + u64::from(c - 2) * u64::from(l.sectors_per_cluster);
        assert!(
            first + u64::from(l.sectors_per_cluster) <= d.sectors,
            "cluster {c} leaves the volume"
        );
        let part = data.chunks(cluster_bytes).nth(i).unwrap_or(&[]);
        for (n, chunk) in part.chunks(ss).enumerate() {
            let mut sector = vec![0u8; ss];
            sector[..chunk.len()].copy_from_slice(chunk);
            d.store(first + n as u64, &sector);
        }
    }
}

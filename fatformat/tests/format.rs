//! fatformat against fatgen103 and against espfat: the layout by Microsoft's
//! table and formula, the boot sector byte for byte, the volume read back, and
//! what a power cut at each write leaves.

use std::collections::BTreeMap;

use espfat::{Disk, IoError as EspIo, Volume};
use fatformat::{BlockDev, IoError, Options, format, plan};

/// A sparse partition: sectors never written (or written zero) read as zero.
#[derive(Clone)]
struct Sparse {
    ss: usize,
    sectors: u64,
    map: BTreeMap<u64, Vec<u8>>,
    /// Every write and flush, in order (`None` is a flush).
    log: Vec<Option<(u64, Vec<u8>)>>,
    keep_log: bool,
    fail_at: Option<usize>,
    writes: usize,
}

impl Sparse {
    fn new(ss: usize, sectors: u64) -> Sparse {
        Sparse {
            ss,
            sectors,
            map: BTreeMap::new(),
            log: Vec::new(),
            keep_log: false,
            fail_at: None,
            writes: 0,
        }
    }

    fn get(&self, lba: u64) -> Vec<u8> {
        self.map.get(&lba).cloned().unwrap_or(vec![0; self.ss])
    }

    fn store(&mut self, lba: u64, data: &[u8]) {
        match data.iter().all(|&b| b == 0) {
            true => self.map.remove(&lba),
            false => self.map.insert(lba, data.to_vec()),
        };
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
        if self.fail_at == Some(self.writes) {
            return Err(IoError);
        }
        self.writes += 1;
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

const OPTS: Options<'static> = Options {
    serial: 0x1234_ABCD,
    label: Some("KAI USB"),
    hidden: 2048,
    align_data: false,
};

/// fatgen103's numbers for a FAT32 volume of `sectors` 512-byte sectors, worked
/// out with the specification's own code: (sectors per cluster, FAT size).
fn fatgen(sectors: u64) -> (u64, u64) {
    let spc = match sectors {
        0..=66_600 => panic!("too small"),
        66_601..=532_480 => 1,
        532_481..=16_777_216 => 8,
        16_777_217..=33_554_432 => 16,
        33_554_433..=67_108_864 => 32,
        _ => 64,
    };
    let tmp1 = sectors - 32;
    let tmp2 = (256 * spc + 2) / 2;
    (spc, tmp1.div_ceil(tmp2))
}

#[test]
fn the_layout_is_fatgen103s_at_64_mib_8_gib_and_two_tib() {
    for sectors in [
        131_072u64,
        16_777_216,
        16_777_217,
        67_108_864,
        67_108_865,
        u64::from(u32::MAX),
    ] {
        let l = plan(512, sectors).unwrap();
        let (spc, fat) = fatgen(sectors);
        assert_eq!(u64::from(l.sectors_per_cluster), spc, "{sectors}");
        assert_eq!(u64::from(l.fat_sectors), fat, "{sectors}");
        assert_eq!(l.reserved, 32);
        let clusters = (sectors - 32 - 2 * fat) / spc;
        assert_eq!(u64::from(l.clusters), clusters);
        // The FAT holds every entry, including the two for the media and the end.
        assert!(fat * 128 >= clusters + 2);
    }
}

/// The boot sector as fatgen103's table gives it, written out by hand.
fn expected_boot(sectors: u32, spc: u8, fat: u32, ss: u16, hidden: u32, serial: u32) -> Vec<u8> {
    let mut b = vec![0u8; ss as usize];
    b[0] = 0xEB;
    b[1] = 0x58;
    b[2] = 0x90;
    b[3..11].copy_from_slice(b"MSWIN4.1");
    b[11..13].copy_from_slice(&ss.to_le_bytes());
    b[13] = spc;
    b[14..16].copy_from_slice(&32u16.to_le_bytes());
    b[16] = 2;
    // 17..19 RootEntCnt, 19..21 TotSec16: 0.
    b[21] = 0xF8;
    // 22..24 FATSz16: 0.
    b[24..26].copy_from_slice(&63u16.to_le_bytes());
    b[26..28].copy_from_slice(&255u16.to_le_bytes());
    b[28..32].copy_from_slice(&hidden.to_le_bytes());
    b[32..36].copy_from_slice(&sectors.to_le_bytes());
    b[36..40].copy_from_slice(&fat.to_le_bytes());
    // 40..42 ExtFlags 0, 42..44 FSVer 0.
    b[44..48].copy_from_slice(&2u32.to_le_bytes());
    b[48..50].copy_from_slice(&1u16.to_le_bytes());
    b[50..52].copy_from_slice(&6u16.to_le_bytes());
    // 52..64 reserved.
    b[64] = 0x80;
    b[66] = 0x29;
    b[67..71].copy_from_slice(&serial.to_le_bytes());
    b[71..82].copy_from_slice(b"KAI USB    ");
    b[82..90].copy_from_slice(b"FAT32   ");
    // The boot code at 0x5A: cld, xor ax ax, mov ds ax, mov si 0x7c7a, lodsb,
    // and al al, jz +11, push si, mov ah 0e, mov bx 7, int 10h, pop si, jmp -16,
    // xor ah ah, int 16h, int 18h, jmp $; then the message at 0x5A + 32.
    let stub = [
        0xFC, 0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x7A, 0x7C, 0xAC, 0x22, 0xC0, 0x74, 0x0B, 0x56, 0xB4,
        0x0E, 0xBB, 0x07, 0x00, 0xCD, 0x10, 0x5E, 0xEB, 0xF0, 0x32, 0xE4, 0xCD, 0x16, 0xCD, 0x18,
        0xEB, 0xFE,
    ];
    b[0x5A..0x5A + 32].copy_from_slice(&stub);
    let msg = b"\r\nNot bootable. Press a key.\r\n\0";
    b[0x7A..0x7A + msg.len()].copy_from_slice(msg);
    b[510] = 0x55;
    b[511] = 0xAA;
    let n = b.len();
    b[n - 2] = 0x55;
    b[n - 1] = 0xAA;
    b
}

#[test]
fn the_boot_sector_fsinfo_and_fats_are_byte_for_byte() {
    let mut d = Sparse::new(512, 131_072);
    let l = format(&mut d, &OPTS).unwrap();
    let want = expected_boot(131_072, 1, 1016, 512, 2048, 0x1234_ABCD);
    assert_eq!(l.fat_sectors, 1016);
    assert_eq!(d.get(0), want);
    // The backup, sector 6, is the same; its FSInfo, sector 7, is sector 1.
    assert_eq!(d.get(6), want);
    let mut info = vec![0u8; 512];
    info[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    info[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    info[488..492].copy_from_slice(&(l.clusters - 1).to_le_bytes());
    info[492..496].copy_from_slice(&3u32.to_le_bytes());
    info[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
    assert_eq!(l.clusters, 129_008);
    assert_eq!(d.get(1), info);
    assert_eq!(d.get(7), info);
    // Sectors 2 and 8: only the trailing signature.
    let mut third = vec![0u8; 512];
    third[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
    assert_eq!((d.get(2), d.get(8)), (third.clone(), third));
    // The other reserved sectors are zero.
    for lba in [3, 4, 5, 9, 10, 20, 31] {
        assert_eq!(d.get(lba), vec![0u8; 512], "{lba}");
    }
    // Both FATs: media byte, end mark, root's end mark, then free.
    let mut fat0 = vec![0u8; 512];
    fat0[0..4].copy_from_slice(&0x0FFF_FFF8u32.to_le_bytes());
    fat0[4..8].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    fat0[8..12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
    for copy in 0..2u64 {
        let start = 32 + copy * 1016;
        assert_eq!(d.get(start), fat0);
        assert!((1..1016).all(|n| d.get(start + n) == vec![0u8; 512]));
    }
    // The root cluster (cluster 2 at sector 32 + 2032): a volume label entry.
    let root = d.get(32 + 2 * 1016);
    assert_eq!(&root[..11], b"KAI USB    ");
    assert_eq!(root[11], 0x08);
    assert!(root[12..].iter().all(|&b| b == 0));
    // Nothing past the root's one cluster: the data area is not touched.
    assert!(d.map.keys().all(|&lba| lba <= 32 + 2 * 1016));
}

#[test]
fn no_label_is_no_name_and_no_entry_and_a_4096_sector_has_its_signatures() {
    let mut d = Sparse::new(512, 131_072);
    let o = Options {
        label: None,
        ..OPTS
    };
    format(&mut d, &o).unwrap();
    assert_eq!(&d.get(0)[71..82], b"NO NAME    ");
    assert!(d.get(32 + 2 * 1016).iter().all(|&b| b == 0));
    let mut e = Sparse::new(512, 131_072);
    format(
        &mut e,
        &Options {
            label: Some(""),
            ..OPTS
        },
    )
    .unwrap();
    assert_eq!(e.map, d.map);
    // 4096-byte sectors: 1 GiB of them.
    let sectors = 262_144u64;
    let mut d = Sparse::new(4096, sectors);
    let l = format(&mut d, &OPTS).unwrap();
    assert_eq!((l.sector_size, l.sectors_per_cluster), (4096, 1));
    let want = expected_boot(sectors as u32, 1, l.fat_sectors, 4096, 2048, 0x1234_ABCD);
    assert_eq!(d.get(0), want);
    assert_eq!(d.get(6), want);
    assert_eq!(&d.get(0)[510..512], &[0x55, 0xAA]);
    assert_eq!(&d.get(0)[4094..], &[0x55, 0xAA]);
    // The FAT has entries for every cluster: 1024 to a sector.
    assert!(u64::from(l.fat_sectors) * 1024 >= u64::from(l.clusters) + 2);
}

#[test]
fn espfat_reads_the_result_back_at_each_size() {
    for sectors in [131_072u64, 16_777_216, u64::from(u32::MAX)] {
        let mut d = Sparse::new(512, sectors);
        let l = format(&mut d, &OPTS).unwrap();
        let mut v = Volume::open(d.clone(), 0, sectors).unwrap();
        let g = v.geometry();
        assert_eq!(
            (g.sectors, g.sectors_per_cluster, g.fat_sectors, g.clusters),
            (l.sectors, l.sectors_per_cluster, l.fat_sectors, l.clusters)
        );
        assert_eq!((g.reserved_sectors, g.fats, g.root_cluster), (32, 2, 2));
        assert_eq!(v.read_file("nothing", 10), Err(espfat::Error::NotFound));
        assert_eq!(v.read_file("a/b", 10), Err(espfat::Error::NotFound));
        if sectors <= 16_777_216 {
            // The whole volume: the root is the one cluster named, nothing leaked.
            let u = v.check().unwrap();
            assert_eq!((u.named, u.leaked, u.bad), (1, 0, 0), "{sectors}");
        }
    }
}

/// Marks of other file systems that an older volume on the partition carries:
/// an NTFS-style backup boot sector in the last sector, an md 0.90-style
/// superblock and a ZFS-style label in the last 256 KiB, exFAT's backup boot
/// region and an ext superblock in the reserved area.
fn old_marks(d: &mut Sparse) {
    let last = d.sectors - 1;
    let mut ntfs = vec![0u8; 512];
    ntfs[3..11].copy_from_slice(b"NTFS    ");
    ntfs[510] = 0x55;
    ntfs[511] = 0xAA;
    d.store(last, &ntfs);
    d.store(last - 200, &[0xFC, 0x4E, 0x2B, 0xA9].repeat(128));
    d.store(last - 511, &[0x0C, 0xB1, 0xBA, 0x00].repeat(128));
    // A ZFS label below the last 512 KiB, which is where the end labels are when
    // the size is not a multiple of 256 KiB (up to 768 KiB from the end).
    d.store(last - 1500, &[0x0C, 0xB1, 0xBA, 0x00].repeat(128));
    let mut exfat = vec![0u8; 512];
    exfat[3..11].copy_from_slice(b"EXFAT   ");
    d.store(12, &exfat);
    d.store(2, &[0x53, 0xEF].repeat(256));
}

fn tail_is_zero(d: &Sparse) -> bool {
    (d.sectors - 1536..d.sectors).all(|lba| d.get(lba).iter().all(|&b| b == 0))
}

/// Whether something the older volume is found by other than its first sector
/// is still there as it was: in the last 768 KiB, the backup boot sector (6),
/// exFAT's backup (12) or ext's superblock (2).
fn a_backup_is_left(d: &Sparse, old: &Sparse) -> bool {
    let tail = old.map.range(d.sectors - 1536..);
    let start = [2u64, 6, 12]
        .into_iter()
        .filter_map(|lba| old.map.get_key_value(&lba));
    tail.chain(start).any(|(lba, s)| d.map.get(lba) == Some(s))
}

/// Whether every sector of `d` that holds anything is the older volume's own:
/// nothing has landed on it but zeros.
fn only_zeros_landed(d: &Sparse, old: &Sparse) -> bool {
    d.map.iter().all(|(lba, s)| old.map.get(lba) == Some(s))
}

/// `old` with its last sector zeroed: what the format's first step leaves.
fn with_last_zeroed(old: &Sparse) -> Sparse {
    let mut d = old.clone();
    d.store(d.sectors - 1, &vec![0; d.ss]);
    d
}

/// Whether sector 0 is zero.
fn zero0(d: &Sparse) -> bool {
    d.get(0).iter().all(|&b| b == 0)
}

/// Whether the last sector, where NTFS keeps its backup boot sector, is zero.
fn last_is_zero(d: &Sparse) -> bool {
    d.get(d.sectors - 1).iter().all(|&b| b == 0)
}

#[test]
fn a_cut_at_any_write_leaves_no_boot_sector_until_the_boot_sector() {
    // An older volume on the partition, with the marks of other file systems,
    // then a format over it with a log.
    let sectors = 131_072u64;
    let mut old = Sparse::new(512, sectors);
    let o = Options {
        serial: 7,
        label: Some("OLD"),
        hidden: 0,
        align_data: false,
    };
    format(&mut old, &o).unwrap();
    for lba in [40u64, 2100, 5000] {
        old.store(lba, &[0xA5; 512]);
    }
    old_marks(&mut old);
    let mut d = old.clone();
    d.keep_log = true;
    format(&mut d, &OPTS).unwrap();
    let writes: Vec<(u64, Vec<u8>)> = d.log.iter().flatten().cloned().collect();
    // The writes of sector 0: the zeros, then the boot sector, then (6) its backup.
    let zero0_at = writes.iter().position(|(lba, _)| *lba == 0).unwrap();
    let boot_at = writes
        .iter()
        .enumerate()
        .filter(|(_, (lba, _))| *lba == 0)
        .map(|(i, _)| i)
        .nth(1)
        .unwrap();
    let backup_at = writes.iter().rposition(|(lba, _)| *lba == 6).unwrap();
    assert!(boot_at < backup_at && backup_at == writes.len() - 1);
    assert_eq!(
        boot_at,
        writes.len() - 2,
        "the boot sector is the second to last"
    );
    // The last sector's zeros first, on their own and flushed; then sector 0's,
    // on their own and flushed; then the rest of the tail (1,535 sectors) and
    // reserved sectors 1..31, and a flush.
    assert_eq!(writes[0], (sectors - 1, vec![0u8; 512]));
    assert_eq!(zero0_at, 1);
    assert!(d.log[0].is_some() && d.log[1].is_none());
    assert!(d.log[2].is_some() && d.log[3].is_none());
    // The third flush ends step 3, after the two zeros and their flushes and
    // the 1,566 zeros of the rest of the tail and reserved sectors 1..31.
    let step3 = d.log.iter().enumerate().filter(|(_, w)| w.is_none()).nth(2);
    assert_eq!(step3.unwrap().0, 2 + 2 + 1535 + 31);
    let zeros_end = 2 + 1535 + 31;
    let old_last = with_last_zeroed(&old);
    assert!(
        writes[..zeros_end]
            .iter()
            .all(|(_, s)| s.iter().all(|&b| b == 0))
    );
    for cut in 0..=writes.len() {
        let mut disk = old.clone();
        for (lba, data) in &writes[..cut] {
            disk.store(*lba, data);
        }
        // Where sector 0 is zero, the last sector is zero too: NTFS's backup
        // boot sector there, which ntfs.sys mounts by when sector 0 is not
        // NTFS, is never left beside a zero sector 0.
        if zero0(&disk) {
            assert!(
                last_is_zero(&disk),
                "cut {cut}: sector 0 is zero, the last sector is not"
            );
        }
        // At no cut is anything but zeros beside a backup of an older volume
        // (NTFS's in the last sector, the backup boot sector, exFAT's), which a
        // driver could mount in place of a zero sector 0.
        if a_backup_is_left(&disk, &old) {
            assert!(
                only_zeros_landed(&disk, &old),
                "cut {cut}: a backup is left beside the new volume"
            );
        }
        // From the end of step 3 on, nothing of the older file systems is left.
        if cut >= zeros_end {
            assert!(tail_is_zero(&disk), "cut {cut}");
            assert!(
                disk.get(12).iter().all(|&b| b == 0),
                "cut {cut}: exFAT backup"
            );
            assert_ne!(
                &disk.get(2)[..2],
                &[0x53, 0xEF],
                "cut {cut}: ext superblock"
            );
        }
        let opened = Volume::open(disk.clone(), 0, sectors);
        match cut {
            // Until sector 0 is zeroed the older volume is still whole, and
            // nothing else has been written but the last sector's zeros.
            c if c <= zero0_at => {
                assert!(opened.is_ok(), "cut {c}");
                let want = if c == 0 { &old } else { &old_last };
                assert!(disk.map == want.map, "cut {c}");
            }
            // From then on no boot sector: not a volume, not half of one.
            c if c <= boot_at => {
                assert!(matches!(opened, Err(espfat::Error::NotFat32(_))), "cut {c}");
                assert_eq!(disk.get(0), vec![0u8; 512]);
            }
            // The boot sector in: a whole volume, and the old one is gone.
            _ => {
                let mut v = opened.unwrap();
                assert_eq!(v.geometry().sectors, 131_072);
                let u = v.check().unwrap();
                assert_eq!((u.named, u.leaked), (1, 0), "cut {cut}");
                // Its backup is zero until the last write.
                let backup = disk.get(6);
                assert_eq!(backup == vec![0u8; 512], cut <= backup_at, "cut {cut}");
            }
        }
    }
    // The flushes separate the steps: the last sector's zeros, sector 0's, the
    // rest of the tail and reserved zeros, the rest, the boot sector, the
    // backup.
    let flushes = d.log.iter().filter(|w| w.is_none()).count();
    assert_eq!(flushes, 6);
    assert!(d.log.last().unwrap().is_none());
}

#[test]
fn a_device_that_reorders_inside_a_flush_interval_leaves_nothing_half_valid() {
    // The model of the crate's docs: between two flushes, any subset of the
    // writes may have landed, in any order. Take each interval, and apply the
    // last k of its writes in reverse order (so the ones written last land
    // without those before them), on top of every earlier interval whole.
    let sectors = 131_072u64;
    let mut old = Sparse::new(512, sectors);
    let o = Options {
        serial: 7,
        label: Some("OLD"),
        hidden: 0,
        align_data: false,
    };
    format(&mut old, &o).unwrap();
    old_marks(&mut old);
    let mut d = old.clone();
    d.keep_log = true;
    format(&mut d, &OPTS).unwrap();
    let mut intervals: Vec<Vec<(u64, Vec<u8>)>> = vec![vec![]];
    for op in &d.log {
        match op {
            Some(w) => intervals.last_mut().unwrap().push(w.clone()),
            None => intervals.push(vec![]),
        }
    }
    intervals.retain(|i| !i.is_empty());
    assert_eq!(intervals.len(), 6);
    let old_last = with_last_zeroed(&old);
    let mut done = old.clone();
    let mut checked = 0;
    for (n, interval) in intervals.iter().enumerate() {
        // The step numbers of the docs (n + 1): 1 the last sector, 2 sector 0,
        // 3 the rest of the tail and reserved, 4 the rest, 5 the boot sector,
        // 6 its backup.
        for k in (0..=interval.len()).step_by(if interval.len() > 100 { 7 } else { 1 }) {
            let mut disk = done.clone();
            for (lba, data) in interval.iter().rev().take(k) {
                disk.store(*lba, data);
            }
            // The older boot sector only over the older volume as it was (its
            // last sector zeroed or not), and beside a backup of it nothing but
            // zeros.
            if disk.get(0) == old.get(0) {
                assert!(
                    disk.map == old.map || disk.map == old_last.map,
                    "interval {n}, last {k}"
                );
            }
            // The primary boot sector is zero only where the last sector is.
            if zero0(&disk) {
                assert!(
                    last_is_zero(&disk),
                    "interval {n}, last {k}: sector 0 is zero, the last sector is not"
                );
            }
            if a_backup_is_left(&disk, &old) {
                assert!(
                    only_zeros_landed(&disk, &old),
                    "interval {n}, last {k}: a backup is left"
                );
            }
            // The new boot sector is there only when the volume it names is whole.
            if disk.get(0)[67..71] == 0x1234_ABCDu32.to_le_bytes() {
                assert!(n >= 4, "interval {n}, last {k}: a boot sector too early");
                let mut v = Volume::open(disk.clone(), 0, sectors).unwrap();
                let u = v.check().unwrap();
                assert_eq!((u.named, u.leaked), (1, 0), "interval {n}, last {k}");
            }
            checked += 1;
        }
        for (lba, data) in interval {
            done.store(*lba, data);
        }
    }
    assert!(checked > 300, "{checked}");
}

#[test]
fn the_boot_stub_is_where_the_jump_goes() {
    let mut d = Sparse::new(512, 131_072);
    format(&mut d, &OPTS).unwrap();
    let b = d.get(0);
    // The jump at 0 is EB 58: 0x58 + 2 = 0x5A, the first byte of the stub.
    assert_eq!(&b[..2], &[0xEB, 0x58]);
    // The stub sets DF and DS itself (cld, xor ax ax, mov ds ax) and points SI at
    // the message: 0x7C00 + 0x7A, the byte after the 32 bytes of the stub.
    assert_eq!(
        &b[0x5A..0x5A + 8],
        &[0xFC, 0x31, 0xC0, 0x8E, 0xD8, 0xBE, 0x7A, 0x7C]
    );
    assert_eq!(0x5A + 32, 0x7A);
    let at = 0x7A;
    assert_eq!(&b[at..at + 3], b"\r\nN");
    let end = b[at..].iter().position(|&c| c == 0).unwrap();
    assert!(at + end < 510);
    assert_eq!(&b[at..at + end], b"\r\nNot bootable. Press a key.\r\n");
    // The stub ends in int 18h and jmp $.
    assert_eq!(&b[0x5A + 28..0x5A + 32], &[0xCD, 0x18, 0xEB, 0xFE]);
}

#[test]
fn the_data_area_can_be_aligned_to_a_flash_page() {
    // A 64 GB-ish stick at hidden 2048: with 32 reserved sectors the data starts at
    // an absolute sector that is not a multiple of 8 (4 KiB).
    let sectors = 125_000_000u64;
    let plain = plan(512, sectors).unwrap();
    assert_ne!((2048 + plain.data_start()) % 8, 0);
    let l = fatformat::plan_aligned(512, sectors, 2048).unwrap();
    assert!(l.reserved >= 32 && l.reserved < 32 + 64);
    // 32 KiB clusters: aligned to them.
    assert_eq!((2048 + l.data_start()) % 64, 0);
    assert!(u64::from(l.fat_sectors) * 128 >= u64::from(l.clusters) + 2);
    assert_eq!(l.sectors_per_cluster, 64);
    // Small clusters: 4 KiB. And 4096-byte sectors: every sector is one already.
    for (ss, n, hidden) in [
        (512usize, 131_072u64, 63u32),
        (512, 16_777_216, 2048),
        (512, 1 << 24, 1),
        (4096, 1 << 22, 5),
    ] {
        let l = fatformat::plan_aligned(ss, n, hidden).unwrap();
        let align = (u64::from(l.sectors_per_cluster) * ss as u64).max(4096) / ss as u64;
        assert_eq!(
            (u64::from(hidden) + l.data_start()) % align,
            0,
            "{ss} {n} {hidden}"
        );
        assert!(l.reserved >= 32);
    }
    // And a format with it reads back, with the reserved count in the boot sector:
    // at hidden 63 the data would start at 63 + 32 + 2 * 16,368 = 32,831, 7 past a
    // multiple of 8 (so the reserved sectors are 33, not 32); at hidden 1 it is 39.
    let mut d = Sparse::new(512, 16_777_216);
    let o = Options {
        align_data: true,
        hidden: 63,
        ..OPTS
    };
    let l = format(&mut d, &o).unwrap();
    assert_eq!(l.reserved, 33);
    assert_ne!(l.reserved, 32);
    assert_eq!((63 + l.data_start()) % 8, 0);
    let mut v = Volume::open(d, 0, 16_777_216).unwrap();
    assert_eq!(v.geometry().reserved_sectors, 33);
    assert_eq!(v.check().unwrap().named, 1);
}

#[test]
fn the_aligned_read_back_at_hidden_one_has_39_reserved_sectors() {
    let o = Options {
        align_data: true,
        hidden: 1,
        ..OPTS
    };
    let mut d = Sparse::new(512, 16_777_216);
    let l = format(&mut d, &o).unwrap();
    assert_eq!(l.reserved, 39);
    assert_eq!((1 + l.data_start()) % 8, 0);
    let mut v = Volume::open(d, 0, 16_777_216).unwrap();
    assert_eq!(v.geometry().reserved_sectors, 39);
    assert_eq!(v.check().unwrap().named, 1);
}

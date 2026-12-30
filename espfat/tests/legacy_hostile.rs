//! FAT12 and FAT16 against a volume that lies: chains that loop or leave the
//! volume, a root that does not fit, a cluster count that contradicts the type,
//! 12-bit entries at the edge of the FAT or past the disk, random damage. Each
//! ends in a named error or a read, never a panic or a hang. A counting
//! allocator, per thread, bounds the memory of a scan of the largest root.

mod legacy_img;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use espfat::{Error, SECTOR, Volume};
use legacy_img::*;

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = LIVE.try_with(|l| {
        l.set(l.get() + n);
        let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
    });
}

fn shrink(n: usize) {
    let _ = LIVE.try_with(|l| l.set(l.get().saturating_sub(n)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrink(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        shrink(l.size());
        grow(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// A disk whose reads of the listed sectors fail.
struct FailAt(Mem, Vec<u64>);

impl espfat::Disk for FailAt {
    fn read(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), espfat::IoError> {
        match self.1.contains(&lba) {
            true => Err(espfat::IoError),
            false => self.0.read(lba, out),
        }
    }
    fn write(&mut self, lba: u64, d: &[u8; SECTOR]) -> Result<(), espfat::IoError> {
        self.0.write(lba, d)
    }
    fn flush(&mut self) -> Result<(), espfat::IoError> {
        self.0.flush()
    }
}

const BOTH: [(Kind, u32); 2] = [(Kind::Fat12, 3000), (Kind::Fat16, 9000)];

fn open(d: Mem) -> Result<Volume<Mem>, Error> {
    let room = d.size;
    Volume::open_read_only(d, 0, room)
}

fn corrupt(r: Result<Vec<u8>, Error>) -> &'static str {
    match r {
        Err(Error::Corrupt(why)) => why,
        other => panic!("not corrupt: {other:?}"),
    }
}

/// A volume with one root file `F.BIN` of `size` bytes starting at `first`,
/// whose chain the caller then sets.
fn lone(kind: Kind, sectors: u32, first: u32, size: u32) -> Img {
    let mut img = Img::new(kind, 1, sectors, 64);
    let e = entry(*b"F       BIN", 0x20, first, size);
    img.disk.patch(img.root_at(), &e);
    img
}

#[test]
fn chains_that_loop_stop_with_a_name() {
    for (kind, sectors) in BOTH {
        // 2 -> 3 -> 2 for a file of three clusters: longer than its file.
        let mut img = lone(kind, sectors, 2, 3 * 512);
        img.set_all(2, 3);
        img.set_all(3, 2);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", 1 << 20)),
            "a chain is longer than its file"
        );
        // A cluster that names itself.
        let mut img = lone(kind, sectors, 2, 5 * 512);
        img.set_all(2, 2);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", 1 << 20)),
            "a chain is longer than its file"
        );
        // A loop in the middle of a long chain.
        let mut img = lone(kind, sectors, 2, 40 * 512);
        img.chain(&(2..42).collect::<Vec<_>>(), &[]);
        img.set_all(30, 10);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", 1 << 20)),
            "a chain is longer than its file"
        );
        // A directory whose chain loops: a lookup in it ends, with a name.
        let mut img = Img::new(kind, 1, sectors, 64);
        let e = entry(*b"D          ", 0x10, 2, 0);
        img.disk.patch(img.root_at(), &e);
        img.set_all(2, 3);
        img.set_all(3, 2);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("d/x", 10)),
            "a directory is larger than FAT allows"
        );
    }
}

#[test]
fn chains_that_leave_the_volume_or_end_wrong() {
    for (kind, sectors) in BOTH {
        let last = {
            let img = Img::new(kind, 1, sectors, 64);
            img.clusters() + 1
        };
        let (bad, reserved) = match kind {
            Kind::Fat12 => (0xFF7, 0xFF0),
            Kind::Fat16 => (0xFFF7, 0xFFF0),
        };
        // Links past the last cluster, to 0 and 1, to a reserved value, to bad.
        for target in [last + 1, last + 100, 0, 1, reserved, bad] {
            let mut img = lone(kind, sectors, 2, 3 * 512);
            img.set_all(2, 3);
            img.set_all(3, target);
            let mut v = open(img.disk).unwrap();
            let r = v.read_file("f.bin", 1 << 20);
            match target {
                0 => assert_eq!(corrupt(r), "a chain reaches a free cluster"),
                t if t == bad => assert_eq!(corrupt(r), "a chain reaches a bad cluster"),
                _ => assert_eq!(corrupt(r), "a chain leaves the volume"),
            }
        }
        // A chain that ends early, one that goes on, and an end mark of every value.
        let mut img = lone(kind, sectors, 2, 3 * 512);
        img.set_all(2, 3);
        img.set_all(3, img.end_mark());
        let mut v = open(img.disk.clone()).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", 1 << 20)),
            "a chain is shorter than its file"
        );
        for end in match kind {
            Kind::Fat12 => 0xFF8..=0xFFF,
            Kind::Fat16 => 0xFFF8..=0xFFFF,
        } {
            let mut img = lone(kind, sectors, 2, 2 * 512);
            img.set_all(2, 3);
            img.set_all(3, end);
            let mut v = open(img.disk).unwrap();
            assert_eq!(
                v.read_file("f.bin", 1 << 20).unwrap().len(),
                1024,
                "{end:#x}"
            );
        }
        // A first cluster off the volume, or an empty file that has one.
        for first in [0, 1, last + 1, 0xFFFF] {
            let img = lone(kind, sectors, first, 512);
            let mut v = open(img.disk).unwrap();
            corrupt(v.read_file("f.bin", 1 << 20));
        }
        let img = lone(kind, sectors, 5, 0);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", 1 << 20)),
            "an empty file has clusters"
        );
        // A size the volume cannot hold is refused before a link is read.
        let img = lone(kind, sectors, 2, u32::MAX);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("f.bin", usize::MAX)),
            "a file is larger than the volume"
        );
        // A subdirectory with no first cluster is not the root.
        let mut img = Img::new(kind, 1, sectors, 64);
        let e = entry(*b"D          ", 0x10, 0, 0);
        img.disk.patch(img.root_at(), &e);
        let mut v = open(img.disk).unwrap();
        assert_eq!(
            corrupt(v.read_file("d/x", 10)),
            "a directory has no first cluster"
        );
    }
}

#[test]
fn a_root_that_does_not_fit_is_refused_from_the_boot_sector() {
    let boot = |entries: u16, sectors: u16, fat: u16| {
        let mut b = [0u8; SECTOR];
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = 1;
        b[14..16].copy_from_slice(&1u16.to_le_bytes());
        b[16] = 2;
        b[17..19].copy_from_slice(&entries.to_le_bytes());
        b[19..21].copy_from_slice(&sectors.to_le_bytes());
        b[22..24].copy_from_slice(&fat.to_le_bytes());
        b[510] = 0x55;
        b[511] = 0xAA;
        let mut d = Mem {
            size: u64::from(sectors).max(1),
            ..Mem::default()
        };
        d.set(0, b);
        d
    };
    // 65535 entries are 4096 sectors of root: a 3000-sector volume cannot hold them.
    let why = |d: Mem| match open(d) {
        Err(Error::NotFat32(w)) => w,
        other => panic!("{:?}", other.map(|_| ())),
    };
    assert_eq!(
        why(boot(65_535, 3000, 3)),
        "the FATs and the root directory fill the volume"
    );
    // Reserved + FATs + root exactly the volume: no data left.
    assert_eq!(
        why(boot(512, 1 + 6 + 32, 3)),
        "the FATs and the root directory fill the volume"
    );
    // One sector more is a volume with one cluster, and opens.
    assert!(open(boot(512, 1 + 6 + 32 + 1, 3)).is_ok());
    // No root entries at all, no FAT, no sectors: refused, by name.
    assert_eq!(why(boot(0, 3000, 3)), "the root directory has no entries");
    // A FAT of no sectors in 16 bits is read as FAT32's, whose fields are not these.
    assert_eq!(why(boot(512, 3000, 0)), "FAT12 or FAT16 fields are set");
    assert_eq!(why(boot(512, 0, 3)), "the volume has no sectors");
    // The root's sector count, rounded up, is what counts: 17 entries are 2 sectors.
    assert!(open(boot(17, 1 + 6 + 2 + 1, 3)).is_ok());
    assert_eq!(
        why(boot(17, 1 + 6 + 2, 3)),
        "the FATs and the root directory fill the volume"
    );
}

#[test]
fn a_cluster_count_that_contradicts_the_fields_is_refused() {
    let why = |r: Result<Volume<Mem>, Error>| match r {
        Err(Error::NotFat32(w)) => w,
        other => panic!("{:?}", other.map(|_| ())),
    };
    // FAT16's fields and FAT32's count.
    let mut img = Img::new(Kind::Fat16, 1, 9000, 512);
    let mut b = img.disk.get(0);
    let sectors: u32 = 70_000;
    b[19..21].copy_from_slice(&0u16.to_le_bytes());
    b[32..36].copy_from_slice(&sectors.to_le_bytes());
    img.disk.set(0, b);
    img.disk.size = u64::from(sectors);
    assert_eq!(
        why(open(img.disk.clone())),
        "the cluster count is FAT32's, the fields FAT16's"
    );
    // FAT32's fields and a count that is not (and the FAT32-only mount alike).
    let mut b = img.disk.get(0);
    b[17..19].copy_from_slice(&0u16.to_le_bytes());
    b[22..24].copy_from_slice(&0u16.to_le_bytes());
    b[36..40].copy_from_slice(&600u32.to_le_bytes());
    b[44..48].copy_from_slice(&2u32.to_le_bytes());
    img.disk.set(0, b);
    img.disk.size = 70_000;
    let room = img.disk.size;
    // 70000 sectors with 2 x 600 of FAT is 68k clusters: FAT32's, so that one opens
    // only by the FAT32 rules; shrink the volume below FAT32's 65525.
    assert!(Volume::open(img.disk.clone(), 0, room).is_ok());
    let mut b = img.disk.get(0);
    b[32..36].copy_from_slice(&9000u32.to_le_bytes());
    img.disk.set(0, b);
    assert_eq!(why(open(img.disk.clone())), "too few clusters for FAT32");
    assert!(matches!(
        Volume::open(img.disk, 0, room),
        Err(Error::NotFat32(_))
    ));
    // A FAT too small for its clusters, FAT12 and FAT16.
    for (kind, sectors) in BOTH {
        let img = Img::new(kind, 1, sectors, 64);
        let mut b = img.disk.get(0);
        b[22..24].copy_from_slice(&1u16.to_le_bytes());
        let mut d = img.disk;
        d.set(0, b);
        assert_eq!(
            why(open(d)),
            "the FAT is too small for the clusters",
            "{kind:?}"
        );
    }
    // The other fields of the boot sector, one at a time.
    let img = Img::new(Kind::Fat12, 1, 3000, 64);
    let patch = |at: usize, bytes: &[u8]| {
        let mut d = img.disk.clone();
        let mut b = d.get(0);
        b[at..at + bytes.len()].copy_from_slice(bytes);
        d.set(0, b);
        open(d)
    };
    for (at, bytes, w) in [
        (510, &[0, 0][..], "no boot sector signature"),
        (11, &[0, 4][..], "sectors are not 512 bytes"),
        (13, &[0][..], "sectors per cluster is not a power of two"),
        (13, &[3][..], "sectors per cluster is not a power of two"),
        (14, &[0, 0][..], "no reserved sectors"),
        (16, &[0][..], "not one or two FATs"),
        (16, &[3][..], "not one or two FATs"),
    ] {
        assert_eq!(why(patch(at, bytes)), w, "{at} {bytes:?}");
    }
    // A volume larger than the partition that holds it.
    let d = img.disk.clone();
    assert!(matches!(
        Volume::open_read_only(d, 0, 2999),
        Err(Error::NotFat32(_))
    ));
}

#[test]
fn fat12_entries_at_the_edges_of_the_fat() {
    // 1022 clusters need exactly 3 sectors of FAT: the last cluster's entry (1023, odd)
    // is the last two bytes of the last sector, and a file ending there reads.
    let mut img = Img::new(Kind::Fat12, 1, 1030, 16);
    assert_eq!((img.fat_sectors, img.clusters()), (3, 1022));
    let body = pattern(1022 * 512, 5);
    let chain: Vec<u32> = (2..=1023).collect();
    img.chain(&chain, &body);
    let e = entry(*b"F       BIN", 0x20, 2, body.len() as u32);
    img.disk.patch(img.root_at(), &e);
    let mut v = open(img.disk.clone()).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22).unwrap(), body);
    // The second copy of the FAT says the same.
    v.read_through(1).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22).unwrap(), body);
    // A disk that fails the second sector of the FAT, and only that: cluster
    // 341's entry begins on the last byte of the first sector and its second
    // byte is in the failing one. The root and the data read; the chain does not.
    let fat1 = u64::from(img.reserved) + 1;
    let broken = FailAt(img.disk.clone(), vec![fat1]);
    let mut v = Volume::open_read_only(broken, 0, 1030).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22), Err(Error::Io));
    // A file whose chain stays inside the first sector of the FAT still reads.
    let mut small = Img::new(Kind::Fat12, 1, 1030, 16);
    small.chain(&[2, 3, 4], &pattern(1500, 1));
    small
        .disk
        .patch(small.root_at(), &entry(*b"S       BIN", 0x20, 2, 1500));
    let mut v = Volume::open_read_only(FailAt(small.disk, vec![fat1]), 0, 1030).unwrap();
    assert_eq!(v.read_file("s.bin", 1 << 22).unwrap(), pattern(1500, 1));
    // The second copy of the FAT is another sector: it reads.
    let fat1_copy = u64::from(img.reserved + img.fat_sectors) + 1;
    let mut v = Volume::open_read_only(FailAt(img.disk.clone(), vec![fat1]), 0, 1030).unwrap();
    v.read_through(1).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22).unwrap(), body);
    let mut v = Volume::open_read_only(FailAt(img.disk.clone(), vec![fat1_copy]), 0, 1030).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22).unwrap(), body);
    v.read_through(1).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22), Err(Error::Io));
    // A chain through 341 and 682, where entries straddle sectors, links right.
    let mut img = Img::new(Kind::Fat12, 1, 2400, 16);
    let body = pattern(700 * 512, 6);
    img.chain(&(2..702).collect::<Vec<u32>>(), &body);
    let e = entry(*b"F       BIN", 0x20, 2, body.len() as u32);
    img.disk.patch(img.root_at(), &e);
    let mut v = open(img.disk.clone()).unwrap();
    assert_eq!(v.read_file("f.bin", 1 << 22).unwrap(), body);
    // The two bytes of a straddling entry hold 12 bits each way: link 341 to 600
    // (0x258: a chain that skips ahead is shorter than its file), and 682 to 0xABC
    // (2748, past the volume's last cluster).
    img.set_all(341, 0x258);
    let mut v = open(img.disk.clone()).unwrap();
    assert_eq!(
        corrupt(v.read_file("f.bin", 1 << 22)),
        "a chain is shorter than its file"
    );
    img.set_all(341, 342);
    img.set_all(682, 0xABC);
    let mut v = open(img.disk).unwrap();
    assert_eq!(
        corrupt(v.read_file("f.bin", 1 << 22)),
        "a chain leaves the volume"
    );
}

#[test]
fn random_damage_never_panics_or_hangs() {
    let mut rng = Rng(0xfeed_beef_1234_5678);
    for (kind, sectors) in BOTH {
        let base = build(
            kind,
            1,
            sectors,
            64,
            &[
                file("A.TXT", Some("a long name.txt"), &pattern(3000, 1)),
                dir(
                    "D",
                    Some("dir"),
                    vec![file("B.TXT", None, &pattern(900, 2))],
                ),
            ],
        );
        for round in 0..400 {
            let mut d = base.clone();
            for _ in 0..1 + rng.next() % 6 {
                // Over the boot sector, the FATs and the root.
                let area = match rng.next() % 3 {
                    0 => 0,
                    1 => 512 + rng.next() % (2 * 512 * 12),
                    _ => 512 * 20 + rng.next() % (512 * 4),
                };
                let n = 1 + rng.next() as usize % 8;
                let bytes: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
                d.patch(area + rng.next() % 500, &bytes);
            }
            let room = d.size;
            let Ok(mut v) = Volume::open_read_only(d, 0, room) else {
                continue;
            };
            for path in ["a.txt", "a long name.txt", "d/b.txt", "dir/b.txt", "d", "x"] {
                let _ = v.read_file(path, 1 << 20);
            }
            let _ = (v.replace("a.txt", b"x"), v.check().err(), round);
        }
    }
}

#[test]
fn the_largest_root_is_scanned_in_bounded_memory() {
    // 65535 entries: 4096 sectors, every slot a deleted entry, so the scan
    // goes through all of them: a name that is not there reads every sector,
    // keeping one in hand.
    let mut img = Img::new(Kind::Fat16, 1, 20_000, 65_535);
    img.fill(&[file("A.TXT", None, b"x")]);
    let first = img.root_at() / SECTOR as u64;
    for n in 0..4096 {
        img.disk.set(first + n, [0xE5; SECTOR]);
    }
    let mut v = open(img.disk).unwrap();
    let (calls0, live0) = (CALLS.get(), LIVE.get());
    PEAK.set(live0);
    assert_eq!(v.read_file("nothere.txt", 10), Err(Error::NotFound));
    let (calls, peak) = (CALLS.get() - calls0, PEAK.get() - live0);
    assert!(peak < 32 * 1024, "peak {peak}");
    // One buffer for each sector read: linear in the root, no more, and no
    // fewer (a scan that stopped early would not be this one).
    assert!(calls >= 4096, "{calls} allocations: the scan stopped early");
    assert!(calls <= 2 * 4096 + 64, "{calls} allocations");
}

#[test]
fn an_exfat_boot_sector_is_refused_by_name() {
    // exFAT: "EXFAT   " where the BPB's OEM name and then 53 zero bytes (the
    // BIOS parameter block's place) are; its sector size is a power of two at
    // byte 108, not the 16 bits at byte 11.
    let mut b = [0u8; SECTOR];
    b[..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
    b[3..11].copy_from_slice(b"EXFAT   ");
    b[108] = 9; // 512-byte sectors
    b[109] = 3; // 8 sectors per cluster
    b[510] = 0x55;
    b[511] = 0xAA;
    let mut d = Mem {
        size: 4096,
        ..Mem::default()
    };
    d.set(0, b);
    for r in [open(d.clone()), Volume::open(d, 0, 4096)] {
        assert!(matches!(r, Err(Error::NotFat32(_))), "{:?}", r.map(|_| ()));
    }
}

#[test]
fn dot_and_dot_dot_are_skipped_and_the_root_as_dot_dot_is_zero() {
    // The subdirectory holds real "." and ".." entries, and its ".." is cluster
    // 0 (the root of FAT12 and FAT16 has no cluster): looking through it works,
    // and neither is a name to find.
    for (kind, sectors) in BOTH {
        let d = build(
            kind,
            1,
            sectors,
            64,
            &[dir(
                "SUB",
                Some("A Sub"),
                vec![file("IN.TXT", Some("in.txt"), b"in")],
            )],
        );
        let mut v = open(d).unwrap();
        assert_eq!(v.read_file("a sub/in.txt", 10).unwrap(), b"in", "{kind:?}");
        assert_eq!(v.read_file("sub/in.txt", 10).unwrap(), b"in");
        assert_eq!(v.read_file("sub/..", 10), Err(Error::BadPath));
        assert_eq!(v.read_file("sub/.", 10), Err(Error::BadPath));
        // The entries are there on the disk, and are not found as names.
        assert_eq!(v.read_file("sub/. ", 10), Err(Error::NotFound));
        assert_eq!(v.read_file("sub/...", 10), Err(Error::NotFound));
    }
}

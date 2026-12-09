//! fatformat against sizes, sector sizes, labels and devices that are wrong:
//! each is a named error, never a panic or a write past the device. A counting
//! allocator (per thread) shows that formatting the largest volume allocates
//! nothing: the one buffer is a sector on the stack.

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;

use fatformat::{BlockDev, Error, IoError, Layout, Options, format, plan};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: AllocLayout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: AllocLayout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: AllocLayout, n: usize) -> *mut u8 {
        add(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// A device that stores nothing: it counts writes and flushes and remembers the
/// highest sector written and every write's size.
struct Count {
    ss: usize,
    sectors: u64,
    writes: u64,
    flushes: u64,
    max_lba: u64,
    bad_len: bool,
    nonzero_fat: u64,
}

impl Count {
    fn new(ss: usize, sectors: u64) -> Count {
        Count {
            ss,
            sectors,
            writes: 0,
            flushes: 0,
            max_lba: 0,
            bad_len: false,
            nonzero_fat: 0,
        }
    }
}

impl BlockDev for Count {
    fn sector_size(&self) -> usize {
        self.ss
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), IoError> {
        self.writes += 1;
        self.max_lba = self.max_lba.max(lba);
        self.bad_len |= data.len() != self.ss;
        assert!(lba < self.sectors, "a write past the device: {lba}");
        Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.flushes += 1;
        Ok(())
    }
}

const OPTS: Options<'static> = Options {
    serial: 1,
    label: None,
    hidden: 0,
    align_data: false,
};

#[test]
fn sizes_outside_what_fat32_can_be() {
    // Units of 512 bytes: 66,600 or fewer have no FAT32 table row; one more is the
    // smallest, with 1-sector clusters and just over 65,525 of them.
    for sectors in [0u64, 1, 31, 32, 33, 1000, 65_525, 66_000, 66_600] {
        assert_eq!(plan(512, sectors), Err(Error::TooSmall), "{sectors}");
    }
    let l = plan(512, 66_601).unwrap();
    assert_eq!((l.sectors_per_cluster, l.clusters), (1, 65_535));
    // 4096-byte sectors: the table's row passes at 8,326 sectors, the clusters
    // (one sector each) do not: under 65,526 of them.
    for sectors in [0u64, 1, 8_326, 8_327, 20_000, 65_524] {
        assert_eq!(plan(4096, sectors), Err(Error::TooSmall), "{sectors}");
    }
    assert!(plan(4096, 66_000).is_ok());
    // More sectors than a 32-bit count: refused before any arithmetic.
    for sectors in [u64::from(u32::MAX) + 1, 1 << 40, u64::MAX - 1, u64::MAX] {
        for ss in [512, 4096] {
            assert_eq!(plan(ss, sectors), Err(Error::TooLarge), "{ss} {sectors}");
        }
    }
    // The largest 32-bit count at 512 is a volume of 32 KiB clusters under the
    // cluster limit; at 4096 bytes it has more clusters than FAT32 numbers.
    assert!(plan(512, u64::from(u32::MAX)).is_ok());
    assert_eq!(plan(4096, u64::from(u32::MAX)), Err(Error::TooLarge));
    // 4096-byte sectors up to where the clusters (32 KiB at most) are too many:
    // 268,435,445 of them is 8 TiB.
    assert!(plan(4096, 2_147_483_647).is_ok());
    assert_eq!(plan(4096, 2_200_000_000), Err(Error::TooLarge));
}

#[test]
fn fat32_starts_at_65526_clusters_where_fatfs_stops_counting_fat16() {
    // fatgen103 makes 65,525 clusters FAT32, but FatFs counts 65,525 and under
    // as FAT16 (MAX_FAT16, 0xFFF5) and so refuses to mount a FAT32 volume of
    // 65,525 (its BPB_RootEntCnt is 0, which FatFs does not take for FAT16):
    // refused here, and 65,526 taken. 66,589 sectors of 512 with 1-sector
    // clusters: 66,557 after the reserved, a FAT of 516 sectors, 65,525.
    assert_eq!(Layout::new(512, 66_589, 1, 32), Err(Error::TooSmall));
    let l = Layout::new(512, 66_590, 1, 32).unwrap();
    assert_eq!((l.fat_sectors, l.clusters), (516, 65_526));
    // 4096-byte sectors, through plan: 65,687 sectors are 65,655 after the
    // reserved, a FAT of 65 sectors, 65,525 clusters; one more is 65,526.
    assert_eq!(plan(4096, 65_687), Err(Error::TooSmall));
    let l = plan(4096, 65_688).unwrap();
    assert_eq!(
        (l.sectors_per_cluster, l.fat_sectors, l.clusters),
        (1, 65, 65_526)
    );
    // A format refuses it before a write.
    let mut d = Count::new(4096, 65_687);
    assert_eq!(format(&mut d, &OPTS), Err(Error::TooSmall));
    assert_eq!((d.writes, d.flushes), (0, 0));
    let mut d = Count::new(4096, 65_688);
    assert_eq!(format(&mut d, &OPTS).unwrap().clusters, 65_526);
}

#[test]
fn sector_sizes_other_than_512_and_4096() {
    for ss in [
        0usize,
        1,
        128,
        256,
        511,
        513,
        1024,
        2048,
        4095,
        4097,
        8192,
        65_536,
        usize::MAX,
    ] {
        assert_eq!(plan(ss, 1 << 20), Err(Error::BadSectorSize), "{ss}");
        assert_eq!(
            Layout::new(ss, 1 << 20, 1, 32),
            Err(Error::BadSectorSize),
            "{ss}"
        );
        let mut d = Count::new(ss.min(1 << 20), 1 << 20);
        d.ss = ss.min(1 << 20);
        assert_eq!(format(&mut d, &OPTS), Err(Error::BadSectorSize));
        assert_eq!(d.writes, 0, "{ss}: a refused format wrote");
    }
}

#[test]
fn reserved_cluster_and_fat_sizes_that_do_not_fit() {
    let ok = Layout::new(512, 131_072, 1, 32).unwrap();
    assert_eq!(ok.fat_sectors, 1016);
    // Cluster sizes: not a power of two, zero, over 64 KiB.
    for spc in [0u32, 3, 5, 6, 7, 129, 255, 256, 1 << 20, u32::MAX] {
        assert_eq!(
            Layout::new(512, 131_072, spc, 32),
            Err(Error::Overflow),
            "{spc}"
        );
    }
    assert_eq!(Layout::new(4096, 1 << 20, 32, 32), Err(Error::Overflow));
    assert!(Layout::new(4096, 1 << 20, 16, 32).is_ok());
    // Reserved sectors: none, past 16 bits, all of u32.
    for r in [0u32, 65_536, 1 << 24, u32::MAX] {
        assert_eq!(Layout::new(512, 131_072, 1, r), Err(Error::Overflow), "{r}");
    }
    // Reserved sectors that leave no room: the volume is smaller than them.
    assert_eq!(Layout::new(512, 100, 1, 200), Err(Error::TooSmall));
    assert_eq!(Layout::new(512, 66_000, 1, 65_535), Err(Error::TooSmall));
    // A FAT whose sum with the reserved sectors would pass a u32: the sectors
    // are u32::MAX and the clusters one sector each, which is too many clusters.
    assert_eq!(
        Layout::new(512, u64::from(u32::MAX), 1, 65_535),
        Err(Error::TooLarge)
    );
    assert_eq!(
        Layout::new(512, u64::from(u32::MAX), 1, 32),
        Err(Error::TooLarge)
    );
    // Every layout that is made fits its boot sector's fields and its own FAT.
    for (ss, sectors, spc, r) in [
        (512usize, 66_601u64, 1u32, 32u32),
        (512, 1 << 22, 8, 32),
        (512, 1 << 24, 64, 32),
        (512, u64::from(u32::MAX), 128, 32),
        (4096, 1 << 22, 2, 64),
        (512, 1 << 24, 8, 65_535),
        (512, 1 << 24, 8, 1),
    ] {
        let l = Layout::new(ss, sectors, spc, r).unwrap();
        assert!(l.data_start() < sectors, "{l:?}");
        assert!(
            u64::from(l.fat_sectors) * (ss as u64 / 4) >= u64::from(l.clusters) + 2,
            "{l:?}"
        );
        assert_eq!(
            u64::from(l.clusters),
            (sectors - l.data_start()) / u64::from(spc)
        );
        assert!(u16::try_from(l.reserved).is_ok());
    }
}

#[test]
fn a_label_with_bad_characters_is_refused_before_a_write() {
    let bad = [
        "lower",
        "Lower",
        "a",
        "TOO LONG LABEL",
        "ABCDEFGHIJKL",
        " LEAD",
        "A*B",
        "A?B",
        "A.B",
        "A,B",
        "A;B",
        "A:B",
        "A/B",
        "A\\B",
        "A|B",
        "A+B",
        "A=B",
        "A<B",
        "A>B",
        "A[B]",
        "A\"B",
        "TAB\tX",
        "NL\nX",
        "CR\rX",
        "NUL\0X",
        "\u{e9}",
        "CAF\u{c9}",
        "\u{1f4a9}",
        "\x7f",
        "A\x1fB",
    ];
    for label in bad {
        let mut d = Count::new(512, 131_072);
        let o = Options {
            label: Some(label),
            ..OPTS
        };
        assert_eq!(format(&mut d, &o), Err(Error::BadLabel), "{label:?}");
        assert_eq!(d.writes, 0, "{label:?}: a refused label wrote");
    }
    for label in [
        "",
        "A",
        "KAI USB",
        "ABCDEFGHIJK",
        "0123456789A",
        "A B",
        "!#$%&'()-@^",
        "_`{}~",
        "TRAIL ",
        "A  B",
    ] {
        let mut d = Count::new(512, 131_072);
        let o = Options {
            label: Some(label),
            ..OPTS
        };
        assert!(format(&mut d, &o).is_ok(), "{label:?}");
    }
}

#[test]
fn a_device_that_disagrees_with_itself_or_fails_is_an_error() {
    // A device that says one size, then another.
    struct Lying(Cell<u32>);
    impl BlockDev for Lying {
        fn sector_size(&self) -> usize {
            self.0.set(self.0.get() + 1);
            if self.0.get() == 1 { 512 } else { 4096 }
        }
        fn sectors(&self) -> u64 {
            131_072
        }
        fn write(&mut self, _: u64, _: &[u8]) -> Result<(), IoError> {
            panic!("wrote to a device that disagreed with itself");
        }
        fn flush(&mut self) -> Result<(), IoError> {
            Ok(())
        }
    }
    assert_eq!(
        format(&mut Lying(Cell::new(0)), &OPTS),
        Err(Error::DeviceMismatch)
    );
    // A device that fails its n-th write ends the format at that write, by name,
    // for every n in a small volume, and after it nothing more is written.
    struct Failing {
        fail: u64,
        writes: u64,
        flushes_after: u64,
    }
    impl BlockDev for Failing {
        fn sector_size(&self) -> usize {
            512
        }
        fn sectors(&self) -> u64 {
            66_601
        }
        fn write(&mut self, lba: u64, _: &[u8]) -> Result<(), IoError> {
            assert!(lba < 66_601);
            assert!(self.writes <= self.fail, "a write after the failure");
            self.writes += 1;
            if self.writes - 1 == self.fail {
                return Err(IoError);
            }
            Ok(())
        }
        fn flush(&mut self) -> Result<(), IoError> {
            if self.writes > self.fail {
                self.flushes_after += 1;
            }
            Ok(())
        }
    }
    let total = {
        let mut c = Count::new(512, 66_601);
        format(&mut c, &OPTS).unwrap();
        c.writes
    };
    for fail in (0..total).step_by(97).chain([total - 2, total - 1]) {
        let mut d = Failing {
            fail,
            writes: 0,
            flushes_after: 0,
        };
        assert_eq!(format(&mut d, &OPTS), Err(Error::Io), "write {fail}");
        assert_eq!(
            d.flushes_after, 0,
            "write {fail}: a flush after the failure"
        );
    }
}

#[test]
fn formatting_the_largest_volume_allocates_nothing_and_writes_inside_it() {
    for (ss, sectors) in [
        (512usize, u64::from(u32::MAX)),
        (512, 131_072),
        (4096, 2_147_483_647),
        (4096, 262_144),
    ] {
        let mut d = Count::new(ss, sectors);
        let (calls0, bytes0) = (CALLS.get(), BYTES.get());
        let l = format(&mut d, &OPTS).unwrap();
        let (calls, bytes) = (CALLS.get() - calls0, BYTES.get() - bytes0);
        assert_eq!(
            calls, 0,
            "{ss} {sectors}: {calls} allocations of {bytes} bytes"
        );
        // The writes: the last 768 KiB zeroed, every reserved sector zeroed,
        // FSInfo, its backup and sectors 2 and 8, both FATs, the root cluster,
        // then the boot sector and its backup.
        let tail = 768 * 1024 / ss as u64;
        let want = tail
            + u64::from(l.reserved)
            + 4
            + 2 * u64::from(l.fat_sectors)
            + u64::from(l.sectors_per_cluster)
            + 2;
        assert_eq!(d.writes, want, "{ss} {sectors}");
        // A flush after the last sector's zeros, sector 0's, the rest of the
        // zeros, the FATs and root, the boot sector and its backup.
        assert_eq!(d.flushes, 6);
        // The tail does not reach the root cluster or the FATs.
        assert!(sectors - tail > l.data_start() + u64::from(l.sectors_per_cluster));
        assert!(!d.bad_len);
        // The highest sector written is the last one of the partition (zeroed, for
        // the end-of-device signatures), and none is past it.
        assert_eq!(d.max_lba, sectors - 1, "{ss} {sectors}");
        assert!(d.max_lba < sectors);
        let _ = d.nonzero_fat;
    }
}

#[test]
fn the_aligned_plan_refuses_what_the_plain_one_does_and_never_overflows() {
    use fatformat::plan_aligned;
    assert_eq!(plan_aligned(513, 1 << 20, 0), Err(Error::BadSectorSize));
    assert_eq!(plan_aligned(512, 1000, 2048), Err(Error::TooSmall));
    assert_eq!(plan_aligned(512, 1 << 33, 0), Err(Error::TooLarge));
    assert_eq!(
        plan_aligned(4096, u64::from(u32::MAX), 0),
        Err(Error::TooLarge)
    );
    // Any hidden count, including the largest, gives an aligned layout that fits.
    for hidden in [0u32, 1, 63, 2048, 1 << 20, u32::MAX] {
        for sectors in [66_601u64, 131_072, 1 << 24, u64::from(u32::MAX)] {
            let l = plan_aligned(512, sectors, hidden).unwrap();
            let align = (u64::from(l.sectors_per_cluster) * 512).max(4096) / 512;
            assert_eq!((u64::from(hidden) + l.data_start()) % align, 0);
            assert!(l.data_start() < sectors);
            assert!(l.reserved <= 32 + 1024);
        }
    }
    // A format with the option never writes past the device either.
    let mut d = Count::new(512, 66_601);
    let o = Options {
        align_data: true,
        hidden: u32::MAX,
        ..OPTS
    };
    let (calls0, _) = (CALLS.get(), BYTES.get());
    format(&mut d, &o).unwrap();
    assert_eq!(CALLS.get() - calls0, 0);
    assert_eq!(d.max_lba, 66_600);
}

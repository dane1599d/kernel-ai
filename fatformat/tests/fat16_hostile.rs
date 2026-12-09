//! fatformat's FAT16 path against the sizes, sector sizes, labels and devices
//! it must refuse, each by name and before any write, and the edges it must
//! take: exactly 4,087 and 65,524 clusters. Every image made is read back with
//! espfat's `open_read_only`. A counting allocator (per thread) shows that
//! formatting allocates nothing.

mod common;

use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::cell::Cell;

use common::{Sparse, read_back};
use fatformat::fat16::{self, Layout, Options, format, plan};
use fatformat::{BlockDev, Error, IoError};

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

/// A device that keeps the sectors before `keep` in a buffer made before the
/// format (so a write allocates nothing) and checks that every write past them
/// is zeros; it counts writes and flushes and the highest sector written.
struct Head {
    ss: usize,
    sectors: u64,
    keep: u64,
    head: Vec<u8>,
    writes: u64,
    flushes: u64,
    max_lba: u64,
}

impl Head {
    fn new(ss: usize, sectors: u64, keep: u64) -> Head {
        Head {
            ss,
            sectors,
            keep,
            head: vec![0; keep as usize * ss],
            writes: 0,
            flushes: 0,
            max_lba: 0,
        }
    }

    /// The image: the kept sectors, and zeros after them.
    fn image(&self) -> Sparse {
        let mut d = Sparse::new(self.ss, self.sectors);
        for (lba, s) in self.head.chunks(self.ss).enumerate() {
            d.store(lba as u64, s);
        }
        d
    }
}

impl BlockDev for Head {
    fn sector_size(&self) -> usize {
        self.ss
    }
    fn sectors(&self) -> u64 {
        self.sectors
    }
    fn write(&mut self, lba: u64, data: &[u8]) -> Result<(), IoError> {
        assert_eq!(data.len(), self.ss, "a write is one sector");
        assert!(lba < self.sectors, "a write past the device: {lba}");
        self.writes += 1;
        self.max_lba = self.max_lba.max(lba);
        match lba < self.keep {
            true => {
                let at = lba as usize * self.ss;
                self.head[at..at + self.ss].copy_from_slice(data);
            }
            false => assert!(data.iter().all(|&b| b == 0), "data past the root: {lba}"),
        }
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
};

/// Formats a blank partition of `sectors` sectors through [`Head`], checks
/// that it allocated nothing and wrote what it should, and reads it back.
fn format_and_read_back(ss: usize, sectors: u64, o: &Options<'_>) -> Layout {
    let l = plan(ss, sectors).unwrap();
    let mut d = Head::new(ss, sectors, l.data_start());
    let calls0 = CALLS.get();
    let got = format(&mut d, o).unwrap();
    assert_eq!(CALLS.get() - calls0, 0, "{ss} {sectors}: format allocated");
    assert_eq!(got, l);
    // The last 768 KiB (its last sector first, on its own), sector 0's zeros,
    // sectors 1 to 31, both FATs, the root, the boot sector; five flushes; the
    // last sector written is the partition's last.
    let want = 768 * 1024 / ss as u64
        + 31
        + 1
        + 2 * u64::from(l.fat_sectors)
        + u64::from(l.root_sectors)
        + 1;
    assert_eq!((d.writes, d.flushes), (want, 5), "{ss} {sectors}");
    assert_eq!(d.max_lba, sectors - 1);
    read_back(&d.image(), &l);
    l
}

/// A refusal: `want` from [`plan`] and from [`format`], and no write.
fn refused(ss: usize, sectors: u64, o: &Options<'_>, want: Error) {
    if o.label.is_none() {
        assert_eq!(plan(ss, sectors), Err(want), "{ss} {sectors}");
    }
    let mut d = Head::new(ss, sectors, 0);
    assert_eq!(format(&mut d, o), Err(want), "{ss} {sectors}");
    assert_eq!(
        (d.writes, d.flushes),
        (0, 0),
        "{ss} {sectors}: a refused format wrote"
    );
}

#[test]
fn exactly_4087_and_65524_clusters_are_taken_one_past_is_refused_by_name() {
    assert_eq!(fat16::MIN_CLUSTERS, 4_087);
    // 4096-byte sectors, where a cluster is one sector up to 256 MB: 4,096
    // sectors are 1 + 2 * 2 + 4 + 4,087.
    let l = format_and_read_back(4096, 4_096, &OPTS);
    assert_eq!(
        (l.sectors_per_cluster, l.fat_sectors, l.clusters),
        (1, 2, 4_087)
    );
    // 4,095 and 4,094 sectors are 4,086 and 4,085 clusters: FAT16 to fatgen103
    // and Linux, FAT12 to Windows' fastfat (under 4,087) and, at 4,085, to
    // FatFs (0xFF5 and under), so refused like any FAT12 size.
    for sectors in [4_095u64, 4_094, 4_093] {
        refused(4096, sectors, &OPTS, Error::TooSmall);
        assert_eq!(Layout::new(4096, sectors, 1), Err(Error::TooSmall));
    }
    // 512-byte sectors reach 4,087 only with a cluster under the table's 1 KiB,
    // through the public Layout::new: 4,151 and 4,150 sectors are 4,086 and
    // 4,085 clusters, refused there too.
    assert_eq!(Layout::new(512, 4_152, 1).unwrap().clusters, 4_087);
    assert_eq!(Layout::new(512, 4_151, 1), Err(Error::TooSmall));
    assert_eq!(Layout::new(512, 4_150, 1), Err(Error::TooSmall));
    assert_eq!(Layout::new(512, 4_149, 1), Err(Error::TooSmall));
    // The top: 32 KiB clusters, 65,524 of them, and one more is FAT32's.
    let l = format_and_read_back(512, 4_194_144, &OPTS);
    assert_eq!(
        (l.sectors_per_cluster, l.fat_sectors, l.clusters),
        (64, 256, 65_524)
    );
    refused(512, 4_194_145, &OPTS, Error::UseFat32);
    let l = format_and_read_back(4096, 524_268, &OPTS);
    assert_eq!(
        (l.sectors_per_cluster, l.fat_sectors, l.clusters),
        (8, 32, 65_524)
    );
    refused(4096, 524_269, &OPTS, Error::UseFat32);
    assert_eq!(Layout::new(512, 66_069, 1).unwrap().clusters, 65_524);
    assert_eq!(Layout::new(512, 66_070, 1), Err(Error::UseFat32));
}

#[test]
fn a_disk_too_small_is_refused_by_name() {
    // fatgen103's table: 8,400 units of 512 bytes or fewer has no cluster size.
    for sectors in [0u64, 1, 2, 32, 33, 34, 100, 4_150, 8_000, 8_400] {
        refused(512, sectors, &OPTS, Error::TooSmall);
    }
    let l = format_and_read_back(512, 8_401, &OPTS);
    assert_eq!((l.sectors_per_cluster, l.clusters), (2, 4_167));
    // 4096-byte sectors: the table's row passes at 1,051, the clusters (one
    // sector each) not until 4,096.
    for sectors in [0u64, 1, 4, 5, 6, 1_050, 1_051, 2_000, 4_093, 4_094, 4_095] {
        refused(4096, sectors, &OPTS, Error::TooSmall);
    }
    // No room for the boot sector and the root, or for a FAT after them.
    for sectors in [0u64, 32, 33, 34, 35] {
        assert_eq!(
            Layout::new(512, sectors, 1),
            Err(Error::TooSmall),
            "{sectors}"
        );
    }
    assert_eq!(Layout::new(4096, 5, 1), Err(Error::TooSmall));
}

#[test]
fn four_kib_sectors_at_every_row_and_other_sector_sizes_refused() {
    // Each row of the table with 4096-byte sectors: a cluster of the table's
    // size, never less than one sector; a root of 4 sectors.
    for (sectors, spc) in [
        (4_096u64, 1u32),
        (32_768, 1),
        (32_769, 1),
        (65_536, 1),
        (65_537, 2),
        (131_072, 2),
        (131_073, 4),
        (262_144, 4),
        (262_145, 8),
        (524_268, 8),
    ] {
        let l = format_and_read_back(4096, sectors, &OPTS);
        assert_eq!(
            (l.sector_size, l.sectors_per_cluster, l.root_sectors),
            (4096, spc, 4),
            "{sectors}"
        );
        assert!(u64::from(l.fat_sectors) * 2048 >= u64::from(l.clusters) + 2);
    }
    // Past the table at 4096 bytes: 524,288 is 2 GiB, 65,527 clusters.
    refused(4096, 524_288, &OPTS, Error::UseFat32);
    refused(4096, 524_289, &OPTS, Error::UseFat32);
    for ss in [
        0usize,
        1,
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
        assert_eq!(plan(ss, 32_768), Err(Error::BadSectorSize), "{ss}");
        assert_eq!(
            Layout::new(ss, 32_768, 1),
            Err(Error::BadSectorSize),
            "{ss}"
        );
        let mut d = Head::new(ss.min(4096), 32_768, 0);
        d.ss = ss;
        assert_eq!(format(&mut d, &OPTS), Err(Error::BadSectorSize));
        assert_eq!(d.writes, 0, "{ss}: a refused format wrote");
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
        "NUL\0X",
        "\u{e9}",
        "CAF\u{c9}",
        "\u{1f4a9}",
        "\x7f",
        "A\x1fB",
    ];
    for label in bad {
        let o = Options {
            label: Some(label),
            ..OPTS
        };
        refused(512, 32_768, &o, Error::BadLabel);
    }
    for (label, eleven) in [
        ("A", b"A          "),
        ("KAI SD", b"KAI SD     "),
        ("ABCDEFGHIJK", b"ABCDEFGHIJK"),
        ("!#$%&'()-@^", b"!#$%&'()-@^"),
        ("_`{}~ 09", b"_`{}~ 09   "),
        ("TRAIL ", b"TRAIL      "),
    ] {
        let o = Options {
            label: Some(label),
            ..OPTS
        };
        let l = plan(512, 8_401).unwrap();
        let mut d = Head::new(512, 8_401, l.data_start());
        format(&mut d, &o).unwrap();
        let img = d.image();
        assert_eq!(&img.get(0)[43..54], eleven, "{label:?}");
        let root = img.get(l.root_start());
        assert_eq!((&root[..11], root[11]), (&eleven[..], 0x08), "{label:?}");
        read_back(&img, &l);
    }
}

#[test]
fn a_volume_where_fat32_is_the_only_fit_is_refused_for_the_fat32_path() {
    // Past fatgen103's FAT16 table (2 GiB), and the top of its last row, where
    // 32 KiB clusters number over 65,524: FAT32 takes each of them.
    for sectors in [
        4_194_145u64,
        4_194_200,
        4_194_304,
        4_194_305,
        8_388_608,
        16_777_216,
        125_000_000,
        u64::from(u32::MAX),
    ] {
        refused(512, sectors, &OPTS, Error::UseFat32);
        assert!(
            fatformat::plan(512, sectors).is_ok(),
            "{sectors}: FAT32 takes it"
        );
    }
    // More sectors than either can count: too large for both.
    for sectors in [u64::from(u32::MAX) + 1, 1 << 40, u64::MAX] {
        for ss in [512, 4096] {
            refused(ss, sectors, &OPTS, Error::TooLarge);
            assert_eq!(fatformat::plan(ss, sectors), Err(Error::TooLarge));
        }
    }
    // A layout asked for directly: clusters over 32 KiB, or not a power of two.
    for (ss, spc) in [
        (512usize, 0u32),
        (512, 3),
        (512, 128),
        (512, 256),
        (4096, 16),
        (4096, 5),
    ] {
        assert_eq!(
            Layout::new(ss, 1 << 20, spc),
            Err(Error::Overflow),
            "{ss} {spc}"
        );
    }
    assert_eq!(
        Layout::new(512, u64::from(u32::MAX), 64),
        Err(Error::UseFat32)
    );
    assert_eq!(
        Layout::new(512, u64::from(u32::MAX) + 1, 64),
        Err(Error::TooLarge)
    );
}

#[test]
fn a_device_that_disagrees_with_itself_or_fails_is_an_error() {
    // A device that says one sector size, then another.
    struct Lying(Cell<u32>);
    impl BlockDev for Lying {
        fn sector_size(&self) -> usize {
            self.0.set(self.0.get() + 1);
            if self.0.get() == 1 { 512 } else { 4096 }
        }
        fn sectors(&self) -> u64 {
            32_768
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
    // A device that fails its n-th write ends the format there, by name, and
    // nothing is written or flushed after it.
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
            8_401
        }
        fn write(&mut self, lba: u64, _: &[u8]) -> Result<(), IoError> {
            assert!(lba < 8_401);
            assert!(self.writes <= self.fail, "a write after the failure");
            self.writes += 1;
            match self.writes - 1 == self.fail {
                true => Err(IoError),
                false => Ok(()),
            }
        }
        fn flush(&mut self) -> Result<(), IoError> {
            if self.writes > self.fail {
                self.flushes_after += 1;
            }
            Ok(())
        }
    }
    let total = 1536 + 31 + 1 + 2 * 17 + 32 + 1;
    for fail in (0..total).step_by(13).chain([total - 2, total - 1]) {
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
    format_and_read_back(512, 8_401, &OPTS);
}

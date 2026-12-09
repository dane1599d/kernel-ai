//! FAT12 and FAT16, read only: images built here, read by path with long and
//! short names; the type from the cluster count; the crash-safe write path
//! left alone (a FAT12 or FAT16 volume refuses every write by name).

mod legacy_img;
use espfat::{Disk, Error, FatKind, Geometry, SECTOR, Volume};
use legacy_img::*;

const BOTH: [(Kind, u32); 2] = [(Kind::Fat12, 3000), (Kind::Fat16, 9000)];
const HELLO: &[u8] = b"hello, small volume\n";

fn open(d: Mem) -> Volume<Mem> {
    let room = d.size;
    Volume::open_read_only(d, 0, room).unwrap()
}

fn read(v: &mut Volume<Mem>, path: &str) -> Result<Vec<u8>, Error> {
    v.read_file(path, 1 << 24)
}

fn tree<'a>(big: &'a [u8], scatter: &'a [u8]) -> Vec<Node<'a>> {
    vec![
        file("HELLO.TXT", Some("Hello World.txt"), HELLO),
        file("EMPTY.BIN", None, b""),
        file("BIG.BIN", None, big),
        dir(
            "DOCS",
            Some("Documentation"),
            vec![
                file(
                    "README~1.MD",
                    Some("Read Me First, Please.md"),
                    b"# read me\n",
                ),
                dir(
                    "SUB",
                    None,
                    vec![file("DEEP.TXT", Some("a deeper file.txt"), b"deep")],
                ),
            ],
        ),
        file("SCATTER.BIN", Some("scattered clusters.bin"), scatter),
    ]
}

fn check_tree(mut v: Volume<Mem>, big: &[u8], scatter: &[u8]) {
    // Long names and short names, with and without regard to case.
    assert_eq!(read(&mut v, "Hello World.txt").unwrap(), HELLO);
    assert_eq!(read(&mut v, "/hello world.TXT").unwrap(), HELLO);
    assert_eq!(read(&mut v, "hello.txt").unwrap(), HELLO);
    assert_eq!(read(&mut v, "HELLO.TXT").unwrap(), HELLO);
    assert_eq!(read(&mut v, "EMPTY.BIN").unwrap(), b"");
    assert_eq!(read(&mut v, "big.bin").unwrap(), big);
    assert_eq!(read(&mut v, "scattered Clusters.bin").unwrap(), scatter);
    assert_eq!(
        read(&mut v, "documentation/Read Me First, Please.md").unwrap(),
        b"# read me\n"
    );
    assert_eq!(read(&mut v, "DOCS/README~1.MD").unwrap(), b"# read me\n");
    assert_eq!(
        read(&mut v, "Documentation/sub/A Deeper File.TXT").unwrap(),
        b"deep"
    );
    // Names that are not there, a directory read as a file, a file as a directory.
    assert_eq!(read(&mut v, "nope.txt"), Err(Error::NotFound));
    assert_eq!(read(&mut v, "docs/nope"), Err(Error::NotFound));
    assert_eq!(read(&mut v, "docs"), Err(Error::IsDir));
    assert_eq!(read(&mut v, "hello.txt/x"), Err(Error::NotDir));
    assert_eq!(read(&mut v, ""), Err(Error::BadPath));
    assert_eq!(read(&mut v, "docs/../hello.txt"), Err(Error::BadPath));
    // The limit.
    assert_eq!(v.read_file("big.bin", big.len() - 1), Err(Error::TooLarge));
}

#[test]
fn fat12_by_path_with_long_names() {
    // BIG.BIN crosses clusters 341 and 682, whose 12-bit entries straddle a
    // sector of the FAT (bytes 511/512 and 1023/1024), one odd and one even.
    let big = pattern(700 * 512 + 100, 3);
    let scatter = pattern(5 * 512 - 7, 9);
    let mut img = Img::new(Kind::Fat12, 1, 2400, 64);
    let nodes = tree(&big, &scatter);
    // SCATTER.BIN's clusters are taken out of order, after everything else.
    let rest: Vec<Node> = nodes
        .into_iter()
        .filter(|n| n.short != "SCATTER.BIN")
        .collect();
    img.fill_with_scatter(&rest, "scattered clusters.bin", &scatter);
    assert_eq!(img.clusters(), 2400 - img.data_start());
    let d = img.disk;
    let v = open(d.clone());
    assert_eq!(v.geometry().kind, FatKind::Fat12);
    assert!(v.geometry().clusters < 4085);
    check_tree(v, &big, &scatter);
}

#[test]
fn fat16_by_path_with_long_names() {
    let big = pattern(700 * 512 + 100, 4);
    let scatter = pattern(5 * 512 - 7, 1);
    let mut img = Img::new(Kind::Fat16, 1, 9000, 512);
    let nodes = tree(&big, &scatter);
    let rest: Vec<Node> = nodes
        .into_iter()
        .filter(|n| n.short != "SCATTER.BIN")
        .collect();
    img.fill_with_scatter(&rest, "scattered clusters.bin", &scatter);
    let v = open(img.disk.clone());
    assert_eq!(v.geometry().kind, FatKind::Fat16);
    assert!(v.geometry().clusters >= 4085);
    check_tree(v, &big, &scatter);
}

#[test]
fn clusters_of_many_sectors_and_a_second_fat() {
    // 4-sector clusters on FAT16, and a FAT12 read through the second copy.
    let big = pattern(300_000, 8);
    let d = build(
        Kind::Fat16,
        4,
        40_000,
        512,
        &[file("A.BIN", Some("a long one.bin"), &big)],
    );
    let mut v = open(d);
    assert_eq!(v.geometry().sectors_per_cluster, 4);
    assert_eq!(read(&mut v, "a long one.bin").unwrap(), big);
    let d = build(
        Kind::Fat12,
        2,
        6000,
        224,
        &[file("A.BIN", None, &big[..9000])],
    );
    let mut v = open(d);
    v.read_through(1).unwrap();
    assert_eq!(read(&mut v, "a.bin").unwrap(), &big[..9000]);
    assert!(v.read_through(2).is_err());
}

#[test]
fn a_root_that_is_not_a_whole_number_of_sectors() {
    // 20 entries: two sectors of the root hold them; slots past the 20th are
    // not entries even if they look like one. Slots 1 to 18 are deleted ones
    // (so a scan that stops early never reaches slot 19), slot 19, the last
    // entry, is live, and slot 20 is a ghost that must not be read.
    let mut img = Img::new(Kind::Fat12, 1, 2000, 20);
    img.fill(&[file("ONE.TXT", None, b"1"), file("LAST.TXT", None, b"last")]);
    let base = img.root_at();
    let at = |slot: u64| base + slot * 32;
    let mut last = [0u8; 32];
    let live = img.disk.get(at(1) / 512);
    let off = (at(1) % 512) as usize;
    last.copy_from_slice(&live[off..off + 32]);
    for slot in 1..19 {
        img.disk.patch(at(slot), &[0xE5; 32]);
    }
    img.disk.patch(at(19), &last);
    let ghost = entry(*b"GHOST   TXT", 0x20, 0, 0);
    img.disk.patch(at(20), &ghost);
    let mut v = open(img.disk);
    assert_eq!(read(&mut v, "one.txt").unwrap(), b"1");
    assert_eq!(read(&mut v, "last.txt").unwrap(), b"last");
    assert_eq!(read(&mut v, "ghost.txt"), Err(Error::NotFound));
}

#[test]
fn the_high_cluster_bytes_are_fat32s_alone() {
    // On FAT12 and FAT16 bytes 20 and 21 of an entry are an extended-attribute
    // handle, never part of the first cluster: a file, an empty file and a
    // subdirectory with them set read as if they were not.
    let data = pattern(1500, 2);
    for (kind, sectors) in BOTH {
        let mut img = Img::new(kind, 1, sectors, 64);
        img.fill(&[
            file("A.BIN", None, &data),
            file("EMPTY.BIN", None, b""),
            dir("SUB", None, vec![file("IN.BIN", None, b"inner")]),
        ]);
        let root = img.root_at();
        let sub_first = {
            let e = img.disk.get(root / 512);
            u32::from(u16::from_le_bytes([e[2 * 32 + 26], e[2 * 32 + 27]]))
        };
        for slot in 0..3u64 {
            img.disk.patch(root + slot * 32 + 20, &[0xEF, 0xBE]);
        }
        // The file inside the subdirectory: its third entry (after . and ..).
        let inner = img.cluster_at(sub_first) + 2 * 32 + 20;
        img.disk.patch(inner, &[0xAD, 0xDE]);
        let mut v = open(img.disk);
        assert_eq!(read(&mut v, "a.bin").unwrap(), data, "{kind:?}");
        assert_eq!(read(&mut v, "empty.bin").unwrap(), b"", "{kind:?}");
        assert_eq!(read(&mut v, "sub/in.bin").unwrap(), b"inner", "{kind:?}");
    }
    // FAT32 still takes them as the high half.
    let d = image(&[Fat32Node::File("A.TXT", b"abc".to_vec())]);
    let mut d = d;
    d.patch(cluster_of_root_entry(), &[1, 0]);
    let room = d.size;
    let mut v = Volume::open_read_only(d, 0, room).unwrap();
    assert!(matches!(v.read_file("a.txt", 10), Err(Error::Corrupt(_))));
}

/// The byte offset of bytes 20 and 21 of the first root entry of `image`'s
/// FAT32 volume (its root is cluster 2, one sector per cluster).
fn cluster_of_root_entry() -> u64 {
    let data = 32 + 2 * espfat_fat_sectors();
    (u64::from(data) * 512) + 20
}

fn espfat_fat_sectors() -> u32 {
    (70_000u32 - 32).div_ceil(129)
}

#[test]
fn the_type_comes_from_the_cluster_count_and_nothing_else() {
    // spc 1, 1 reserved, 1 FAT, 16 root entries (1 sector): the data starts at
    // 2 + fat_sectors. Counts at and around 4085 and 65525.
    let boot = |clusters: u32, fat_sectors: u16, label: &[u8; 8]| {
        let sectors = 2 + u32::from(fat_sectors) + clusters;
        let mut b = [0u8; SECTOR];
        b[11..13].copy_from_slice(&512u16.to_le_bytes());
        b[13] = 1;
        b[14..16].copy_from_slice(&1u16.to_le_bytes());
        b[16] = 1;
        b[17..19].copy_from_slice(&16u16.to_le_bytes());
        if sectors < 0x10000 {
            b[19..21].copy_from_slice(&(sectors as u16).to_le_bytes());
        } else {
            b[32..36].copy_from_slice(&sectors.to_le_bytes());
        }
        b[22..24].copy_from_slice(&fat_sectors.to_le_bytes());
        b[54..62].copy_from_slice(label);
        b[510] = 0x55;
        b[511] = 0xAA;
        (b, u64::from(sectors))
    };
    let parse = |clusters, fat, label| {
        let (b, room) = boot(clusters, fat, label);
        Geometry::parse_any(&b, 0, room)
    };
    // The label is not read: FAT12's count with a FAT16 label is FAT12.
    let g = parse(4084, 12, b"FAT16   ").unwrap();
    assert_eq!((g.kind, g.clusters), (FatKind::Fat12, 4084));
    let g = parse(4085, 16, b"FAT12   ").unwrap();
    assert_eq!((g.kind, g.clusters), (FatKind::Fat16, 4085));
    let g = parse(65_524, 256, b"FAT32   ").unwrap();
    assert_eq!((g.kind, g.clusters), (FatKind::Fat16, 65_524));
    assert_eq!(FatKind::from_clusters(0), FatKind::Fat12);
    assert_eq!(FatKind::from_clusters(4084), FatKind::Fat12);
    assert_eq!(FatKind::from_clusters(4085), FatKind::Fat16);
    assert_eq!(FatKind::from_clusters(65_524), FatKind::Fat16);
    assert_eq!(FatKind::from_clusters(65_525), FatKind::Fat32);
    // 65525 clusters with FAT16's fields contradicts itself: refused by name.
    assert!(matches!(
        parse(65_525, 256, b"FAT16   "),
        Err(Error::NotFat32(_))
    ));
    // And a FAT too small for the clusters it must hold, by type: 4084
    // clusters of FAT12 need 6126 bytes (12 sectors), FAT16's 4085 need 8174.
    assert!(parse(4084, 11, b"FAT12   ").is_err());
    assert!(parse(4084, 12, b"FAT12   ").is_ok());
    assert!(parse(4085, 15, b"FAT16   ").is_err());
    assert!(parse(4085, 16, b"FAT16   ").is_ok());
    // Open as the FAT32-only mount: the same boot sector is refused by name.
    let (b, room) = boot(2000, 6, b"FAT12   ");
    let mut d = Mem {
        size: room,
        ..Mem::default()
    };
    d.set(0, b);
    assert!(matches!(
        Volume::open(d.clone(), 0, room),
        Err(Error::NotFat32(_))
    ));
    assert!(Volume::open_read_only(d, 0, room).is_ok());
}

#[test]
fn fat32_still_mounts_both_ways_and_writes_only_when_opened_to() {
    let d = image(&[Fat32Node::File("A.TXT", b"abc".to_vec())]);
    let room = d.size;
    let mut v = Volume::open_read_only(d.clone(), 0, room).unwrap();
    assert_eq!(v.geometry().kind, FatKind::Fat32);
    assert_eq!(v.read_file("a.txt", 100).unwrap(), b"abc");
    // Read-only means it, FAT32 too.
    assert_eq!(v.replace("a.txt", b"xyz"), Err(Error::ReadOnly));
    assert_eq!(v.reclaim(), Err(Error::ReadOnly));
    assert!(v.check().is_ok());
    // The ordinary mount replaces as before.
    let mut v = Volume::open(d, 0, room).unwrap();
    v.replace("a.txt", b"xyz").unwrap();
    assert_eq!(v.read_file("a.txt", 100).unwrap(), b"xyz");
}

/// A disk that counts writes and flushes.
struct Watch(Mem, usize);

impl Disk for Watch {
    fn read(&mut self, lba: u64, out: &mut [u8; SECTOR]) -> Result<(), espfat::IoError> {
        self.0.read(lba, out)
    }
    fn write(&mut self, lba: u64, d: &[u8; SECTOR]) -> Result<(), espfat::IoError> {
        self.1 += 1;
        self.0.write(lba, d)
    }
    fn flush(&mut self) -> Result<(), espfat::IoError> {
        self.1 += 1;
        self.0.flush()
    }
}

#[test]
fn a_fat12_or_fat16_volume_refuses_every_write_by_name() {
    for (kind, sectors) in [(Kind::Fat12, 3000), (Kind::Fat16, 9000)] {
        let d = build(
            kind,
            1,
            sectors,
            512,
            &[file("A.TXT", Some("a long name.txt"), b"abc")],
        );
        let before = d.clone();
        let room = d.size;
        let mut v = Volume::open_read_only(Watch(d, 0), 0, room).unwrap();
        assert_eq!(v.replace("a.txt", b"new"), Err(Error::ReadOnly), "{kind:?}");
        assert_eq!(v.replace("a long name.txt", b""), Err(Error::ReadOnly));
        assert_eq!(v.replace("missing", b"x"), Err(Error::ReadOnly));
        assert_eq!(v.reclaim(), Err(Error::ReadOnly));
        assert_eq!(v.check().err(), Some(Error::ReadOnly));
        assert_eq!(v.read_file("a.txt", 10).unwrap(), b"abc");
        let Watch(after, writes) = v.into_disk();
        assert_eq!(writes, 0, "{kind:?}: a refused write wrote or flushed");
        assert!(
            after
                .sectors
                .iter()
                .all(|(k, s)| *before.sectors.get(k).unwrap() == *s)
        );
    }
}

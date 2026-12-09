//! Archives in each format, built in the test, listed, planned and extracted.

mod kit;

use kaitar::{Archive, Kind, Limits, Step};
use kit::*;

#[test]
fn ustar_files_and_folders() {
    let bytes = tar(&[
        folder("docs/"),
        file("docs/a.txt", b"alpha"),
        file("b.txt", b""),
        file("c/d/e.bin", &[7; 1000]),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    let list: Vec<_> = archive
        .entries()
        .iter()
        .map(|e| (e.path.as_str(), e.kind, e.size))
        .collect();
    assert_eq!(
        list,
        [
            ("docs", Kind::Folder, 0),
            ("docs/a.txt", Kind::File, 5),
            ("b.txt", Kind::File, 0),
            ("c/d/e.bin", Kind::File, 1000)
        ]
    );
    assert_eq!(archive.entries()[1].mtime, 0o14540000000);
    assert_eq!(
        archive.plan(),
        [
            Step::Folder("docs".into()),
            Step::File("docs/a.txt".into(), 5),
            Step::File("b.txt".into(), 0),
            Step::Folder("c".into()),
            Step::Folder("c/d".into()),
            Step::File("c/d/e.bin".into(), 1000),
        ]
    );
    let tree = open(&bytes).unwrap();
    assert_eq!(tree.files["docs/a.txt"], b"alpha");
    assert_eq!(tree.files["c/d/e.bin"], vec![7; 1000]);
    assert!(tree.folders.contains("c/d"));
}

#[test]
fn ustar_prefix_is_the_front_of_the_name() {
    let mut h = header(b"name.txt", b'0', 2, false);
    set(&mut h, 345, b"some/long/prefix");
    let tree = open(&tar(&[with_data(h, b"hi")])).unwrap();
    assert_eq!(tree.files["some/long/prefix/name.txt"], b"hi");
    // GNU's prefix field holds other things, and is not a name.
    let mut h = header(b"name.txt", b'0', 2, true);
    set(&mut h, 345, b"ignored");
    let tree = open(&tar(&[with_data(h, b"hi")])).unwrap();
    assert_eq!(tree.files["name.txt"], b"hi");
}

#[test]
fn pax_path_size_and_mtime() {
    let long = format!("{}/file.txt", "d".repeat(150));
    let bytes = tar(&[
        pax(
            b'x',
            &[
                ("path", &long),
                ("mtime", "1700000000.123456789"),
                ("size", "3"),
                ("comment", "x"),
            ],
        ),
        file("short", b"abc"),
        pax(b'x', &[("mtime", "-5")]),
        file("old.txt", b""),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert_eq!(archive.entries()[0].path, long);
    assert_eq!(archive.entries()[0].mtime, 1_700_000_000);
    assert_eq!(archive.entries()[1].mtime, -5);
    assert_eq!(open(&bytes).unwrap().files[&long], b"abc");
}

#[test]
fn pax_global_headers_without_a_name_or_size_are_taken() {
    let bytes = tar(&[pax(b'g', &[("comment", "made by git")]), file("a", b"1")]);
    assert_eq!(open(&bytes).unwrap().files["a"], b"1");
}

#[test]
fn gnu_long_names() {
    let long = format!("{}/{}", "x".repeat(120), "y".repeat(200));
    let bytes = tar(&[
        gnu_long(b'L', &long),
        gnu_file("trunc", b"data"),
        gnu_file("plain", b"p"),
    ]);
    let tree = open(&bytes).unwrap();
    assert_eq!(tree.files[&long], b"data");
    assert_eq!(tree.files["plain"], b"p");
}

#[test]
fn gzip_in_every_header_form() {
    let inner = tar(&[folder("d/"), file("d/f", &[1; 3000]), file("g", b"gee")]);
    for flags in [0, 0x08, 0x10, 0x04, 0x02, 0x1E] {
        let tree =
            open(&gzip_with(&inner, flags)).unwrap_or_else(|e| panic!("flags {flags:#x}: {e}"));
        assert_eq!(tree.files["d/f"], vec![1; 3000]);
        assert_eq!(tree.files["g"], b"gee");
    }
}

#[test]
fn a_large_gzip_file_streams() {
    let data: Vec<u8> = (0..3_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let tree = open(&gzip(&tar(&[file("big", &data)]))).unwrap();
    assert_eq!(tree.files["big"], data);
}

#[test]
fn padding_after_the_end_and_one_end_block_are_read() {
    let mut bytes = tar(&[file("a", b"1")]);
    bytes.resize(10240, 0);
    assert!(open(&bytes).is_ok());
    assert!(open(&gzip(&bytes)).is_ok());
    let mut one = [file("a", b"1")].concat();
    one.extend_from_slice(&[0; BLOCK]);
    assert!(open(&one).is_ok());
}

#[test]
fn the_same_folder_twice_is_one_folder() {
    let bytes = tar(&[folder("d/"), file("d/a", b""), folder("d")]);
    assert_eq!(
        Archive::open(&bytes, Limits::default())
            .unwrap()
            .entries()
            .len(),
        3
    );
}

#[test]
fn checksums_summed_as_signed_bytes_are_taken() {
    let mut h = header("caf\u{e9}".as_bytes(), b'0', 0, false);
    h[148..156].fill(b' ');
    let signed: i32 = h.iter().map(|&b| i32::from(b as i8)).sum();
    put(&mut h, 148, format!("{signed:06o}\0 ").as_bytes());
    assert!(open(&tar(&[h.to_vec()])).is_ok());
}

#[test]
fn dot_slash_names_and_the_root_entry_are_taken() {
    // `tar -C dir -czf x.tgz .`, as GNU tar, bsdtar and Python write it.
    let bytes = tar(&[
        folder("./"),
        folder("./sub/"),
        file("./sub/a.txt", b"a"),
        file("././b.txt", b"b"),
        gnu_long(b'L', "./c.txt"),
        gnu_file("x", b"c"),
        pax(b'x', &[("path", "./d.txt")]),
        file("y", b"d"),
        of_kind(".", b'5'),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    let paths: Vec<_> = archive.entries().iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["sub", "sub/a.txt", "b.txt", "c.txt", "d.txt"]);
    let tree = open(&gzip(&bytes)).unwrap();
    assert_eq!(tree.files["sub/a.txt"], b"a");
    // A file named `.` is not a root.
    assert!(matches!(
        Archive::open(&tar(&[file(".", b"x")]), Limits::default()),
        Err(kaitar::Error::Name { .. })
    ));
}

#[test]
fn old_magics_volume_labels_and_solaris_pax_are_read() {
    // ustar with Ant's `0\0` version, and GNU's magic with another version.
    let mut ant = header(b"ant.txt", b'0', 1, false);
    set(&mut ant, 263, b"0\0");
    let mut gnu = header(b"gnu.txt", b'0', 1, true);
    set(&mut gnu, 263, b"00");
    let bytes = tar(&[
        with_data(header(b"VOLUME 1", b'V', 0, true), b""),
        with_data(ant, b"a"),
        with_data(gnu, b"g"),
        pax(b'X', &[("path", "solaris.txt")]),
        file("s", b"s"),
    ]);
    let tree = open(&bytes).unwrap();
    assert_eq!(
        tree.files.keys().collect::<Vec<_>>(),
        ["ant.txt", "gnu.txt", "solaris.txt"]
    );
}

#[test]
fn a_global_mtime_applies_and_negative_fractions_round_down() {
    let bytes = tar(&[
        pax(b'g', &[("mtime", "1000")]),
        file("a", b""),
        pax(b'x', &[("mtime", "-1.5")]),
        file("b", b""),
        pax(b'x', &[("mtime", "-2.0")]),
        file("c", b""),
        pax(b'x', &[("mtime", "7.9")]),
        file("d", b""),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    let times: Vec<_> = archive.entries().iter().map(|e| e.mtime).collect();
    assert_eq!(times, [1000, -2, -2, 7]);
}

#[test]
fn implied_folders_count_against_the_entries() {
    let limits = Limits {
        max_entries: 9,
        ..Limits::default()
    };
    // 3 files and 6 implied folders (a, a/b, a/b/c, a/b/d, e, e/g): 9.
    let ok = tar(&[
        file("a/b/c/f1", b""),
        file("a/b/d/f2", b""),
        file("e/g/f3", b""),
    ]);
    assert_eq!(Archive::open(&ok, limits).unwrap().plan().len(), 9);
    let over = tar(&[
        file("a/b/c/f1", b""),
        file("a/b/d/f2", b""),
        file("e/g/h/f3", b""),
    ]);
    assert!(matches!(
        Archive::open(&over, limits),
        Err(kaitar::Error::TooManyEntries { count: 10, max: 9 })
    ));
}

//! 8.3 names, numeric tails and long-name entries: hand-derived names,
//! hostile ones, and what making them costs, counted per thread.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use espfat::shortname::{
    CASE_BASE, CASE_EXT, MAX_TAIL, NameError, basis, clean, fits_short, long_entries, pick, plan,
    with_tail,
};

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text(b: &[u8; 11]) -> String {
    let base = String::from_utf8_lossy(&b[..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&b[8..]).trim_end().to_string();
    match ext.is_empty() {
        true => base,
        false => format!("{base}.{ext}"),
    }
}

fn made(name: &str, used: &[&str]) -> Result<(String, u8, usize), NameError> {
    let used: Vec<String> = used.iter().map(|s| s.to_string()).collect();
    plan(&u(name), |n| used.contains(&text(n))).map(|p| (text(&p.short), p.case, p.entries.len()))
}

#[test]
fn the_basis_is_the_specifications() {
    for (name, want, lossy) in [
        ("Hello World.txt", "HELLOWOR.TXT", true),
        ("This is a long name.txt", "THISISAL.TXT", true),
        ("Program Files", "PROGRAMF", true),
        ("verylongfilename.extension", "VERYLONG.EXT", true),
        ("my file.txt", "MYFILE.TXT", true),
        (".gitignore", "GITIGNOR", true),
        ("..a", "A", true),
        ("a.b.c.txt", "ABC.TXT", true),
        ("a..b", "A.B", true),
        ("a+b,c;d=e[f].txt", "A_B_C_D_.TXT", true),
        ("日本語.txt", "___.TXT", true),
        ("😀x.txt", "_X.TXT", true),
        ("abc.d e", "ABC.DE", true),
        ("abcdefgh.ijkl", "ABCDEFGH.IJK", true),
        ("123456789.123", "12345678.123", true),
        ("Readme.txt", "README.TXT", false),
        ("README.TXT", "README.TXT", false),
        ("a!#$%&'()-@^_`{}~.b", "A!#$%&'(.B", true),
        ("a!#$%&'.b", "A!#$%&'.B", false),
        ("noext", "NOEXT", false),
        ("a\u{7F}b", "A_B", true),
    ] {
        let units = u(name);
        let b = basis(clean(&units).unwrap());
        assert_eq!((text(&b.name).as_str(), b.lossy), (want, lossy), "{name:?}");
    }
}

#[test]
fn names_that_are_their_own_8_3_form_need_no_entries() {
    for (name, short, case) in [
        ("README.TXT", "README.TXT", 0),
        ("readme.txt", "README.TXT", CASE_BASE | CASE_EXT),
        ("README.txt", "README.TXT", CASE_EXT),
        ("readme.TXT", "README.TXT", CASE_BASE),
        ("noext", "NOEXT", CASE_BASE),
        ("NOEXT", "NOEXT", 0),
        ("12345678.123", "12345678.123", 0),
        ("123.456", "123.456", 0),
        ("a.b", "A.B", CASE_BASE | CASE_EXT),
        ("~tilde", "~TILDE", CASE_BASE),
        ("a!#.b", "A!#.B", CASE_BASE | CASE_EXT),
        // Trailing dots and spaces and leading spaces are not part of it.
        ("a. .", "A", CASE_BASE),
        ("  lead.txt", "LEAD.TXT", CASE_BASE | CASE_EXT),
    ] {
        let (got, c, entries) = made(name, &[]).unwrap();
        assert_eq!((got.as_str(), c, entries), (short, case, 0), "{name:?}");
    }
    // Everything else wants entries.
    for name in [
        "Readme.txt",
        "MiXed.TXT",
        "README.Txt",
        "a.b.c",
        ".gitignore",
        "123456789",
        "abc.defg",
        "a b.txt",
        "a+b",
        "日本.txt",
        "a..b",
    ] {
        let units = u(name);
        assert_eq!(fits_short(clean(&units).unwrap()), None, "{name:?}");
        assert!(made(name, &[]).unwrap().2 >= 1, "{name:?}");
    }
}

#[test]
fn a_name_that_is_not_lossy_takes_its_basis_and_a_lossy_one_a_tail() {
    // Mixed case, not lossy: the capitals, entries, no tail.
    assert_eq!(made("Readme.txt", &[]), Ok(("README.TXT".into(), 0, 1)));
    // Taken: a tail.
    assert_eq!(
        made("Readme.txt", &["README.TXT"]),
        Ok(("README~1.TXT".into(), 0, 1))
    );
    // Lossy: a tail even when the basis is free.
    assert_eq!(
        made("This is a long name.txt", &[]),
        Ok(("THISIS~1.TXT".into(), 0, 2))
    );
    assert_eq!(made("my file.txt", &[]), Ok(("MYFILE~1.TXT".into(), 0, 1)));
    assert_eq!(made(".gitignore", &[]), Ok(("GITIGN~1".into(), 0, 1)));
    assert_eq!(
        made("verylongfilename.extension", &[]),
        Ok(("VERYLO~1.EXT".into(), 0, 2))
    );
    assert_eq!(made("日本語.txt", &[]), Ok(("___~1.TXT".into(), 0, 1)));
    // The first tail free.
    assert_eq!(
        made(
            "This is a long name.txt",
            &["THISIS~1.TXT", "THISIS~2.TXT", "THISIS~4.TXT"]
        ),
        Ok(("THISIS~3.TXT".into(), 0, 2))
    );
    // A name that is its own 8.3 form, taken: no tail may take its place.
    assert_eq!(made("readme.txt", &["README.TXT"]), Err(NameError::InUse));
    assert_eq!(made("README.TXT", &["README.TXT"]), Err(NameError::InUse));
}

#[test]
fn tails_cut_the_base_to_leave_room() {
    let b = *b"ABCDEFGHTXT";
    for (n, want) in [
        (1, "ABCDEF~1.TXT"),
        (9, "ABCDEF~9.TXT"),
        (10, "ABCDE~10.TXT"),
        (99, "ABCDE~99.TXT"),
        (100, "ABCD~100.TXT"),
        (12_345, "AB~12345.TXT"),
        (100_000, "A~100000.TXT"),
        (999_999, "A~999999.TXT"),
    ] {
        let got = with_tail(&b, n);
        assert_eq!(text(&got), want, "{n}");
        assert_eq!(got.len(), 11);
    }
    // A short base keeps all of itself.
    assert_eq!(&with_tail(b"AB         ", 7)[..8], b"AB~7    ");
    assert_eq!(&with_tail(b"A          ", 999_999)[..8], b"A~999999");
    assert_eq!(&with_tail(b"ABCDEFGH   ", 1)[..8], b"ABCDEF~1");
    // The numbers are 1 to 999999, whatever is asked.
    assert_eq!(with_tail(&b, 0), with_tail(&b, 1));
    assert_eq!(with_tail(&b, u32::MAX), with_tail(&b, MAX_TAIL));
}

#[test]
fn all_999999_tails_taken() {
    let mut calls = 0u32;
    let r = pick(b"ABCDEFGHTXT", |_| {
        calls += 1;
        true
    });
    assert_eq!(r, Err(NameError::NoTail));
    assert_eq!(calls, 999_999);
    // The last one free.
    let r = pick(b"ABCDEFGHTXT", |n| n != &with_tail(b"ABCDEFGHTXT", 999_999));
    assert_eq!(text(&r.unwrap()), "A~999999.TXT");
    // Through plan: the basis asked once, then every tail.
    let mut calls = 0u32;
    let r = plan(&u("Readme.txt"), |_| {
        calls += 1;
        true
    });
    assert_eq!(r, Err(NameError::NoTail));
    assert_eq!(calls, 1_000_000);
    let mut calls = 0u32;
    let r = plan(&u("my file.txt"), |_| {
        calls += 1;
        true
    });
    assert_eq!(r, Err(NameError::NoTail));
    assert_eq!(calls, 999_999);
    // Taken one at a time as they are made, names are all different.
    let mut taken: Vec<[u8; 11]> = Vec::new();
    for _ in 0..30 {
        let p = plan(&u("same long name.txt"), |n| taken.contains(n)).unwrap();
        assert!(!taken.contains(&p.short));
        taken.push(p.short);
    }
    assert_eq!(text(taken.last().unwrap()), "SAMEL~30.TXT");
}

#[test]
fn entries_are_laid_as_the_format_says() {
    // "ab": one part, ordinal 1 marked last, a 0 after the units, 0xFFFF after.
    let short = *b"AB         ";
    let sum = {
        let mut s = 0u8;
        for &b in &short {
            s = s.rotate_right(1).wrapping_add(b);
        }
        s
    };
    let e = long_entries(&u("ab"), &short);
    assert_eq!(e.len(), 1);
    let mut want = [0xFFu8; 32];
    want[0] = 0x41;
    want[1..5].copy_from_slice(&[b'a', 0, b'b', 0]);
    want[5..7].copy_from_slice(&[0, 0]);
    want[11] = 0x0F;
    want[12] = 0;
    want[13] = sum;
    want[26..28].copy_from_slice(&[0, 0]);
    assert_eq!(e[0], want);
    // 13 units fill one part and have no terminator; 14 take a second.
    let e = long_entries(&u("abcdefghijklm"), &short);
    assert_eq!(e.len(), 1);
    assert_eq!(&e[0][28..32], &[b'l', 0, b'm', 0]);
    let e = long_entries(&u("abcdefghijklmn"), &short);
    assert_eq!(e.len(), 2);
    assert_eq!(e[0][0], 0x42);
    assert_eq!(e[1][0], 0x01);
    assert_eq!(&e[0][1..5], &[b'n', 0, 0, 0]);
    assert_eq!(&e[0][5..11], &[0xFF; 6]);
    assert_eq!(&e[1][28..32], &[b'l', 0, b'm', 0]);
    assert!(
        e.iter()
            .all(|x| x[11] == 0x0F && x[13] == sum && x[26..28] == [0, 0])
    );
    // A character past the BMP is its two units.
    let e = long_entries(&u("😀"), &short);
    assert_eq!(&e[0][1..5], &[0x3D, 0xD8, 0x00, 0xDE]);
    // 255 units: 20 parts, the last holding 8, marked.
    let name = "a".repeat(255);
    let e = long_entries(&u(&name), &short);
    assert_eq!(e.len(), 20);
    assert_eq!(e[0][0], 0x40 | 20);
    assert_eq!(e[19][0], 1);
    // 255 = 19 * 13 + 8: 8 units, a 0, then padding.
    assert_eq!(&e[0][1..3], &[b'a', 0]);
    assert_eq!(&e[0][18..20], &[b'a', 0], "unit 7 of the last part");
    assert_eq!(&e[0][20..22], &[0, 0], "unit 8 of the last part is the 0");
    assert_eq!(&e[0][22..26], &[0xFF; 4]);
}

#[test]
fn names_that_are_refused() {
    let long = "a".repeat(256);
    assert_eq!(clean(&u(&long)), Err(NameError::TooLong));
    assert_eq!(made(&long, &[]), Err(NameError::TooLong));
    assert!(clean(&u(&"a".repeat(255))).is_ok());
    // Trailing dots and spaces are dropped before the count.
    assert_eq!(
        clean(&u(&format!("{}. .", "a".repeat(255)))).unwrap().len(),
        255
    );
    assert_eq!(
        clean(&u(&format!(" {}", "a".repeat(255)))).unwrap().len(),
        255
    );
    // A million units are refused without being read through.
    assert_eq!(clean(&vec![0x61; 1 << 20]), Err(NameError::TooLong));
    for s in [
        "",
        " ",
        "   ",
        ".",
        "..",
        "...",
        ". . .",
        " . ",
        "\u{20}.\u{20}.",
    ] {
        assert_eq!(clean(&u(s)), Err(NameError::Empty), "{s:?}");
    }
    for bad in [
        vec![0xD800],
        vec![0xDBFF],
        vec![0xDC00],
        vec![0xDFFF],
        vec![0x61, 0xD800, 0x62],
        vec![0x61, 0xDC00],
        vec![0xDC00, 0xD800],
        vec![0xD800, 0xD800, 0xDC00],
        vec![0x61, 0xD83D],
    ] {
        assert_eq!(clean(&bad), Err(NameError::LoneSurrogate), "{bad:x?}");
    }
    assert!(clean(&[0xD83D, 0xDE00]).is_ok());
    assert!(clean(&[0xD800, 0xDC00]).is_ok());
    for c in "*?<>|\"/\\:".chars() {
        for s in [
            format!("{c}"),
            format!("a{c}"),
            format!("{c}a"),
            format!("a{c}b.txt"),
        ] {
            assert_eq!(clean(&u(&s)), Err(NameError::Illegal(c as u16)), "{s:?}");
        }
    }
    for c in (0u16..0x20).chain([0x20]).filter(|&c| c != 0x20) {
        for v in [vec![0x61, c, 0x62], vec![c, 0x61], vec![0x61, c]] {
            assert_eq!(clean(&v), Err(NameError::Illegal(c)), "{v:x?}");
        }
    }
    // Not refused: other punctuation, DEL, and non-ASCII.
    for s in ["a+b", "a,b", "a;b", "a=b", "a[b]", "a\u{7F}", "é", "a b"] {
        assert!(clean(&u(s)).is_ok(), "{s:?}");
    }
    // The first bad one is named when there are several.
    assert_eq!(clean(&u("a*b?")), Err(NameError::Illegal(b'*' as u16)));
}

#[test]
fn a_name_of_only_dots_and_spaces_never_reaches_the_basis() {
    for s in [".", "..", " .", ". ", "....", "  "] {
        assert_eq!(made(s, &[]), Err(NameError::Empty), "{s:?}");
    }
}

#[test]
fn what_it_costs() {
    let name = u(&"a".repeat(255));
    // Nothing but the entries and the basis allocates; the tails, the checks
    // and the picking do not.
    let (r, peak) = hostile::peak_alloc(|| clean(&name).map(|n| n.len()));
    assert_eq!((r, peak), (Ok(255), 0));
    let (_, peak) = hostile::peak_alloc(|| fits_short(&name));
    assert_eq!(peak, 0);
    let (_, peak) = hostile::peak_alloc(|| pick(b"ABCDEFGHTXT", |_| true));
    assert_eq!(peak, 0);
    let (_, peak) = hostile::peak_alloc(|| with_tail(b"ABCDEFGHTXT", 123_456));
    assert_eq!(peak, 0);
    // 20 entries of 32 bytes, once.
    let (e, peak) = hostile::peak_alloc(|| long_entries(&name, b"AAAAAA~1   "));
    assert_eq!(e.len(), 20);
    assert_eq!(peak, 20 * 32);
    // The basis holds the name as characters, once: 4 bytes a unit.
    let (_, peak) = hostile::peak_alloc(|| basis(&name));
    assert_eq!(peak, 255 * 4);
    // A whole plan: both, and never more.
    let (p, peak) = hostile::peak_alloc(|| plan(&name, |_| false).unwrap());
    assert_eq!(p.entries.len(), 20);
    assert!(peak <= 20 * 32 + 255 * 4, "{peak} bytes");
    // A name that needs no entries allocates nothing at all.
    let units = u("README.TXT");
    let (p, peak) = hostile::peak_alloc(|| plan(&units, |_| false).unwrap());
    assert!(p.entries.is_empty());
    assert_eq!(peak, 0);
}

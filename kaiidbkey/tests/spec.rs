//! The spec's rules with hand-written vectors: the type order, each type's
//! value order, the written forms, "convert a value to a key" and valid key
//! paths.

mod common;
use common::*;
use kaiidbkey::{Key, KeyPath, Kind, Limits, Path, PathError, Value, View, convert};

/// Each sorts below the next, as keys and as bytes.
fn ascending(keys: &[Key]) {
    for w in keys.windows(2) {
        assert!(w[0] < w[1], "{:?} < {:?}", w[0], w[1]);
        assert!(
            w[0].encode() < w[1].encode(),
            "bytes of {:?} < {:?}",
            w[0],
            w[1]
        );
        assert_eq!(spec_cmp(&w[0], &w[1]), std::cmp::Ordering::Less);
    }
}

#[test]
fn types_sort_number_date_string_binary_array_whatever_the_values() {
    let ladder = [
        n(f64::INFINITY),
        d(-8.64e15),
        d(8.64e15),
        s(&[]),
        s(&[0xFFFF, 0xFFFF]),
        b(&[]),
        b(&[0xFF; 4]),
        a(vec![]),
        a(vec![a(vec![])]),
    ];
    ascending(&ladder);
    let kinds: Vec<Kind> = ladder.iter().map(Key::kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Number,
            Kind::Date,
            Kind::Date,
            Kind::String,
            Kind::String,
            Kind::Binary,
            Kind::Binary,
            Kind::Array,
            Kind::Array
        ]
    );
    assert!(Kind::Number < Kind::Date && Kind::Date < Kind::String && Kind::Binary < Kind::Array);
    // A number and a date of the same value are different keys.
    assert_ne!(n(5.0), d(5.0));
}

#[test]
fn numbers_and_dates_by_value_and_negative_zero_equals_zero() {
    ascending(&[
        n(f64::NEG_INFINITY),
        n(-f64::MAX),
        n(-1.0),
        n(-5e-324),
        n(0.0),
        n(5e-324),
        n(1.0),
        n(1.0 + f64::EPSILON),
        n(f64::MAX),
        n(f64::INFINITY),
    ]);
    ascending(&[d(-8.64e15), d(-1.0), d(0.0), d(1.0), d(8.64e15)]);
    assert_eq!(n(-0.0), n(0.0));
    assert_eq!(n(-0.0).view(), View::Number(0.0));
    assert!(
        n(-0.0).view() == View::Number(0.0)
            && matches!(n(-0.0).view(), View::Number(z) if z.is_sign_positive())
    );
    assert_eq!(d(-0.0), d(0.0));
}

#[test]
fn strings_by_code_unit_with_a_prefix_first() {
    ascending(&[
        t(""),
        t("A"),
        t("Z"),
        t("a"),
        t("aa"),
        t("ab"),
        t("b"),
        t("\u{7F}"),
        t("\u{E9}"),
        t("\u{4E00}"),
    ]);
    ascending(&[
        s(&[0]),
        s(&[0, 0]),
        s(&[1]),
        s(&[0x7E]),
        s(&[0x7F]),
        s(&[0x407E]),
        s(&[0x407F]),
        s(&[0xFFFF]),
    ]);
    assert_eq!(t("abc"), s(&[0x61, 0x62, 0x63]));
}

#[test]
fn binary_by_unsigned_byte_with_a_prefix_first() {
    ascending(&[
        b(&[]),
        b(&[0]),
        b(&[0, 0]),
        b(&[0, 0xFF]),
        b(&[1]),
        b(&[0x7F]),
        b(&[0x80]),
        b(&[0xFD]),
        b(&[0xFE]),
        b(&[0xFE, 0]),
        b(&[0xFF]),
    ]);
}

#[test]
fn arrays_element_by_element_then_by_length() {
    ascending(&[
        a(vec![]),
        a(vec![n(f64::NEG_INFINITY)]),
        a(vec![n(0.0)]),
        a(vec![n(0.0), n(0.0)]),
        a(vec![n(0.0), t("")]),
        a(vec![n(1.0)]),
        a(vec![d(0.0)]),
        a(vec![t("a")]),
        a(vec![b(&[])]),
        a(vec![a(vec![])]),
        a(vec![a(vec![n(1.0)]), n(2.0)]),
        a(vec![a(vec![n(1.0), n(3.0)])]),
        a(vec![a(vec![a(vec![])])]),
    ]);
    assert_eq!(a(vec![n(-0.0), t("x")]), a(vec![n(0.0), t("x")]));
}

#[test]
fn the_written_forms() {
    let z = [0u8; 7];
    let cases: Vec<(Key, Vec<u8>)> = vec![
        (n(0.0), [&[0x10, 0x80][..], &z].concat()),
        (n(1.0), [&[0x10, 0xBF, 0xF0][..], &z[1..]].concat()),
        (n(-1.0), [&[0x10, 0x40, 0x0F][..], &[0xFF; 6]].concat()),
        (d(0.0), [&[0x20, 0x80][..], &z].concat()),
        (t(""), vec![0x30, 0x00]),
        (t("A"), vec![0x30, 0x42, 0x00]),
        (s(&[0]), vec![0x30, 0x01, 0x00]),
        (s(&[0x7E]), vec![0x30, 0x7F, 0x00]),
        (s(&[0x7F]), vec![0x30, 0x80, 0x00, 0x00]),
        (s(&[0x407E]), vec![0x30, 0xBF, 0xFF, 0x00]),
        (s(&[0x407F]), vec![0x30, 0xC0, 0x00, 0x00, 0x00]),
        (s(&[0xD800]), vec![0x30, 0xC0, 0x97, 0x81, 0x00]),
        (s(&[0xFFFF]), vec![0x30, 0xC0, 0xBF, 0x80, 0x00]),
        (b(&[]), vec![0x40, 0x00]),
        (
            b(&[0, 0xFD, 0xFE, 0xFF]),
            vec![0x40, 0x01, 0xFE, 0xFF, 0x00, 0xFF, 0x01, 0x00],
        ),
        (a(vec![]), vec![0x50, 0x00]),
        (
            a(vec![t(""), a(vec![])]),
            vec![0x50, 0x30, 0x00, 0x50, 0x00, 0x00],
        ),
    ];
    for (k, want) in cases {
        assert_eq!(k.encode(), want, "{k:?}");
        assert_eq!(k.encoded_len(), want.len());
        assert!(identical(&dec(&want).unwrap(), &k));
    }
}

#[test]
fn convert_a_value_to_a_key() {
    let mut h = TestHeap::default();
    let inner = h.add(vec![
        El::Str(vec![0x68, 0x69]),
        El::Bin(Some(vec![0, 0xFF])),
    ]);
    let empty = h.add(vec![]);
    let outer = h.add(vec![
        El::Num(-0.0),
        El::Date(1e12),
        El::Arr(inner),
        El::Arr(empty),
    ]);
    let k = convert(&h, Value::Array(outer), &Limits::default()).unwrap();
    let want = a(vec![
        n(0.0),
        d(1e12),
        a(vec![t("hi"), b(&[0, 0xFF])]),
        a(vec![]),
    ]);
    assert!(identical(&k, &want), "{k:?}");
    assert_eq!(k.depth(), 2);
    for (v, want) in [
        (Value::Number(2.5), n(2.5)),
        (Value::Date(-1.0), d(-1.0)),
        (Value::String(&[0xD800]), s(&[0xD800])),
        (Value::Binary(Some(&[])), b(&[])),
    ] {
        assert!(identical(
            &convert(&h, v, &Limits::default()).unwrap(),
            &want
        ));
    }
}

#[test]
fn views_kinds_and_depths() {
    let k = a(vec![n(1.0), a(vec![a(vec![])]), t("x")]);
    assert_eq!(k.depth(), 3);
    assert_eq!((n(1.0).depth(), a(vec![]).depth()), (0, 1));
    let View::Array(items) = k.view() else {
        panic!()
    };
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].view(), View::Number(1.0));
    assert_eq!(items[2].view(), View::String(&[0x78]));
    assert_eq!(b(&[7]).view(), View::Binary(&[7]));
    assert_eq!(d(3.0).view(), View::Date(3.0));
}

fn ids(p: &str) -> Vec<String> {
    Path::parse(p)
        .unwrap()
        .identifiers()
        .map(String::from)
        .collect()
}

#[test]
fn valid_key_paths() {
    for p in [
        "",
        "a",
        "a.b.c",
        "$",
        "_",
        "$a._b.c1",
        "A1.b2",
        // IdentifierName: reserved words are allowed.
        "if.class.new.null",
        "\u{E9}t\u{E9}",
        "\u{540D}\u{524D}.\u{5024}",
        "x\u{301}",
        "a\u{200C}b",
        "a\u{200D}",
        "\u{10400}",
        "\u{2118}",
        "\u{212E}x",
        "\u{309D}",
        "\u{216B}",
        "a\u{B7}b",
        "a\u{203F}b",
        "a\u{663}",
        "\u{915}\u{94D}\u{937}",
        // Exactly ID_Continue: Tibetan marks (Mn) outside the common blocks.
        // Other_ID_Start keeps a mark and a sound mark, and Other_ID_Continue
        // two digits that are not decimal (No).
        "a\u{F18}",
        "a\u{F35}",
        "\u{1885}",
        "\u{309B}",
        "a\u{19DA}",
        "a\u{1369}",
    ] {
        let path = Path::parse(p).unwrap_or_else(|e| panic!("{p:?}: {e:?}"));
        assert_eq!(path.as_str(), p);
        assert_eq!(path.is_empty(), p.is_empty());
        assert_eq!(KeyPath::parse(p), Ok(KeyPath::One(path)));
    }
    assert_eq!(ids(""), Vec::<String>::new());
    assert_eq!(ids("a"), ["a"]);
    assert_eq!(ids("a.b.c"), ["a", "b", "c"]);
}

#[test]
fn invalid_key_paths() {
    use PathError::*;
    for (p, want) in [
        ("a..b", EmptyIdentifier),
        ("1a", BadStart),
        (".a", EmptyIdentifier),
        ("a.", EmptyIdentifier),
        (".", EmptyIdentifier),
        ("..", EmptyIdentifier),
        ("a.1", BadStart),
        ("a.1b", BadStart),
        ("\u{663}a", BadStart),
        ("\u{301}a", BadStart),
        ("\u{200C}a", BadStart),
        // Exactly ID_Start: vowel signs and marks Unicode calls alphabetic
        // only continue one.
        ("\u{93E}", BadStart),
        ("\u{345}", BadStart),
        ("\u{BBE}", BadStart),
        ("\u{93E}a", BadStart),
        (" a", BadChar),
        ("a ", BadChar),
        ("a b", BadChar),
        ("a-b", BadChar),
        ("a,b", BadChar),
        ("[]", BadChar),
        ("a[0]", BadChar),
        ("a\0", BadChar),
        ("\\u0061", BadChar),
        ("a\\u0062", BadChar),
        ("\u{B2}", BadChar),
        ("a\u{B2}", BadChar),
        ("\u{24D0}", BadChar),
        ("a\u{2E2F}", BadChar),
        ("a\u{3000}b", BadChar),
        ("\u{1F600}", BadChar),
        ("a\u{FEFF}", BadChar),
        // Exactly ID_Continue: numbers that are not decimal digits (No) are in
        // no identifier.
        ("a\u{F2A}", BadChar),
        ("a\u{9F4}", BadChar),
        ("a\u{10107}", BadChar),
        ("a.\u{F2A}", BadChar),
    ] {
        assert_eq!(Path::parse(p), Err(want), "{p:?}");
        assert_eq!(KeyPath::parse(p), Err(want), "{p:?}");
    }
}

#[test]
fn key_paths_from_code_units() {
    let utf16 = |p: &str| p.encode_utf16().collect::<Vec<u16>>();
    for p in ["", "a.b", "\u{10400}.x", "a\u{200D}"] {
        assert_eq!(Path::parse_utf16(&utf16(p)), Path::parse(p));
    }
    for p in ["a..b", "1a", "a b"] {
        assert_eq!(Path::parse_utf16(&utf16(p)), Path::parse(p));
    }
    // A lone surrogate is a character in no identifier.
    for units in [
        &[0xD801][..],
        &[0x61, 0xDC00],
        &[0x61, 0xD801, 0x2E, 0x62],
        &[0xDC00, 0xD801],
    ] {
        assert_eq!(
            Path::parse_utf16(units),
            Err(PathError::BadChar),
            "{units:x?}"
        );
    }
    assert_eq!(
        Path::parse_utf16(&[0xD801, 0xDC00]).unwrap().as_str(),
        "\u{10400}"
    );
}

#[test]
fn list_key_paths() {
    assert_eq!(KeyPath::list::<&str>(&[]), Err(PathError::EmptyList));
    let KeyPath::List(paths) = KeyPath::list(&["a", "b.c", "", "a"]).unwrap() else {
        panic!()
    };
    let strs: Vec<&str> = paths.iter().map(Path::as_str).collect();
    assert_eq!(strs, ["a", "b.c", "", "a"]);
    assert_eq!(KeyPath::list(&["a", "1"]), Err(PathError::BadStart));
    assert_eq!(
        KeyPath::list(&[String::from("x..y")]),
        Err(PathError::EmptyIdentifier)
    );
}

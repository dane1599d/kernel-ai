use kaisrcset::{
    Env, Error, MAX_CANDIDATES, MAX_ENTRIES, MAX_SIZES, MAX_SRCSET, Sizes, parse_srcset, select,
};

#[test]
fn a_hundred_thousand_candidates_are_refused_as_too_many() {
    let s = "a.png 1x,".repeat(100_000);
    assert_eq!(parse_srcset(&s), Err(Error::TooMany));
    let s = "a ,".repeat(100_000);
    assert_eq!(parse_srcset(&s), Err(Error::TooMany));
    // At the cap, and one over.
    let ok = "a 1x,".repeat(MAX_CANDIDATES);
    assert_eq!(parse_srcset(&ok).unwrap().len(), MAX_CANDIDATES);
    let over = "a 1x,".repeat(MAX_CANDIDATES + 1);
    assert_eq!(parse_srcset(&over), Err(Error::TooMany));
    // Dropped candidates do not count toward it.
    let bad = "a 0w,".repeat(100_000);
    assert_eq!(parse_srcset(&bad).unwrap(), []);
}

#[test]
fn a_big_attribute_is_refused_before_it_is_read() {
    assert_eq!(
        parse_srcset(&"a".repeat(MAX_SRCSET + 1)),
        Err(Error::TooLong)
    );
    assert_eq!(
        parse_srcset(&" ".repeat(MAX_SRCSET + 1)),
        Err(Error::TooLong)
    );
    assert!(parse_srcset(&"a".repeat(MAX_SRCSET)).is_ok());
    assert_eq!(
        Sizes::parse(&"1px,".repeat(MAX_SIZES)).err(),
        Some(Error::TooLong)
    );
    assert_eq!(
        Sizes::parse(&"a".repeat(MAX_SIZES + 1)).err(),
        Some(Error::TooLong)
    );
}

#[test]
fn too_many_sizes_entries_are_refused() {
    assert_eq!(
        Sizes::parse(&"1px,".repeat(MAX_ENTRIES + 1)).err(),
        Some(Error::TooMany)
    );
    assert!(Sizes::parse(&"1px,".repeat(MAX_ENTRIES)).is_ok());
    // Empty entries are free and do not count.
    assert!(Sizes::parse(&",".repeat(MAX_SIZES)).is_ok());
}

#[test]
fn long_pieces_and_odd_text_never_panic() {
    // One huge descriptor, a huge URL, parentheses that never close.
    let big = "x".repeat(200_000);
    assert_eq!(parse_srcset(&format!("a.png {big}")).unwrap(), []);
    assert_eq!(parse_srcset(&format!("{big} 1x")).unwrap().len(), 1);
    assert_eq!(parse_srcset(&format!("a.png ({big}")).unwrap(), []);
    assert_eq!(parse_srcset(&format!("a.png 1x ({big}")).unwrap(), []);
    // Non-ASCII, in URLs and around descriptors; whitespace that is not the
    // standard's (NBSP, U+3000) is part of the URL.
    assert_eq!(parse_srcset("é.png 1x, 画像.png 2x").unwrap().len(), 2);
    assert_eq!(
        parse_srcset("a.png\u{a0}1x").unwrap()[0].url,
        "a.png\u{a0}1x"
    );
    assert_eq!(parse_srcset("a.png 1\u{ff58}").unwrap(), []);
    assert_eq!(parse_srcset("a.png １x").unwrap(), []);
    assert_eq!(parse_srcset("\0 1x\0").unwrap().len(), 0);
    // Deep parentheses in sizes.
    let deep = format!(
        "{}(min-width: 1px){} 10px",
        "(".repeat(3000),
        ")".repeat(3000)
    );
    let s = Sizes::parse(&deep).unwrap();
    assert_eq!(
        s.slot_width(&Env {
            viewport_w: 100.0,
            em: 16.0
        }),
        100.0
    );
    // Ten deep is nested conditions, true; 3000 deep is past the depth cap, never true.
    let deep = format!("{}(min-width: 1px){} 10px", "(".repeat(10), ")".repeat(10));
    assert_eq!(
        Sizes::parse(&deep).unwrap().slot_width(&Env {
            viewport_w: 100.0,
            em: 16.0
        }),
        10.0
    );
    let s = format!(
        "{}(min-width: 1px){} 10px",
        "not (".repeat(8),
        ")".repeat(8)
    );
    assert!(Sizes::parse(&s).is_ok());
    // Unicode keywords and units do not match.
    for sz in [
        "ＮＯＴ (min-width: 1px) 10px",
        "(min-width: 1px) ａｎｄ (max-width: 9px) 10px",
        "10ｐｘ",
    ] {
        let _ = Sizes::parse(sz).unwrap().slot_width(&Env {
            viewport_w: 100.0,
            em: 16.0,
        });
    }
}

#[test]
fn unbalanced_parentheses_are_named_not_followed() {
    let env = Env {
        viewport_w: 500.0,
        em: 16.0,
    };
    for (sz, want) in [
        ("(", 500.0),
        (")", 500.0),
        (")(", 500.0),
        ("calc(", 500.0),
        ("calc(1px, 2px", 500.0),
        ("calc(1px)) , 3px", 3.0),
        ("(min-width: 1px)) 10px, 4px", 4.0),
        ("(min-width: 1px 10px", 500.0),
    ] {
        assert_eq!(Sizes::parse(sz).unwrap().slot_width(&env), want, "{sz}");
    }
}

#[test]
fn the_choice_over_a_thousand_candidates_is_one_pass() {
    let s: String = (1..=MAX_CANDIDATES)
        .map(|i| format!("u{i}.png {i}w,"))
        .collect();
    let list = parse_srcset(&s).unwrap();
    assert_eq!(list.len(), MAX_CANDIDATES);
    let pick = select(&list, 100.0, 5.0).unwrap();
    assert_eq!(pick.url, "u500.png");
    assert_eq!(pick.density, 5.0);
    assert_eq!(select(&list, 100.0, 1e9).unwrap().url, "u1024.png");
    assert_eq!(select(&list, 100.0, 1e-9).unwrap().url, "u1.png");
}

#[test]
fn a_fuzz_of_fragments_never_panics_and_keeps_its_promises() {
    let mut x = 0x1234_5678_9ABC_DEF1u64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let bits = [
        "a.png",
        " ",
        ",",
        "1x",
        "2.5x",
        "100w",
        "0w",
        "-1x",
        "(",
        ")",
        "calc(",
        "\t",
        "é",
        "1e400x",
        "50h",
        "x",
        "w",
        "min-width:",
        "(min-width: 10px)",
        "and",
        "or",
        "not",
        "10px",
        "5em",
        "20vw",
        "%",
        ".",
    ];
    let env = Env {
        viewport_w: 800.0,
        em: 16.0,
    };
    for _ in 0..30_000 {
        let mut s = String::new();
        for _ in 0..(1 + next() % 12) {
            s.push_str(bits[(next() % bits.len() as u64) as usize]);
        }
        if let Ok(list) = parse_srcset(&s) {
            for c in &list {
                assert!(s.contains(c.url));
                assert!(c.width != Some(0));
                assert!(c.density.is_none_or(|d| d >= 0.0 && d.is_finite()));
            }
            if let Some(p) = select(&list, 300.0, 2.0) {
                assert!(p.density >= 0.0 && p.density.is_finite());
            }
        }
        if let Ok(z) = Sizes::parse(&s) {
            let w = z.slot_width(&env);
            assert!(w > 0.0 && w.is_finite());
        }
    }
}

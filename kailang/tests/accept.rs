//! `Accept-Language` read, built and matched.

use kailang::{AcceptLanguage, Error, LanguageTag, Preference, Range};

fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap()
}
fn qs(h: &str) -> Vec<(String, u16)> {
    AcceptLanguage::parse(h)
        .unwrap()
        .preferences()
        .iter()
        .map(|p| (p.range.as_str().to_string(), p.q))
        .collect()
}

#[test]
fn a_header_is_read_with_its_weights() {
    // RFC 9110 §12.5.4's example, and RFC 4647's.
    assert_eq!(
        qs("da, en-gb;q=0.8, en;q=0.7"),
        [
            ("da".into(), 1000),
            ("en-gb".into(), 800),
            ("en".into(), 700)
        ]
    );
    assert_eq!(
        qs("en-US, fr;q=0.5, *;q=0.1"),
        [
            ("en-us".into(), 1000),
            ("fr".into(), 500),
            ("*".into(), 100)
        ]
    );
    assert_eq!(qs("de;q=0"), [("de".into(), 0)]);
}

#[test]
fn white_space_empty_elements_and_the_case_of_q_are_taken_as_rfc_9110_says() {
    assert_eq!(
        qs(" en ;Q=0.5 ,, ,\tde\t"),
        [("en".into(), 500), ("de".into(), 1000)]
    );
    assert!(qs("").is_empty());
    assert!(qs(" , ,").is_empty());
}

#[test]
fn every_qvalue_in_the_grammar_reads() {
    for (v, thousandths) in [
        ("0", 0),
        ("0.", 0),
        ("0.0", 0),
        ("0.000", 0),
        ("0.5", 500),
        ("0.05", 50),
        ("0.001", 1),
        ("0.123", 123),
        ("0.999", 999),
        ("1", 1000),
        ("1.", 1000),
        ("1.0", 1000),
        ("1.00", 1000),
        ("1.000", 1000),
    ] {
        assert_eq!(
            qs(&format!("en;q={v}")),
            [("en".into(), thousandths)],
            "{v}"
        );
    }
}

#[test]
fn a_weight_outside_the_grammar_is_a_named_error() {
    for bad in [
        "1.0000", "1.001", "1.5", "2", "-1", "-0.5", "0.0001", "0.1234", "00", "01", ".5", "0.5x",
        "", "q", "+1", "1e0", " 0.5",
    ] {
        assert_eq!(
            AcceptLanguage::parse(&format!("en;q={bad}")),
            Err(Error::BadQuality),
            "q={bad:?}"
        );
    }
    for bad in [
        "en;x=1",
        "en;q",
        "en;",
        "en; q = 0.5",
        "en;q=0.5;q=0.4",
        "en;level=1;q=0.5",
    ] {
        assert_eq!(
            AcceptLanguage::parse(bad),
            Err(Error::BadQuality),
            "{bad:?}"
        );
    }
}

#[test]
fn a_bad_range_is_named() {
    assert_eq!(AcceptLanguage::parse("en--US"), Err(Error::EmptySubtag));
    assert_eq!(AcceptLanguage::parse("en-"), Err(Error::EmptySubtag));
    assert_eq!(AcceptLanguage::parse("123"), Err(Error::BadRange));
    assert_eq!(AcceptLanguage::parse("en-*"), Err(Error::BadCharacter));
    assert_eq!(
        AcceptLanguage::parse("deutsch-schweizerisch"),
        Err(Error::SubtagTooLong)
    );
    assert_eq!(AcceptLanguage::parse("fr-é"), Err(Error::NonAscii));
}

#[test]
fn the_cap_is_on_ranges_and_on_bytes() {
    let ok: Vec<String> = (0..kailang::MAX_RANGES)
        .map(|i| format!("a{}", (b'a' + (i % 26) as u8) as char))
        .collect();
    assert_eq!(
        AcceptLanguage::parse(&ok.join(","))
            .unwrap()
            .preferences()
            .len(),
        32
    );
    let too_many = format!("{},en", ok.join(","));
    assert_eq!(AcceptLanguage::parse(&too_many), Err(Error::TooManyRanges));
    // Empty elements do not count against it.
    let padded = format!("{},,,,", ok.join(","));
    assert!(AcceptLanguage::parse(&padded).is_ok());
    let huge = "en,".repeat(10_000);
    assert_eq!(AcceptLanguage::parse(&huge), Err(Error::HeaderTooLong));
    let at = "x".repeat(kailang::MAX_HEADER_LEN);
    assert_eq!(AcceptLanguage::parse(&at), Err(Error::TooLong));
    let over = "x".repeat(kailang::MAX_HEADER_LEN + 1);
    assert_eq!(AcceptLanguage::parse(&over), Err(Error::HeaderTooLong));
}

#[test]
fn priority_is_by_weight_then_order_and_q_zero_is_refused() {
    let h = AcceptLanguage::parse("fr;q=0.5, de, en;q=0.5, it;q=0, es").unwrap();
    let order: Vec<_> = h
        .priority()
        .iter()
        .map(|r| r.as_str().to_string())
        .collect();
    assert_eq!(order, ["de", "es", "fr", "en"]);
    assert_eq!(h.refused(), [Range::parse("it").unwrap()]);
}

#[test]
fn best_match_looks_up_by_priority_and_never_returns_a_refused_tag() {
    let avail = [tag("en-US"), tag("de-CH"), tag("fr")];
    let h = |s: &str| AcceptLanguage::parse(s).unwrap();
    assert_eq!(
        h("de-CH-1996, en;q=0.5").best_match(&avail),
        Some(&avail[1])
    );
    assert_eq!(
        h("en-GB;q=0.9, fr;q=0.8").best_match(&avail),
        None.or(Some(&avail[2]))
    );
    assert_eq!(h("it, es;q=0.5").best_match(&avail), None);
    // A range for a tag the person refused, whole or by a shorter range.
    assert_eq!(h("fr, de-CH;q=0").best_match(&avail), Some(&avail[2]));
    assert_eq!(
        h("de-CH-1996;q=0, de-CH;q=0.1, en-US;q=0.2").best_match(&avail),
        Some(&avail[0])
    );
    assert_eq!(h("en-US, en;q=0").best_match(&avail), Some(&avail[0]));
    assert_eq!(h("en-US;q=0, en;q=0.5").best_match(&avail), None);
    // The wildcard does not pick a tag, as RFC 4647 §3.4 says.
    assert_eq!(h("*").best_match(&avail), None);
}

#[test]
fn a_tag_takes_the_weight_of_the_longest_range_that_matches_it() {
    // HTTP: `*` covers only the tags no other range matches, and a longer range
    // beats a shorter one, whatever the order they were given in.
    let en = [tag("en")];
    let h = |s: &str| AcceptLanguage::parse(s).unwrap();
    assert_eq!(h("en, *;q=0").best_match(&en), Some(&en[0]));
    assert_eq!(h("*;q=0, en").best_match(&en), Some(&en[0]));
    let us = [tag("en-US")];
    assert_eq!(h("en-US, en;q=0").best_match(&us), Some(&us[0]));
    assert_eq!(h("en;q=0, en-US").best_match(&us), Some(&us[0]));
    let ch = [tag("de-CH")];
    assert_eq!(h("de-CH, de;q=0").best_match(&ch), Some(&ch[0]));
    assert_eq!(h("de;q=0, de-CH").best_match(&ch), Some(&ch[0]));
    // And the other way: the longer range is the refusal.
    assert_eq!(h("de, de-CH;q=0").best_match(&ch), None);
    assert_eq!(h("en-US;q=0, en").best_match(&us), None);
    // `*;q=0` refuses a tag nothing else matches.
    let fr = [tag("fr")];
    assert_eq!(h("en, *;q=0").best_match(&fr), None);
    // The weights themselves.
    let l = h("en;q=0.4, en-US;q=0.9, *;q=0.1, de;q=0");
    assert_eq!(l.weight_of(&tag("en-US")), Some(900));
    assert_eq!(l.weight_of(&tag("en-GB")), Some(400));
    assert_eq!(l.weight_of(&tag("de-CH")), Some(0));
    assert_eq!(l.weight_of(&tag("fr")), Some(100));
    assert_eq!(h("en").weight_of(&tag("fr")), None);
    // A tag no range matches stays a candidate: lookup reaches it by cutting
    // a longer range, as RFC 4647 has it.
    assert_eq!(h("en-US-x-a").best_match(&en), Some(&en[0]));
}

#[test]
fn a_range_cannot_carry_a_header_line_of_its_own() {
    // The only ways to make a range check its text; there is no other.
    for evil in [
        "en\r\nX-Evil: 1",
        "en\nX-Evil: 1",
        "en, x",
        "en;q=1",
        "en\u{0}",
    ] {
        assert!(Range::parse(evil).is_err(), "{evil:?}");
    }
    let h = AcceptLanguage::from_tags(&[tag("en-US"), tag("de")]).unwrap();
    assert!(!h.to_header().contains(['\r', '\n']));
}

#[test]
fn a_list_is_built_from_a_persons_tags_and_read_back_in_order() {
    let tags = [tag("de-CH"), tag("en-US"), tag("fr")];
    let h = AcceptLanguage::from_tags(&tags).unwrap();
    assert_eq!(h.to_header(), "de-ch, en-us;q=0.97, fr;q=0.94");
    let back = AcceptLanguage::parse(&h.to_header()).unwrap();
    assert_eq!(back, h);
    // Every weight is lower than the one before, to the 32nd, so the order is
    // the weights' own and no reader needs the order of equal ones.
    let many: Vec<_> = (0..32)
        .map(|i| {
            tag(&format!(
                "{}{}",
                (b'a' + (i / 26) as u8) as char,
                (b'a' + (i % 26) as u8) as char
            ))
        })
        .collect();
    let h = AcceptLanguage::from_tags(&many).unwrap();
    let order: Vec<_> = h
        .priority()
        .iter()
        .map(|r| r.as_str().to_string())
        .collect();
    assert_eq!(
        order,
        many.iter()
            .map(|t| t.as_str().to_string())
            .collect::<Vec<_>>()
    );
    let qs: Vec<u16> = h.preferences().iter().map(|p| p.q).collect();
    assert_eq!(qs[0], 1000);
    assert!(qs.windows(2).all(|w| w[0] > w[1]), "{qs:?}");
    assert!(*qs.last().unwrap() > 0, "the 32nd is still acceptable");
    let too_many: Vec<_> = (0..33).map(|_| tag("en")).collect();
    assert_eq!(
        AcceptLanguage::from_tags(&too_many),
        Err(Error::TooManyRanges)
    );
}

#[test]
fn a_list_that_parse_would_refuse_is_not_built() {
    // 32 tags of 58 bytes make a header past MAX_HEADER_LEN.
    let long = tag("en-x-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh");
    assert_eq!(long.as_str().len(), 58);
    let tags = vec![long; 32];
    assert_eq!(AcceptLanguage::from_tags(&tags), Err(Error::HeaderTooLong));
    let prefs = tags
        .iter()
        .map(|t| Preference {
            range: Range::of(t),
            q: 1000,
        })
        .collect();
    assert_eq!(AcceptLanguage::new(prefs), Err(Error::HeaderTooLong));
    // A list at the limit builds, and parse reads it back.
    let some = vec![tag("en-x-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh-abcdefgh"); 15];
    let h = AcceptLanguage::from_tags(&some).unwrap();
    assert!(h.to_header().len() <= kailang::MAX_HEADER_LEN);
    assert_eq!(AcceptLanguage::parse(&h.to_header()).unwrap(), h);
}

#[test]
fn the_header_is_written_with_the_fewest_decimals() {
    let p = |range: &str, q| Preference {
        range: Range::parse(range).unwrap(),
        q,
    };
    let h = AcceptLanguage::new(vec![
        p("en", 1000),
        p("de", 800),
        p("fr", 50),
        p("it", 1),
        p("es", 0),
        p("*", 120),
    ])
    .unwrap();
    assert_eq!(
        h.to_header(),
        "en, de;q=0.8, fr;q=0.05, it;q=0.001, es;q=0, *;q=0.12"
    );
    assert_eq!(AcceptLanguage::parse(&h.to_header()).unwrap(), h);
    assert_eq!(
        AcceptLanguage::new(vec![p("en", 1001)]),
        Err(Error::BadQuality)
    );
    assert_eq!(AcceptLanguage::new(vec![]).unwrap().to_header(), "");
}

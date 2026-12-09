//! Hostile tags, ranges and headers: each is a named error, never a panic.

use kailang::{AcceptLanguage, Error, LanguageTag, MAX_SUBTAGS, MAX_TAG_LEN, Range};

fn bad(s: &str) -> Error {
    match LanguageTag::parse(s) {
        Err(e) => e,
        Ok(t) => panic!("{s:?} parsed as {t}"),
    }
}

#[test]
fn nothing_and_empty_subtags() {
    assert_eq!(bad(""), Error::Empty);
    assert_eq!(bad("-"), Error::EmptySubtag);
    assert_eq!(bad("en--US"), Error::EmptySubtag);
    assert_eq!(bad("en-"), Error::EmptySubtag);
    assert_eq!(bad("-en"), Error::EmptySubtag);
    assert_eq!(bad("en-US-"), Error::EmptySubtag);
    assert_eq!(bad("en-x-"), Error::EmptySubtag);
    assert_eq!(bad("en---US"), Error::EmptySubtag);
}

#[test]
fn a_subtag_over_eight_characters_and_the_length_caps() {
    assert_eq!(bad("abcdefghi"), Error::SubtagTooLong);
    assert_eq!(bad("en-abcdefghi"), Error::SubtagTooLong);
    assert_eq!(bad("en-x-abcdefghi"), Error::SubtagTooLong);
    assert_eq!(bad("en-u-abcdefghi"), Error::SubtagTooLong);
    assert!(LanguageTag::parse("en-x-abcdefgh").is_ok());
    // The whole tag.
    let long = format!("en-x-{}", "abcdefgh-".repeat(10));
    assert_eq!(bad(&long[..long.len() - 1]), Error::TooLong);
    let at = format!("en-x-{}", ["abcdefgh"; 6].join("-"));
    assert_eq!(at.len(), 5 + 6 * 8 + 5);
    assert!(at.len() <= MAX_TAG_LEN);
    assert!(LanguageTag::parse(&at).is_ok());
    assert_eq!(bad(&"a".repeat(MAX_TAG_LEN + 1)), Error::TooLong);
    assert_eq!(bad(&"a".repeat(100_000)), Error::TooLong);
    // The subtag count, with every subtag short enough.
    let many = ["en", "x"]
        .into_iter()
        .chain(["a"; MAX_SUBTAGS])
        .collect::<Vec<_>>()
        .join("-");
    assert!(many.len() <= MAX_TAG_LEN);
    assert_eq!(bad(&many), Error::TooManySubtags);
}

#[test]
fn the_length_and_subtag_edges_are_exact() {
    // Exactly MAX_TAG_LEN bytes parses; one more is TooLong.
    let mut at = String::from("en-x");
    while at.len() + 9 <= MAX_TAG_LEN {
        at.push_str("-abcdefgh");
    }
    let rest = MAX_TAG_LEN - at.len();
    if rest >= 2 {
        at.push('-');
        at.push_str(&"a".repeat(rest - 1));
    }
    assert_eq!(at.len(), MAX_TAG_LEN, "{at}");
    assert!(LanguageTag::parse(&at).is_ok());
    assert_eq!(bad(&format!("{at}a")), Error::TooLong);
    assert_eq!(Range::parse(&at).map(|_| ()), Ok(()));
    assert_eq!(Range::parse(&format!("{at}a")), Err(Error::TooLong));
    // Exactly MAX_SUBTAGS subtags parses; one more is TooManySubtags.
    let with = |n: usize| {
        ["en", "x"]
            .into_iter()
            .chain(vec!["a"; n - 2])
            .collect::<Vec<_>>()
            .join("-")
    };
    assert_eq!(with(MAX_SUBTAGS).split('-').count(), MAX_SUBTAGS);
    assert!(LanguageTag::parse(&with(MAX_SUBTAGS)).is_ok());
    assert_eq!(bad(&with(MAX_SUBTAGS + 1)), Error::TooManySubtags);
    assert!(Range::parse(&with(MAX_SUBTAGS)).is_ok());
    assert_eq!(
        Range::parse(&with(MAX_SUBTAGS + 1)),
        Err(Error::TooManySubtags)
    );
    // A subtag of exactly 8 characters parses; 9 does not (above).
    assert!(LanguageTag::parse("en-x-12345678").is_ok());
    assert!(LanguageTag::parse("en-12345678").is_ok());
}

#[test]
fn repeated_variants_and_extension_singletons() {
    assert_eq!(bad("sl-rozaj-rozaj"), Error::DuplicateVariant);
    assert_eq!(bad("sl-rozaj-ROZAJ"), Error::DuplicateVariant);
    assert_eq!(bad("de-1901-1996-1901"), Error::DuplicateVariant);
    assert_eq!(bad("en-a-bbb-a-ccc"), Error::DuplicateExtension);
    assert_eq!(bad("en-a-bbb-b-ccc-A-ddd"), Error::DuplicateExtension);
    assert_eq!(bad("en-a"), Error::EmptyExtension);
    assert_eq!(bad("en-a-b-ccc"), Error::EmptyExtension);
    assert_eq!(bad("en-a-x-priv"), Error::EmptyExtension);
    assert_eq!(bad("en-x"), Error::EmptyPrivateUse);
    assert_eq!(bad("x"), Error::EmptyPrivateUse);
    // Different variants, singletons, and private use repeating a word are fine.
    assert!(LanguageTag::parse("sl-rozaj-biske").is_ok());
    assert!(LanguageTag::parse("en-a-bbb-b-ccc").is_ok());
    assert!(LanguageTag::parse("en-x-a-a-a").is_ok());
}

#[test]
fn no_language_is_a_named_error() {
    assert_eq!(bad("a"), Error::InvalidLanguage);
    assert_eq!(bad("e"), Error::InvalidLanguage);
    assert_eq!(bad("1"), Error::InvalidLanguage);
    assert_eq!(bad("12"), Error::InvalidLanguage);
    assert_eq!(bad("e1"), Error::InvalidLanguage);
    assert_eq!(bad("419"), Error::InvalidLanguage);
    // A four-letter first subtag is a (reserved) language by the grammar.
    assert_eq!(
        LanguageTag::parse("Latn-US").map(|t| t.as_str().to_string()),
        Ok("latn-US".into())
    );
    assert_eq!(bad("en-abc-def-ghi-jkl"), Error::TooManyExtlangs);
    assert!(LanguageTag::parse("en-abc-def-ghi").is_ok());
}

#[test]
fn out_of_order_subtags() {
    assert_eq!(bad("en-US-Latn"), Error::UnexpectedSubtag);
    assert_eq!(bad("en-US-GB"), Error::UnexpectedSubtag);
    assert_eq!(bad("en-Latn-Cyrl"), Error::UnexpectedSubtag);
    assert_eq!(bad("en-rozaj-US"), Error::UnexpectedSubtag);
    // After `x` everything is private use, even what looks like a singleton.
    assert!(LanguageTag::parse("en-x-foo-a-bbb").is_ok());
    assert_eq!(bad("de-419-DE"), Error::UnexpectedSubtag);
    assert_eq!(bad("en-123-456"), Error::UnexpectedSubtag);
}

#[test]
fn non_ascii_and_stray_characters() {
    for s in [
        "en-é",
        "français",
        "zh-汉",
        "en-US\u{0301}",
        "ｅｎ",
        "en-\u{202e}US",
        "e\u{0000}n",
    ] {
        assert!(
            matches!(bad(s), Error::NonAscii | Error::BadCharacter),
            "{s:?}"
        );
    }
    assert_eq!(bad("en-é"), Error::NonAscii);
    assert_eq!(bad("zh-汉"), Error::NonAscii);
    assert_eq!(bad("en_US"), Error::BadCharacter);
    assert_eq!(bad("en US"), Error::BadCharacter);
    assert_eq!(bad("en-US "), Error::BadCharacter);
    assert_eq!(bad(" en"), Error::BadCharacter);
    assert_eq!(bad("en\n"), Error::BadCharacter);
    assert_eq!(bad("en-*"), Error::BadCharacter);
    assert_eq!(bad("en;q=1"), Error::BadCharacter);
}

#[test]
fn ranges_are_basic_ranges_only() {
    assert_eq!(Range::parse("*"), Ok(Range::Wildcard));
    assert_eq!(Range::parse(""), Err(Error::Empty));
    assert_eq!(Range::parse("**"), Err(Error::BadCharacter));
    assert_eq!(Range::parse("*-US"), Err(Error::BadCharacter));
    assert_eq!(Range::parse("de-*-DE"), Err(Error::BadCharacter));
    assert_eq!(Range::parse("9"), Err(Error::BadRange));
    assert_eq!(Range::parse("1en"), Err(Error::BadRange));
    assert_eq!(Range::parse("en-"), Err(Error::EmptySubtag));
    assert_eq!(Range::parse("abcdefghi"), Err(Error::SubtagTooLong));
    assert_eq!(Range::parse("é"), Err(Error::NonAscii));
    assert_eq!(Range::parse(&"a".repeat(65)), Err(Error::TooLong));
    // Looser than a tag: one letter, and any subtags after.
    assert_eq!(Range::parse("i-DEFAULT").unwrap().as_str(), "i-default");
    assert_eq!(Range::parse("en-US-x-a").unwrap().as_str(), "en-us-x-a");
}

#[test]
fn headers_that_try_everything() {
    for h in [
        ";",
        ";q=1",
        "en;",
        ",;q=1",
        "en;q=",
        "en;q=;",
        "en,;q=0.5",
        "en;q=1;",
        "en;q=1,;",
        "\u{0}",
        "en\0",
        "en;q=\u{0661}",
        "en;q=0.\u{0665}",
        "EN;Q=0.5;",
        "%",
        "\"en\"",
        "en;q=0.5\r\n",
        "en\r\nde",
        "*;q=1.",
        "*;*",
        "en;;q=1",
    ] {
        // Whatever it is, it is one of the named errors or a list: no panic.
        let _ = AcceptLanguage::parse(h);
    }
    assert!(AcceptLanguage::parse("en;q=0.5\r\n").is_err());
    assert!(AcceptLanguage::parse("en\r\nde").is_err());
    assert_eq!(AcceptLanguage::parse("en;q=\u{0661}"), Err(Error::NonAscii));
    assert_eq!(AcceptLanguage::parse("en;;q=1"), Err(Error::BadQuality));
}

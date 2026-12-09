//! Tags of the kinds RFC 5646 Appendix A lists (simple, script, extlang, region,
//! variant, private use, extensions, and its invalid ones), the grandfathered
//! tags, canonical case, and lookup and basic filtering by RFC 4647's rules.

use kailang::matching::{fallback_chain, filter, lookup, matches};
use kailang::{Error, Kind, LanguageTag, Range};

fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"))
}
fn tags(list: &[&str]) -> Vec<LanguageTag> {
    list.iter().map(|s| tag(s)).collect()
}
fn range(s: &str) -> Range {
    Range::parse(s).unwrap()
}
fn names(v: &[&LanguageTag]) -> Vec<String> {
    v.iter().map(|t| t.as_str().to_string()).collect()
}

#[test]
fn appendix_a_valid_tags_parse() {
    // The kinds of Appendix A, "Simple language subtag" to "Tags that use
    // extensions", with its examples as we have them written out.
    for ok in [
        "de",
        "fr",
        "ja",
        "i-enochian",
        "zh-Hant",
        "zh-Hans",
        "sr-Cyrl",
        "sr-Latn",
        "zh-cmn-Hans-CN",
        "cmn-Hans-CN",
        "zh-yue-HK",
        "yue-HK",
        "zh-Hans-CN",
        "sr-Latn-RS",
        "sl-rozaj",
        "sl-rozaj-biske",
        "sl-nedis",
        "de-CH-1901",
        "sl-IT-nedis",
        "hy-Latn-IT-arevela",
        "de-DE",
        "en-US",
        "es-419",
        "de-CH-x-phonebk",
        "az-Arab-x-AZE-derbend",
        "x-whatever",
        "qaa-Qaaa-QM-x-southern",
        "de-Qaaa",
        "sr-Latn-QM",
        "sr-Qaaa-RS",
        "en-US-u-islamcal",
        "zh-CN-a-myext-x-private",
        "en-a-myext-b-another",
    ] {
        // The RFC writes private use in mixed case (AZE); the canonical form
        // is lower case after `x`, and no subtag changes otherwise.
        assert!(tag(ok).as_str().eq_ignore_ascii_case(ok), "{ok}");
    }
    assert_eq!(
        tag("az-Arab-x-AZE-derbend").as_str(),
        "az-Arab-x-aze-derbend"
    );
}

#[test]
fn appendix_a_invalid_tags_are_named_errors() {
    // "de-419-DE": two region subtags.
    assert_eq!(
        LanguageTag::parse("de-419-DE"),
        Err(Error::UnexpectedSubtag)
    );
    // "a-DE": a single-character subtag in the primary position.
    assert_eq!(LanguageTag::parse("a-DE"), Err(Error::InvalidLanguage));
    // "ar-a-aaa-b-bbb-a-ccc": two extensions with the same singleton.
    assert_eq!(
        LanguageTag::parse("ar-a-aaa-b-bbb-a-ccc"),
        Err(Error::DuplicateExtension)
    );
}

#[test]
fn the_parts_are_split_out() {
    let t = tag("zh-cmn-Hans-CN-1996-u-ca-chinese-x-priv");
    assert_eq!(t.kind(), Kind::Langtag);
    assert_eq!(t.language(), Some("zh"));
    assert_eq!(t.extlangs(), ["cmn"]);
    assert_eq!(t.script(), Some("Hans"));
    assert_eq!(t.region(), Some("CN"));
    assert_eq!(t.variants(), ["1996"]);
    assert_eq!(t.extensions().len(), 1);
    assert_eq!(t.extensions()[0].singleton, 'u');
    assert_eq!(t.extensions()[0].subtags, ["ca", "chinese"]);
    assert_eq!(t.private_use(), ["priv"]);
    let p = tag("x-whatever");
    assert_eq!((p.kind(), p.language()), (Kind::PrivateUse, None));
    assert_eq!(p.private_use(), ["whatever"]);
    assert_eq!(tag("es-419").region(), Some("419"));
}

#[test]
fn canonical_case_is_lower_title_upper() {
    for (given, want) in [
        ("EN-us", "en-US"),
        ("en-LATN-us", "en-Latn-US"),
        ("ZH-hANT-tw", "zh-Hant-TW"),
        ("SL-ROZAJ-BISKE", "sl-rozaj-biske"),
        ("en-us-U-IslamCal-X-PHONEBK", "en-US-u-islamcal-x-phonebk"),
        ("X-Whatever", "x-whatever"),
        ("ES-419", "es-419"),
        ("de-ch-1901", "de-CH-1901"),
    ] {
        assert_eq!(tag(given).as_str(), want, "{given}");
        assert_eq!(tag(given), tag(want));
    }
}

#[test]
fn every_grandfathered_tag_is_kept_as_the_rfc_writes_it() {
    for g in [
        "en-GB-oed",
        "i-ami",
        "i-bnn",
        "i-default",
        "i-enochian",
        "i-hak",
        "i-klingon",
        "i-lux",
        "i-mingo",
        "i-navajo",
        "i-pwn",
        "i-tao",
        "i-tay",
        "i-tsu",
        "sgn-BE-FR",
        "sgn-BE-NL",
        "sgn-CH-DE",
        "art-lojban",
        "cel-gaulish",
        "no-bok",
        "no-nyn",
        "zh-guoyu",
        "zh-hakka",
        "zh-min",
        "zh-min-nan",
        "zh-xiang",
    ] {
        let t = tag(g);
        assert_eq!(t.kind(), Kind::Grandfathered, "{g}");
        assert_eq!(t.as_str(), g);
        let shouted = g.to_ascii_uppercase();
        assert_eq!(tag(&shouted).as_str(), g, "{shouted}");
    }
    // Not grandfathered: one letter before the hyphen is no language.
    assert_eq!(LanguageTag::parse("i-unknown"), Err(Error::InvalidLanguage));
    // Close to one, but a plain tag by the grammar.
    assert_eq!(tag("en-GB-oxendict").kind(), Kind::Langtag);
}

#[test]
fn the_subtags_come_in_order() {
    let t = tag("en-Latn-US");
    assert_eq!(t.subtags().collect::<Vec<_>>(), ["en", "Latn", "US"]);
}

#[test]
fn rfc_4647_lookup_cuts_a_range_back_a_subtag_at_a_time() {
    // In the manner of RFC 4647 §3.4's walk (the RFC's own list differs): the
    // range "zh-Hant-CN-x-private1-private2" is tried as itself, then
    // zh-Hant-CN-x-private1, zh-Hant-CN (the dangling "x" is cut with it),
    // zh-Hant, zh.
    let r = [range("zh-Hant-CN-x-private1-private2")];
    for (avail, want) in [
        (
            &["zh-Hant-CN-x-private1-private2"][..],
            "zh-Hant-CN-x-private1-private2",
        ),
        (&["zh-Hant-CN-x-private1"][..], "zh-Hant-CN-x-private1"),
        (&["zh-Hant-CN", "zh"][..], "zh-Hant-CN"),
        (&["zh-Hant", "zh"][..], "zh-Hant"),
        (&["de", "zh"][..], "zh"),
    ] {
        let a = tags(avail);
        assert_eq!(lookup(&r, &a).map(|t| t.as_str()), Some(want), "{avail:?}");
    }
    assert_eq!(lookup(&r, &tags(&["de", "fr"])), None);
    assert_eq!(lookup(&r, &[]), None);
}

#[test]
fn lookup_ignores_case_and_takes_the_first_range_that_finds_something() {
    let a = tags(&["en-US", "de-CH", "fr"]);
    // The first range wins even when a later one is a closer match.
    assert_eq!(
        lookup(&[range("DE-ch-1996"), range("en-us")], &a).map(|t| t.as_str()),
        Some("de-CH")
    );
    assert_eq!(
        lookup(&[range("it"), range("en-GB"), range("fr-CA")], &a).map(|t| t.as_str()),
        Some("fr")
    );
    // A tag shorter than the range is never matched by it: "en" is not "en-US".
    assert_eq!(lookup(&[range("en")], &tags(&["en-US"])), None);
    // The wildcard is skipped.
    assert_eq!(lookup(&[range("*")], &a), None);
    assert_eq!(
        lookup(&[range("*"), range("de")], &tags(&["de"])).map(|t| t.as_str()),
        Some("de")
    );
}

#[test]
fn a_singleton_is_not_a_lookup_candidate_and_i_klingon_does_not_fall_to_i() {
    let a = tags(&["en", "i-klingon", "en-a-bbb"]);
    assert_eq!(
        lookup(&[range("en-a-ccc")], &a).map(|t| t.as_str()),
        Some("en")
    );
    assert_eq!(
        lookup(&[range("i-klingon")], &a).map(|t| t.as_str()),
        Some("i-klingon")
    );
    assert_eq!(lookup(&[range("i-default")], &tags(&["i-klingon"])), None);
}

#[test]
fn rfc_4647_basic_filtering() {
    // By RFC 4647 §3.3.1's rule (these tags are ours, not the RFC's list): the
    // range "de-de" matches de-DE, de-DE-1996 (and the same in other
    // case) but not de-Deva, de-Latn-DE, de-Latn-DE-1996, de-Deva-DE.
    let a = tags(&[
        "de-DE",
        "de-de",
        "de-Latn-DE",
        "de-Latn-DE-1996",
        "de-Deva",
        "de-Deva-DE",
        "de-DE-1996",
        "de",
    ]);
    let got = filter(&[range("de-de")], &a);
    assert_eq!(names(&got), ["de-DE", "de-DE", "de-DE-1996"]);
    // "de" matches them all, "deva" is not "de-" so it matches none of them.
    assert_eq!(filter(&[range("de")], &a).len(), a.len());
    assert!(filter(&[range("deva")], &a).is_empty());
    assert_eq!(filter(&[range("*")], &a).len(), a.len());
    // Equal ignoring case, and the end of the tag stops a prefix.
    assert!(matches(&range("EN"), &tag("en")));
    assert!(!matches(&range("en-us"), &tag("en")));
    assert!(!matches(&range("en"), &tag("eng")));
}

#[test]
fn filtering_keeps_the_ranges_order_and_lists_a_tag_once() {
    let a = tags(&["en-US", "en", "de-DE", "de"]);
    let got = filter(&[range("de"), range("en-US"), range("*")], &a);
    assert_eq!(names(&got), ["de-DE", "de", "en-US", "en"]);
    assert!(filter(&[], &a).is_empty());
}

#[test]
fn the_fallback_chain_goes_from_the_tag_to_its_language() {
    let chain = |s: &str| {
        fallback_chain(&tag(s))
            .iter()
            .map(|t| t.as_str().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(chain("zh-Hant-TW"), ["zh-Hant-TW", "zh-Hant", "zh"]);
    assert_eq!(chain("en"), ["en"]);
    assert_eq!(
        chain("zh-cmn-Hans-CN"),
        ["zh-cmn-Hans-CN", "zh-cmn-Hans", "zh-cmn", "zh"]
    );
    assert_eq!(chain("sl-IT-nedis"), ["sl-IT-nedis", "sl-IT", "sl"]);
    // A singleton is cut with what follows it, never left dangling.
    assert_eq!(
        chain("en-US-u-islamcal"),
        ["en-US-u-islamcal", "en-US", "en"]
    );
    assert_eq!(chain("de-CH-x-phonebk"), ["de-CH-x-phonebk", "de-CH", "de"]);
    // An extension goes in one step, never with a piece of it left on.
    assert_eq!(
        chain("zh-Hant-TW-u-ca-chinese"),
        ["zh-Hant-TW-u-ca-chinese", "zh-Hant-TW", "zh-Hant", "zh"]
    );
    assert_eq!(
        chain("en-US-u-ca-gregory-t-fr-x-priv"),
        ["en-US-u-ca-gregory-t-fr-x-priv", "en-US", "en"]
    );
    // Grandfathered and private use.
    assert_eq!(chain("en-GB-oed"), ["en-GB-oed", "en-GB", "en"]);
    assert_eq!(chain("i-klingon"), ["i-klingon"]);
    assert_eq!(chain("zh-min-nan"), ["zh-min-nan", "zh-min", "zh"]);
    assert_eq!(chain("x-whatever-else"), ["x-whatever-else"]);
}

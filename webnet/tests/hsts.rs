//! RFC 6797, section by section.
mod common;
use common::h;
use webnet::hsts::{
    MAX_AGE_CAP, MAX_HOSTS, Policy, Refused, Store, Upgrade, normalize_host, parse, upgrade_url,
};

const NOW: u64 = 1_000_000;

fn policy(max_age: u64, include_subdomains: bool) -> Policy {
    Policy {
        max_age,
        include_subdomains,
    }
}

/// RFC 6797 6.2's examples, and 6.1's grammar for the rest.
#[test]
fn the_rfcs_header_examples_parse() {
    assert_eq!(parse("max-age=15768000"), Ok(policy(15_768_000, false)));
    assert_eq!(
        parse("max-age=15768000 ; includeSubDomains"),
        Ok(policy(15_768_000, true))
    );
    assert_eq!(
        parse("max-age=31536000;includeSubDomains"),
        Ok(policy(31_536_000, true))
    );
    // 6.1.1: the value may be a quoted string; names do not depend on case; the
    // order is free; empty directives and unknown ones are skipped.
    assert_eq!(parse("max-age=\"31536000\""), Ok(policy(31_536_000, false)));
    assert_eq!(parse("MAX-AGE=10; INCLUDESUBDOMAINS"), Ok(policy(10, true)));
    assert_eq!(parse("includeSubDomains; max-age=10"), Ok(policy(10, true)));
    assert_eq!(
        parse(";; max-age=10 ;; preload; foo=bar;"),
        Ok(policy(10, false))
    );
    assert_eq!(parse("max-age=0"), Ok(policy(0, false)));
    assert_eq!(parse("max-age=007"), Ok(policy(7, false)));
}

/// 6.1: a header that does not follow the grammar is ignored whole.
#[test]
fn a_header_that_breaks_the_grammar_is_refused() {
    for bad in [
        "",
        "includeSubDomains",
        "max-age",
        "max-age=",
        "max-age=abc",
        "max-age=-1",
        "max-age=+1",
        "max-age=1.5",
        "max-age=1 2",
        "max-age=\"1",
        "max-age=\"1\"x",
        "max-age=10; max-age=20",
        "max-age=10; includeSubDomains; includesubdomains",
        "max-age=10; includeSubDomains=true",
        "max-age=10; foo=bar; foo=baz",
        "max-age=10, includeSubDomains",
        "max-age=10; =x",
        "max-age=10; a b",
        "max-age=10; \u{e9}",
    ] {
        assert_eq!(parse(bad), Err(Refused::Syntax), "{bad:?}");
    }
}

/// A `max-age` of any size is read, and held to two years; a header of any
/// length is refused before it is read.
#[test]
fn a_huge_max_age_is_held_to_two_years_and_a_huge_header_is_refused() {
    assert_eq!(parse("max-age=63072000").unwrap().max_age, MAX_AGE_CAP);
    assert_eq!(parse("max-age=63072001").unwrap().max_age, MAX_AGE_CAP);
    assert_eq!(
        parse("max-age=99999999999999999999999999").unwrap().max_age,
        MAX_AGE_CAP
    );
    assert_eq!(
        parse(&format!("max-age={}", "9".repeat(2100))),
        Err(Refused::TooLong)
    );
    assert_eq!(
        parse(&format!("max-age=1; x={}", "a".repeat(3000))),
        Err(Refused::TooLong)
    );
    // Within the length, a number of 1,900 digits is still a number.
    assert_eq!(
        parse(&format!("max-age={}", "9".repeat(1900)))
            .unwrap()
            .max_age,
        MAX_AGE_CAP
    );
}

/// 8.1: the header counts only from secure transport without certificate
/// errors, from a host name; only the first line counts.
#[test]
fn only_a_secure_clean_answer_from_a_host_name_is_noted() {
    let sts = h(&[("strict-transport-security", "max-age=100")]);
    let mut s = Store::new();
    assert_eq!(
        s.note("example.test", &sts, false, false, NOW),
        Err(Refused::Insecure)
    );
    assert_eq!(
        s.note("example.test", &sts, true, true, NOW),
        Err(Refused::CertErrors)
    );
    for ip in [
        "192.0.2.1",
        "127.0.0.1",
        "[::1]",
        "::1",
        "2001:db8::1",
        "1.2.3.4.",
        "0x7f.1",
        "300.1.1.1",
        "1",
    ] {
        assert_eq!(
            s.note(ip, &sts, true, false, NOW),
            Err(Refused::IpHost),
            "{ip}"
        );
    }
    for name in [
        "",
        ".",
        "a..b",
        "-.a",
        "a b",
        "a/b",
        "ex\u{e9}.test",
        "a@b",
        &"a".repeat(64),
        &format!("{}.test", "a.".repeat(130)),
    ] {
        assert!(s.note(name, &sts, true, false, NOW).is_err(), "{name:?}");
    }
    assert_eq!(
        s.note("example.test", &h(&[]), true, false, NOW),
        Err(Refused::Absent)
    );
    assert!(s.is_empty());
    // Two lines: the first is read, the second not, even when the first is bad.
    let two = h(&[
        ("strict-transport-security", "max-age=100"),
        ("strict-transport-security", "max-age=1"),
    ]);
    s.note("example.test", &two, true, false, NOW).unwrap();
    assert!(s.is_known("example.test", NOW + 99));
    assert!(!s.is_known("example.test", NOW + 100));
    let bad_first = h(&[
        ("strict-transport-security", "nonsense"),
        ("strict-transport-security", "max-age=100"),
    ]);
    assert_eq!(
        s.note("other.test", &bad_first, true, false, NOW),
        Err(Refused::Syntax)
    );
    assert!(!s.is_known("other.test", NOW));
}

/// 8.2: a host matches itself, and a parent domain that has `includeSubDomains`
/// matches its subdomains; a name that only ends alike does not match.
#[test]
fn a_known_host_and_its_subdomains() {
    let mut s = Store::new();
    s.note(
        "example.test",
        &h(&[(
            "strict-transport-security",
            "max-age=100; includeSubDomains",
        )]),
        true,
        false,
        NOW,
    )
    .unwrap();
    s.note(
        "plain.test",
        &h(&[("strict-transport-security", "max-age=100")]),
        true,
        false,
        NOW,
    )
    .unwrap();
    for yes in [
        "example.test",
        "EXAMPLE.test.",
        "www.example.test",
        "a.b.c.example.test",
        "plain.test",
    ] {
        assert!(s.is_known(yes, NOW), "{yes}");
    }
    for no in [
        "test",
        "badexample.test",
        "example.test.evil.test",
        "www.plain.test",
        "example.tes",
        "",
        "192.0.2.1",
    ] {
        assert!(!s.is_known(no, NOW), "{no}");
    }
    assert!(!s.is_known("example.test", NOW + 100));
}

/// 6.1.1 and 8.1: `max-age=0` makes the host no longer known; a later header
/// replaces the earlier one, `includeSubDomains` with it.
#[test]
fn zero_forgets_and_a_later_header_replaces() {
    let mut s = Store::new();
    let note = |s: &mut Store, v: &str, at| {
        s.note(
            "example.test",
            &h(&[("strict-transport-security", v)]),
            true,
            false,
            at,
        )
        .unwrap()
    };
    note(&mut s, "max-age=100; includeSubDomains", NOW);
    assert!(s.is_known("a.example.test", NOW));
    note(&mut s, "max-age=100", NOW + 1);
    assert!(!s.is_known("a.example.test", NOW + 1));
    assert!(s.is_known("example.test", NOW + 1));
    note(&mut s, "max-age=0", NOW + 2);
    assert!(!s.is_known("example.test", NOW + 2));
    assert!(s.is_empty());
}

/// 8.3: `http` becomes `https` and port 80, named or not, becomes 443; any other
/// port is kept; a host that is not known is left alone.
#[test]
fn a_known_host_is_upgraded() {
    let mut s = Store::new();
    s.note(
        "example.test",
        &h(&[(
            "strict-transport-security",
            "max-age=100; includeSubDomains",
        )]),
        true,
        false,
        NOW,
    )
    .unwrap();
    let up = |url: &str| upgrade_url(&s, url, NOW);
    assert_eq!(up("http://example.test/a"), Upgrade::Secure { port: None });
    assert_eq!(
        up("http://example.test:80/a"),
        Upgrade::Secure { port: None }
    );
    assert_eq!(
        up("http://example.test:8080/a"),
        Upgrade::Secure { port: Some(8080) }
    );
    assert_eq!(
        up("http://user@sub.example.test:81/a"),
        Upgrade::Secure { port: Some(81) }
    );
    assert_eq!(up("ws://example.test/chat"), Upgrade::Secure { port: None });
    assert_eq!(up("https://example.test/a"), Upgrade::No);
    assert_eq!(up("http://other.test/a"), Upgrade::No);
    assert_eq!(up("http://192.0.2.1/a"), Upgrade::No);
    assert_eq!(up("ftp://example.test/a"), Upgrade::No);
    assert_eq!(up("not a url"), Upgrade::No);
    assert_eq!(up("http://example.test.evil.test/"), Upgrade::No);
    // After it ends, no more.
    assert_eq!(
        upgrade_url(&s, "http://example.test/", NOW + 100),
        Upgrade::No
    );
}

/// 8.4 and 12.1: for a known host a certificate error is not clicked through.
#[test]
fn no_click_through_for_a_known_host() {
    let mut s = Store::new();
    assert!(s.may_click_through("example.test", NOW));
    s.note(
        "example.test",
        &h(&[("strict-transport-security", "max-age=100")]),
        true,
        false,
        NOW,
    )
    .unwrap();
    assert!(!s.may_click_through("example.test", NOW));
    assert!(s.may_click_through("example.test", NOW + 100));
}

/// The store holds [`MAX_HOSTS`] hosts, the one ending first going first, and
/// a saved copy is held to the same bounds.
#[test]
fn the_store_is_bounded() {
    let mut s = Store::new();
    for n in 0..MAX_HOSTS + 50 {
        let sts = h(&[(
            "strict-transport-security",
            &format!("max-age={}", 1000 + n),
        )]);
        s.note(&format!("h{n}.test"), &sts, true, false, NOW)
            .unwrap();
    }
    assert_eq!(s.len(), MAX_HOSTS);
    assert!(!s.is_known("h0.test", NOW));
    assert!(s.is_known(&format!("h{}.test", MAX_HOSTS + 49), NOW));
    let mut r = Store::new();
    for (host, expires, sub) in s.entries() {
        r.restore(host, expires, sub, NOW);
    }
    assert_eq!(r.len(), MAX_HOSTS);
    // A saved entry from a bad file: far in the future, past, or no host name.
    let mut r = Store::new();
    r.restore("far.test", u64::MAX, false, NOW);
    r.restore("past.test", NOW, false, NOW);
    r.restore("192.0.2.1", NOW + 5, false, NOW);
    r.restore("", NOW + 5, false, NOW);
    assert_eq!(r.len(), 1);
    assert_eq!(r.entries().next().unwrap().1, NOW + MAX_AGE_CAP);
    assert!(!r.is_known("far.test", u64::MAX));
}

#[test]
fn host_names_have_one_form() {
    assert_eq!(
        normalize_host("WWW.Example.TEST."),
        Ok("www.example.test".into())
    );
    assert_eq!(normalize_host("a_b.test"), Ok("a_b.test".into()));
    assert_eq!(
        normalize_host("xn--bcher-kva.test"),
        Ok("xn--bcher-kva.test".into())
    );
    assert_eq!(normalize_host("1.2.3"), Err(Refused::IpHost));
    assert_eq!(normalize_host("a.1"), Err(Refused::IpHost));
    assert_eq!(normalize_host("a1.test"), Ok("a1.test".into()));
}

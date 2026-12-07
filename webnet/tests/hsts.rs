//! RFC 6797, section by section.
mod common;
use common::h;
use webnet::hsts::{
    self, MAX_AGE_CAP, Policy, Refused, Store, Upgrade, normalize_host, parse, upgrade_url,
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
    assert_eq!(up("not a url"), Upgrade::Unreadable);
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

fn note(s: &mut Store, host: &str, v: &str, at: u64) -> Result<hsts::Policy, Refused> {
    s.note(
        host,
        &h(&[("strict-transport-security", v)]),
        true,
        false,
        at,
    )
}

/// HIGH 6: a page that gets a certificate for many names cannot push the
/// person's own sites out: a domain holds 64 hosts, and a full store makes room
/// from its largest bucket, which is the flood's.
#[test]
fn an_injected_flood_cannot_flush_known_hosts() {
    let mut s = Store::new();
    note(&mut s, "bank.test", "max-age=100", NOW).unwrap();
    note(&mut s, "mail.test", "max-age=100; includeSubDomains", NOW).unwrap();
    note(&mut s, "shop.co.uk", "max-age=100", NOW).unwrap();
    for n in 0..hsts::MAX_PER_DOMAIN {
        note(&mut s, &format!("h{n}.evil.test"), "max-age=63072000", NOW).unwrap();
    }
    assert_eq!(
        note(&mut s, "extra.evil.test", "max-age=63072000", NOW),
        Err(Refused::DomainFull)
    );
    assert!(note(&mut s, "h0.evil.test", "max-age=63072000", NOW + 1).is_ok());
    // Many domains: the store fills and stays full, and takes new hosts by
    // dropping the flood's, not the person's.
    for d in 0..40 {
        for n in 0..hsts::MAX_PER_DOMAIN {
            let host = format!("h{n}.d{d}.test");
            note(&mut s, &host, "max-age=63072000", NOW + 2).unwrap();
            assert!(s.len() <= hsts::MAX_HOSTS);
        }
    }
    assert_eq!(s.len(), hsts::MAX_HOSTS);
    for known in ["bank.test", "www.mail.test", "shop.co.uk"] {
        assert!(s.is_known(known, NOW + 50), "{known}");
    }
    assert_eq!(
        s.upgrade("http", "bank.test", None, NOW + 50),
        Upgrade::Secure { port: None }
    );
    // A known host may be updated, or forgotten, in a full store.
    assert!(note(&mut s, "bank.test", "max-age=200", NOW + 3).is_ok());
    assert!(note(&mut s, "bank.test", "max-age=0", NOW + 4).is_ok());
    assert!(!s.is_known("bank.test", NOW + 5));
}

/// MEDIUM B: under a multi-label public suffix each registered name has its own
/// bucket, so one `.co.uk` site cannot lock the rest out.
#[test]
fn a_public_suffix_is_not_one_bucket() {
    let mut s = Store::new();
    for n in 0..hsts::MAX_PER_DOMAIN {
        note(&mut s, &format!("h{n}.evil.co.uk"), "max-age=1000", NOW).unwrap();
    }
    assert_eq!(
        note(&mut s, "x.evil.co.uk", "max-age=1000", NOW),
        Err(Refused::DomainFull)
    );
    for host in [
        "bank.co.uk",
        "www.shop.co.uk",
        "a.com.au",
        "b.co.jp",
        "tenant.github.io",
        "other.github.io",
        "x.herokuapp.com",
        "y.herokuapp.com",
    ] {
        note(&mut s, host, "max-age=1000", NOW).unwrap_or_else(|e| panic!("{host}: {e:?}"));
    }
    // And a name that is a suffix itself, or one label, is its own bucket.
    note(&mut s, "co.uk", "max-age=1000", NOW).unwrap();
    note(&mut s, "localhost", "max-age=1000", NOW).unwrap();
    // The tenants of one shared host are separate buckets too.
    for n in 0..hsts::MAX_PER_DOMAIN {
        note(&mut s, &format!("h{n}.big.github.io"), "max-age=1000", NOW).unwrap();
    }
    assert!(note(&mut s, "other2.github.io", "max-age=1000", NOW).is_ok());
}

/// MEDIUM B: a store filled with cheap domains, each at its cap, still takes a
/// new host, by dropping one from the largest bucket.
#[test]
fn a_full_store_still_takes_a_new_host() {
    let mut s = Store::new();
    for d in 0..16 {
        for n in 0..hsts::MAX_PER_DOMAIN {
            note(&mut s, &format!("h{n}.d{d}.test"), "max-age=63072000", NOW).unwrap();
        }
    }
    assert_eq!(s.len(), hsts::MAX_HOSTS);
    note(&mut s, "fresh.test", "max-age=100", NOW).unwrap();
    assert_eq!(s.len(), hsts::MAX_HOSTS);
    assert!(s.is_known("fresh.test", NOW + 1));
    assert!(s.is_known("fresh.test", NOW + 99));
    // One went from a bucket of 64, never from one of 1.
    let known = |d: usize| {
        (0..hsts::MAX_PER_DOMAIN)
            .filter(|n| s.is_known(&format!("h{n}.d{d}.test"), NOW + 1))
            .count()
    };
    let lost: usize = (0..16).map(|d| hsts::MAX_PER_DOMAIN - known(d)).sum();
    assert_eq!(lost, 1);
}

/// LOW H: every trailing dot is one, so a name is not read as a different one.
#[test]
fn trailing_dots_do_not_hide_a_known_host() {
    let mut s = Store::new();
    note(
        &mut s,
        "example.test",
        "max-age=100; includeSubDomains",
        NOW,
    )
    .unwrap();
    for host in [
        "example.test.",
        "example.test..",
        "www.example.test...",
        "EXAMPLE.TEST..",
    ] {
        assert!(s.is_known(host, NOW), "{host}");
        assert_eq!(
            s.upgrade("http", host, None, NOW),
            Upgrade::Secure { port: None },
            "{host}"
        );
    }
    assert!(!s.is_known("example.test.x", NOW));
}

/// HIGH 6: a host a known parent already covers, for as long, is not kept.
#[test]
fn a_host_a_parent_covers_is_not_kept() {
    let mut s = Store::new();
    note(
        &mut s,
        "example.test",
        "max-age=1000; includeSubDomains",
        NOW,
    )
    .unwrap();
    note(&mut s, "a.example.test", "max-age=500", NOW).unwrap();
    note(
        &mut s,
        "b.a.example.test",
        "max-age=1000; includeSubDomains",
        NOW,
    )
    .unwrap();
    assert_eq!(s.len(), 1);
    assert!(s.is_known("a.example.test", NOW + 10));
    // Longer than the parent: kept, since the parent ends first. A parent that
    // has no `includeSubDomains` covers nothing.
    note(&mut s, "c.example.test", "max-age=2000", NOW).unwrap();
    assert_eq!(s.len(), 2);
    note(&mut s, "plain.test", "max-age=1000", NOW).unwrap();
    note(&mut s, "x.plain.test", "max-age=10", NOW).unwrap();
    assert_eq!(s.len(), 4);
}

/// The store keeps what a saved copy says, to the same bounds; a saved entry from a
/// bad file is held to them.
#[test]
fn a_saved_copy_is_held_to_the_bounds() {
    let mut s = Store::new();
    for d in 0..30 {
        for n in 0..hsts::MAX_PER_DOMAIN {
            let _ = note(&mut s, &format!("h{n}.d{d}.test"), "max-age=1000", NOW);
        }
    }
    assert_eq!(s.len(), hsts::MAX_HOSTS);
    let mut r = Store::new();
    for (host, expires, sub) in s.entries() {
        r.restore(host, expires, sub, NOW);
    }
    assert_eq!(r.len(), hsts::MAX_HOSTS);
    let mut r = Store::new();
    r.restore("far.test", u64::MAX, false, NOW);
    r.restore("past.test", NOW, false, NOW);
    r.restore("192.0.2.1", NOW + 5, false, NOW);
    r.restore("", NOW + 5, false, NOW);
    assert_eq!(r.len(), 1);
    assert_eq!(r.entries().next().unwrap().1, NOW + MAX_AGE_CAP);
    assert!(!r.is_known("far.test", u64::MAX));
}

/// HIGH 5: a subdomain this store would not keep is still under a parent that
/// asked for its subdomains, so it is upgraded, not sent in the clear.
#[test]
fn a_subdomain_of_a_known_host_is_known_whatever_its_labels_look_like() {
    let mut s = Store::new();
    note(
        &mut s,
        "example.test",
        "max-age=100; includeSubDomains",
        NOW,
    )
    .unwrap();
    for sub in [
        "-x.example.test",
        "x-.example.test",
        "a..example.test",
        "a b.example.test",
        "x_y.example.test",
        "\u{e9}.example.test",
        "ex\tample.example.test",
        ".example.test",
        "A.B.EXAMPLE.TEST.",
        "xn--.example.test",
        &format!("{}.example.test", "a".repeat(70)),
    ] {
        assert!(s.is_known(sub, NOW), "{sub:?}");
        assert_eq!(
            s.upgrade("http", sub, None, NOW),
            Upgrade::Secure { port: None },
            "{sub:?}"
        );
    }
    // Not under it, and addresses, are not.
    for no in [
        "-x.example.tes",
        "example.test.-x",
        "x",
        "",
        "192.0.2.1",
        "0x7f000001",
        "[::1]",
        "::1",
    ] {
        assert!(!s.is_known(no, NOW), "{no:?}");
    }
    assert!(!s.is_known(&"a.".repeat(2000), NOW));
}

/// MEDIUM 9: a URL this crate cannot read is not "no upgrade".
#[test]
fn a_url_that_cannot_be_read_is_not_sent_as_it_is() {
    let s = Store::new();
    for bad in [
        "http:\\\\bank.test\\",
        "http://ba\tnk.test/",
        "http://bank.test\\@evil.test/",
        "http://\u{e9}.test/",
        "http://bank.test:99999/",
        "http://bank .test/",
        "HTTP://[::1/",
        " http://bank.test/",
        "http://",
        "ws:bank.test",
        "",
        "bank.test",
    ] {
        assert_eq!(upgrade_url(&s, bad, NOW), Upgrade::Unreadable, "{bad:?}");
    }
    assert_eq!(upgrade_url(&s, "https://bank.test/", NOW), Upgrade::No);
    assert_eq!(upgrade_url(&s, "http://bank.test/", NOW), Upgrade::No);
    assert_eq!(upgrade_url(&s, "http://192.0.2.1/", NOW), Upgrade::No);
    assert_eq!(upgrade_url(&s, "data:text/plain,x", NOW), Upgrade::No);
    assert_eq!(
        s.upgrade("http", &"a".repeat(2000), None, NOW),
        Upgrade::Unreadable
    );
}

/// LOW 16: a header of too many directives is ignored, never read short.
#[test]
fn too_many_directives_ignore_the_header() {
    let list = |n: usize| (0..n).map(|i| format!(";d{i}")).collect::<String>();
    let many = format!("max-age=100{}", list(200));
    assert_eq!(parse(&many), Err(Refused::TooMany));
    let fits = format!("max-age=100{}", list(100));
    assert_eq!(parse(&fits), Ok(policy(100, false)));
}

/// LOW 17: a single-label hex address is an address.
#[test]
fn a_hex_address_is_not_a_host() {
    for ip in [
        "0x7f000001",
        "0X7F000001",
        "a.0x7f",
        "0x",
        "127.1",
        "1.2.3.4",
    ] {
        assert_eq!(normalize_host(ip), Err(Refused::IpHost), "{ip}");
    }
    assert_eq!(normalize_host("0xhost.test"), Ok("0xhost.test".into()));
    assert_eq!(normalize_host("host.0xg"), Ok("host.0xg".into()));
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

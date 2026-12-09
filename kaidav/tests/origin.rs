//! Where a principal or a home set may be (iCloud puts them on another
//! host), and what a path may look like once it is resolved.

mod common;
use common::*;
use kaidav::discovery::{self, Place};
use kaidav::{Base, Error, Fault};

fn prop(set: &str, href: &str) -> String {
    wrap(&format!(
        "<D:response><D:href>/</D:href><D:propstat><D:prop><{set}><D:href>{href}</D:href></{set}></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    ))
}

const SETS: [&str; 3] = [
    "D:current-user-principal",
    "C:calendar-home-set",
    "A:addressbook-home-set",
];

#[test]
fn a_principal_or_home_on_another_https_host_is_reported_as_a_url() {
    for set in SETS {
        let m = ms(&prop(
            set,
            "https://p42-caldav.icloud.com:443/1234567/principal/",
        ))
        .unwrap();
        let p = m.responses[0].found().next().unwrap();
        let url = p
            .principal_url
            .iter()
            .chain(&p.calendar_home_urls)
            .chain(&p.addressbook_home_urls)
            .collect::<Vec<_>>();
        // The default port is dropped, the path is as given.
        assert_eq!(
            url,
            ["https://p42-caldav.icloud.com/1234567/principal/"],
            "{set}"
        );
        assert!(
            p.principal.is_none() && p.calendar_home.is_empty() && p.addressbook_home.is_empty()
        );
        // Another port is kept.
        let m = ms(&prop(set, "https://P7-contacts.icloud.com:8443/a/../b/")).unwrap();
        let p = m.responses[0].found().next().unwrap();
        assert!(
            p.principal_url
                .iter()
                .chain(&p.calendar_home_urls)
                .chain(&p.addressbook_home_urls)
                .all(|u| u == "https://p7-contacts.icloud.com:8443/b/")
        );
    }
}

#[test]
fn an_icloud_shaped_discovery() {
    let b = Base::parse("https://caldav.icloud.com/").unwrap();
    let l = lim();
    // Step 1: the principal is on the origin asked.
    let m = ms_with(
        &b,
        &l,
        &prop("D:current-user-principal", "/1234567/principal/"),
    )
    .unwrap();
    assert_eq!(
        discovery::principal(&m).unwrap(),
        Place::Path("/1234567/principal/".into())
    );
    // Step 2: the home set is on another host, and the reply still reads.
    let reply = wrap(
        "<D:response><D:href>/1234567/principal/</D:href><D:propstat><D:prop>\
         <C:calendar-home-set><D:href>https://p42-caldav.icloud.com:443/1234567/calendars</D:href></C:calendar-home-set>\
         <D:displayname>Alice</D:displayname></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
    );
    let m = ms_with(&b, &l, &reply).unwrap();
    let homes = discovery::homes(&m, false, &l).unwrap();
    assert_eq!(
        homes,
        [Place::Url(
            "https://p42-caldav.icloud.com/1234567/calendars".into()
        )]
    );
    // The caller decides: it makes a base of it and goes on there.
    let Place::Url(url) = &homes[0] else { panic!() };
    let there = Base::parse(url).unwrap();
    assert_eq!(
        (there.authority(), there.path()),
        ("p42-caldav.icloud.com", "/1234567/calendars")
    );
    let r = discovery::collections_request(&there, there.path(), &l).unwrap();
    assert_eq!(r.url.authority(), "p42-caldav.icloud.com");
    // Members, though, never leave the origin they were asked of.
    let member = wrap(&member(
        "https://p42-caldav.icloud.com/1234567/calendars/a.ics",
        "e",
    ));
    assert_eq!(
        ms_with(&b, &l, &member).unwrap_err(),
        Error::Href(Fault::Origin)
    );
    // And a calendar-home-set on the same host as a path still is one.
    let m = ms_with(
        &b,
        &l,
        &prop("C:calendar-home-set", "https://caldav.icloud.com/home/"),
    )
    .unwrap();
    assert_eq!(
        discovery::homes(&m, false, &l).unwrap(),
        [Place::Path("/home/".into())]
    );
}

#[test]
fn an_external_url_is_https_without_user_info_and_a_clean_href() {
    let cases: &[(&str, Fault)] = &[
        ("http://p42-caldav.icloud.com/x", Fault::Scheme),
        ("ftp://p42-caldav.icloud.com/x", Fault::Scheme),
        ("javascript:alert(1)", Fault::Scheme),
        ("https://user@p42-caldav.icloud.com/x", Fault::Origin),
        ("https://user:pw@p42-caldav.icloud.com/x", Fault::Origin),
        ("//p42-caldav.icloud.com/x", Fault::Origin),
        ("https:/x", Fault::Origin),
        ("https://p42-caldav.icloud.com/x#f", Fault::Fragment),
        ("https://p42-caldav.icloud.com/a b", Fault::BadChar),
        ("https://p42-caldav.icloud.com/a%00b", Fault::BadEscape),
        ("https://p42-caldav.icloud.com/..", Fault::EscapesRoot),
        (
            "https://p42-caldav.icloud.com//evil.example.com/x",
            Fault::Origin,
        ),
        ("https://p42-caldav.icloud.com:99999/x", Fault::Origin),
        ("https://:443/x", Fault::Origin),
        ("https://exa mple.com/x", Fault::BadChar),
    ];
    for set in SETS {
        for (href, why) in cases {
            assert_eq!(
                ms(&prop(set, href)).unwrap_err(),
                Error::Href(*why),
                "{set} {href}"
            );
        }
    }
    // Over the length cap.
    let long = format!("https://p42-caldav.icloud.com/{}", "a".repeat(2100));
    assert!(matches!(
        ms(&prop(SETS[1], &long)).unwrap_err(),
        Error::TooLong { .. }
    ));
    // The same cap on how many.
    let hs: String = (0..17)
        .map(|i| format!("<D:href>https://h{i}.icloud.com/x</D:href>"))
        .collect();
    let m = wrap(&format!(
        "<D:response><D:href>/a</D:href><D:propstat><D:prop><C:calendar-home-set>{hs}</C:calendar-home-set></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    ));
    assert_eq!(
        ms(&m).unwrap_err(),
        Error::TooMany {
            what: "values in a set",
            max: 16
        }
    );
}

#[test]
fn a_resolved_path_never_starts_with_two_slashes() {
    let b = base();
    for href in [
        "https://cal.example.com//evil.example.com/x",
        "/.//evil.example.com/x",
        "/%2e//evil.example.com/x",
        "/%2E/%2e/./evil.example.com/x",
        "..//evil.example.com/x",
        "//cal.example.com//evil.example.com/x",
        "/a/..//evil.example.com/x",
        "/././/x",
    ] {
        let r = b.resolve(href, 4096);
        assert!(
            r.as_ref().map_or(true, |p| !p.starts_with("//")),
            "{href} {r:?}"
        );
    }
    // The same for a base URL and what is made from it.
    for url in [
        "https://cal.example.com//evil.example.com/x",
        "https://cal.example.com/.//evil.example.com/x",
        "https://cal.example.com/a/..//x",
    ] {
        assert_eq!(
            Base::parse(url).unwrap_err(),
            Error::Href(Fault::Origin),
            "{url}"
        );
    }
    // A double slash inside a path is a path.
    assert_eq!(b.resolve("/a//b", 99).unwrap(), "/a//b");
    assert_eq!(b.resolve("/a/.//b", 99).unwrap(), "/a//b");
}

#[test]
fn escapes_are_written_in_upper_case() {
    let b = base();
    assert_eq!(
        b.resolve("/a%2fb%c3%a9/%e2%9c%93.ics", 99).unwrap(),
        "/a%2Fb%C3%A9/%E2%9C%93.ics"
    );
    assert_eq!(b.resolve("/a%2Fb", 99).unwrap(), "/a%2Fb");
    assert_eq!(b.resolve("/a?q=%2f%2F", 99).unwrap(), "/a?q=%2F%2F");
    assert_eq!(b.resolve("/100%25", 99).unwrap(), "/100%25");
}

/// An escape of a character a path may hold as itself, and that means
/// nothing in one (letters, digits, `-._~`, `:`, `@`), is written as the
/// character: `%40` and `@` are one path. What only an escape can say (a
/// slash, a percent, a space, a sub-delimiter) stays escaped, and the query
/// is left as it is but for the case.
#[test]
fn escapes_of_plain_characters_are_written_plain() {
    let b = base();
    assert_eq!(
        b.resolve("/dav/u%40x/%7e%2D%2e%5F%3a%41z.ics", 99).unwrap(),
        "/dav/u@x/~-._:Az.ics"
    );
    assert_eq!(b.resolve("/u%40x/", 99), b.resolve("/u@x/", 99));
    assert_eq!(
        b.resolve("/a%2fb%25%20%3b%2B?q=%40%3a", 99).unwrap(),
        "/a%2Fb%25%20%3B%2B?q=%40%3A"
    );
    assert_eq!(
        Base::parse("https://cal.example.com/dav/u%40x/")
            .unwrap()
            .path(),
        "/dav/u@x/"
    );
}

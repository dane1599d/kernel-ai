//! The server is the adversary: each of these is a named error, never a
//! panic, and what comes out of a damaged reply keeps its invariants.

mod common;
use common::*;
use kaidav::request::{self, Component, Match, Prop};
use kaidav::{Base, Condition, Error, Fault, Limits, SyncState, parse_multistatus};

fn one(href: &str) -> String {
    let esc = href
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    wrap(&member(&esc, "e"))
}

fn is_href(e: Error, f: Fault) {
    assert_eq!(e, Error::Href(f));
}

#[test]
fn hrefs_that_leave_the_origin() {
    let cases: &[(&str, Fault)] = &[
        ("https://evil.example.com/x", Fault::Origin),
        ("https://cal.example.com.evil.com/x", Fault::Origin),
        ("https://cal.example.com:8443/x", Fault::Origin),
        ("//evil.example.com/x", Fault::Origin),
        ("https://user@cal.example.com/x", Fault::Origin),
        ("https://cal.example.com@evil.com/x", Fault::Origin),
        ("https:/x", Fault::Origin),
        ("http://cal.example.com/x", Fault::Scheme),
        ("ftp://cal.example.com/x", Fault::Scheme),
        ("javascript:alert(1)", Fault::Scheme),
        ("file:///etc/passwd", Fault::Scheme),
        ("/../x", Fault::EscapesRoot),
        ("/a/../../x", Fault::EscapesRoot),
        ("/a/%2e%2e/%2E%2e/x", Fault::EscapesRoot),
        ("../../../x", Fault::EscapesRoot),
        ("/x#frag", Fault::Fragment),
        ("/a b", Fault::BadChar),
        ("/a\\b", Fault::BadChar),
        ("/a\"b", Fault::BadChar),
        ("/a<b>", Fault::BadChar),
        ("/caf\u{e9}", Fault::BadChar),
        ("/a%zz", Fault::BadChar),
        ("/a%4", Fault::BadChar),
        ("/a\tb", Fault::BadChar),
        ("/a%00b", Fault::BadEscape),
        ("/a%0d%0aHost:x", Fault::BadEscape),
        ("/a%0Ab", Fault::BadEscape),
    ];
    for (href, why) in cases {
        // Where it appears in a reply, and in a request.
        is_href(ms(&one(href)).unwrap_err(), *why);
        is_href(
            request::delete(&base(), href, "\"e\"", &lim()).unwrap_err(),
            *why,
        );
        is_href(base().resolve(href, 4096).unwrap_err(), *why);
    }
    for href in ["", " ", "\n"] {
        assert!(ms(&one(href)).is_err());
    }
    // The empty one is a bad char too.
    is_href(base().resolve("", 9).unwrap_err(), Fault::BadChar);
    // Over the length cap.
    let long = format!("/{}", "a".repeat(2048));
    let too_long = Error::TooLong {
        what: "href",
        max: 2048,
    };
    assert_eq!(ms(&one(&long)).unwrap_err(), too_long);
    assert_eq!(base().resolve(&long, 2048).unwrap_err(), too_long);
    let l = Limits {
        max_href: 4000,
        ..lim()
    };
    assert!(ms_with(&base(), &l, &one(&long)).is_ok());
}

#[test]
fn hrefs_in_principal_and_home_set_are_checked_too() {
    for set in [
        "D:current-user-principal",
        "C:calendar-home-set",
        "A:addressbook-home-set",
    ] {
        let m = wrap(&format!(
            "<D:response><D:href>/</D:href><D:propstat><D:prop><{set}><D:href>https://evil.example.com/x</D:href></{set}></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        ));
        is_href(ms(&m).unwrap_err(), Fault::Origin);
    }
}

#[test]
fn multiget_hrefs_are_checked_before_a_request_is_built() {
    let hrefs = ["/dav/a.ics", "https://evil.example.com/b.ics"];
    is_href(
        request::multiget(&base(), "/dav/", false, &hrefs, &[Prop::GetEtag], &lim()).unwrap_err(),
        Fault::Origin,
    );
    assert!(request::multiget(&base(), "/dav/", false, &[], &[Prop::GetEtag], &lim()).is_err());
    // A path that splits the request, in every place a path goes.
    let bad = "/dav/x\r\nHost: evil";
    is_href(
        request::propfind(&base(), bad, request::Depth::One, &[Prop::GetEtag], &lim()).unwrap_err(),
        Fault::BadChar,
    );
    is_href(
        request::sync_collection(&base(), bad, None, None, &[Prop::GetEtag], &lim()).unwrap_err(),
        Fault::BadChar,
    );
    is_href(
        request::put(
            &base(),
            bad,
            false,
            ICS_A.as_bytes(),
            Condition::Create,
            &lim(),
        )
        .unwrap_err(),
        Fault::BadChar,
    );
}

#[test]
fn counts_past_a_cap() {
    let l = Limits {
        max_responses: 100,
        ..lim()
    };
    let rows: String = (0..101)
        .map(|i| member(&format!("/dav/{i}.ics"), "e"))
        .collect();
    assert_eq!(
        ms_with(&base(), &l, &wrap(&rows)).unwrap_err(),
        Error::TooMany {
            what: "responses",
            max: 100
        }
    );
    let rows: String = (0..100)
        .map(|i| member(&format!("/dav/{i}.ics"), "e"))
        .collect();
    assert_eq!(
        ms_with(&base(), &l, &wrap(&rows)).unwrap().responses.len(),
        100
    );
    // Propstats in one response.
    let ps = "<D:propstat><D:prop/><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>";
    let m = wrap(&format!(
        "<D:response><D:href>/a</D:href>{}</D:response>",
        ps.repeat(17)
    ));
    assert_eq!(
        ms(&m).unwrap_err(),
        Error::TooMany {
            what: "propstats",
            max: 16
        }
    );
    // Hrefs in a home set, and components.
    let hs: String = (0..17)
        .map(|i| format!("<D:href>/h{i}/</D:href>"))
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
    // Elements, known or not.
    let l = Limits {
        max_elements: 1000,
        ..lim()
    };
    let m = wrap(&format!(
        "<D:response><D:href>/a</D:href><D:status>HTTP/1.1 200 OK</D:status>{}</D:response>",
        "<x:y xmlns:x=\"u\"/>".repeat(1000)
    ));
    assert_eq!(
        ms_with(&base(), &l, &m).unwrap_err(),
        Error::TooMany {
            what: "elements",
            max: 1000
        }
    );
    // A multiget past the cap.
    let many: Vec<String> = (0..11).map(|i| format!("/dav/{i}.ics")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let l = Limits {
        max_responses: 10,
        ..lim()
    };
    assert_eq!(
        request::multiget(&base(), "/dav/", false, &many, &[Prop::GetEtag], &l).unwrap_err(),
        Error::TooMany {
            what: "hrefs",
            max: 10
        }
    );
    // A body past the cap, either way.
    let l = Limits {
        max_body: 100,
        ..lim()
    };
    assert_eq!(
        ms_with(&base(), &l, &wrap(&rows)).unwrap_err(),
        Error::TooLong {
            what: "body",
            max: 100
        }
    );
    assert!(
        request::put(
            &base(),
            "/dav/a.ics",
            false,
            ICS_A.as_bytes(),
            Condition::Create,
            &l
        )
        .is_err()
    );
    let props = vec![Prop::GetEtag; 2];
    assert!(request::propfind(&base(), "/dav/", request::Depth::Zero, &props, &lim()).is_err());
}

#[test]
fn deep_nesting() {
    let deep = |n: usize| {
        wrap(&format!(
            "<D:response><D:href>/a</D:href><D:status>HTTP/1.1 200 OK</D:status>{}{}</D:response>",
            "<x:a xmlns:x=\"u\">".repeat(n),
            "</x:a>".repeat(n)
        ))
    };
    assert_eq!(
        ms(&deep(100_000)).unwrap_err(),
        Error::Xml(kaidoc::Error::TooBig("depth"))
    );
    assert_eq!(
        ms(&deep(40)).unwrap_err(),
        Error::Xml(kaidoc::Error::TooBig("depth"))
    );
    assert!(ms(&deep(20)).is_ok());
    let l = Limits {
        max_depth: 8,
        ..lim()
    };
    assert_eq!(
        ms_with(&base(), &l, &deep(10)).unwrap_err(),
        Error::Xml(kaidoc::Error::TooBig("depth"))
    );
}

#[test]
fn entities_and_other_xml_the_reader_refuses() {
    let bomb = "<?xml version=\"1.0\"?><!DOCTYPE lolz [<!ENTITY lol \"lol\"><!ENTITY lol2 \"&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;\">]><D:multistatus xmlns:D=\"DAV:\"><D:sync-token>&lol2;</D:sync-token></D:multistatus>";
    assert_eq!(ms(bomb).unwrap_err(), Error::Xml(kaidoc::Error::Doctype));
    let xxe =
        "<!DOCTYPE m [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><D:multistatus xmlns:D=\"DAV:\"/>";
    assert_eq!(ms(xxe).unwrap_err(), Error::Xml(kaidoc::Error::Doctype));
    assert_eq!(
        ms(&wrap("<D:sync-token>&lol;</D:sync-token>")).unwrap_err(),
        Error::Xml(kaidoc::Error::BadEntity)
    );
    assert_eq!(
        ms(&wrap("<D:sync-token>&#0;</D:sync-token>")).unwrap_err(),
        Error::Xml(kaidoc::Error::BadEntity)
    );
    for (bytes, why) in [
        (&b"\xff\xfe<a/>"[..], kaidoc::Error::BadUtf8),
        (
            b"<D:multistatus xmlns:D=\"DAV:\"><D:response>",
            kaidoc::Error::Truncated,
        ),
        (
            b"<D:multistatus xmlns:D=\"DAV:\"></D:response>",
            kaidoc::Error::Mismatched,
        ),
    ] {
        assert_eq!(
            parse_multistatus(207, bytes, &base(), &lim()).unwrap_err(),
            Error::Xml(why)
        );
    }
    let nul = "<D:multistatus xmlns:D=\"DAV:\">\u{0}</D:multistatus>";
    assert!(matches!(
        ms(nul).unwrap_err(),
        Error::Xml(kaidoc::Error::Malformed(_))
    ));
    // A reply that is XML and not a multistatus.
    for root in [
        "<html/>",
        "<x:multistatus xmlns:x=\"urn:other\"/>",
        "<multistatus/>",
    ] {
        assert_eq!(ms(root).unwrap_err(), Error::NotMultistatus, "{root}");
    }
    assert!(matches!(
        ms("").unwrap_err(),
        Error::Xml(_) | Error::NotMultistatus
    ));
}

#[test]
fn bad_status_lines() {
    for s in [
        "",
        "200 OK",
        "HTTP/2 200 OK",
        "HTTP/1.1",
        "HTTP/1.1 20 OK",
        "HTTP/1.1 2000 OK",
        "HTTP/1.1 abc OK",
        "HTTP/1.1  200 OK",
        "HTTP/1.1 200OK",
        "HTTP/1.1 099 Low",
        "HTTP/1.1 600 High",
        "http/1.1 200 OK",
        "HTTP/1.1 200 O\u{1}K",
        "HTTP/1.1 +200 OK",
        "HTTP/1.x 200 OK",
        "HTTP/1. 200 OK",
        "HTTP/1.1 200\tOK",
    ] {
        assert_eq!(
            kaidav::multistatus::status_line(s),
            Err(Error::BadStatusLine),
            "{s:?}"
        );
        let inner = format!("<D:response><D:href>/a</D:href><D:status>{s}</D:status></D:response>");
        let want = match s.contains('\u{1}') {
            true => Error::Xml(kaidoc::Error::Malformed("a character XML does not allow")),
            false => Error::BadStatusLine,
        };
        assert_eq!(ms(&wrap(&inner)).unwrap_err(), want, "{s:?}");
    }
    // Not 207 at all.
    for code in [200, 204, 301, 401, 403, 404, 412, 500, 507] {
        assert_eq!(
            parse_multistatus(code, b"<x/>", &base(), &lim()).unwrap_err(),
            Error::Status(code)
        );
    }
}

#[test]
fn shapes_the_protocol_does_not_have() {
    let st = "<D:status>HTTP/1.1 200 OK</D:status>";
    let ps = |p: &str| format!("<D:propstat><D:prop>{p}</D:prop>{st}</D:propstat>");
    let cases: Vec<(String, &str)> = vec![
        (format!("<D:response>{st}</D:response>"), "href"),
        (
            "<D:response><D:href>/a</D:href></D:response>".into(),
            "no status",
        ),
        (
            format!("<D:response><D:href>/a</D:href><D:href>/b</D:href>{st}</D:response>"),
            "two hrefs",
        ),
        (
            format!("<D:response><D:href>/a</D:href>{st}{st}</D:response>"),
            "two statuses",
        ),
        (
            "<D:response><D:href>/a</D:href><D:propstat><D:prop/></D:propstat></D:response>".into(),
            "propstat no status",
        ),
        (
            format!(
                "<D:response><D:href>/a</D:href>{}</D:response>",
                ps("<D:getetag>\"a\"</D:getetag><D:getetag>\"b\"</D:getetag>")
            ),
            "two etags",
        ),
        (
            format!(
                "<D:response><D:href>/a</D:href>{}</D:response>",
                ps("<D:displayname>a<b/></D:displayname>")
            ),
            "element in text",
        ),
        (
            format!("<D:response><D:href>/a<b/></D:href>{st}</D:response>"),
            "element in href",
        ),
        (
            format!("<D:propstat><D:prop/>{st}</D:propstat>"),
            "propstat outside a response",
        ),
    ];
    for (inner, what) in cases {
        assert!(
            matches!(ms(&wrap(&inner)).unwrap_err(), Error::Malformed(_)),
            "{what}"
        );
    }
    assert!(matches!(
        ms(&wrap(
            "<D:sync-token>a</D:sync-token><D:sync-token>b</D:sync-token>"
        ))
        .unwrap_err(),
        Error::Malformed(_)
    ));
    // Unknown things are skipped.
    let m = ms(&wrap(&format!("<D:response><D:href>/a</D:href>{}<x:extra xmlns:x=\"u\"><x:deep/></x:extra></D:response><D:responsedescription>hi</D:responsedescription>", ps("<D:getetag>\"a\"</D:getetag><x:odd xmlns:x=\"u\">1</x:odd>")))).unwrap();
    assert_eq!(m.responses[0].etag(), Some("\"a\""));
}

#[test]
fn writes_with_no_etag() {
    let b = base();
    let l = lim();
    let put = |c| request::put(&b, "/dav/a.ics", false, ICS_A.as_bytes(), c, &l);
    assert_eq!(put(Condition::Replace("")).unwrap_err(), Error::NoEtag);
    assert_eq!(
        request::delete(&b, "/dav/a.ics", "", &l).unwrap_err(),
        Error::NoEtag
    );
    for bad in [
        "abc",
        "W/\"abc\"",
        "\"abc",
        "abc\"",
        "\"a\"b\"",
        "\"a\r\nX: y\"",
        "\"a b\"",
        "*",
        "\"\u{e9}\"",
        "\"a\u{0}\"",
    ] {
        assert_eq!(
            put(Condition::Replace(bad)).unwrap_err(),
            Error::BadEtag,
            "{bad:?}"
        );
        assert_eq!(
            request::delete(&b, "/dav/a.ics", bad, &l).unwrap_err(),
            Error::BadEtag,
            "{bad:?}"
        );
    }
    let long = format!("\"{}\"", "a".repeat(255));
    assert_eq!(put(Condition::Replace(&long)).unwrap_err(), Error::BadEtag);
    assert!(put(Condition::Replace("\"\"")).is_ok());
    // The body must be what it says.
    assert!(matches!(
        request::put(
            &b,
            "/dav/a.ics",
            false,
            b"not a calendar",
            Condition::Create,
            &l
        )
        .unwrap_err(),
        Error::Data(_)
    ));
    assert!(matches!(
        request::put(
            &b,
            "/dav/a.vcf",
            true,
            b"BEGIN:VCARD\nEND:VCALENDAR\n",
            Condition::Create,
            &l
        )
        .unwrap_err(),
        Error::Data(_)
    ));
    // Weak or malformed tags in a reply.
    for bad in ["abc", "\"a", "\"a\"b\"", "W/abc"] {
        let m = wrap(&format!(
            "<D:response><D:href>/a</D:href><D:propstat><D:prop><D:getetag>{bad}</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        ));
        assert_eq!(ms(&m).unwrap_err(), Error::BadEtag, "{bad}");
    }
    let m = wrap(
        "<D:response><D:href>/dav/a</D:href><D:propstat><D:prop><D:getetag>W/\"w\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
    );
    assert_eq!(ms(&m).unwrap().responses[0].etag(), Some("W/\"w\""));
    // A sync reply for a member that has no etag cannot be tracked.
    let m = ms(&wrap("<D:response><D:href>/dav/c/a.ics</D:href><D:propstat><D:prop/><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response><D:sync-token>t</D:sync-token>")).unwrap();
    let mut st = SyncState::new("/dav/c/");
    assert_eq!(st.apply(&m, &l).unwrap_err(), Error::NoEtag);
    assert!(st.token().is_none() && st.items().is_empty());
}

#[test]
fn a_sync_token_over_its_cap() {
    let (b, l) = (base(), lim());
    let cap = l.max_token;
    let ok = "t".repeat(cap);
    let big = "t".repeat(cap + 1);
    assert!(request::sync_collection(&b, "/dav/c/", Some(&ok), None, &[Prop::GetEtag], &l).is_ok());
    for bad in [big.as_str(), "", "a\nb", "a\u{0}b", "a\u{7f}"] {
        assert_eq!(
            request::sync_collection(&b, "/dav/c/", Some(bad), None, &[Prop::GetEtag], &l)
                .unwrap_err(),
            Error::BadToken,
            "{bad:?}"
        );
    }
    // The server's own reply.
    assert!(ms(&wrap(&format!("<D:sync-token>{ok}</D:sync-token>"))).is_ok());
    assert_eq!(
        ms(&wrap(&format!("<D:sync-token>{big}</D:sync-token>"))).unwrap_err(),
        Error::BadToken
    );
    assert_eq!(
        ms(&wrap("<D:sync-token>  </D:sync-token>")).unwrap_err(),
        Error::BadToken
    );
    let prop = format!(
        "<D:response><D:href>/a</D:href><D:propstat><D:prop><D:sync-token>{big}</D:sync-token></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    );
    assert_eq!(ms(&wrap(&prop)).unwrap_err(), Error::BadToken);
    // No token, no apply; and nothing changes.
    let mut st = SyncState::new("/dav/c/");
    assert_eq!(
        st.apply(&ms(&wrap(&member("/dav/c/a.ics", "1"))).unwrap(), &l)
            .unwrap_err(),
        Error::Malformed("no sync-token")
    );
    assert!(st.items().is_empty());
    // A lower cap holds for requests and replies.
    let l = Limits {
        max_token: 8,
        ..lim()
    };
    assert_eq!(
        request::sync_collection(&b, "/dav/c/", Some("123456789"), None, &[Prop::GetEtag], &l)
            .unwrap_err(),
        Error::BadToken
    );
    assert_eq!(
        ms_with(&b, &l, &wrap("<D:sync-token>123456789</D:sync-token>")).unwrap_err(),
        Error::BadToken
    );
}

#[test]
fn a_sync_reply_cannot_reach_outside_its_collection_or_grow_without_end() {
    let l = lim();
    let mut st = SyncState::new("/dav/c/");
    for path in ["/dav/other/a.ics", "/dav/c2/a.ics", "/a.ics", "/dav/"] {
        let m = ms(&wrap(&format!(
            "{}<D:sync-token>t</D:sync-token>",
            member(path, "1")
        )))
        .unwrap();
        assert_eq!(
            st.apply(&m, &l).unwrap_err(),
            Error::Malformed("a member outside the collection"),
            "{path}"
        );
    }
    let m = ms(&wrap("<D:response><D:href>/dav/c/a.ics</D:href><D:status>HTTP/1.1 500 Oops</D:status></D:response><D:sync-token>t</D:sync-token>")).unwrap();
    assert_eq!(st.apply(&m, &l).unwrap_err(), Error::Status(500));
    assert!(st.token().is_none());
    let small = Limits {
        max_items: 3,
        ..lim()
    };
    let rows: String = (0..4)
        .map(|i| member(&format!("/dav/c/{i}.ics"), "1"))
        .collect();
    let m = ms(&wrap(&format!("{rows}<D:sync-token>t</D:sync-token>"))).unwrap();
    assert_eq!(
        st.apply(&m, &small).unwrap_err(),
        Error::TooMany {
            what: "synced items",
            max: 3
        }
    );
    assert!(st.items().is_empty() && st.token().is_none());
}

#[test]
fn data_that_kaical_refuses_is_a_named_error() {
    let m = ms(&wrap("<D:response><D:href>/a.ics</D:href><D:propstat><D:prop><C:calendar-data>BEGIN:VCALENDAR\nEND:VEVENT\n</C:calendar-data><A:address-data>junk</A:address-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")).unwrap();
    let k = kaical::Limits::default();
    assert!(matches!(m.responses[0].calendar(&k), Err(Error::Data(_))));
    assert!(matches!(m.responses[0].contacts(&k), Err(Error::Data(_))));
    let l = Limits {
        max_data: 10,
        ..lim()
    };
    let e = ms_with(&base(), &l, &wrap("<D:response><D:href>/a</D:href><D:propstat><D:prop><C:calendar-data>0123456789ab</C:calendar-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")).unwrap_err();
    assert_eq!(
        e,
        Error::TooLong {
            what: "data",
            max: 10
        }
    );
}

#[test]
fn request_values_that_do_not_belong() {
    let (b, l) = (base(), lim());
    for name in ["", "fn", "FN\"", "A".repeat(33).as_str(), "E MAIL"] {
        assert!(
            matches!(
                request::addressbook_query(
                    &b,
                    "/dav/a/",
                    Some((name, Match::Equals, "x")),
                    None,
                    &[Prop::GetEtag],
                    &l
                ),
                Err(Error::BadValue(_))
            ),
            "{name:?}"
        );
    }
    for text in ["a\u{0}", "a\u{1}", "a\u{ffff}"] {
        assert!(
            request::addressbook_query(
                &b,
                "/dav/a/",
                Some(("FN", Match::Equals, text)),
                None,
                &[Prop::GetEtag],
                &l
            )
            .is_err()
        );
    }
    // Text is escaped, not trusted.
    let r = request::addressbook_query(
        &b,
        "/dav/a/",
        Some(("FN", Match::StartsWith, "</A:text-match><x/>&\"")),
        None,
        &[Prop::GetEtag],
        &l,
    )
    .unwrap();
    assert!(events(body(&r)).contains(&"'</A:text-match><x/>&\"'".to_string()));
    assert!(
        request::calendar_query(
            &b,
            "/dav/c/",
            Component::Event,
            None,
            &[Prop::AddressData],
            &l
        )
        .is_err()
    );
    assert!(
        request::addressbook_query(&b, "/dav/a/", None, None, &[Prop::CalendarData], &l).is_err()
    );
    assert!(
        request::multiget(
            &b,
            "/dav/c/",
            true,
            &["/dav/a.vcf"],
            &[Prop::CalendarData],
            &l
        )
        .is_err()
    );
    for (a, z) in [
        (5, 5),
        (6, 5),
        (-70_000_000_000_000, 0),
        (0, 300_000_000_000),
    ] {
        assert_eq!(
            request::calendar_query(
                &b,
                "/dav/c/",
                Component::Event,
                Some((a, z)),
                &[Prop::GetEtag],
                &l
            )
            .unwrap_err(),
            Error::BadRange
        );
    }
    assert!(
        request::calendar_query(
            &b,
            "/dav/c/",
            Component::Event,
            Some((i64::MIN, i64::MAX)),
            &[Prop::GetEtag],
            &l
        )
        .is_err()
    );
    for url in [
        "",
        "cal.example.com/x",
        "ftp://h/x",
        "https://",
        "https:///x",
        "https://h:99999/",
        "https://h:/",
        "https://u@h/",
        "https://h/x#f",
        "https://h/ x",
        "https://[::1/",
        "https://h/..",
        "https://h name/",
    ] {
        assert!(Base::parse(url).is_err(), "{url}");
    }
}

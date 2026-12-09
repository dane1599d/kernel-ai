//! Sync state, weak tags, refusals, and what a request remembers.

mod common;
use common::*;
use kaidav::discovery;
use kaidav::precondition::{Failed, precondition};
use kaidav::request::{self, Depth, Prop};
use kaidav::{Error, Fault, SyncState, parse_multistatus};

fn state(path: &str) -> SyncState {
    SyncState::new(&base(), path, &lim()).unwrap()
}

#[test]
fn the_sync_request_asks_for_resourcetype_so_children_can_be_told() {
    let st = state("/dav/c/");
    let r = st.request(&base(), None, &lim()).unwrap();
    assert!(
        events(body(&r)).contains(&"<resourcetype \"DAV\" ".to_string()),
        "{}",
        body(&r)
    );
    // A member that is a collection is not an item.
    let reply = wrap(&format!(
        "{}<D:response><D:href>/dav/c/sub/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype><D:getetag>\"x\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response><D:sync-token>t</D:sync-token>",
        member("/dav/c/a.ics", "1")
    ));
    let mut st = state("/dav/c/");
    let ch = st.apply(&ms(&reply).unwrap(), &lim()).unwrap();
    assert_eq!(ch.changed, ["/dav/c/a.ics"]);
    assert_eq!(st.items().len(), 1);
}

/// A limit of no members is refused before anything is built: the only
/// answer to it is a `507` at the token it was asked from, which makes no
/// progress.
#[test]
fn a_sync_limit_of_zero_is_refused() {
    let st = state("/dav/c/");
    let zero = Err(Error::BadValue("a limit of no members"));
    assert_eq!(st.request(&base(), Some(0), &lim()), zero.clone());
    let ask = |token, limit| {
        request::sync_collection(&base(), "/dav/c/", token, limit, &[Prop::GetEtag], &lim())
    };
    assert_eq!(ask(Some("t"), Some(0)), zero);
    assert!(ask(Some("t"), Some(1)).is_ok() && ask(None, None).is_ok());
    assert!(st.request(&base(), Some(1), &lim()).is_ok());
}

#[test]
fn weak_tags_are_flagged_where_they_come_out() {
    let weak = "<D:response><D:href>/dav/c/w.ics</D:href><D:propstat><D:prop><D:getetag>W/\"w1\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>";
    let reply = wrap(&format!(
        "{}{weak}<D:sync-token>t</D:sync-token>",
        member("/dav/c/s.ics", "1")
    ));
    let m = ms(&reply).unwrap();
    assert!(!m.responses[0].etag_is_weak() && m.responses[1].etag_is_weak());
    assert!(m.responses[1].found().next().unwrap().etag_is_weak());
    let mut st = state("/dav/c/");
    let ch = st.apply(&m, &lim()).unwrap();
    assert_eq!(ch.changed, ["/dav/c/s.ics", "/dav/c/w.ics"]);
    assert_eq!(ch.weak, ["/dav/c/w.ics"]);
    // A weak tag cannot be sent back as a condition.
    let tag = st.items()["/dav/c/w.ics"].as_str();
    assert_eq!(
        request::delete(&base(), "/dav/c/w.ics", tag, &lim()).unwrap_err(),
        Error::BadEtag
    );
    // Unchanged, it is not flagged again.
    let again = wrap(&format!("{weak}<D:sync-token>u</D:sync-token>"));
    assert!(
        st.apply(&ms(&again).unwrap(), &lim())
            .unwrap()
            .weak
            .is_empty()
    );
}

#[test]
fn the_collection_is_a_resolved_path_and_escapes_compare_in_one_case() {
    let st = SyncState::new(&base(), "/dav/c%c3%a9/", &lim()).unwrap();
    assert_eq!(st.collection(), "/dav/c%C3%A9/");
    let mut st = st;
    let reply = wrap(&format!(
        "{}{}<D:sync-token>t</D:sync-token>",
        member("/dav/c%c3%a9/a.ics", "1"),
        member("https://cal.example.com/dav/c%C3%A9/b%2fc.ics", "2")
    ));
    let ch = st.apply(&ms(&reply).unwrap(), &lim()).unwrap();
    assert_eq!(ch.changed, ["/dav/c%C3%A9/a.ics", "/dav/c%C3%A9/b%2Fc.ics"]);
    // No slash and a relative form still name the same collection.
    assert_eq!(
        SyncState::new(&base(), "c", &lim()).unwrap().collection(),
        "/dav/c/"
    );
    // Only one on the origin.
    for (path, why) in [
        ("https://evil.example.com/dav/c/", Fault::Origin),
        ("http://cal.example.com/dav/c/", Fault::Scheme),
        ("/dav/c/#x", Fault::Fragment),
        ("/..", Fault::EscapesRoot),
        ("//evil.example.com/c/", Fault::Origin),
    ] {
        assert_eq!(
            SyncState::new(&base(), path, &lim()).unwrap_err(),
            Error::Href(why),
            "{path}"
        );
    }
}

#[test]
fn a_refused_sync_token_resets_the_state() {
    let err =
        |inner: &str| format!("<?xml version=\"1.0\"?><D:error xmlns:D=\"DAV:\">{inner}</D:error>");
    let l = lim();
    let mut st = state("/dav/c/");
    st.apply(
        &ms(&wrap(&format!(
            "{}<D:sync-token>old</D:sync-token>",
            member("/dav/c/a.ics", "1")
        )))
        .unwrap(),
        &l,
    )
    .unwrap();
    assert_eq!(st.token(), Some("old"));
    // Not the token: nothing changes.
    for (code, body) in [
        (403, err("<D:no-conflicting-lock/>")),
        (403, err("")),
        (500, err("<D:valid-sync-token/>")),
        (200, err("<D:valid-sync-token/>")),
        (507, err("<D:valid-sync-token/>")),
    ] {
        assert_eq!(
            st.token_rejected(code, body.as_bytes(), &l),
            Ok(false),
            "{code} {body}"
        );
        assert_eq!(st.token(), Some("old"));
    }
    for code in [403, 409, 412] {
        let mut s = st.clone();
        assert_eq!(
            s.token_rejected(code, err("<D:valid-sync-token/>").as_bytes(), &l),
            Ok(true)
        );
        assert!(s.token().is_none() && s.items().is_empty());
    }
    // A body that is not one, or is hostile, is a named error and no reset.
    assert_eq!(
        st.token_rejected(403, b"<html/>", &l),
        Err(Error::Malformed("not a DAV:error"))
    );
    let bomb = "<!DOCTYPE e [<!ENTITY a \"b\">]><D:error xmlns:D=\"DAV:\"/>";
    assert_eq!(
        st.token_rejected(403, bomb.as_bytes(), &l),
        Err(Error::Xml(kaidoc::Error::Doctype))
    );
    assert_eq!(st.token(), Some("old"));
}

#[test]
fn the_error_body_names_its_condition() {
    let l = lim();
    let p = |b: &str| precondition(b.as_bytes(), &l);
    let e = |inner: &str| {
        format!(
            "<D:error xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">{inner}</D:error>"
        )
    };
    assert_eq!(
        p(&e("<D:valid-sync-token/>")),
        Ok(Some(Failed::ValidSyncToken))
    );
    assert_eq!(
        p(&e("<D:number-of-matches-within-limits/>")),
        Ok(Some(Failed::NumberOfMatchesWithinLimits))
    );
    assert_eq!(
        p(&e("<C:supported-calendar-data/>")),
        Ok(Some(Failed::Other("supported-calendar-data".into())))
    );
    // The first one is the answer; a nested one is not a condition.
    assert_eq!(
        p(&e(
            "<D:no-conflicting-lock><D:valid-sync-token/></D:no-conflicting-lock><D:valid-sync-token/>"
        )),
        Ok(Some(Failed::Other("no-conflicting-lock".into())))
    );
    assert_eq!(p(&e("")), Ok(None));
    assert_eq!(
        p("<x:error xmlns:x=\"u\"/>"),
        Err(Error::Malformed("not a DAV:error"))
    );
    assert_eq!(
        p("<D:error xmlns:D=\"DAV:\">"),
        Err(Error::Xml(kaidoc::Error::Truncated))
    );
    let deep = e(&"<D:a>".repeat(100));
    assert_eq!(p(&deep), Err(Error::Xml(kaidoc::Error::TooBig("depth"))));
    let small = kaidav::Limits {
        max_body: 10,
        ..lim()
    };
    assert_eq!(
        precondition(e("").as_bytes(), &small),
        Err(Error::TooLong {
            what: "body",
            max: 10
        })
    );
    let many = kaidav::Limits {
        max_elements: 5,
        ..lim()
    };
    assert_eq!(
        precondition(e(&"<D:a/>".repeat(9)).as_bytes(), &many),
        Err(Error::TooMany {
            what: "elements",
            max: 5
        })
    );
}

#[test]
fn a_reply_is_read_against_the_url_its_request_went_to() {
    let l = lim();
    let r = request::propfind(&base(), "/dav/home/cal/", Depth::One, &[Prop::GetEtag], &l).unwrap();
    assert_eq!(r.url.path(), "/dav/home/cal/");
    assert_eq!(r.url.authority(), base().authority());
    let reply = wrap(&format!(
        "{}{}",
        member("a.ics", "1"),
        member("../other/b.ics", "2")
    ));
    let m = parse_multistatus(207, reply.as_bytes(), &r.url, &l).unwrap();
    assert_eq!(m.responses[0].href, "/dav/home/cal/a.ics");
    assert_eq!(m.responses[1].href, "/dav/home/other/b.ics");
    // Against the base's own path they would be somewhere else.
    let wrong = parse_multistatus(207, reply.as_bytes(), &base(), &l).unwrap();
    assert_eq!(wrong.responses[0].href, "/dav/a.ics");
    // Every kind of request carries it.
    let c = request::Component::Event;
    let all = [
        request::calendar_query(&base(), "x/", c, None, &[Prop::GetEtag], &l).unwrap(),
        request::multiget(&base(), "x/", false, &["a.ics"], &[Prop::GetEtag], &l).unwrap(),
        request::sync_collection(&base(), "x/", None, None, &[Prop::GetEtag], &l).unwrap(),
        request::delete(&base(), "x/a.ics", "\"e\"", &l).unwrap(),
        request::put(
            &base(),
            "x/a.ics",
            false,
            ICS_A.as_bytes(),
            kaidav::Condition::Create,
            &l,
        )
        .unwrap(),
        discovery::principal_request(&base(), "x/", &l).unwrap(),
    ];
    for r in all {
        assert_eq!(r.url.path(), r.path);
        assert_eq!(r.url.scheme(), "https");
    }
}

#[test]
fn propstats_with_nothing_we_keep_are_not_stored_but_still_count() {
    let none = "<D:propstat><D:prop><x:odd xmlns:x=\"u\"/><C:calendar-data/></D:prop><D:status>HTTP/1.1 404 Not Found</D:status></D:propstat>";
    let m = ms(&wrap(&format!(
        "<D:response><D:href>/a</D:href>{none}{none}</D:response>"
    )))
    .unwrap();
    // The response is there, with its href, and holds nothing.
    assert_eq!(
        (m.responses[0].href.as_str(), m.responses[0].propstats.len()),
        ("/a", 0)
    );
    // The cap is on what was read, not on what was kept.
    let many = none.repeat(17);
    let r = ms(&wrap(&format!(
        "<D:response><D:href>/a</D:href>{many}</D:response>"
    )));
    assert_eq!(
        r.unwrap_err(),
        Error::TooMany {
            what: "propstats",
            max: 16
        }
    );
    // A response with no status and no propstat at all is still refused.
    assert!(ms(&wrap("<D:response><D:href>/a</D:href></D:response>")).is_err());
    // One with a 200 and a 404: the 200 is kept.
    let m = ms(&wrap(&format!("<D:response><D:href>/a</D:href>{none}<D:propstat><D:prop><D:displayname>n</D:displayname></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"))).unwrap();
    assert_eq!(m.responses[0].propstats.len(), 1);
}

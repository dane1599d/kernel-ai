//! Two spellings of one href: hrefs are compared in the normal form, and
//! requests go to the server's own spelling, so a server that keys by the
//! raw path gets its own bytes back (PUT, DELETE, multiget). And in a full
//! listing, a member made here under another spelling of a listed one
//! (`a+b.ics`, listed `a%2Bb.ics`) is refused, not taken for gone.

mod common;
use common::*;
use kaidav::request::{self, Prop};
use kaidav::sync::Server;
use kaidav::{Condition, Error, Fault, Local, Plan, Step, SyncState};

fn state() -> SyncState {
    SyncState::new(&base(), "/dav/c/", &lim()).unwrap()
}

/// A reply carrying `token`, cut short (`507` on the collection) if `cut`.
fn page(inner: &str, token: &str, cut: bool) -> String {
    let cut = if cut {
        "<D:response><D:href>/dav/c/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response>"
    } else {
        ""
    };
    wrap(&format!("{inner}{cut}<D:sync-token>{token}</D:sync-token>"))
}

/// A state that has synced once, at `token`: a reply to it is a delta.
fn at(token: &str) -> SyncState {
    let mut st = state();
    let p = st
        .plan(&[], &ms(&page("", token, false)).unwrap(), &lim())
        .unwrap();
    assert!(st.advance(&p));
    st
}

fn held<'a>(href: &'a str, spelled: Option<&'a str>) -> Local<'a> {
    Local {
        href,
        spelled,
        etag: Some("\"1\""),
        dirty: false,
        deleted: false,
    }
}

/// Every step's spelling, in order.
fn spellings(p: &Plan) -> Vec<&str> {
    (0..p.steps().len())
        .map(|i| p.spelled(i).unwrap())
        .collect()
}

/// `spelled` keeps the escapes as written; the origin, the characters and
/// the dot segments are checked as `resolve` checks them.
#[test]
fn spelled_keeps_the_escapes_and_checks_the_rest() {
    let b = base();
    for (href, spelled, normal) in [
        (
            "/dav/c/uid%40h.ics",
            "/dav/c/uid%40h.ics",
            "/dav/c/uid@h.ics",
        ),
        (
            "/dav/c/a%2bb%7e.ics",
            "/dav/c/a%2bb%7e.ics",
            "/dav/c/a%2Bb~.ics",
        ),
        ("c/./x/../%2e/u%3a.ics", "/dav/c/u%3a.ics", "/dav/c/u:.ics"),
        (
            "https://CAL.example.com:443/dav/c/u%40x",
            "/dav/c/u%40x",
            "/dav/c/u@x",
        ),
        ("/dav/c/plain.ics", "/dav/c/plain.ics", "/dav/c/plain.ics"),
    ] {
        assert_eq!(b.spelled(href, 99).unwrap(), spelled, "{href}");
        assert_eq!(b.resolve(href, 99).unwrap(), normal, "{href}");
        // The spelling is a fixed point, and resolves to the normal form.
        assert_eq!(b.spelled(spelled, 99).unwrap(), spelled, "{href}");
        assert_eq!(b.resolve(spelled, 99).unwrap(), normal, "{href}");
    }
    for (href, fault) in [
        ("https://evil.example.com/u%40x", Fault::Origin),
        ("/a/..//evil.example.com/x", Fault::Origin),
        ("/a/%2e%2e/%2e%2e/x", Fault::EscapesRoot),
        ("/a%0d%0aHost:x", Fault::BadEscape),
        ("/a b", Fault::BadChar),
    ] {
        assert_eq!(b.spelled(href, 99), Err(Error::Href(fault)), "{href}");
    }
    assert!(matches!(b.spelled("/abc", 3), Err(Error::TooLong { .. })));
}

/// The case the review found: the server spells a member `uid%40h.ics` and
/// keys by those bytes. Its DELETE, PUT and multiget go to `uid%40h.ics`,
/// not to `uid@h.ics` (a 404 the DELETE would have taken for done).
#[test]
fn requests_go_to_the_spelling_they_are_given() {
    let (b, l) = (base(), lim());
    let raw = "/dav/c/uid%40h.ics";
    let del = request::delete(&b, raw, "\"1\"", &l).unwrap();
    assert_eq!((del.path.as_str(), del.url.path()), (raw, raw));
    let ics = ICS_A.as_bytes();
    let put = request::put(&b, raw, false, ics, Condition::Replace("\"1\""), &l).unwrap();
    assert_eq!(put.path, raw);
    let get = request::multiget(&b, "/dav/c/", false, &[raw], &[Prop::GetEtag], &l).unwrap();
    assert!(
        events(body(&get)).contains(&format!("'{raw}'")),
        "{}",
        body(&get)
    );
    // Lower-case hex is sent as written too.
    let put = request::put(&b, "/dav/c/a%2bb.ics", false, ics, Condition::Create, &l).unwrap();
    assert_eq!(put.path, "/dav/c/a%2bb.ics");
}

/// A reply's href is kept in both spellings; one the server spells normally
/// has one spelling.
#[test]
fn a_reply_keeps_the_servers_spelling() {
    let m = ms(&page(
        &format!(
            "{}{}{}",
            member("/dav/c/uid%40h.ics", "1"),
            member("https://cal.example.com/dav/c/a%2bb.ics", "2"),
            member("/dav/c/x.ics", "3")
        ),
        "T1",
        false,
    ))
    .unwrap();
    let both: Vec<(&str, &str)> = m
        .responses
        .iter()
        .map(|r| (r.href.as_str(), r.spelled()))
        .collect();
    assert_eq!(
        both,
        [
            ("/dav/c/uid@h.ics", "/dav/c/uid%40h.ics"),
            ("/dav/c/a%2Bb.ics", "/dav/c/a%2bb.ics"),
            ("/dav/c/x.ics", "/dav/c/x.ics"),
        ]
    );
    // apply() says which members to fetch under another spelling.
    let ch = state().apply(&m, &lim()).unwrap();
    assert_eq!(
        ch.changed,
        ["/dav/c/a%2Bb.ics", "/dav/c/uid@h.ics", "/dav/c/x.ics"]
    );
    let pairs = [
        ("/dav/c/a%2Bb.ics", "/dav/c/a%2bb.ics"),
        ("/dav/c/uid@h.ics", "/dav/c/uid%40h.ics"),
    ];
    let want: Vec<(String, String)> = pairs.map(|(h, s)| (h.into(), s.into())).to_vec();
    assert_eq!(ch.spelled, want);
}

/// Each step goes to the server's spelling: the reply's if it lists the
/// member (it is the server's word now), else the one the device kept, else
/// the href. A refused upload that becomes a conflict keeps it.
#[test]
fn each_step_goes_to_the_servers_spelling() {
    let mut dirty = held("/dav/c/ed@h.ics", None);
    dirty.dirty = true;
    let mut gone = held("/dav/c/del@h.ics", Some("/dav/c/del%40h.ics"));
    gone.deleted = true;
    let local = [
        held("/dav/c/uid@h.ics", Some("/dav/c/uid%40h.ics")),
        gone,
        dirty,
        // The reply spells it plainly now: its spelling wins.
        held("/dav/c/now@h.ics", Some("/dav/c/now%40h.ics")),
    ];
    let reply = ms(&page(
        &format!(
            "{}{}{}",
            member("/dav/c/uid%40h.ics", "2"),
            member("/dav/c/now@h.ics", "2"),
            member("/dav/c/new%3ah.ics", "1")
        ),
        "T2",
        false,
    ))
    .unwrap();
    let mut p = at("T1").plan(&local, &reply, &lim()).unwrap();
    let hrefs: Vec<&str> = p.steps().iter().map(Step::href).collect();
    assert_eq!(
        hrefs,
        [
            "/dav/c/uid@h.ics",
            "/dav/c/del@h.ics",
            "/dav/c/ed@h.ics",
            "/dav/c/now@h.ics",
            "/dav/c/new:h.ics"
        ]
    );
    assert_eq!(
        spellings(&p),
        [
            "/dav/c/uid%40h.ics",
            "/dav/c/del%40h.ics",
            "/dav/c/ed@h.ics",
            "/dav/c/now@h.ics",
            "/dav/c/new%3ah.ics"
        ]
    );
    assert_eq!(p.spelled(5), None);
    // The DELETE goes where the server keeps the member.
    let Step::Delete { if_match, .. } = &p.steps()[1] else {
        panic!("{:?}", p.steps()[1]);
    };
    let del = request::delete(&base(), p.spelled(1).unwrap(), if_match, &lim()).unwrap();
    assert_eq!(del.path, "/dav/c/del%40h.ics");
    // Refused as a conflict, it is fetched from the same spelling.
    let conflict = p.report(1, 412).unwrap().cloned();
    assert_eq!(
        conflict,
        Some(Step::Conflict {
            href: "/dav/c/del@h.ics".into(),
            server: Server::Unknown,
            local_deleted: true
        })
    );
    assert_eq!(p.spelled(1), Some("/dav/c/del%40h.ics"));
}

/// A kept spelling must be one of the href: escapes may differ, the path may
/// not.
#[test]
fn a_local_spelling_of_another_href_is_refused() {
    let empty = ms(&page("", "T2", false)).unwrap();
    let bad = Err(Error::BadValue("a local spelling of another href"));
    for spelled in [
        "/dav/c/other.ics",
        "/dav/c/uid%2540h.ics",
        "/dav/c/x/../uid@h.ics",
        "/dav/c/./uid@h.ics",
        "dav/c/uid@h.ics",
        "//dav/c/uid@h.ics",
        "/dav/c/uid@h.ics#f",
        "/dav/c/uid h.ics",
        "/dav/c/uid%40h.ics?x",
    ] {
        let local = [held("/dav/c/uid@h.ics", Some(spelled))];
        assert_eq!(at("T1").plan(&local, &empty, &lim()), bad, "{spelled}");
    }
    for spelled in [
        "/dav/c/uid%40h.ics",
        "/dav/c/uid@h.ics",
        "/dav/c/uid%40h%2eics",
        "/dav/c/%75id@h.ics",
    ] {
        let local = [held("/dav/c/uid@h.ics", Some(spelled))];
        assert!(at("T1").plan(&local, &empty, &lim()).is_ok(), "{spelled}");
    }
}

/// Radicale lists a member made here as `a+b.ics` under `a%2Bb.ics`. In a
/// full listing, `a+b.ics` would be taken for gone and `a%2Bb.ics` fetched
/// as new: a delete made here undone, or the member renamed. Refused,
/// either way round, and on a page cut short too.
#[test]
fn a_full_listing_of_another_spelling_of_a_local_member_is_refused() {
    let twin = Err(Error::BadValue(
        "a local member listed under another spelling",
    ));
    let mut deleted = held("/dav/c/a+b.ics", None);
    deleted.deleted = true;
    for (local, listed) in [
        (deleted, "/dav/c/a%2Bb.ics"),
        (held("/dav/c/a+b.ics", None), "/dav/c/a%2bb.ics"),
        (held("/dav/c/a%2Bb.ics", None), "/dav/c/a+b.ics"),
        (held("/dav/c/a%2B%3Bb.ics", None), "/dav/c/a+%3bb.ics"),
        (held("/dav/c/x/y.ics", None), "/dav/c/x%2Fy.ics"),
    ] {
        let others = member("/dav/c/k.ics", "1");
        for cut in [false, true] {
            let body = page(&format!("{}{others}", member(listed, "1")), "T1", cut);
            assert_eq!(
                state().plan(&[local], &ms(&body).unwrap(), &lim()),
                twin,
                "{} {listed} {cut}",
                local.href
            );
        }
    }
    // A member simply gone is still gone, and one the device matched
    // exactly is not a twin of anything.
    let body = page(&member("/dav/c/a%2Bb.ics", "1"), "T1", false);
    let local = [held("/dav/c/a%2Bb.ics", None), held("/dav/c/a@b.ics", None)];
    let p = state().plan(&local, &ms(&body).unwrap(), &lim()).unwrap();
    assert_eq!(
        p.steps(),
        [Step::DeleteLocal {
            href: "/dav/c/a@b.ics".into()
        }]
    );
    // In a delta nothing is taken for gone: the listed one is fetched as
    // new (the device names its members from unreserved characters).
    let p = at("T0")
        .plan(&[deleted], &ms(&body).unwrap(), &lim())
        .unwrap();
    assert_eq!(
        p.steps(),
        [
            Step::Delete {
                href: "/dav/c/a+b.ics".into(),
                if_match: "\"1\"".into()
            },
            Step::Fetch {
                href: "/dav/c/a%2Bb.ics".into(),
                weak: false
            }
        ]
    );
}

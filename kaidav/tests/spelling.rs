//! Two spellings of one href: hrefs are compared in the normal form, and
//! requests go to the server's own spelling, so a server that keys by the
//! raw path gets its own bytes back (PUT, DELETE, multiget). And in a full
//! listing, a member deleted or changed here under another spelling of a
//! listed one (`a+b.ics`, listed `a%2Bb.ics`) is refused, not taken for gone;
//! a clean one is gone, and the listed one fetched.

mod common;
use common::*;
use kaidav::request::{self, Prop};
use kaidav::sync::Server;
use kaidav::{Condition, Error, Fault, Local, Plan, Step, SyncState};
use std::collections::BTreeMap;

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

fn fetched(href: &str) -> Step {
    Step::Fetch {
        href: href.into(),
        weak: false,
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
/// as new: a delete or a change made here lost. Refused for one deleted or
/// changed here, either way round, and on a page cut short too, naming both
/// hrefs. A clean one has nothing to lose: it is gone (on a page cut short,
/// it waits for the pages after it) and the listed one is fetched.
#[test]
fn a_full_listing_of_another_spelling_of_a_local_member_is_refused() {
    let mut deleted = held("/dav/c/a+b.ics", None);
    deleted.deleted = true;
    // The device's href, the listing's spelling of its twin, and the
    // twin's normal form.
    for (href, listed, normal) in [
        ("/dav/c/a+b.ics", "/dav/c/a%2Bb.ics", "/dav/c/a%2Bb.ics"),
        ("/dav/c/a+b.ics", "/dav/c/a%2bb.ics", "/dav/c/a%2Bb.ics"),
        ("/dav/c/a%2Bb.ics", "/dav/c/a+b.ics", "/dav/c/a+b.ics"),
        (
            "/dav/c/a%2B%3Bb.ics",
            "/dav/c/a+%3bb.ics",
            "/dav/c/a+%3Bb.ics",
        ),
        ("/dav/c/x/y.ics", "/dav/c/x%2Fy.ics", "/dav/c/x%2Fy.ics"),
    ] {
        let others = member("/dav/c/k.ics", "1");
        let twin = Err(Error::Twin {
            local: href.into(),
            listed: normal.into(),
        });
        let mut changed = held(href, None);
        changed.dirty = true;
        let mut gone = held(href, None);
        gone.deleted = true;
        for cut in [false, true] {
            let body = page(&format!("{}{others}", member(listed, "1")), "T1", cut);
            let reply = ms(&body).unwrap();
            for local in [gone, changed] {
                assert_eq!(
                    state().plan(&[local], &reply, &lim()),
                    twin,
                    "{href} {listed} {cut} {local:?}"
                );
            }
            // Clean: gone, or waiting, and the twin fetched at its spelling.
            let p = state().plan(&[held(href, None)], &reply, &lim()).unwrap();
            let mut fetch = [(normal, listed), ("/dav/c/k.ics", "/dav/c/k.ics")];
            fetch.sort();
            let mut want: Vec<(Step, &str)> =
                fetch.iter().map(|(h, sp)| (fetched(h), *sp)).collect();
            if !cut {
                let gone = Step::DeleteLocal { href: href.into() };
                want.insert(0, (gone, href));
            }
            let got: Vec<(Step, &str)> = p.steps().iter().cloned().zip(spellings(&p)).collect();
            assert_eq!(got, want, "{href} {listed} {cut}");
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

/// A member held as `%2525` (bytes `%25`) is not a twin of a listed `%25`
/// (the member `%`): decoded once it reads the same as the listed href's
/// text, but that href is spelled with an escape, so it is another member.
/// Nothing is refused: the held one is gone (or in conflict) and the listed
/// one fetched.
#[test]
fn a_decoded_escape_is_not_a_twin_of_a_listed_escape() {
    let href = "/dav/c/%2525";
    let listed = "/dav/c/%25";
    let (mut deleted, mut changed) = (held(href, None), held(href, None));
    deleted.deleted = true;
    changed.dirty = true;
    for cut in [false, true] {
        let reply = ms(&page(&member(listed, "1"), "T1", cut)).unwrap();
        for local in [deleted, changed] {
            let p = state().plan(&[local], &reply, &lim()).unwrap();
            let steps = p.steps();
            assert!(steps.contains(&fetched(listed)), "{cut} {local:?}");
            assert_eq!(steps.len(), 1 + usize::from(!cut), "{cut} {local:?}");
        }
    }
}

/// The twin is looked for among what the listing has that the device does
/// not: a member the device holds under the listed spelling is matched
/// first, and one beside it under another spelling is simply gone, whatever
/// was done to it here.
#[test]
fn a_twin_is_looked_for_after_the_matched_members() {
    let body = page(&member("/dav/c/a%2Bb.ics", "1"), "T1", false);
    let reply = ms(&body).unwrap();
    let href = "/dav/c/a+b.ics";
    let (mut deleted, mut changed) = (held(href, None), held(href, None));
    deleted.deleted = true;
    changed.dirty = true;
    let conflict = Step::Conflict {
        href: href.into(),
        server: Server::Gone,
        local_deleted: false,
    };
    let gone = Step::DeleteLocal { href: href.into() };
    for (local, step) in [
        (held(href, None), gone.clone()),
        (deleted, gone),
        (changed, conflict),
    ] {
        let both = [local, held("/dav/c/a%2Bb.ics", None)];
        let p = state().plan(&both, &reply, &lim()).unwrap();
        assert_eq!(p.steps(), [step], "{local:?}");
    }
}

/// A reply that lists a member twice is read by its last word, spelling and
/// all: spelled first and plain last, the multiget goes to the plain href.
/// The state keeps the last tag under the href, and no spelling.
#[test]
fn apply_takes_the_last_spelling_of_a_member_listed_twice() {
    let href = "/dav/c/uid@h.ics";
    for (first, last, spelled) in [
        ("/dav/c/uid%40h.ics", href, None),
        (href, "/dav/c/uid%40h.ics", Some("/dav/c/uid%40h.ics")),
    ] {
        let both = format!("{}{}", member(first, "1"), member(last, "2"));
        let mut st = state();
        let ch = st
            .apply(&ms(&page(&both, "T1", false)).unwrap(), &lim())
            .unwrap();
        assert_eq!(ch.changed, [href]);
        let want: Vec<(String, String)> = spelled
            .map(|s| (href.into(), s.into()))
            .into_iter()
            .collect();
        assert_eq!(ch.spelled, want, "{first} then {last}");
        let items: Vec<(&str, &str)> = st
            .items()
            .iter()
            .map(|(h, e)| (h.as_str(), e.as_str()))
            .collect();
        assert_eq!(items, [(href, "\"2\"")]);
    }
}

/// The wedge the review found: a device's first sync comes in pages, and it
/// holds `a+b.ics`, made offline. Page 1 PUTs it, and the server (Radicale)
/// lists it as `a%2Bb.ics` from then on. Page 2 fetches that while `a+b.ics`
/// waits, and the last page has `a+b.ics` gone: the device ends with the
/// server's members under the server's names, and the next delta is quiet.
#[test]
fn a_member_uploaded_on_a_first_page_and_listed_respelled_heals() {
    // The server once the upload is in, by href.
    let server: BTreeMap<&str, &str> = [
        ("/dav/c/a%2Bb.ics", "\"5\""),
        ("/dav/c/k1.ics", "\"1\""),
        ("/dav/c/k2.ics", "\"1\""),
        ("/dav/c/k3.ics", "\"1\""),
        ("/dav/c/k4.ics", "\"1\""),
    ]
    .into();
    // The device: href to the tag held, `None` for never uploaded.
    let mut device: BTreeMap<String, Option<String>> = BTreeMap::new();
    device.insert("/dav/c/a+b.ics".into(), None);
    let mut st = state();
    let mut sync = |body: String| {
        let local: Vec<Local<'_>> = device
            .iter()
            .map(|(href, etag)| Local {
                href,
                spelled: None,
                etag: etag.as_deref(),
                dirty: etag.is_none(),
                deleted: false,
            })
            .collect();
        let mut p = st.plan(&local, &ms(&body).unwrap(), &lim()).unwrap();
        let steps = p.steps().to_vec();
        for (i, step) in steps.iter().enumerate() {
            match step {
                // The server keeps it, and answers with its tag.
                Step::Put { href, .. } => {
                    assert_eq!(p.spelled(i), Some(href.as_str()));
                    device.insert(href.clone(), Some("\"5\"".into()));
                }
                Step::Fetch { href, .. } => {
                    device.insert(href.clone(), Some(server[href.as_str()].into()));
                }
                Step::DeleteLocal { href } => {
                    device.remove(href);
                }
                other => panic!("{other:?}"),
            }
            p.report(i, 200).unwrap();
        }
        assert!(st.advance(&p));
        steps
    };
    let k = |i: usize| member(&format!("/dav/c/k{i}.ics"), "1");
    let put = Step::Put {
        href: "/dav/c/a+b.ics".into(),
        if_match: None,
    };
    let k12 = format!("{}{}", k(1), k(2));
    let steps = sync(page(&k12, "L1", true));
    assert_eq!(
        steps,
        [put, fetched("/dav/c/k1.ics"), fetched("/dav/c/k2.ics")]
    );
    // Page 2 has k3, and the upload since page 1, under its spelling.
    let k3 = format!("{}{}", k(3), member("/dav/c/a%2Bb.ics", "5"));
    let steps = sync(page(&k3, "L2", true));
    assert_eq!(
        steps,
        [fetched("/dav/c/a%2Bb.ics"), fetched("/dav/c/k3.ics")]
    );
    let steps = sync(page(&k(4), "D6", false));
    let gone = Step::DeleteLocal {
        href: "/dav/c/a+b.ics".into(),
    };
    assert_eq!(steps, [gone, fetched("/dav/c/k4.ics")]);
    assert!(sync(page("", "D6", false)).is_empty());
    let have: Vec<(&str, Option<&str>)> = device
        .iter()
        .map(|(h, e)| (h.as_str(), e.as_deref()))
        .collect();
    let want: Vec<(&str, Option<&str>)> = server.iter().map(|(h, e)| (*h, Some(*e))).collect();
    assert_eq!(have, want);
}

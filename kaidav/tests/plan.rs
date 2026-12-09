//! The sync plan (A9): what to fetch, delete locally, upload and what is in
//! conflict, how each step's outcome is kept, and the token kept only after
//! every step; and the hostile replies.

mod common;
use common::*;
use kaidav::sync::{Outcome, Server};
use kaidav::{Error, Limits, Local, Plan, Step, SyncState};

fn state() -> SyncState {
    SyncState::new(&base(), "/dav/c/", &lim()).unwrap()
}

fn gone(path: &str) -> String {
    format!(
        "<D:response><D:href>{path}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>"
    )
}

fn reply(inner: &str) -> String {
    wrap(&format!("{inner}<D:sync-token>tok-2</D:sync-token>"))
}

fn plan(local: &[Local<'_>], body: &str) -> Result<Plan, Error> {
    state().plan(local, &ms(body).unwrap(), &lim())
}

fn clean<'a>(href: &'a str, etag: &'a str) -> Local<'a> {
    Local {
        href,
        etag: Some(etag),
        dirty: false,
        deleted: false,
    }
}

fn dirty<'a>(href: &'a str, etag: Option<&'a str>) -> Local<'a> {
    Local {
        href,
        etag,
        dirty: true,
        deleted: false,
    }
}

fn deleted<'a>(href: &'a str, etag: Option<&'a str>) -> Local<'a> {
    Local {
        href,
        etag,
        dirty: false,
        deleted: true,
    }
}

fn fetch(href: &str) -> Step {
    Step::Fetch {
        href: href.into(),
        weak: false,
    }
}

fn conflict(href: &str, server: Server, local_deleted: bool) -> Step {
    Step::Conflict {
        href: href.into(),
        server,
        local_deleted,
    }
}

#[test]
fn each_side_decides_its_step() {
    let local = [
        clean("/dav/c/same.ics", "\"1\""),
        clean("/dav/c/old.ics", "\"1\""),
        clean("/dav/c/removed.ics", "\"1\""),
        dirty("/dav/c/edited.ics", Some("\"1\"")),
        dirty("/dav/c/made.ics", None),
        deleted("/dav/c/binned.ics", Some("\"1\"")),
        deleted("/dav/c/never.ics", None),
    ];
    let body = reply(&format!(
        "{}{}{}{}",
        member("/dav/c/same.ics", "1"),
        member("/dav/c/old.ics", "2"),
        gone("/dav/c/removed.ics"),
        member("/dav/c/new.ics", "1"),
    ));
    let p = plan(&local, &body).unwrap();
    assert_eq!(
        p.steps(),
        [
            fetch("/dav/c/old.ics"),
            Step::DeleteLocal {
                href: "/dav/c/removed.ics".into()
            },
            Step::Put {
                href: "/dav/c/edited.ics".into(),
                if_match: Some("\"1\"".into())
            },
            Step::Put {
                href: "/dav/c/made.ics".into(),
                if_match: None
            },
            Step::Delete {
                href: "/dav/c/binned.ics".into(),
                if_match: "\"1\"".into()
            },
            Step::DeleteLocal {
                href: "/dav/c/never.ics".into()
            },
            fetch("/dav/c/new.ics"),
        ]
    );
    assert!(p.outcomes().iter().all(|o| *o == Outcome::Pending));
}

/// Changed on both sides: the server's copy is kept and the local one saved
/// as a copy, never silently lost.
#[test]
fn a_conflict_keeps_the_servers_copy_and_the_local_one() {
    let local = [
        dirty("/dav/c/both.ics", Some("\"1\"")),
        dirty("/dav/c/gone.ics", Some("\"1\"")),
        deleted("/dav/c/binned.ics", Some("\"1\"")),
    ];
    let body = reply(&format!(
        "{}{}{}",
        member("/dav/c/both.ics", "2"),
        gone("/dav/c/gone.ics"),
        member("/dav/c/binned.ics", "2"),
    ));
    let p = plan(&local, &body).unwrap();
    assert_eq!(
        p.steps(),
        [
            conflict("/dav/c/both.ics", Server::Changed("\"2\"".into()), false),
            conflict("/dav/c/gone.ics", Server::Gone, false),
            conflict("/dav/c/binned.ics", Server::Changed("\"2\"".into()), true),
        ]
    );
    // Both sides removed it: nothing to keep.
    let p = plan(
        &[deleted("/dav/c/x.ics", Some("\"1\""))],
        &reply(&gone("/dav/c/x.ics")),
    )
    .unwrap();
    assert_eq!(
        p.steps(),
        [Step::DeleteLocal {
            href: "/dav/c/x.ics".into()
        }]
    );
}

/// An upload refused as a conflict (403, 409, 412) becomes one; any other
/// failure fails the step.
#[test]
fn a_refused_upload_goes_back_to_conflict() {
    for status in [403, 409, 412] {
        let mut p = plan(
            &[
                dirty("/dav/c/a.ics", Some("\"1\"")),
                deleted("/dav/c/b.ics", Some("\"1\"")),
            ],
            &reply(""),
        )
        .unwrap();
        assert_eq!(
            p.report(0, status).unwrap(),
            Some(&conflict("/dav/c/a.ics", Server::Unknown, false))
        );
        assert_eq!(
            p.report(1, status).unwrap(),
            Some(&conflict("/dav/c/b.ics", Server::Unknown, true))
        );
        assert_eq!(p.outcomes(), [Outcome::Pending, Outcome::Pending]);
        // The conflict is a step like any other.
        p.report(0, 200).unwrap();
        p.report(1, 200).unwrap();
        assert_eq!(p.token(), Some("tok-2"));
    }
    let mut p = plan(&[dirty("/dav/c/a.ics", Some("\"1\""))], &reply("")).unwrap();
    assert_eq!(p.report(0, 500).unwrap(), None);
    assert_eq!(p.outcomes(), [Outcome::Failed]);
    assert_eq!(p.token(), None);
    // A fetch refused as 412 is a failure, not a conflict.
    let mut p = plan(&[], &reply(&member("/dav/c/n.ics", "1"))).unwrap();
    assert_eq!(p.report(0, 412).unwrap(), None);
    assert_eq!(p.outcomes(), [Outcome::Failed]);
    // A step is reported once.
    assert!(p.report(0, 200).is_err());
    assert!(p.report(7, 200).is_err());
}

/// The new token is kept only after every step succeeded.
#[test]
fn the_token_advances_only_after_every_step() {
    let mut st = state();
    let body = reply(&format!(
        "{}{}",
        member("/dav/c/a.ics", "1"),
        member("/dav/c/b.ics", "1")
    ));
    let mut p = st.plan(&[], &ms(&body).unwrap(), &lim()).unwrap();
    assert!(!st.advance(&p));
    p.report(0, 207).unwrap();
    assert!(!st.advance(&p));
    assert_eq!(st.token(), None);
    p.report(1, 207).unwrap();
    assert!(st.advance(&p));
    assert_eq!(st.token(), Some("tok-2"));
    // One failure keeps the old token.
    let mut st = state();
    let mut p = st.plan(&[], &ms(&body).unwrap(), &lim()).unwrap();
    p.report(0, 207).unwrap();
    p.report(1, 503).unwrap();
    assert!(!st.advance(&p));
    assert_eq!(st.token(), None);
    // A plan with nothing to do keeps it at once.
    let p = st.plan(&[], &ms(&reply("")).unwrap(), &lim()).unwrap();
    assert!(st.advance(&p));
}

#[test]
fn hostile_replies() {
    // The same href twice.
    let twice = reply(&format!(
        "{}{}",
        member("/dav/c/a.ics", "1"),
        member("/dav/c/a.ics", "2")
    ));
    assert_eq!(
        plan(&[], &twice),
        Err(Error::Malformed("the same member twice"))
    );
    let twice = reply(&format!(
        "{}{}",
        member("/dav/c/a.ics", "1"),
        gone("/dav/c/a.ics")
    ));
    assert!(plan(&[], &twice).is_err());
    // An href outside the collection is dropped.
    let out = reply(&format!(
        "{}{}",
        member("/dav/other/a.ics", "1"),
        member("/dav/c/b.ics", "1")
    ));
    let p = plan(&[], &out).unwrap();
    assert_eq!(p.dropped, 1);
    assert_eq!(p.steps(), [fetch("/dav/c/b.ics")]);
    // An empty or missing sync-token.
    let empty = wrap(&format!(
        "{}<D:sync-token></D:sync-token>",
        member("/dav/c/a.ics", "1")
    ));
    assert!(matches!(
        ms(&empty).map(|m| state().plan(&[], &m, &lim())),
        Ok(Err(Error::BadToken)) | Err(_)
    ));
    assert_eq!(
        plan(&[], &wrap(&member("/dav/c/a.ics", "1"))),
        Err(Error::Malformed("no sync-token"))
    );
    // A weak tag: a fetch says so; a local edit held at one cannot be an
    // If-Match, so the server's copy is kept and the local one saved.
    let weak = reply(
        "<D:response><D:href>/dav/c/w.ics</D:href><D:propstat><D:prop><D:getetag>W/\"w\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
    );
    let p = plan(&[], &weak).unwrap();
    assert_eq!(
        p.steps(),
        [Step::Fetch {
            href: "/dav/c/w.ics".into(),
            weak: true
        }]
    );
    let p = plan(&[dirty("/dav/c/v.ics", Some("W/\"v\""))], &reply("")).unwrap();
    assert_eq!(
        p.steps(),
        [conflict("/dav/c/v.ics", Server::Unknown, false)]
    );
    let p = plan(&[deleted("/dav/c/v.ics", Some("W/\"v\""))], &reply("")).unwrap();
    assert_eq!(p.steps(), [conflict("/dav/c/v.ics", Server::Unknown, true)]);
    // 507 on the collection: more to fetch, the token not kept.
    let cut = reply(&format!(
        "{}<D:response><D:href>/dav/c/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response>",
        member("/dav/c/a.ics", "1")
    ));
    let mut st = state();
    let mut p = st.plan(&[], &ms(&cut).unwrap(), &lim()).unwrap();
    assert!(p.truncated);
    p.report(0, 207).unwrap();
    assert_eq!(p.token(), None);
    assert!(!st.advance(&p));
    // A member status other than 2xx or 404.
    let odd = reply(
        "<D:response><D:href>/dav/c/a.ics</D:href><D:status>HTTP/1.1 500 Oops</D:status></D:response>",
    );
    assert_eq!(plan(&[], &odd), Err(Error::Status(500)));
}

#[test]
fn hostile_local_members() {
    let a = clean("/dav/c/a.ics", "\"1\"");
    assert_eq!(
        plan(&[a, a], &reply("")),
        Err(Error::Malformed("the same local member twice"))
    );
    for href in ["/dav/other/a.ics", "/dav/c/", "/dav/cx/a.ics"] {
        assert_eq!(
            plan(&[clean(href, "\"1\"")], &reply("")),
            Err(Error::BadValue("a local member outside the collection")),
            "{href}"
        );
    }
}

/// 10^5 items is the cap: the device's members, or theirs and the server's
/// new ones together.
#[test]
fn the_item_cap_holds() {
    let small = Limits {
        max_items: 3,
        ..lim()
    };
    let hrefs: Vec<String> = (0..4).map(|i| format!("/dav/c/{i}.ics")).collect();
    let local: Vec<Local<'_>> = hrefs.iter().map(|h| clean(h, "\"1\"")).collect();
    let empty = ms(&reply("")).unwrap();
    let too_many = Err(Error::TooMany {
        what: "synced items",
        max: 3,
    });
    assert_eq!(state().plan(&local, &empty, &small), too_many);
    assert!(state().plan(&local[..3], &empty, &small).is_ok());
    let two_new = ms(&reply(&format!(
        "{}{}",
        member("/dav/c/x.ics", "1"),
        member("/dav/c/y.ics", "1")
    )))
    .unwrap();
    assert_eq!(state().plan(&local[..2], &two_new, &small), too_many);
    assert!(state().plan(&local[..1], &two_new, &small).is_ok());
    assert_eq!(lim().max_items, 100_000);
    let many: Vec<String> = (0..100_001).map(|i| format!("/dav/c/{i}.ics")).collect();
    let local: Vec<Local<'_>> = many.iter().map(|h| clean(h, "\"1\"")).collect();
    assert!(matches!(
        state().plan(&local, &empty, &lim()),
        Err(Error::TooMany { .. })
    ));
}

//! A full listing in pages (A9): what it keeps across three pages, what a
//! reset or a refused token does to it, what a `404` takes out of it, a page
//! that makes no progress, `apply` ending it, and hrefs compared in one
//! spelling (`@` and `%40` are one path).

mod common;
use common::*;
use kaidav::{Error, Limits, Local, Plan, Step, SyncState};

fn state() -> SyncState {
    SyncState::new(&base(), "/dav/c/", &lim()).unwrap()
}

fn gone(path: &str) -> String {
    format!(
        "<D:response><D:href>{path}</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>"
    )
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

/// Every step reported done.
fn finish(p: &mut Plan) {
    for i in 0..p.steps().len() {
        assert_eq!(p.report(i, 200).unwrap(), None);
    }
}

/// Plan `body` against `local`, do every step and keep the token: the steps.
fn sync(st: &mut SyncState, local: &[Local<'_>], body: &str) -> Vec<Step> {
    let mut p = st.plan(local, &ms(body).unwrap(), &lim()).unwrap();
    let steps = p.steps().to_vec();
    finish(&mut p);
    assert!(st.advance(&p));
    steps
}

fn clean<'a>(href: &'a str, etag: &'a str) -> Local<'a> {
    Local {
        href,
        spelled: None,
        etag: Some(etag),
        dirty: false,
        deleted: false,
    }
}

fn dirty<'a>(href: &'a str, etag: &'a str) -> Local<'a> {
    Local {
        dirty: true,
        ..clean(href, etag)
    }
}

fn deleted<'a>(href: &'a str, etag: &'a str) -> Local<'a> {
    Local {
        deleted: true,
        ..clean(href, etag)
    }
}

fn fetch(href: &str) -> Step {
    Step::Fetch {
        href: href.into(),
        weak: false,
    }
}

fn delete_local(href: &str) -> Step {
    Step::DeleteLocal { href: href.into() }
}

fn put(href: &str, if_match: &str) -> Step {
    Step::Put {
        href: href.into(),
        if_match: Some(if_match.into()),
    }
}

fn delete(href: &str, if_match: &str) -> Step {
    Step::Delete {
        href: href.into(),
        if_match: if_match.into(),
    }
}

/// Over three pages, a member listed only on the first is kept: the listing
/// grows page by page and is not replaced.
#[test]
fn a_member_listed_only_on_the_first_of_three_pages_is_kept() {
    let mut st = state();
    let local = [
        clean("/dav/c/a.ics", "\"1\""),
        clean("/dav/c/b.ics", "\"1\""),
        clean("/dav/c/c.ics", "\"1\""),
        clean("/dav/c/z.ics", "\"1\""),
    ];
    let one = page(&member("/dav/c/a.ics", "1"), "T1", true);
    assert_eq!(sync(&mut st, &local, &one), []);
    let two = page(&member("/dav/c/b.ics", "1"), "T2", true);
    assert_eq!(sync(&mut st, &local, &two), []);
    let three = page(&member("/dav/c/c.ics", "1"), "T3", false);
    assert_eq!(
        sync(&mut st, &local, &three),
        [delete_local("/dav/c/z.ics")]
    );
    assert_eq!(st.token(), Some("T3"));
    // Then a delta: what it leaves out is unchanged.
    assert_eq!(sync(&mut st, &local[..3], &page("", "T4", false)), []);
}

/// A reset, or a token the server refuses, in the middle of a listing starts
/// it over: what the pages before listed no longer counts.
#[test]
fn a_reset_or_a_refused_token_mid_listing_starts_it_over() {
    let refusal =
        "<?xml version=\"1.0\"?><D:error xmlns:D=\"DAV:\"><D:valid-sync-token/></D:error>";
    let local = [
        clean("/dav/c/a.ics", "\"1\""),
        clean("/dav/c/b.ics", "\"1\""),
    ];
    let mut st = state();
    let one = page(&member("/dav/c/a.ics", "1"), "T1", true);
    assert_eq!(sync(&mut st, &local, &one), []);
    let mut reset = st.clone();
    reset.reset();
    let mut refused = st.clone();
    assert_eq!(
        refused.token_rejected(403, refusal.as_bytes(), &lim()),
        Ok(true)
    );
    for st in [reset, refused] {
        assert_eq!(st.token(), None);
        // The new listing leaves a out: it is gone, though the old listing's
        // first page had it.
        let whole = page(&member("/dav/c/b.ics", "1"), "T9", false);
        let p = st.plan(&local, &ms(&whole).unwrap(), &lim()).unwrap();
        assert_eq!(p.steps(), [delete_local("/dav/c/a.ics")]);
    }
}

/// Page 2 is asked from page 1's token, so it says what was removed since:
/// a `404` there is gone at once.
#[test]
fn a_404_on_page_two_is_gone() {
    let mut st = state();
    let local = [
        clean("/dav/c/a.ics", "\"1\""),
        clean("/dav/c/b.ics", "\"1\""),
    ];
    let one = page(
        &format!(
            "{}{}",
            member("/dav/c/a.ics", "1"),
            member("/dav/c/b.ics", "1")
        ),
        "T1",
        true,
    );
    assert_eq!(sync(&mut st, &local, &one), []);
    let two = page(
        &format!("{}{}", gone("/dav/c/a.ics"), member("/dav/c/c.ics", "1")),
        "T2",
        true,
    );
    assert_eq!(
        sync(&mut st, &local, &two),
        [delete_local("/dav/c/a.ics"), fetch("/dav/c/c.ics")]
    );
    // The last page lists nothing more: b and c were listed before.
    let now = [
        clean("/dav/c/b.ics", "\"1\""),
        clean("/dav/c/c.ics", "\"1\""),
    ];
    assert_eq!(sync(&mut st, &now, &page("", "T3", false)), []);
}

/// A member a later page says is gone leaves the listing, and no longer
/// counts against the item cap.
#[test]
fn a_member_since_gone_leaves_the_listing_and_its_count() {
    let small = Limits {
        max_items: 2,
        ..lim()
    };
    let go = |st: &mut SyncState, body: &str| -> Result<(), Error> {
        let mut p = st.plan(&[], &ms(body).unwrap(), &small)?;
        finish(&mut p);
        assert!(st.advance(&p));
        Ok(())
    };
    let mut st = state();
    let two = format!(
        "{}{}",
        member("/dav/c/x.ics", "1"),
        member("/dav/c/y.ics", "1")
    );
    go(&mut st, &page(&two, "T1", true)).unwrap();
    // x is gone: it leaves, so w has room on the page after.
    go(&mut st, &page(&gone("/dav/c/x.ics"), "T2", true)).unwrap();
    go(&mut st, &page(&member("/dav/c/w.ics", "1"), "T3", true)).unwrap();
    // One gone and one new on the same page: room for the new one.
    let swap = format!("{}{}", gone("/dav/c/y.ics"), member("/dav/c/v.ics", "1"));
    go(&mut st, &page(&swap, "T4", true)).unwrap();
    // The listing holds w and v: one more is over the cap.
    assert_eq!(
        go(&mut st, &page(&member("/dav/c/u.ics", "1"), "T5", true)),
        Err(Error::TooMany {
            what: "synced items",
            max: 2
        })
    );
}

/// A `404` for a member no page listed frees no room: only what the listing
/// holds can leave it.
#[test]
fn a_404_for_a_member_never_listed_frees_no_room() {
    let small = Limits {
        max_items: 2,
        ..lim()
    };
    let mut st = state();
    let two = format!(
        "{}{}",
        member("/dav/c/x.ics", "1"),
        member("/dav/c/y.ics", "1")
    );
    let mut p = st
        .plan(&[], &ms(&page(&two, "T1", true)).unwrap(), &small)
        .unwrap();
    finish(&mut p);
    assert!(st.advance(&p));
    // Page 2: a 404 for z, which no page listed, and a new member u. The
    // listing would hold x, y and u.
    let next = format!("{}{}", gone("/dav/c/z.ics"), member("/dav/c/u.ics", "1"));
    assert_eq!(
        st.plan(&[], &ms(&page(&next, "T2", true)).unwrap(), &small),
        Err(Error::TooMany {
            what: "synced items",
            max: 2
        })
    );
}

/// A reply cut short at the token it was asked from makes no progress: asked
/// again from it, the server would say the same for ever. Refused, by
/// `plan` and by `apply`; whole at the same token is a delta with nothing
/// new, which is fine.
#[test]
fn a_page_cut_short_at_the_token_asked_from_is_refused() {
    let no_progress = Error::Malformed("cut short at the token it was asked from");
    let cut = ms(&page(&member("/dav/c/a.ics", "1"), "T1", true)).unwrap();
    assert_eq!(at("T1").plan(&[], &cut, &lim()).unwrap_err(), no_progress);
    let whole = ms(&page("", "T1", false)).unwrap();
    assert!(at("T1").plan(&[], &whole, &lim()).is_ok());
    // The first page of a listing has no token to repeat.
    assert!(state().plan(&[], &cut, &lim()).unwrap().truncated);
    // A listing's second page cut short at the first's token.
    let mut st = state();
    sync(
        &mut st,
        &[],
        &page(&member("/dav/c/a.ics", "1"), "T1", true),
    );
    let again = ms(&page(&member("/dav/c/b.ics", "1"), "T1", true)).unwrap();
    assert_eq!(st.plan(&[], &again, &lim()).unwrap_err(), no_progress);
    // apply() refuses it too, and changes nothing.
    let mut st = state();
    st.apply(&ms(&page("", "T1", false)).unwrap(), &lim())
        .unwrap();
    let before = st.clone();
    assert_eq!(st.apply(&again, &lim()).unwrap_err(), no_progress);
    assert_eq!(st, before);
}

/// `plan` and `apply` are two modes: `apply` ends a listing that `plan`
/// began, so a delta after it does not take what it leaves out for gone.
#[test]
fn apply_ends_a_listing_that_plan_began() {
    let mut st = state();
    let local = [
        clean("/dav/c/a.ics", "\"1\""),
        clean("/dav/c/b.ics", "\"1\""),
    ];
    let one = page(&member("/dav/c/a.ics", "1"), "T1", true);
    assert_eq!(sync(&mut st, &local, &one), []);
    let two = page(&member("/dav/c/b.ics", "1"), "T2", false);
    st.apply(&ms(&two).unwrap(), &lim()).unwrap();
    assert_eq!(st.token(), Some("T2"));
    // A delta through plan: b is not on it, and is unchanged.
    let delta = ms(&page("", "T3", false)).unwrap();
    assert_eq!(st.plan(&local, &delta, &lim()).unwrap().steps(), []);
}

/// A full listing is whole or refused: a member outside the collection would
/// be dropped, and a member the device holds under that spelling taken for
/// gone. Refused as `apply` refuses it; a delta still drops and counts it.
#[test]
fn a_full_listing_that_drops_a_member_is_refused() {
    let outside = Error::Malformed("a member outside the collection");
    let local = [clean("/dav/c/k.ics", "\"1\"")];
    let other = ms(&page(&member("/dav/C/k.ics", "1"), "T1", false)).unwrap();
    assert_eq!(state().plan(&local, &other, &lim()).unwrap_err(), outside);
    let mut st = at("T0");
    st.reset();
    assert_eq!(st.plan(&local, &other, &lim()).unwrap_err(), outside);
    // On a later page of a listing in pages.
    let mut st = state();
    sync(
        &mut st,
        &local,
        &page(&member("/dav/c/k.ics", "1"), "T1", true),
    );
    let later = ms(&page(&member("/dav/C/x.ics", "1"), "T2", false)).unwrap();
    assert_eq!(st.plan(&local, &later, &lim()).unwrap_err(), outside);
    assert_eq!(state().apply(&other, &lim()).unwrap_err(), outside);
    // A delta leaves it out and counts it.
    let p = at("T0").plan(&local, &other, &lim()).unwrap();
    assert_eq!((p.dropped, p.steps()), (1, &[][..]));
}

/// The collection spelled `%40` by the server and `@` by the state (or the
/// other way) is one collection: its members are listed, and its own `507`
/// is seen.
#[test]
fn a_collection_spelled_with_an_escape_is_one_collection() {
    let st = SyncState::new(&base(), "/dav/u%40x/c/", &lim()).unwrap();
    assert_eq!(st.collection(), "/dav/u@x/c/");
    let st = SyncState::new(&base(), "/dav/u@x/c/", &lim()).unwrap();
    let local = [
        clean("/dav/u@x/c/a.ics", "\"1\""),
        dirty("/dav/u@x/c/b.ics", "\"1\""),
        deleted("/dav/u@x/c/c.ics", "\"1\""),
    ];
    let one = wrap(&format!(
        "{}{}{}<D:response><D:href>/dav/u%40x/c/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response><D:sync-token>T1</D:sync-token>",
        member("/dav/u%40x/c/a.ics", "1"),
        member("/dav/u%40x/c/b.ics", "1"),
        member("/dav/u%40x/c/c.ics", "1"),
    ));
    let p = st.plan(&local, &ms(&one).unwrap(), &lim()).unwrap();
    assert!(p.truncated);
    assert_eq!(p.dropped, 0);
    assert_eq!(
        p.steps(),
        [
            put("/dav/u@x/c/b.ics", "\"1\""),
            delete("/dav/u@x/c/c.ics", "\"1\"")
        ]
    );
}

/// A member spelled `%40` by the server and `@` by the device is one member;
/// a local href spelled otherwise than the replies are refuses the plan.
#[test]
fn a_member_spelled_with_an_escape_is_one_member() {
    let local = [
        clean("/dav/c/uid@h.ics", "\"1\""),
        deleted("/dav/c/del@h.ics", "\"1\""),
        dirty("/dav/c/ed@h.ics", "\"1\""),
    ];
    let listing = page(
        &format!(
            "{}{}{}",
            member("/dav/c/uid%40h.ics", "1"),
            member("/dav/c/del%40h.ics", "1"),
            member("/dav/c/ed%40h.ics", "1")
        ),
        "T1",
        false,
    );
    let p = state()
        .plan(&local, &ms(&listing).unwrap(), &lim())
        .unwrap();
    assert_eq!(
        p.steps(),
        [
            delete("/dav/c/del@h.ics", "\"1\""),
            put("/dav/c/ed@h.ics", "\"1\"")
        ]
    );
    // In a delta, a change to it is one fetch of it.
    let delta = ms(&page(&member("/dav/c/uid%40h.ics", "2"), "T2", false)).unwrap();
    let p = at("T1").plan(&local[..1], &delta, &lim()).unwrap();
    assert_eq!(p.steps(), [fetch("/dav/c/uid@h.ics")]);
    let bad = Err(Error::BadValue("a local href not spelled as replies are"));
    let empty = ms(&page("", "T2", false)).unwrap();
    for href in [
        "/dav/c/uid%40h.ics",
        "/dav/c/%7Ea.ics",
        "/dav/c/a%2fb.ics",
        "/dav/c/./a.ics",
        "/dav/c/x/../a.ics",
        "/dav/c/a b.ics",
    ] {
        assert_eq!(
            at("T1").plan(&[clean(href, "\"1\"")], &empty, &lim()),
            bad,
            "{href}"
        );
    }
    // What only an escape can say stays one, in upper case, on both sides.
    let odd = ms(&page(&member("/dav/c/a%2fb%25.ics", "2"), "T2", false)).unwrap();
    let p = at("T1")
        .plan(&[clean("/dav/c/a%2Fb%25.ics", "\"1\"")], &odd, &lim())
        .unwrap();
    assert_eq!(p.steps(), [fetch("/dav/c/a%2Fb%25.ics")]);
}

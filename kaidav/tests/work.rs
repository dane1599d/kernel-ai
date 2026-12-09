//! Work and memory bounds, counted and not timed: a counting global
//! allocator, per thread (the test harness allocates on its own threads), so
//! these tests may run in parallel. A reply is read in one pass, what it
//! allocates is bounded by what it carries, and one that is refused early
//! stops early.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::*;
use kaidav::{Error, Limits, SyncState, parse_multistatus};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn add(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = BYTES.try_with(|b| b.set(b.get() + n));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        add(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        add(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The allocations and bytes this thread made while `f` ran.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.get(), BYTES.get());
    let r = f();
    (r, CALLS.get() - c, BYTES.get() - b)
}

fn rows(n: usize) -> String {
    wrap(
        &(0..n)
            .map(|i| member(&format!("/dav/c/{i}.ics"), "tag"))
            .collect::<String>(),
    )
}

#[test]
fn allocations_grow_with_the_responses_and_no_faster() {
    let (a, b) = (rows(10_000), rows(20_000));
    let l = lim();
    let (m, c1, y1) = count(|| ms_with(&base(), &l, &a).unwrap());
    assert_eq!(m.responses.len(), 10_000);
    let (m, c2, y2) = count(|| ms_with(&base(), &l, &b).unwrap());
    assert_eq!(m.responses.len(), 20_000);
    // A few allocations a response (href, propstats, etag, the vectors), and
    // twice the input costs about twice: no pass over the earlier ones.
    assert!(c1 <= 12 * 10_000, "{c1}");
    assert!(c2 * 10 <= c1 * 21, "{c1} {c2}");
    assert!(y2 * 10 <= y1 * 22, "{y1} {y2}");
    assert!(y1 <= 600 * 10_000, "{y1}");
}

#[test]
fn deep_nesting_is_refused_at_the_cap_with_a_constant_allocation() {
    let l = lim();
    let body = wrap(&format!(
        "<D:response><D:href>/a</D:href><D:status>HTTP/1.1 200 OK</D:status>{}</D:response>",
        "<x:a xmlns:x=\"u\">".repeat(200_000)
    ));
    let (r, calls, bytes) = count(|| ms_with(&base(), &l, &body));
    assert_eq!(r.unwrap_err(), Error::Xml(kaidoc::Error::TooBig("depth")));
    assert!(calls <= 150 && bytes <= 64 << 10, "{calls} {bytes}");
}

#[test]
fn an_element_flood_stops_at_the_cap() {
    let l = Limits {
        max_elements: 50_000,
        ..lim()
    };
    let body = wrap(&format!(
        "<D:response><D:href>/a</D:href><D:status>HTTP/1.1 200 OK</D:status>{}</D:response>",
        "<D:foo/>".repeat(400_000)
    ));
    let (r, calls, bytes) = count(|| ms_with(&base(), &l, &body));
    assert_eq!(
        r.unwrap_err(),
        Error::TooMany {
            what: "elements",
            max: 50_000
        }
    );
    // Unknown empty elements keep nothing: it is the same few buffers whether
    // the flood is 50 000 elements or 400 000.
    assert!(calls <= 150 && bytes <= 64 << 10, "{calls} {bytes}");
}

#[test]
fn a_refused_href_stops_the_reading_at_once() {
    let l = lim();
    let evil: String = (0..20_000)
        .map(|i| member(&format!("https://evil.example.com/{i}"), "t"))
        .collect();
    let (r, calls, bytes) = count(|| ms_with(&base(), &l, &wrap(&evil)));
    assert_eq!(r.unwrap_err(), Error::Href(kaidav::Fault::Origin));
    // `wrap` allocated the string once more, and that is counted: what the
    // read did is the small remainder.
    let (_, wrap_calls, wrap_bytes) = count(|| wrap(&evil));
    assert!(
        calls <= wrap_calls + 150 && bytes <= wrap_bytes + (64 << 10),
        "{calls} {bytes}"
    );
}

#[test]
fn a_large_calendar_body_is_held_a_bounded_number_of_times() {
    let l = lim();
    let filler: String = (0..40_000)
        .map(|i| format!("X-LINE-{i}:value {i} of the padding that makes this long\n"))
        .collect();
    let ics = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//T//EN\nBEGIN:VEVENT\nUID:big\nDTSTAMP:20240101T000000Z\nDTSTART:20240102T090000Z\nSUMMARY:big\n{filler}END:VEVENT\nEND:VCALENDAR\n"
    );
    let body = wrap(&format!(
        "<D:response><D:href>/a.ics</D:href><D:propstat><D:prop><C:calendar-data>{ics}</C:calendar-data></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
    ));
    assert!(ics.len() > 1 << 20);
    let (m, calls, bytes) = count(|| ms_with(&base(), &l, &body).unwrap());
    assert_eq!(
        m.responses[0]
            .found()
            .next()
            .unwrap()
            .calendar_data
            .as_deref(),
        Some(ics.as_str())
    );
    // The text buffer doubles up to its size, and the property keeps a copy.
    assert!(calls <= 200, "{calls}");
    assert!(
        bytes <= 4 * ics.len() + (64 << 10),
        "{bytes} for {}",
        ics.len()
    );
    // And a body over the cap is not read.
    let small = Limits {
        max_data: 1 << 20,
        ..lim()
    };
    let (r, calls, _) = count(|| ms_with(&base(), &small, &body));
    assert_eq!(
        r.unwrap_err(),
        Error::TooLong {
            what: "data",
            max: 1 << 20
        }
    );
    assert!(calls <= 100, "{calls}");
}

#[test]
fn a_sync_costs_what_it_changes() {
    let l = lim();
    let n = 10_000;
    let all: String = (0..n)
        .map(|i| member(&format!("/dav/c/{i}.ics"), "tag"))
        .collect();
    let first = ms(&wrap(&format!("{all}<D:sync-token>t1</D:sync-token>"))).unwrap();
    let mut st = SyncState::new(&base(), "/dav/c/", &lim()).unwrap();
    let (ch, calls, _) = count(|| st.apply(&first, &l).unwrap());
    assert_eq!(ch.changed.len(), n);
    assert!(calls <= 6 * n, "{calls}");
    // The same reply again: nothing changed, and it costs the delta only.
    let again = ms(&wrap(&format!("{all}<D:sync-token>t2</D:sync-token>"))).unwrap();
    let (ch, calls, _) = count(|| st.apply(&again, &l).unwrap());
    assert!(ch.changed.is_empty() && ch.removed.is_empty());
    assert!(calls <= 2 * n, "{calls}");
    // One change in ten thousand: the work is the reply's size.
    let one = ms(&wrap(&format!(
        "{}<D:sync-token>t3</D:sync-token>",
        member("/dav/c/77.ics", "new")
    )))
    .unwrap();
    let (ch, calls, _) = count(|| st.apply(&one, &l).unwrap());
    assert_eq!(ch.changed, ["/dav/c/77.ics"]);
    assert!(calls <= 20, "{calls}");
    assert_eq!(st.items().len(), n);
}

#[test]
fn a_status_flood_and_entity_text_cost_nothing_more() {
    // 100 000 empty responses with a status each: refused at the cap of
    // responses, not after.
    let l = Limits {
        max_responses: 1000,
        ..lim()
    };
    let body = wrap(
        &"<D:response><D:href>/a</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>"
            .repeat(100_000),
    );
    let (r, calls, _) = count(|| ms_with(&base(), &l, &body));
    assert_eq!(
        r.unwrap_err(),
        Error::TooMany {
            what: "responses",
            max: 1000
        }
    );
    assert!(calls <= 1000 * 3 + 100, "{calls}");
    // A declared entity is refused before one is expanded.
    let bomb = "<!DOCTYPE m [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\">]><D:multistatus xmlns:D=\"DAV:\">&b;</D:multistatus>";
    let (r, calls, bytes) = count(|| parse_multistatus(207, bomb.as_bytes(), &base(), &lim()));
    assert_eq!(r.unwrap_err(), Error::Xml(kaidoc::Error::Doctype));
    assert!(calls <= 20 && bytes <= 4096, "{calls} {bytes}");
}

/// The sync plan allocates in proportion to the members it is given and the
/// steps it makes: twice the members, about twice the allocations.
#[test]
fn the_plan_allocates_with_its_members_and_no_faster() {
    use kaidav::Local;
    let run = |n: usize| {
        let hrefs: Vec<String> = (0..n).map(|i| format!("/dav/c/{i}.ics")).collect();
        let local: Vec<Local<'_>> = hrefs
            .iter()
            .map(|h| Local {
                href: h,
                spelled: None,
                etag: Some("\"old\""),
                dirty: false,
                deleted: false,
            })
            .collect();
        let reply = parse_multistatus(
            207,
            wrap(&format!(
                "{}<D:sync-token>t</D:sync-token>",
                (0..n)
                    .map(|i| member(&format!("/dav/c/{i}.ics"), "tag"))
                    .collect::<String>()
            ))
            .as_bytes(),
            &base(),
            &Limits::default(),
        )
        .unwrap();
        let st = SyncState::new(&base(), "/dav/c/", &Limits::default()).unwrap();
        let (plan, calls, bytes) = count(|| st.plan(&local, &reply, &Limits::default()));
        assert_eq!(plan.unwrap().steps().len(), n);
        (calls, bytes)
    };
    let (c1, b1) = run(5_000);
    let (c2, b2) = run(10_000);
    assert!(c2 <= c1 * 2 + 64, "{c1} then {c2} allocations");
    assert!(b2 <= b1 * 2 + 4096, "{b1} then {b2} bytes");
    // A step, its href and the map's share each: a few per member.
    assert!(c2 <= 10_000 * 4, "{c2} allocations for 10,000 members");
}

/// Past the item cap the plan is refused before it builds anything.
#[test]
fn a_plan_over_the_cap_is_refused_before_any_work() {
    use kaidav::Local;
    let hrefs: Vec<String> = (0..100_001).map(|i| format!("/dav/c/{i}.ics")).collect();
    let local: Vec<Local<'_>> = hrefs
        .iter()
        .map(|h| Local {
            href: h,
            spelled: None,
            etag: Some("\"1\""),
            dirty: false,
            deleted: false,
        })
        .collect();
    let reply = parse_multistatus(
        207,
        wrap("<D:sync-token>t</D:sync-token>").as_bytes(),
        &base(),
        &Limits::default(),
    )
    .unwrap();
    let st = SyncState::new(&base(), "/dav/c/", &Limits::default()).unwrap();
    let (r, calls, _) = count(|| st.plan(&local, &reply, &Limits::default()));
    assert!(matches!(r, Err(Error::TooMany { .. })));
    assert!(calls <= 4, "{calls} allocations to refuse");
}

/// A page of a full listing cut short keeps the hrefs it listed, and
/// `advance` adds them to the listing: both grow with the page, and a page on
/// a listing already holding as many costs about what the first did.
#[test]
fn a_listing_in_pages_allocates_with_each_page() {
    let page = |from: usize, n: usize, token: &str| {
        let members: String = (from..from + n)
            .map(|i| member(&format!("/dav/c/{i}.ics"), "tag"))
            .collect();
        parse_multistatus(
            207,
            wrap(&format!(
                "{members}<D:response><D:href>/dav/c/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response><D:sync-token>{token}</D:sync-token>"
            ))
            .as_bytes(),
            &base(),
            &Limits::default(),
        )
        .unwrap()
    };
    let run = |n: usize| {
        let mut st = SyncState::new(&base(), "/dav/c/", &Limits::default()).unwrap();
        let mut costs = Vec::new();
        for (i, token) in ["t1", "t2"].into_iter().enumerate() {
            let reply = page(i * n, n, token);
            let (p, plan, _) = count(|| st.plan(&[], &reply, &Limits::default()));
            let mut p = p.unwrap();
            assert!(p.truncated && p.steps().len() == n);
            for s in 0..n {
                p.report(s, 207).unwrap();
            }
            let (kept, advance, _) = count(|| st.advance(&p));
            assert!(kept);
            costs.push((plan, advance));
        }
        costs
    };
    let small = run(5_000);
    let large = run(10_000);
    for ((p1, a1), (p2, a2)) in small.iter().zip(&large) {
        // Twice the page, about twice the allocations.
        assert!(p2 <= &(p1 * 2 + 64), "{p1} then {p2} to plan");
        assert!(a2 <= &(a1 * 2 + 64), "{a1} then {a2} to advance");
        // The plan: a step and a listed href each, and the map's share. The
        // advance: a copy of each href, and the set's share.
        assert!(*p2 <= 10_000 * 4 && *a2 <= 10_000 * 2, "{p2} {a2}");
    }
    // The second page, on a listing of n already, costs about the first's.
    let ((p1, a1), (p2, a2)) = (large[0], large[1]);
    assert!(
        p2 <= p1 + p1 / 4 && a2 <= a1 + a1 / 4,
        "{p1} {a1} then {p2} {a2}"
    );
}

/// A reply the server spells otherwise keeps the second spelling at a few
/// allocations more a response (the spelling, its normal form and a box),
/// and a plan against it grows with it and no faster: a full listing that
/// leaves every local member out, each deleted here, so each escaped href is
/// decoded for the twin check, and each fetch keeps its spelling.
#[test]
fn spellings_cost_a_few_allocations_a_member() {
    use kaidav::Local;
    let l = lim();
    let reply = |n: usize, href: &dyn Fn(usize) -> String| {
        let members: String = (0..n).map(|i| member(&href(i), "tag")).collect();
        wrap(&format!("{members}<D:sync-token>t</D:sync-token>"))
    };
    let plain = reply(10_000, &|i| format!("/dav/c/a{i}.ics"));
    let spelled = reply(10_000, &|i| format!("/dav/c/a%2b{i}.ics"));
    let (_, c_plain, _) = count(|| ms_with(&base(), &l, &plain).unwrap());
    let (m, c_spelled, _) = count(|| ms_with(&base(), &l, &spelled).unwrap());
    assert_eq!(m.responses[9].spelled(), "/dav/c/a%2b9.ics");
    assert!(
        c_spelled <= c_plain + 3 * 10_000 + 100,
        "{c_plain} {c_spelled}"
    );
    let run = |n: usize| {
        let hrefs: Vec<String> = (0..n).map(|i| format!("/dav/c/k{i}.ics")).collect();
        let local: Vec<Local<'_>> = hrefs
            .iter()
            .map(|h| Local {
                href: h,
                spelled: None,
                etag: Some("\"1\""),
                dirty: false,
                deleted: true,
            })
            .collect();
        let m = ms_with(&base(), &l, &reply(n, &|i| format!("/dav/c/a%2b{i}.ics"))).unwrap();
        let st = SyncState::new(&base(), "/dav/c/", &l).unwrap();
        let (p, calls, bytes) = count(|| st.plan(&local, &m, &l));
        let p = p.unwrap();
        // Every local member gone, every listed one fetched at its spelling.
        assert_eq!(p.steps().len(), 2 * n);
        assert_eq!(p.spelled(n), Some("/dav/c/a%2b0.ics"));
        (calls, bytes)
    };
    let (c1, b1) = run(5_000);
    let (c2, b2) = run(10_000);
    assert!(
        c2 * 10 <= c1 * 21 && b2 * 10 <= b1 * 21,
        "{c1} {b1} then {c2} {b2}"
    );
    // Two steps, a spelling, a decoded href and the maps' share: a few per
    // member.
    assert!(
        c2 <= 10_000 * 7,
        "{c2} allocations for 10,000 members a side"
    );
}

/// The twin check decodes each escaped href, listed or left out, into a
/// buffer sized for it at once: a long href costs the plan no more
/// allocations than a short one.
#[test]
fn the_twin_check_decodes_an_href_in_one_allocation() {
    use kaidav::Local;
    let l = lim();
    let n = 2_000;
    let run = |pad: usize| {
        let pad = "x".repeat(pad);
        let hrefs: Vec<String> = (0..n).map(|i| format!("/dav/c/k%2B{i}{pad}.ics")).collect();
        let local: Vec<Local<'_>> = hrefs
            .iter()
            .map(|h| Local {
                href: h,
                spelled: None,
                etag: Some("\"1\""),
                dirty: false,
                deleted: true,
            })
            .collect();
        let members: String = (0..n)
            .map(|i| member(&format!("/dav/c/a%2b{i}{pad}.ics"), "tag"))
            .collect();
        let body = wrap(&format!("{members}<D:sync-token>t</D:sync-token>"));
        let m = ms_with(&base(), &l, &body).unwrap();
        let st = SyncState::new(&base(), "/dav/c/", &l).unwrap();
        let (p, calls, _) = count(|| st.plan(&local, &m, &l));
        // Every local member gone (none is a twin), every listed one fetched.
        assert_eq!(p.unwrap().steps().len(), 2 * n);
        calls
    };
    let (short, long) = (run(0), run(1_000));
    // 2n hrefs decoded: a buffer grown as it fills would take several
    // allocations more for each long one than for a short one.
    assert!(long <= short + 64, "{short} then {long} allocations");
}

//! Damaged replies and arbitrary request inputs: nothing panics, what comes
//! out keeps its invariants, and nothing a request is built from can split it.

mod common;
use common::*;
use kaidav::request::{self, Prop};
use kaidav::{Condition, Local, SyncState, parse_multistatus};

fn mutate(rng: &mut Rng, src: &[u8]) -> Vec<u8> {
    let mut v = src.to_vec();
    for _ in 0..1 + rng.below(4) {
        let at = rng.below(v.len());
        match rng.below(5) {
            0 => v[at] = rng.next() as u8,
            1 => v[at] = b"<>&\"'/ ;%#\\"[rng.below(11)],
            2 => v.truncate(at),
            3 => {
                v.remove(at);
            }
            _ => v.insert(at, b"<>&/%#\r\n\0 "[rng.below(10)]),
        }
        if v.is_empty() {
            v.push(b'<');
        }
    }
    v
}

#[test]
fn damaged_replies_never_panic_and_keep_their_invariants() {
    let seeds = [
        wrap(&format!("{}<D:response><D:href>/dav/b.ics</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response><D:sync-token>http://example.com/ns/sync/1233</D:sync-token>", member("/dav/a.ics", "e1"))),
        "<D:multistatus xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\"><D:response><D:href>/dav/home/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/><C:calendar/></D:resourcetype><C:calendar-home-set><D:href>/dav/h/</D:href></C:calendar-home-set><C:calendar-data>BEGIN:VCALENDAR\nEND:VCALENDAR\n</C:calendar-data><C:supported-calendar-component-set><C:comp name=\"VEVENT\"/></C:supported-calendar-component-set></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>".to_string(),
    ];
    let (mut ok, mut err) = (0, 0);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..20_000 {
        let bytes = mutate(&mut rng, seeds[i % 2].as_bytes());
        match parse_multistatus(207, &bytes, &base(), &lim()) {
            Ok(m) => {
                ok += 1;
                let all = m.responses.iter().flat_map(|r| {
                    let ps = r.found().flat_map(|p| {
                        p.calendar_home
                            .iter()
                            .chain(p.addressbook_home.iter())
                            .chain(p.principal.iter())
                    });
                    std::iter::once(&r.href).chain(ps).collect::<Vec<_>>()
                });
                for h in all {
                    assert!(
                        h.starts_with('/') && !h.contains(['#', ' ', '\\', '\r', '\n', '\0']),
                        "{h:?}"
                    );
                    assert!(!h.starts_with("//"), "{h:?}");
                    assert!(!h.contains("/../") && !h.ends_with("/.."), "{h:?}");
                }
                assert!(
                    m.sync_token
                        .as_deref()
                        .is_none_or(|t| !t.is_empty() && !t.contains(char::is_control))
                );
                for p in m.responses.iter().flat_map(|r| &r.propstats) {
                    assert!((100..600).contains(&p.status));
                }
            }
            Err(_) => err += 1,
        }
    }
    assert!(ok > 500 && err > 5000, "{ok} {err}");
}

#[test]
fn whatever_a_request_is_built_from_it_cannot_split_the_request() {
    let mut rng = Rng(0xDEAD_BEEF_1234_5678);
    let alphabet = b"/ab.%2e0\r\n \"*W:#?\\\x00\x7f&<>;,=-_~@";
    let word = |rng: &mut Rng| -> String {
        (0..rng.below(24))
            .map(|_| alphabet[rng.below(alphabet.len())] as char)
            .collect()
    };
    let (b, l) = (base(), lim());
    let mut built = 0;
    for _ in 0..20_000 {
        let (path, etag, token) = (word(&mut rng), word(&mut rng), word(&mut rng));
        let reqs = [
            request::delete(&b, &path, &etag, &l),
            request::put(
                &b,
                &path,
                false,
                ICS_A.as_bytes(),
                Condition::Replace(&etag),
                &l,
            ),
            request::sync_collection(&b, &path, Some(&token), None, &[Prop::GetEtag], &l),
            request::propfind(&b, &path, request::Depth::One, &[Prop::GetEtag], &l),
        ];
        for r in reqs.into_iter().flatten() {
            built += 1;
            assert!(
                r.path.starts_with('/') && !r.path.contains(['\r', '\n', ' ', '#', '\0']),
                "{:?}",
                r.path
            );
            for (n, v) in &r.headers {
                assert!(
                    !n.contains(['\r', '\n', ':']) && !v.contains(['\r', '\n', '\0']),
                    "{n}: {v:?}"
                );
            }
            events(body_of(&r));
        }
    }
    assert!(built > 1000);
}

/// Whatever `resolve` writes under the collection is spelled as replies are:
/// as a local href it never refuses a plan, and what `spelled` writes of the
/// same href is a spelling of it. A segment of three dots or more is a name,
/// not `..`.
#[test]
fn whatever_resolve_writes_under_the_collection_a_plan_takes() {
    let parts = [
        "/", "a", "Z9", ".", "..", "...", "%2e", "%2E", "%40", "@", ":", "%3a", "~", "%7e", "%2f",
        "%25", "+", "%2B", ";", "?", "%c3%a9", "-_", "//",
    ];
    let (b, l) = (base(), lim());
    let reply = |token: &str| {
        let body = wrap(&format!("<D:sync-token>{token}</D:sync-token>"));
        parse_multistatus(207, body.as_bytes(), &b, &l).unwrap()
    };
    let mut st = SyncState::new(&b, "/dav/c/", &l).unwrap();
    let first = st.plan(&[], &reply("T1"), &l).unwrap();
    assert!(st.advance(&first));
    let empty = reply("T2");
    let mut rng = Rng(0x2129_0286_5EED_0001);
    let (mut checked, mut dots) = (0, 0);
    for _ in 0..40_000 {
        let tail: String = (0..1 + rng.below(8))
            .map(|_| parts[rng.below(parts.len())])
            .collect();
        let href = format!("/dav/c/{tail}");
        let (Ok(normal), Ok(spelled)) = (b.resolve(&href, 2048), b.spelled(&href, 2048)) else {
            continue;
        };
        if !normal.starts_with("/dav/c/") || normal.len() == "/dav/c/".len() {
            continue;
        }
        assert_eq!(b.resolve(&spelled, 2048).as_deref(), Ok(normal.as_str()));
        let local = [Local {
            href: &normal,
            spelled: Some(&spelled),
            etag: Some("\"1\""),
            dirty: false,
            deleted: false,
        }];
        let r = st.plan(&local, &empty, &l);
        assert!(r.is_ok(), "{href} is {normal} ({spelled}): {r:?}");
        checked += 1;
        let path = normal.split('?').next().unwrap();
        let many = |s: &str| s.len() >= 3 && s.bytes().all(|c| c == b'.');
        dots += usize::from(path.split('/').any(many));
    }
    assert!(checked > 30_000 && dots > 500, "{checked} {dots}");
}

fn body_of(r: &kaidav::Request) -> &str {
    if r.body.is_empty() || r.method == "PUT" {
        "<x/>"
    } else {
        body(r)
    }
}

//! Hrefs, status lines, time ranges, and discovery then sync against a
//! scripted server.

mod common;
use common::*;
use kaidav::discovery::{
    self, collections, collections_request, home_request, homes, principal_request,
};
use kaidav::multistatus::status_line;
use kaidav::request::{self, Prop};
use kaidav::{Base, Error, Place, Request, SyncState, parse_multistatus};

#[test]
fn hrefs_resolve_on_the_origin() {
    let b = Base::parse("https://cal.example.com/dav/cal/main/").unwrap();
    let r = |h: &str| b.resolve(h, 2048).unwrap();
    assert_eq!(r("/x/y.ics"), "/x/y.ics");
    assert_eq!(r("y.ics"), "/dav/cal/main/y.ics");
    assert_eq!(r("../other/y.ics"), "/dav/cal/other/y.ics");
    assert_eq!(r("./a/./b/"), "/dav/cal/main/a/b/");
    assert_eq!(r("https://cal.example.com/x"), "/x");
    assert_eq!(r("HTTPS://CAL.example.com:443/x"), "/x");
    assert_eq!(r("//cal.example.com/x"), "/x");
    assert_eq!(r("https://cal.example.com"), "/");
    assert_eq!(r("/a%20b/%2e%2e/c"), "/c");
    assert_eq!(r("/a/b?x=1&y=2"), "/a/b?x=1&y=2");
    assert_eq!(r("?sync=1"), "/dav/cal/main/?sync=1");
    assert_eq!(r("/a//b"), "/a//b");
    let p = Base::parse("http://host:8008/").unwrap();
    assert_eq!(p.authority(), "host:8008");
    assert_eq!(p.resolve("http://host:8008/x", 99).unwrap(), "/x");
    assert_eq!(
        Base::parse("http://[::1]:80/a").unwrap().authority(),
        "[::1]"
    );
}

#[test]
fn status_lines() {
    for (s, code) in [
        ("HTTP/1.1 200 OK", 200),
        ("HTTP/1.0 404 Not Found", 404),
        ("HTTP/1.1 507 Insufficient Storage", 507),
        ("  HTTP/1.1 200\n", 200),
        ("HTTP/1.1 424 Failed Dependency", 424),
    ] {
        assert_eq!(status_line(s), Ok(code), "{s}");
    }
}

#[test]
fn time_ranges_are_utc() {
    let q = |a, b| {
        request::calendar_query(
            &base(),
            "/dav/c/",
            request::Component::Todo,
            Some((a, b)),
            &[Prop::GetEtag],
            &lim(),
        )
    };
    let at = |a, b| {
        let r = q(a, b).unwrap();
        let t = body(&r);
        let s = t.find("start=\"").unwrap() + 7;
        let e = t.find("end=\"").unwrap() + 5;
        (t[s..s + 16].to_string(), t[e..e + 16].to_string())
    };
    assert_eq!(
        at(0, 1),
        ("19700101T000000Z".into(), "19700101T000001Z".into())
    );
    assert_eq!(at(951_782_400, 951_868_800).0, "20000229T000000Z");
    assert_eq!(at(-1, 0).0, "19691231T235959Z");
    assert_eq!(
        at(1_136_332_800 + 3661, 1_136_419_200).0,
        "20060104T010101Z"
    );
    assert_eq!(at(-62_167_219_200, 0).0, "00000101T000000Z");
    assert_eq!(at(0, 253_402_300_799).1, "99991231T235959Z");
    assert!(body(&q(0, 1).unwrap()).contains("VTODO"));
}

/// A server of three calendar objects, scripted by path and body.
struct Server {
    events: Vec<(String, String, String)>, // (path, etag, summary)
    token: u32,
    log: Vec<String>,
}

impl Server {
    fn ics(summary: &str, uid: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//T//EN\nBEGIN:VEVENT\nUID:{uid}\nDTSTAMP:20240101T000000Z\nDTSTART:20240102T090000Z\nSUMMARY:{summary}\nEND:VEVENT\nEND:VCALENDAR\n"
        )
    }

    fn serve(&mut self, r: &Request) -> (u16, String) {
        let b = body(r).to_string();
        self.log.push(format!("{} {}", r.method, r.path));
        let ok = "<D:status>HTTP/1.1 200 OK</D:status>";
        let reply = match (r.method, r.path.as_str()) {
            ("PROPFIND", "/") => {
                assert!(b.contains("current-user-principal"));
                wrap(&format!(
                    "<D:response><D:href>/</D:href><D:propstat><D:prop><D:current-user-principal><D:href>https://cal.example.com/principals/alice/</D:href></D:current-user-principal></D:prop>{ok}</D:propstat></D:response>"
                ))
            }
            ("PROPFIND", "/principals/alice/") => {
                assert!(b.contains("calendar-home-set"));
                wrap(&format!(
                    "<D:response><D:href>/principals/alice/</D:href><D:propstat><D:prop><C:calendar-home-set><D:href>/calendars/alice/</D:href></C:calendar-home-set></D:prop>{ok}</D:propstat></D:response>"
                ))
            }
            ("PROPFIND", "/calendars/alice/") => {
                assert_eq!(header(r, "Depth"), Some("1"));
                wrap(&format!(
                    "<D:response><D:href>/calendars/alice/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>{ok}</D:propstat></D:response>\
                     <D:response><D:href>/calendars/alice/work/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/><C:calendar/></D:resourcetype><D:displayname>Work</D:displayname><CS:getctag>ct-1</CS:getctag><D:sync-token>tok-0</D:sync-token><C:supported-calendar-component-set><C:comp name=\"VEVENT\"/><C:comp name=\"VTODO\"/></C:supported-calendar-component-set></D:prop>{ok}</D:propstat></D:response>\
                     <D:response><D:href>/calendars/alice/inbox/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop>{ok}</D:propstat></D:response>"
                ))
            }
            ("REPORT", "/calendars/alice/work/") if b.contains("sync-collection") => {
                let known = b.contains(&format!("<D:sync-token>tok-{}</D:sync-token>", self.token));
                assert!(
                    (self.token == 0 && b.contains("<D:sync-token/>")) || known,
                    "{b}"
                );
                // The first sync lists everything; the second what changed.
                let rows: Vec<String> = self
                    .events
                    .iter()
                    .filter(|e| self.token == 0 || e.1.ends_with('*'))
                    .map(|e| member_path(&e.0, e.1.trim_end_matches('*')))
                    .collect();
                let gone = if self.token == 1 {
                    "<D:response><D:href>/calendars/alice/work/b.ics</D:href><D:status>HTTP/1.1 404 Not Found</D:status></D:response>"
                } else {
                    ""
                };
                let t = self.token + 1;
                wrap(&format!(
                    "{}{gone}<D:sync-token>tok-{t}</D:sync-token>",
                    rows.concat()
                ))
            }
            ("REPORT", "/calendars/alice/work/") => {
                assert!(b.contains("calendar-multiget"));
                let mut out = String::new();
                for e in &self.events {
                    if b.contains(&format!("<D:href>{}</D:href>", e.0)) {
                        let data = Self::ics(&e.2, &e.0.replace('/', "-"));
                        out.push_str(&format!("<D:response><D:href>{}</D:href><D:propstat><D:prop><D:getetag>\"{}\"</D:getetag><C:calendar-data>{data}</C:calendar-data></D:prop>{ok}</D:propstat></D:response>", e.0, e.1.trim_end_matches('*')));
                    }
                }
                wrap(&out)
            }
            other => panic!("unexpected request {other:?}"),
        };
        (207, reply)
    }
}

fn member_path(path: &str, etag: &str) -> String {
    member(path, etag)
}

#[test]
fn discovery_then_sync_against_scripted_replies() {
    let b = base();
    let l = lim();
    let mut s = Server {
        events: vec![
            (
                "/calendars/alice/work/a.ics".into(),
                "e1".into(),
                "Alpha".into(),
            ),
            (
                "/calendars/alice/work/b.ics".into(),
                "e2".into(),
                "Beta".into(),
            ),
            (
                "/calendars/alice/work/c.ics".into(),
                "e3".into(),
                "Gamma".into(),
            ),
        ],
        token: 0,
        log: vec![],
    };
    let go = |r: Request, s: &mut Server| {
        let (st, text) = s.serve(&r);
        parse_multistatus(st, text.as_bytes(), &r.url, &l).unwrap()
    };
    // Discovery.
    let p = discovery::principal(&go(principal_request(&b, "/", &l).unwrap(), &mut s)).unwrap();
    assert_eq!(p, Place::Path("/principals/alice/".into()));
    let Place::Path(p) = p else { panic!() };
    let hs = homes(
        &go(home_request(&b, &p, false, &l).unwrap(), &mut s),
        false,
        &l,
    )
    .unwrap();
    assert_eq!(hs, [Place::Path("/calendars/alice/".into())]);
    let Place::Path(home) = &hs[0] else { panic!() };
    let cs = collections(
        &go(collections_request(&b, home, &l).unwrap(), &mut s),
        false,
    );
    assert_eq!(cs.len(), 1);
    let work = &cs[0];
    assert_eq!(
        (
            work.path.as_str(),
            work.name.as_deref(),
            work.ctag.as_deref()
        ),
        ("/calendars/alice/work/", Some("Work"), Some("ct-1"))
    );
    assert_eq!(work.components, ["VEVENT", "VTODO"]);
    assert_eq!(work.sync_token.as_deref(), Some("tok-0"));
    // First sync: all three.
    let mut st = SyncState::new(&base(), &work.path, &lim()).unwrap();
    let ch = st
        .apply(&go(st.request(&b, None, &l).unwrap(), &mut s), &l)
        .unwrap();
    assert_eq!(ch.changed.len(), 3);
    assert!(ch.removed.is_empty() && !ch.truncated);
    assert_eq!(st.token(), Some("tok-1"));
    // Fetch them.
    let hrefs: Vec<&str> = ch.changed.iter().map(String::as_str).collect();
    let got = go(
        request::multiget(
            &b,
            &work.path,
            false,
            &hrefs,
            &[Prop::GetEtag, Prop::CalendarData],
            &l,
        )
        .unwrap(),
        &mut s,
    );
    let mut names: Vec<String> = got
        .responses
        .iter()
        .map(|r| {
            r.calendar(&kaical::Limits::default())
                .unwrap()
                .unwrap()
                .events[0]
                .summary
                .clone()
        })
        .collect();
    names.sort();
    assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
    // The server changes a, drops b, adds d.
    s.events[0].1 = "e1b*".into();
    s.events.remove(1);
    s.events.push((
        "/calendars/alice/work/d.ics".into(),
        "e4*".into(),
        "Delta".into(),
    ));
    s.token = 1;
    let ch = st
        .apply(&go(st.request(&b, None, &l).unwrap(), &mut s), &l)
        .unwrap();
    assert_eq!(
        ch.changed,
        ["/calendars/alice/work/a.ics", "/calendars/alice/work/d.ics"]
    );
    assert_eq!(ch.removed, ["/calendars/alice/work/b.ics"]);
    assert_eq!(st.token(), Some("tok-2"));
    assert_eq!(st.items().len(), 3);
    assert_eq!(st.items()["/calendars/alice/work/a.ics"], "\"e1b\"");
    assert_eq!(s.log.len(), 6);
    // The same reply again changes nothing.
    let same = wrap(&format!(
        "{}<D:sync-token>tok-3</D:sync-token>",
        member("/calendars/alice/work/a.ics", "e1b")
    ));
    let ch = st.apply(&ms(&same).unwrap(), &l).unwrap();
    assert!(ch.changed.is_empty() && ch.removed.is_empty());
    st.reset();
    assert!(st.token().is_none() && st.items().is_empty());
}

#[test]
fn a_truncated_sync_says_so() {
    let mut st = SyncState::new(&base(), "/dav/home", &lim()).unwrap();
    let m = ms(&wrap(&format!(
        "{}<D:response><D:href>/dav/home/</D:href><D:status>HTTP/1.1 507 Insufficient Storage</D:status></D:response><D:sync-token>t1</D:sync-token>",
        member("/dav/home/a.ics", "1")
    )))
    .unwrap();
    let ch = st.apply(&m, &lim()).unwrap();
    assert!(ch.truncated);
    assert_eq!(ch.changed, ["/dav/home/a.ics"]);
}

#[test]
fn an_error_in_the_xml_is_a_named_one() {
    let e = parse_multistatus(
        207,
        br#"<D:multistatus xmlns:D="DAV:"><D:response>"#,
        &base(),
        &lim(),
    )
    .unwrap_err();
    assert_eq!(e, Error::Xml(kaidoc::Error::Truncated));
    assert!(e.to_string().contains("XML"));
}

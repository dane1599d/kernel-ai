//! The requests and replies of the RFCs' examples. A generated request is
//! compared with the example by its elements, attributes and text (the
//! examples' spacing and namespace prefixes are theirs). The replies are the
//! examples' shapes with the hosts changed to the test base.

mod common;
use common::*;
use kaidav::request::{self, Component, Match};
use kaidav::{Base, Condition, Depth, Prop};

fn same(request: &kaidav::Request, example: &str) {
    assert_eq!(events(body(request)), events(example));
}

#[test]
fn propfind_current_user_principal_rfc5397() {
    let r = request::propfind(
        &base(),
        "/dav/",
        Depth::Zero,
        &[Prop::CurrentUserPrincipal],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propfind xmlns:D="DAV:"><D:prop><D:current-user-principal/></D:prop></D:propfind>"#,
    );
    assert_eq!(
        (r.method, r.path.as_str(), header(&r, "Depth")),
        ("PROPFIND", "/dav/", Some("0"))
    );
    assert_eq!(
        header(&r, "Content-Type"),
        Some("application/xml; charset=utf-8")
    );
}

#[test]
fn propfind_calendar_home_set_rfc4791_6_2_1() {
    let r = request::propfind(
        &base(),
        "/principals/bernard/",
        Depth::Zero,
        &[Prop::CalendarHomeSet],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<D:propfind xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><C:calendar-home-set/></D:prop></D:propfind>"#,
    );
}

#[test]
fn calendar_query_with_a_time_range_rfc4791_7_8() {
    let r = request::calendar_query(
        &base(),
        "/dav/bernard/work/",
        Component::Event,
        Some((1_136_332_800, 1_136_419_200)),
        &[Prop::GetEtag, Prop::CalendarData],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<?xml version="1.0" encoding="utf-8" ?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><D:getetag/><C:calendar-data/></D:prop>
  <C:filter>
    <C:comp-filter name="VCALENDAR">
      <C:comp-filter name="VEVENT">
        <C:time-range start="20060104T000000Z" end="20060105T000000Z"/>
      </C:comp-filter>
    </C:comp-filter>
  </C:filter>
</C:calendar-query>"#,
    );
    assert_eq!((r.method, header(&r, "Depth")), ("REPORT", Some("1")));
}

#[test]
fn calendar_multiget_rfc4791_7_9() {
    let r = request::multiget(
        &base(),
        "/dav/bernard/work/",
        false,
        &["/dav/bernard/work/abcd1.ics", "abcd2.ics"],
        &[Prop::GetEtag, Prop::CalendarData],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<C:calendar-multiget xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><D:getetag/><C:calendar-data/></D:prop>
  <D:href>/dav/bernard/work/abcd1.ics</D:href>
  <D:href>/dav/abcd2.ics</D:href>
</C:calendar-multiget>"#,
    );
}

#[test]
fn addressbook_query_rfc6352_8_6() {
    let r = request::addressbook_query(
        &base(),
        "/dav/addressbooks/bernard/work/",
        Some(("EMAIL", Match::Contains, "daboo")),
        None,
        &[Prop::GetEtag, Prop::AddressData],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<?xml version="1.0" encoding="utf-8" ?>
<C:addressbook-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav">
  <D:prop><D:getetag/><C:address-data/></D:prop>
  <C:filter>
    <C:prop-filter name="EMAIL">
      <C:text-match collation="i;unicode-casemap" match-type="contains">daboo</C:text-match>
    </C:prop-filter>
  </C:filter>
</C:addressbook-query>"#,
    );
    let r = request::addressbook_query(
        &base(),
        "/dav/ab/",
        None,
        Some(10),
        &[Prop::GetEtag],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<C:addressbook-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav">
  <D:prop><D:getetag/></D:prop><C:filter/><C:limit><C:nresults>10</C:nresults></C:limit></C:addressbook-query>"#,
    );
}

#[test]
fn sync_collection_rfc6578_3_2() {
    let r = request::sync_collection(
        &base(),
        "/dav/home/",
        Some("http://example.com/ns/sync/1232"),
        None,
        &[Prop::GetEtag],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<?xml version="1.0" encoding="utf-8" ?>
<D:sync-collection xmlns:D="DAV:">
  <D:sync-token>http://example.com/ns/sync/1232</D:sync-token>
  <D:sync-level>1</D:sync-level>
  <D:prop><D:getetag/></D:prop>
</D:sync-collection>"#,
    );
    assert_eq!(header(&r, "Depth"), Some("0"));
    // The first sync has an empty token element.
    let r = request::sync_collection(
        &base(),
        "/dav/home/",
        None,
        Some(100),
        &[Prop::GetEtag],
        &lim(),
    )
    .unwrap();
    same(
        &r,
        r#"<D:sync-collection xmlns:D="DAV:"><D:sync-token/><D:sync-level>1</D:sync-level>
  <D:limit><D:nresults>100</D:nresults></D:limit><D:prop><D:getetag/></D:prop></D:sync-collection>"#,
    );
}

#[test]
fn put_and_delete_with_their_preconditions_rfc4791_5_3_2() {
    let r = request::put(
        &base(),
        "/dav/bernard/work/abcd3.ics",
        false,
        ICS_A.as_bytes(),
        Condition::Create,
        &lim(),
    )
    .unwrap();
    assert_eq!(
        (r.method, r.path.as_str()),
        ("PUT", "/dav/bernard/work/abcd3.ics")
    );
    assert_eq!(header(&r, "If-None-Match"), Some("*"));
    assert_eq!(header(&r, "If-Match"), None);
    assert_eq!(
        header(&r, "Content-Type"),
        Some("text/calendar; charset=utf-8")
    );
    assert_eq!(r.body, ICS_A.as_bytes());
    let r = request::put(
        &base(),
        "/dav/ab/c.vcf",
        true,
        VCF_A.as_bytes(),
        Condition::Replace("\"fffff-abcd2\""),
        &lim(),
    )
    .unwrap();
    assert_eq!(header(&r, "If-Match"), Some("\"fffff-abcd2\""));
    assert_eq!(
        header(&r, "Content-Type"),
        Some("text/vcard; charset=utf-8")
    );
    let r = request::delete(
        &base(),
        "/dav/bernard/work/abcd3.ics",
        "\"00001-abcd1\"",
        &lim(),
    )
    .unwrap();
    assert_eq!(
        (r.method, header(&r, "If-Match"), r.body.len()),
        ("DELETE", Some("\"00001-abcd1\""), 0)
    );
}

const CAL_REPLY: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
 <D:response>
  <D:href>https://cal.example.com/dav/bernard/work/abcd2.ics</D:href>
  <D:propstat>
   <D:prop>
    <D:getetag>"fffff-abcd2"</D:getetag>
    <C:calendar-data>BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Example//EN
BEGIN:VEVENT
UID:abcd2@example.com
DTSTAMP:20060102T000000Z
DTSTART:20060104T140000Z
DTEND:20060104T150000Z
SUMMARY:Review &amp; sign off
END:VEVENT
END:VCALENDAR
</C:calendar-data>
   </D:prop>
   <D:status>HTTP/1.1 200 OK</D:status>
  </D:propstat>
 </D:response>
 <D:response>
  <D:href>/dav/bernard/work/mtg1.ics</D:href>
  <D:propstat>
   <D:prop><D:getetag>"fffff-abcd3"</D:getetag></D:prop>
   <D:status>HTTP/1.1 200 OK</D:status>
  </D:propstat>
  <D:propstat>
   <D:prop><C:calendar-data/></D:prop>
   <D:status>HTTP/1.1 404 Not Found</D:status>
  </D:propstat>
 </D:response>
</D:multistatus>"#;

#[test]
fn calendar_query_reply_rfc4791_7_8() {
    let m = ms(CAL_REPLY).unwrap();
    assert_eq!(m.responses.len(), 2);
    let a = &m.responses[0];
    // An absolute URL on the origin is a path.
    assert_eq!(a.href, "/dav/bernard/work/abcd2.ics");
    assert_eq!(a.etag(), Some("\"fffff-abcd2\""));
    let cal = a.calendar(&kaical::Limits::default()).unwrap().unwrap();
    assert_eq!(cal.events.len(), 1);
    assert_eq!(cal.events[0].summary, "Review & sign off");
    let b = &m.responses[1];
    assert_eq!(
        b.propstats.iter().map(|p| p.status).collect::<Vec<_>>(),
        // The `404` one named a property we do not keep, and is not stored.
        [200]
    );
    assert!(b.calendar(&kaical::Limits::default()).unwrap().is_none());
}

#[test]
fn addressbook_query_reply_rfc6352_8_6() {
    let reply = format!(
        r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><D:response>
 <D:href>/dav/addressbooks/bernard/work/v102.vcf</D:href>
 <D:propstat><D:prop><D:getetag>"23ba4d-ff11fd"</D:getetag><C:address-data>{VCF_A}</C:address-data></D:prop>
  <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#
    );
    let m = ms(&reply).unwrap();
    let cards = m.responses[0]
        .contacts(&kaical::Limits::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        (cards.len(), cards[0].name.as_str(), cards[0].uid.as_str()),
        (1, "Cyrus Daboo", "card-1")
    );
}

#[test]
fn sync_collection_reply_rfc6578_3_5() {
    let reply = r#"<?xml version="1.0" encoding="utf-8" ?>
<D:multistatus xmlns:D="DAV:">
 <D:response>
  <D:href>https://cal.example.com/dav/home/file1.ics</D:href>
  <D:propstat><D:prop><D:getetag>"00001-abcd1"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
 </D:response>
 <D:response>
  <D:href>https://cal.example.com/dav/home/file3.ics</D:href>
  <D:status>HTTP/1.1 404 Not Found</D:status>
 </D:response>
 <D:sync-token>http://example.com/ns/sync/1233</D:sync-token>
</D:multistatus>"#;
    let m = ms(reply).unwrap();
    assert_eq!(
        m.sync_token.as_deref(),
        Some("http://example.com/ns/sync/1233")
    );
    assert_eq!(
        (m.responses[0].href.as_str(), m.responses[0].status),
        ("/dav/home/file1.ics", None)
    );
    assert_eq!(
        (m.responses[1].href.as_str(), m.responses[1].status),
        ("/dav/home/file3.ics", Some(404))
    );
}

#[test]
fn propfind_replies_for_discovery_rfc5397_and_rfc4791_6_2_1() {
    let m = ms(
        r#"<D:multistatus xmlns:D="DAV:"><D:response><D:href>/dav/</D:href><D:propstat><D:prop>
 <D:current-user-principal><D:href>/dav/principals/bernard/</D:href></D:current-user-principal>
 </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#,
    )
    .unwrap();
    assert_eq!(
        kaidav::discovery::principal(&m).unwrap(),
        kaidav::Place::Path("/dav/principals/bernard/".into())
    );
    let m = ms(
        r#"<D:multistatus xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:response>
 <D:href>/dav/principals/bernard/</D:href><D:propstat><D:prop><C:calendar-home-set>
 <D:href>https://cal.example.com/dav/bernard/</D:href></C:calendar-home-set></D:prop>
 <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>"#,
    )
    .unwrap();
    assert_eq!(
        kaidav::discovery::homes(&m, false, &lim()).unwrap(),
        [kaidav::Place::Path("/dav/bernard/".into())]
    );
    assert!(kaidav::discovery::homes(&m, true, &lim()).is_err());
}

#[test]
fn the_base_url_is_kept_as_a_origin_and_path() {
    let b = Base::parse("HTTPS://Cal.Example.COM:443/dav/x/../").unwrap();
    assert_eq!(
        (b.scheme(), b.authority(), b.path()),
        ("https", "cal.example.com", "/dav/")
    );
    assert_eq!(b.url("/a?b=1"), "https://cal.example.com/a?b=1");
}

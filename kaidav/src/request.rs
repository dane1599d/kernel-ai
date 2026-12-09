//! The requests: a method, a path on the base's origin, headers and a body.
//! Nothing is sent from here; `Host`, `Content-Length` and credentials are
//! the caller's.

use crate::time::utc;
use crate::url::Base;
use crate::xmlw::{PROLOG, esc, plain};
use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// A request for the caller to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: &'static str,
    /// Path and query, on the base's origin.
    pub path: String,
    /// The URL this request goes to: what a reply's hrefs are resolved
    /// against (pass it to [`crate::parse_multistatus`]), so a relative href
    /// in the reply to a request for `/a/b/` is relative to `/a/b/`.
    pub url: Base,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// The `Depth` of a PROPFIND: the resource, or it and its children. (`infinity`
/// is not offered: servers may refuse it and it is unbounded.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Zero,
    One,
}

/// A property to ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    DisplayName,
    ResourceType,
    GetEtag,
    GetContentType,
    /// `CS:getctag`, Apple's collection tag.
    Ctag,
    /// `DAV:sync-token`.
    SyncToken,
    CurrentUserPrincipal,
    CalendarHomeSet,
    AddressbookHomeSet,
    SupportedComponents,
    CalendarData,
    AddressData,
}

impl Prop {
    fn tag(self) -> &'static str {
        match self {
            Prop::DisplayName => "D:displayname",
            Prop::ResourceType => "D:resourcetype",
            Prop::GetEtag => "D:getetag",
            Prop::GetContentType => "D:getcontenttype",
            Prop::Ctag => "CS:getctag",
            Prop::SyncToken => "D:sync-token",
            Prop::CurrentUserPrincipal => "D:current-user-principal",
            Prop::CalendarHomeSet => "C:calendar-home-set",
            Prop::AddressbookHomeSet => "A:addressbook-home-set",
            Prop::SupportedComponents => "C:supported-calendar-component-set",
            Prop::CalendarData => "C:calendar-data",
            Prop::AddressData => "A:address-data",
        }
    }
}

const NS: &str = " xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\" \
xmlns:A=\"urn:ietf:params:xml:ns:carddav\" xmlns:CS=\"http://calendarserver.org/ns/\"";
const XML_TYPE: &str = "application/xml; charset=utf-8";

fn props(out: &mut String, list: &[Prop], limits: &Limits) -> Result<(), Error> {
    if list.len() > limits.max_set {
        return Err(Error::TooMany {
            what: "properties",
            max: limits.max_set,
        });
    }
    out.push_str("<D:prop>");
    for (i, p) in list.iter().enumerate() {
        if list[..i].contains(p) {
            return Err(Error::BadValue("a property twice"));
        }
        out.push('<');
        out.push_str(p.tag());
        out.push_str("/>");
    }
    out.push_str("</D:prop>");
    Ok(())
}

fn finish(
    method: &'static str,
    base: &Base,
    path: &str,
    headers: Vec<(&'static str, String)>,
    body: String,
    limits: &Limits,
) -> Result<Request, Error> {
    if body.len() > limits.max_body {
        return Err(Error::TooLong {
            what: "request body",
            max: limits.max_body,
        });
    }
    let path = base.resolve(path, limits.max_href)?;
    Ok(Request {
        method,
        url: base.with_path(path.clone()),
        path,
        headers,
        body: body.into_bytes(),
    })
}

fn xml_headers(depth: Depth) -> Vec<(&'static str, String)> {
    alloc::vec![
        (
            "Depth",
            String::from(if depth == Depth::Zero { "0" } else { "1" })
        ),
        ("Content-Type", String::from(XML_TYPE)),
    ]
}

/// PROPFIND of `path` for the named properties.
pub fn propfind(
    base: &Base,
    path: &str,
    depth: Depth,
    list: &[Prop],
    limits: &Limits,
) -> Result<Request, Error> {
    let mut b = String::from(PROLOG);
    b.push_str("<D:propfind");
    b.push_str(NS);
    b.push('>');
    props(&mut b, list, limits)?;
    b.push_str("</D:propfind>");
    finish("PROPFIND", base, path, xml_headers(depth), b, limits)
}

/// The kind of component a `calendar-query` looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Event,
    Todo,
    Journal,
}

/// REPORT `calendar-query` (RFC 4791 7.8) over the calendar at `path`: the
/// components of one kind, and with `range` (Unix seconds, start before end)
/// only those that overlap it.
pub fn calendar_query(
    base: &Base,
    path: &str,
    comp: Component,
    range: Option<(i64, i64)>,
    list: &[Prop],
    limits: &Limits,
) -> Result<Request, Error> {
    if list.contains(&Prop::AddressData) {
        return Err(Error::BadValue("address-data in a calendar query"));
    }
    let name = match comp {
        Component::Event => "VEVENT",
        Component::Todo => "VTODO",
        Component::Journal => "VJOURNAL",
    };
    let mut b = String::from(PROLOG);
    b.push_str("<C:calendar-query");
    b.push_str(NS);
    b.push('>');
    props(&mut b, list, limits)?;
    b.push_str("<C:filter><C:comp-filter name=\"VCALENDAR\"><C:comp-filter name=\"");
    b.push_str(name);
    match range {
        Some((from, to)) => {
            if from >= to {
                return Err(Error::BadRange);
            }
            b.push_str("\"><C:time-range start=\"");
            b.push_str(&utc(from)?);
            b.push_str("\" end=\"");
            b.push_str(&utc(to)?);
            b.push_str("\"/></C:comp-filter>");
        }
        None => b.push_str("\"/>"),
    }
    b.push_str("</C:comp-filter></C:filter></C:calendar-query>");
    finish("REPORT", base, path, xml_headers(Depth::One), b, limits)
}

/// How `addressbook-query` matches text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Contains,
    Equals,
    StartsWith,
}

/// REPORT `addressbook-query` (RFC 6352 8.6): every card, or those whose vCard
/// property `prop` (`FN`, `EMAIL`, ...) matches `text` (case-insensitive,
/// `i;unicode-casemap`), at most `limit` of them.
pub fn addressbook_query(
    base: &Base,
    path: &str,
    filter: Option<(&str, Match, &str)>,
    limit: Option<u32>,
    list: &[Prop],
    limits: &Limits,
) -> Result<Request, Error> {
    if list.contains(&Prop::CalendarData) {
        return Err(Error::BadValue("calendar-data in an address book query"));
    }
    let mut b = String::from(PROLOG);
    b.push_str("<A:addressbook-query");
    b.push_str(NS);
    b.push('>');
    props(&mut b, list, limits)?;
    match filter {
        None => b.push_str("<A:filter/>"),
        Some((name, how, text)) => {
            let ok = !name.is_empty()
                && name.len() <= 32
                && name
                    .bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-');
            if !ok {
                return Err(Error::BadValue("a vCard property name"));
            }
            plain(text, "match text", limits.max_text)?;
            let how = match how {
                Match::Contains => "contains",
                Match::Equals => "equals",
                Match::StartsWith => "starts-with",
            };
            b.push_str("<A:filter><A:prop-filter name=\"");
            b.push_str(name);
            b.push_str("\"><A:text-match collation=\"i;unicode-casemap\" match-type=\"");
            b.push_str(how);
            b.push_str("\">");
            esc(&mut b, text);
            b.push_str("</A:text-match></A:prop-filter></A:filter>");
        }
    }
    if let Some(n) = limit {
        b.push_str(&alloc::format!(
            "<A:limit><A:nresults>{n}</A:nresults></A:limit>"
        ));
    }
    b.push_str("</A:addressbook-query>");
    finish("REPORT", base, path, xml_headers(Depth::One), b, limits)
}

/// REPORT `calendar-multiget` or `addressbook-multiget` (`cards`): the named
/// resources, each href resolved against `base` first and sent as spelled
/// ([`Base::spelled`]): pass the server's own spelling
/// ([`crate::Response::spelled`], [`crate::Plan::spelled`]).
pub fn multiget(
    base: &Base,
    path: &str,
    cards: bool,
    hrefs: &[&str],
    list: &[Prop],
    limits: &Limits,
) -> Result<Request, Error> {
    if hrefs.is_empty() {
        return Err(Error::BadValue("a multiget of nothing"));
    }
    if hrefs.len() > limits.max_responses {
        return Err(Error::TooMany {
            what: "hrefs",
            max: limits.max_responses,
        });
    }
    let (root, bad) = match cards {
        true => ("A:addressbook-multiget", Prop::CalendarData),
        false => ("C:calendar-multiget", Prop::AddressData),
    };
    if list.contains(&bad) {
        return Err(Error::BadValue("the other kind's data in a multiget"));
    }
    let mut b = String::from(PROLOG);
    b.push('<');
    b.push_str(root);
    b.push_str(NS);
    b.push('>');
    props(&mut b, list, limits)?;
    for h in hrefs {
        b.push_str("<D:href>");
        esc(&mut b, &base.spelled(h, limits.max_href)?);
        b.push_str("</D:href>");
    }
    b.push_str("</");
    b.push_str(root);
    b.push('>');
    finish("REPORT", base, path, xml_headers(Depth::One), b, limits)
}

/// A sync-token as the server gave it: not empty, under the cap, no control
/// character.
pub(crate) fn check_token(token: &str, limits: &Limits) -> Result<(), Error> {
    if token.is_empty() || token.len() > limits.max_token {
        return Err(Error::BadToken);
    }
    plain(token, "a sync-token", limits.max_token).map_err(|_| Error::BadToken)
}

/// REPORT `sync-collection` (RFC 6578): what changed under `path` since
/// `token` (`None` for the first sync), with `list` for each member, at most
/// `limit` members. A limit of 0 is refused: the server could only answer
/// `507` at the token it was asked from, which makes no progress.
pub fn sync_collection(
    base: &Base,
    path: &str,
    token: Option<&str>,
    limit: Option<u32>,
    list: &[Prop],
    limits: &Limits,
) -> Result<Request, Error> {
    if limit == Some(0) {
        return Err(Error::BadValue("a limit of no members"));
    }
    let mut b = String::from(PROLOG);
    b.push_str("<D:sync-collection");
    b.push_str(NS);
    b.push('>');
    match token {
        None => b.push_str("<D:sync-token/>"),
        Some(t) => {
            check_token(t, limits)?;
            b.push_str("<D:sync-token>");
            esc(&mut b, t);
            b.push_str("</D:sync-token>");
        }
    }
    b.push_str("<D:sync-level>1</D:sync-level>");
    if let Some(n) = limit {
        b.push_str(&alloc::format!(
            "<D:limit><D:nresults>{n}</D:nresults></D:limit>"
        ));
    }
    props(&mut b, list, limits)?;
    b.push_str("</D:sync-collection>");
    finish("REPORT", base, path, xml_headers(Depth::Zero), b, limits)
}

/// What a write is conditional on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition<'a> {
    /// Only if nothing is there: `If-None-Match: *`.
    Create,
    /// Only if the resource still has this entity tag: `If-Match`.
    Replace(&'a str),
}

/// A strong entity tag: `"` then printable ASCII but `"`, then `"`.
pub(crate) fn check_etag(etag: &str, limits: &Limits) -> Result<(), Error> {
    if etag.is_empty() {
        return Err(Error::NoEtag);
    }
    let inner = etag.strip_prefix('"').and_then(|e| e.strip_suffix('"'));
    let ok = etag.len() <= limits.max_etag
        && inner.is_some_and(|e| e.bytes().all(|b| b == 0x21 || (0x23..=0x7E).contains(&b)));
    match ok {
        true => Ok(()),
        false => Err(Error::BadEtag),
    }
}

fn condition(cond: Condition, limits: &Limits) -> Result<(&'static str, String), Error> {
    match cond {
        Condition::Create => Ok(("If-None-Match", String::from("*"))),
        Condition::Replace(etag) => {
            check_etag(etag, limits)?;
            Ok(("If-Match", String::from(etag)))
        }
    }
}

/// PUT of an iCalendar (`cards` false) or vCard body at `path`, under
/// `cond`. The body must read as what it says it is (kaical's limits).
/// `path` is sent as spelled ([`Base::spelled`]): pass the server's own
/// spelling ([`crate::Plan::spelled`]).
pub fn put(
    base: &Base,
    path: &str,
    cards: bool,
    body: &[u8],
    cond: Condition,
    limits: &Limits,
) -> Result<Request, Error> {
    let header = condition(cond, limits)?;
    if body.len() > limits.max_body {
        return Err(Error::TooLong {
            what: "request body",
            max: limits.max_body,
        });
    }
    let data = kaical::Limits {
        max_bytes: limits.max_body,
        ..kaical::Limits::default()
    };
    match cards {
        true => kaical::vcard::parse(body, &data).map(drop),
        false => kaical::Calendar::parse(body, &data).map(drop),
    }
    .map_err(Error::Data)?;
    let kind = if cards {
        "text/vcard; charset=utf-8"
    } else {
        "text/calendar; charset=utf-8"
    };
    let path = base.spelled(path, limits.max_href)?;
    Ok(Request {
        method: "PUT",
        url: base.with_path(path.clone()),
        path,
        headers: alloc::vec![("Content-Type", String::from(kind)), (header.0, header.1)],
        body: body.to_vec(),
    })
}

/// DELETE of `path`, only if it still has entity tag `etag`. `path` is sent
/// as spelled ([`Base::spelled`]): pass the server's own spelling
/// ([`crate::Plan::spelled`]).
pub fn delete(base: &Base, path: &str, etag: &str, limits: &Limits) -> Result<Request, Error> {
    let header = condition(Condition::Replace(etag), limits)?;
    let path = base.spelled(path, limits.max_href)?;
    Ok(Request {
        method: "DELETE",
        url: base.with_path(path.clone()),
        path,
        headers: alloc::vec![(header.0, header.1)],
        body: Vec::new(),
    })
}

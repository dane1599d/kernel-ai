//! The 207 multistatus reply (RFC 4918 13): every `response` with its href
//! and status or its `propstat`s, and the properties CalDAV and CardDAV ask
//! for. One pass over the body with `kaidoc::xml`, under [`Limits`]; a
//! property this crate does not read is skipped with its subtree.

use crate::request::check_etag;
use crate::url::{Base, Fault};
use crate::{Error, Limits};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use kaidoc::xml::{Event, Ns, Reader};

/// The properties of one `propstat` that this crate reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Props {
    pub display_name: Option<String>,
    /// As the server wrote it, with the quotes (and `W/` if weak).
    pub etag: Option<String>,
    pub content_type: Option<String>,
    /// `CS:getctag`.
    pub ctag: Option<String>,
    /// `DAV:sync-token` as a property of a collection.
    pub sync_token: Option<String>,
    /// `resourcetype` has `DAV:collection`, `C:calendar`, `A:addressbook`.
    pub collection: bool,
    pub calendar: bool,
    pub addressbook: bool,
    /// `current-user-principal`, as a path on the base's origin.
    pub principal: Option<String>,
    /// `calendar-home-set` and `addressbook-home-set`, as paths.
    pub calendar_home: Vec<String>,
    pub addressbook_home: Vec<String>,
    /// The same three when the server puts them on another host (iCloud's
    /// `pNN-caldav.icloud.com`), as `https://host[:port]/path` for the caller
    /// to decide on: `https` only, no user info ([`Base::external`]).
    pub principal_url: Option<String>,
    pub calendar_home_urls: Vec<String>,
    pub addressbook_home_urls: Vec<String>,
    /// `supported-calendar-component-set`: `VEVENT`, `VTODO`, ...
    pub components: Vec<String>,
    /// The body of an `.ics` or `.vcf`, for kaical ([`Response::calendar`]).
    pub calendar_data: Option<String>,
    pub address_data: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Propstat {
    /// The status of these properties (`200`, `404`).
    pub status: u16,
    pub props: Props,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// The resource, as a path on the base's origin, in the normal form
    /// [`Base::resolve`] writes: the one to compare. Requests go to
    /// [`Response::spelled`].
    pub href: String,
    /// The status of the whole resource, as a sync-collection says `404` for a
    /// member that is gone.
    pub status: Option<u16>,
    pub propstats: Vec<Propstat>,
    /// The same path as the server spelled it ([`Base::spelled`]), when that
    /// is not `href`.
    #[allow(
        clippy::box_collection,
        reason = "one word when absent, as it is in most of a reply's many responses"
    )]
    spelling: Option<Box<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Multistatus {
    pub responses: Vec<Response>,
    /// The `sync-token` of a `sync-collection` reply.
    pub sync_token: Option<String>,
}

impl Response {
    /// The path a request for this resource goes to (a PUT, a DELETE, an
    /// href in a multiget): the server's own spelling of `href`, so a server
    /// that keys by the bytes it wrote gets them back.
    pub fn spelled(&self) -> &str {
        self.spelling().unwrap_or(&self.href)
    }

    /// [`Response::spelled`], when it is not `href`.
    pub(crate) fn spelling(&self) -> Option<&str> {
        self.spelling.as_deref().map(String::as_str)
    }

    /// The properties the server found (`2xx` propstats), in order.
    pub fn found(&self) -> impl Iterator<Item = &Props> {
        self.propstats
            .iter()
            .filter(|p| (200..300).contains(&p.status))
            .map(|p| &p.props)
    }

    /// The first entity tag the server gave. A weak one (`W/"..."`) says the
    /// content may differ in ways that do not matter; it is kept as written
    /// and cannot go into an `If-Match` ([`Error::BadEtag`]): see
    /// [`Response::etag_is_weak`].
    pub fn etag(&self) -> Option<&str> {
        self.found().find_map(|p| p.etag.as_deref())
    }

    /// The first entity tag is weak.
    pub fn etag_is_weak(&self) -> bool {
        self.etag().is_some_and(|e| e.starts_with("W/"))
    }

    /// The `calendar-data` read by kaical, if the reply has one.
    pub fn calendar(&self, limits: &kaical::Limits) -> Result<Option<kaical::Calendar>, Error> {
        match self.found().find_map(|p| p.calendar_data.as_deref()) {
            Some(text) => kaical::Calendar::parse(text.as_bytes(), limits)
                .map(Some)
                .map_err(Error::Data),
            None => Ok(None),
        }
    }

    /// The `address-data` read by kaical, if the reply has one.
    pub fn contacts(&self, limits: &kaical::Limits) -> Result<Option<Vec<kaical::Contact>>, Error> {
        match self.found().find_map(|p| p.address_data.as_deref()) {
            Some(text) => kaical::vcard::parse(text.as_bytes(), limits)
                .map(Some)
                .map_err(Error::Data),
            None => Ok(None),
        }
    }
}

impl Props {
    /// The entity tag is weak.
    pub fn etag_is_weak(&self) -> bool {
        self.etag.as_deref().is_some_and(|e| e.starts_with("W/"))
    }
}

/// `HTTP/1.x NNN` and an optional reason: the status, 100 to 599.
pub fn status_line(s: &str) -> Result<u16, Error> {
    let s = s.trim_matches([' ', '\t', '\r', '\n']);
    let rest = s.strip_prefix("HTTP/1.").ok_or(Error::BadStatusLine)?;
    let b = rest.as_bytes();
    let shape = b.len() >= 5
        && b[0].is_ascii_digit()
        && b[1] == b' '
        && b[2..5].iter().all(u8::is_ascii_digit);
    let reason_ok = shape
        && (b.len() == 5 || (b[5] == b' ' && b[6..].iter().all(|c| *c >= b' ' && *c != 0x7F)));
    let code: u16 = match reason_ok {
        true => rest[2..5].parse().map_err(|_| Error::BadStatusLine)?,
        false => return Err(Error::BadStatusLine),
    };
    match (100..600).contains(&code) {
        true => Ok(code),
        false => Err(Error::BadStatusLine),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Href,
    Status,
    Token,
    DisplayName,
    Etag,
    ContentType,
    Ctag,
    PropToken,
    CalData,
    AddrData,
    Principal,
    CalHome,
    AbHome,
}

type Path<'a> = Vec<(Ns, &'a str)>;

/// What the element at the end of `path` is, if it is one this reads.
fn target(path: &[(Ns, &str)]) -> Option<Target> {
    use Ns::{CalDav, CalServer, CardDav, Dav};
    match path {
        [(Dav, "multistatus"), (Dav, "response"), (Dav, "href")] => Some(Target::Href),
        [(Dav, "multistatus"), (Dav, "response"), (Dav, "status")] => Some(Target::Status),
        [(Dav, "multistatus"), (Dav, "sync-token")] => Some(Target::Token),
        [
            (Dav, "multistatus"),
            (Dav, "response"),
            (Dav, "propstat"),
            (Dav, "status"),
        ] => Some(Target::Status),
        [
            (Dav, "multistatus"),
            (Dav, "response"),
            (Dav, "propstat"),
            (Dav, "prop"),
            (ns, name),
        ] => match (ns, *name) {
            (Dav, "displayname") => Some(Target::DisplayName),
            (Dav, "getetag") => Some(Target::Etag),
            (Dav, "getcontenttype") => Some(Target::ContentType),
            (CalServer, "getctag") => Some(Target::Ctag),
            (Dav, "sync-token") => Some(Target::PropToken),
            (CalDav, "calendar-data") => Some(Target::CalData),
            (CardDav, "address-data") => Some(Target::AddrData),
            _ => None,
        },
        [
            (Dav, "multistatus"),
            (Dav, "response"),
            (Dav, "propstat"),
            (Dav, "prop"),
            (ns, set),
            (Dav, "href"),
        ] => match (ns, *set) {
            (Dav, "current-user-principal") => Some(Target::Principal),
            (CalDav, "calendar-home-set") => Some(Target::CalHome),
            (CardDav, "addressbook-home-set") => Some(Target::AbHome),
            _ => None,
        },
        _ => None,
    }
}

fn put(slot: &mut Option<String>, text: &str) -> Result<(), Error> {
    if text.is_empty() {
        return Ok(());
    }
    match slot.replace(String::from(text)) {
        Some(_) => Err(Error::Malformed("a property twice")),
        None => Ok(()),
    }
}

fn push_limited(v: &mut Vec<String>, item: String, limits: &Limits) -> Result<(), Error> {
    if v.len() >= limits.max_set {
        return Err(Error::TooMany {
            what: "values in a set",
            max: limits.max_set,
        });
    }
    v.push(item);
    Ok(())
}

struct Resp {
    /// `propstat`s read, whether or not they had a property we keep (one
    /// with none is not stored, but it still counts against the cap).
    seen: usize,
    /// The normal form and the server's spelling ([`Base::resolve_both`]).
    href: Option<(String, Option<String>)>,
    status: Option<u16>,
    propstats: Vec<Propstat>,
}

struct Ps {
    status: Option<u16>,
    props: Props,
}

/// Read a reply: `status` is the HTTP status of the reply, which must be 207.
pub fn parse(status: u16, body: &[u8], base: &Base, limits: &Limits) -> Result<Multistatus, Error> {
    if status != 207 {
        return Err(Error::Status(status));
    }
    if body.len() > limits.max_body {
        return Err(Error::TooLong {
            what: "body",
            max: limits.max_body,
        });
    }
    let xml = kaidoc::Limits {
        max_part: limits.max_body,
        max_depth: limits.max_depth,
        max_attrs: 16,
        max_value: 1024,
        ..kaidoc::Limits::default()
    };
    let mut reader = Reader::new(body, xml)?;
    let mut out = Multistatus::default();
    let mut path: Path = Vec::new();
    let mut active: Option<(Target, usize)> = None;
    let mut buf = String::new();
    let mut elements = 0usize;
    let (mut resp, mut ps): (Option<Resp>, Option<Ps>) = (None, None);
    while let Some(event) = reader.event()? {
        match event {
            Event::Start(tag) => {
                elements += 1;
                if elements > limits.max_elements {
                    return Err(Error::TooMany {
                        what: "elements",
                        max: limits.max_elements,
                    });
                }
                if active.is_some() {
                    return Err(Error::Malformed("an element inside a text value"));
                }
                path.push((tag.ns, tag.local));
                match path.as_slice() {
                    [(Ns::Dav, "multistatus")] => {}
                    [_] => return Err(Error::NotMultistatus),
                    [_, (Ns::Dav, "propstat" | "status" | "href")] => {
                        return Err(Error::Malformed("an element outside its response"));
                    }
                    [_, (Ns::Dav, "response")] => {
                        if out.responses.len() >= limits.max_responses {
                            return Err(Error::TooMany {
                                what: "responses",
                                max: limits.max_responses,
                            });
                        }
                        resp = Some(Resp {
                            seen: 0,
                            href: None,
                            status: None,
                            propstats: Vec::with_capacity(1),
                        });
                    }
                    [_, (Ns::Dav, "response"), (Ns::Dav, "propstat")] => {
                        let r = resp.as_ref().ok_or(Error::Malformed("propstat"))?;
                        if r.seen >= limits.max_propstats {
                            return Err(Error::TooMany {
                                what: "propstats",
                                max: limits.max_propstats,
                            });
                        }
                        ps = Some(Ps {
                            status: None,
                            props: Props::default(),
                        });
                    }
                    [.., (Ns::Dav, "resourcetype"), (ns, name)] if path.len() == 6 => {
                        if let Some(ps) = ps.as_mut() {
                            match (ns, *name) {
                                (Ns::Dav, "collection") => ps.props.collection = true,
                                (Ns::CalDav, "calendar") => ps.props.calendar = true,
                                (Ns::CardDav, "addressbook") => ps.props.addressbook = true,
                                _ => {}
                            }
                        }
                    }
                    [
                        ..,
                        (Ns::CalDav, "supported-calendar-component-set"),
                        (Ns::CalDav, "comp"),
                    ] if path.len() == 6 => {
                        if let (Some(ps), Some(name)) = (ps.as_mut(), tag.attr(Ns::None, "name")) {
                            if name.len() > 32 {
                                return Err(Error::TooLong {
                                    what: "component name",
                                    max: 32,
                                });
                            }
                            push_limited(&mut ps.props.components, String::from(name), limits)?;
                        }
                    }
                    p => {
                        if let Some(t) = target(p) {
                            active = Some((t, p.len()));
                            buf.clear();
                        }
                    }
                }
            }
            Event::Text(text) => {
                let Some((t, _)) = active else { continue };
                let cap = match t {
                    Target::CalData | Target::AddrData => limits.max_data,
                    Target::Href | Target::Principal | Target::CalHome | Target::AbHome => {
                        limits.max_href
                    }
                    Target::Token | Target::PropToken => limits.max_token,
                    Target::Etag => limits.max_etag + 2,
                    _ => limits.max_text,
                };
                if buf.len() + text.len() > cap {
                    return Err(match t {
                        Target::Token | Target::PropToken => Error::BadToken,
                        Target::Etag => Error::BadEtag,
                        Target::Href | Target::Principal | Target::CalHome | Target::AbHome => {
                            Error::TooLong {
                                what: "href",
                                max: limits.max_href,
                            }
                        }
                        Target::CalData | Target::AddrData => Error::TooLong {
                            what: "data",
                            max: limits.max_data,
                        },
                        _ => Error::TooLong {
                            what: "text value",
                            max: limits.max_text,
                        },
                    });
                }
                buf.push_str(&text);
            }
            Event::End(..) => {
                if let Some((t, depth)) = active {
                    if depth == path.len() {
                        active = None;
                        let text = match t {
                            Target::CalData | Target::AddrData => buf.as_str(),
                            _ => buf.trim_matches([' ', '\t', '\r', '\n']),
                        };
                        let r = resp.as_mut();
                        match t {
                            Target::Href => {
                                let h = base.resolve_both(text, limits.max_href)?;
                                match r.ok_or(Error::Malformed("href"))? {
                                    Resp {
                                        href: slot @ None, ..
                                    } => *slot = Some(h),
                                    _ => {
                                        return Err(Error::Malformed(
                                            "a response with several hrefs",
                                        ));
                                    }
                                }
                            }
                            Target::Status if path.len() == 3 => {
                                let r = r.ok_or(Error::Malformed("status"))?;
                                if r.status.replace(status_line(text)?).is_some() {
                                    return Err(Error::Malformed("a response with two statuses"));
                                }
                            }
                            Target::Status => {
                                let p = ps.as_mut().ok_or(Error::Malformed("status"))?;
                                if p.status.replace(status_line(text)?).is_some() {
                                    return Err(Error::Malformed("a propstat with two statuses"));
                                }
                            }
                            Target::Token => {
                                crate::request::check_token(text, limits)?;
                                put(&mut out.sync_token, text)?;
                            }
                            _ => {
                                let p = &mut ps.as_mut().ok_or(Error::Malformed("property"))?.props;
                                match t {
                                    Target::DisplayName => put(&mut p.display_name, text)?,
                                    Target::Etag => {
                                        if !text.is_empty() {
                                            let strong = text.strip_prefix("W/").unwrap_or(text);
                                            check_etag(strong, limits)?;
                                            put(&mut p.etag, text)?;
                                        }
                                    }
                                    Target::ContentType => put(&mut p.content_type, text)?,
                                    Target::Ctag => put(&mut p.ctag, text)?,
                                    Target::PropToken => {
                                        if !text.is_empty() {
                                            crate::request::check_token(text, limits)?;
                                        }
                                        put(&mut p.sync_token, text)?;
                                    }
                                    Target::CalData => put(&mut p.calendar_data, text)?,
                                    Target::AddrData => put(&mut p.address_data, text)?,
                                    Target::Principal => {
                                        match base.resolve(text, limits.max_href) {
                                            Ok(h) => put(&mut p.principal, &h)?,
                                            Err(Error::Href(Fault::Origin)) => {
                                                let u = Base::external(text, limits.max_href)?;
                                                put(&mut p.principal_url, &u)?
                                            }
                                            Err(e) => return Err(e),
                                        }
                                    }
                                    Target::CalHome => match base.resolve(text, limits.max_href) {
                                        Ok(h) => push_limited(&mut p.calendar_home, h, limits)?,
                                        Err(Error::Href(Fault::Origin)) => {
                                            let u = Base::external(text, limits.max_href)?;
                                            push_limited(&mut p.calendar_home_urls, u, limits)?
                                        }
                                        Err(e) => return Err(e),
                                    },
                                    Target::AbHome => match base.resolve(text, limits.max_href) {
                                        Ok(h) => push_limited(&mut p.addressbook_home, h, limits)?,
                                        Err(Error::Href(Fault::Origin)) => {
                                            let u = Base::external(text, limits.max_href)?;
                                            push_limited(&mut p.addressbook_home_urls, u, limits)?
                                        }
                                        Err(e) => return Err(e),
                                    },
                                    _ => {}
                                }
                            }
                        }
                    }
                } else if let [_, (Ns::Dav, "response"), (Ns::Dav, "propstat")] = path.as_slice() {
                    let p = ps.take().ok_or(Error::Malformed("propstat"))?;
                    let status = p
                        .status
                        .ok_or(Error::Malformed("a propstat with no status"))?;
                    let r = resp.as_mut().ok_or(Error::Malformed("propstat"))?;
                    r.seen += 1;
                    if p.props != Props::default() {
                        r.propstats.push(Propstat {
                            status,
                            props: p.props,
                        });
                    }
                } else if let [_, (Ns::Dav, "response")] = path.as_slice() {
                    let r = resp.take().ok_or(Error::Malformed("response"))?;
                    let (href, spelling) =
                        r.href.ok_or(Error::Malformed("a response with no href"))?;
                    if r.status.is_none() && r.seen == 0 {
                        return Err(Error::Malformed(
                            "a response with no status and no propstat",
                        ));
                    }
                    out.responses.push(Response {
                        href,
                        status: r.status,
                        propstats: r.propstats,
                        spelling: spelling.map(Box::new),
                    });
                }
                path.pop();
            }
        }
    }
    Ok(out)
}

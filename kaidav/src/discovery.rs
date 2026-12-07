//! Finding the calendars and address books: the principal of the signed-in
//! user, its `calendar-home-set` or `addressbook-home-set`, and the
//! collections under a home. Each step is a PROPFIND and a reading of the
//! multistatus that comes back; every href is already on the origin
//! ([`Base::resolve`]).

use crate::multistatus::Multistatus;
use crate::request::{Depth, Prop, Request, propfind};
use crate::url::Base;
use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// Where RFC 6764 says to start when only a host is known.
pub const WELL_KNOWN_CALDAV: &str = "/.well-known/caldav";
pub const WELL_KNOWN_CARDDAV: &str = "/.well-known/carddav";

/// Step 1: PROPFIND for `current-user-principal`, at the context path or the
/// well-known one.
pub fn principal_request(base: &Base, path: &str, limits: &Limits) -> Result<Request, Error> {
    propfind(
        base,
        path,
        Depth::Zero,
        &[Prop::CurrentUserPrincipal],
        limits,
    )
}

/// The principal's path from step 1's reply.
pub fn principal(ms: &Multistatus) -> Result<String, Error> {
    ms.responses
        .iter()
        .flat_map(|r| r.found())
        .find_map(|p| p.principal.clone())
        .ok_or(Error::Malformed("no current-user-principal"))
}

/// Step 2: PROPFIND of the principal for the home set (`cards`: the address
/// book home).
pub fn home_request(
    base: &Base,
    principal: &str,
    cards: bool,
    limits: &Limits,
) -> Result<Request, Error> {
    let prop = if cards {
        Prop::AddressbookHomeSet
    } else {
        Prop::CalendarHomeSet
    };
    propfind(base, principal, Depth::Zero, &[prop], limits)
}

/// The homes (usually one) from step 2's reply.
pub fn homes(ms: &Multistatus, cards: bool, limits: &Limits) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for p in ms.responses.iter().flat_map(|r| r.found()) {
        let set = if cards {
            &p.addressbook_home
        } else {
            &p.calendar_home
        };
        for h in set {
            if out.len() >= limits.max_set {
                return Err(Error::TooMany {
                    what: "homes",
                    max: limits.max_set,
                });
            }
            if !out.contains(h) {
                out.push(h.clone());
            }
        }
    }
    match out.is_empty() {
        true => Err(Error::Malformed("no home set")),
        false => Ok(out),
    }
}

/// Step 3: PROPFIND, depth 1, of a home for what is in it.
pub fn collections_request(base: &Base, home: &str, limits: &Limits) -> Result<Request, Error> {
    let list = [
        Prop::ResourceType,
        Prop::DisplayName,
        Prop::Ctag,
        Prop::SyncToken,
        Prop::SupportedComponents,
    ];
    propfind(base, home, Depth::One, &list, limits)
}

/// A calendar or an address book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub path: String,
    pub name: Option<String>,
    pub ctag: Option<String>,
    pub sync_token: Option<String>,
    /// `VEVENT`, `VTODO`, ... for a calendar; empty when not said.
    pub components: Vec<String>,
    /// An address book, not a calendar.
    pub cards: bool,
}

/// The calendars (or address books, with `cards`) in step 3's reply.
pub fn collections(ms: &Multistatus, cards: bool) -> Vec<Collection> {
    let mut out = Vec::new();
    for r in &ms.responses {
        let mut c = Collection {
            path: r.href.clone(),
            name: None,
            ctag: None,
            sync_token: None,
            components: Vec::new(),
            cards,
        };
        let mut is = false;
        for p in r.found() {
            is |= if cards { p.addressbook } else { p.calendar };
            c.name = c.name.or_else(|| p.display_name.clone());
            c.ctag = c.ctag.or_else(|| p.ctag.clone());
            c.sync_token = c.sync_token.or_else(|| p.sync_token.clone());
            if c.components.is_empty() {
                c.components = p.components.clone();
            }
        }
        if is {
            out.push(c);
        }
    }
    out
}

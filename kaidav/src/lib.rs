//! kaidav, WebDAV for CalDAV and CardDAV (P6 plan W-3, ahead of the wiring).
//! Sans-IO: this crate builds the requests ([`Request`]: method, path,
//! headers, body) and reads the replies; the caller owns the socket, TLS,
//! credentials and redirects.
//!
//! - **Requests** ([`request`]): PROPFIND, the REPORTs (`calendar-query` with a
//!   time range, `addressbook-query`, `calendar-multiget`,
//!   `addressbook-multiget`, `sync-collection`), PUT with `If-Match` or
//!   `If-None-Match`, and DELETE with `If-Match`. A write with no etag, or one
//!   that is not a strong entity tag, is [`Error::NoEtag`] or
//!   [`Error::BadEtag`] before anything is built.
//! - **207 multistatus** ([`multistatus`]): hrefs, each propstat with its
//!   status, `getetag`, `getctag`, `sync-token`, `calendar-data` and
//!   `address-data` (handed to [`kaical`] by [`Response::calendar`] and
//!   [`Response::contacts`]).
//! - **Discovery** ([`discovery`]): `current-user-principal`,
//!   `calendar-home-set`, `addressbook-home-set` and the collections under a
//!   home, by PROPFIND.
//! - **Sync** ([`sync`]): the sync-token and the etags last seen, and what a
//!   `sync-collection` reply changed; and the sync plan ([`sync::Plan`]):
//!   against the device's members, what to fetch, delete locally, upload
//!   (`If-Match`) and what is in conflict (the server's copy kept, the local
//!   one saved as a copy), with the new token kept only after every step
//!   succeeded.
//!
//! The server is the adversary. Every `href` is resolved against the request
//! URL ([`Base::resolve`]) and one that leaves the origin, changes the scheme,
//! climbs past the root or is not a URI is [`Error::Href`]. Each is kept in
//! its normal form, to compare, and as the server spelled it, to send back
//! ([`Response::spelled`]). The XML is read by
//! `kaidoc::xml`, which refuses a DOCTYPE (so any entity), caps nesting and
//! checks that tags match; on top of that [`Limits`] caps the body, the
//! responses, the properties in one, the hrefs in one set, the text of a
//! value, and the sync-token. Every refusal is a named [`Error`]; nothing
//! panics, and the work is one pass over the body.
//!
//! A reply is read whole or not at all: one bad href, status or value anywhere
//! in a multistatus is an [`Error`] for the whole reply, and nothing from the
//! part before it is returned ([`SyncState::apply`] likewise changes nothing
//! on an error). A server with one odd member therefore fails the sync, which
//! is the safe side. The one href that may leave the origin is a principal or
//! home set, reported as a URL ([`discovery::Place::Url`], iCloud's shape).
//! Entity tags are kept as written; a weak one (`W/"..."`) is flagged
//! ([`Response::etag_is_weak`], [`Changes::weak`]) and is refused in
//! `If-Match`. A refusal's `DAV:error` body is read by
//! [`precondition::precondition`] (`valid-sync-token` resets a [`SyncState`]).
//!
//! Not here: sockets, TLS, authentication, redirects, `Depth: infinity`,
//! locks, ACLs, scheduling (iTIP), free-busy, `expand`, and the retry after
//! a `412` (the caller sees the status).
//!
//! `no_std` with `alloc`.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod discovery;
pub mod multistatus;
pub mod precondition;
pub mod request;
pub mod sync;
mod time;
pub mod url;
mod xmlw;

pub use discovery::{Collection, Place};
pub use multistatus::{Multistatus, Props, Propstat, Response, parse as parse_multistatus};
pub use request::{Component, Condition, Depth, Match, Prop, Request};
pub use sync::{Changes, Local, Plan, Step, SyncState};
pub use url::{Base, Fault};

use alloc::string::String;
use core::fmt;

/// What one reply, or one request, may take. The defaults hold a large real
/// calendar and no more; a caller may lower them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The body's bytes, read or written.
    pub max_body: usize,
    /// XML elements open at once.
    pub max_depth: usize,
    /// `response` elements in a multistatus (and hrefs in a multiget).
    pub max_responses: usize,
    /// Elements in the whole body, known or not.
    pub max_elements: usize,
    /// `propstat` elements in one response.
    pub max_propstats: usize,
    /// Hrefs in one set (`calendar-home-set`) or components in one list.
    pub max_set: usize,
    /// One href's bytes (and a request path's).
    pub max_href: usize,
    /// One entity tag's bytes.
    pub max_etag: usize,
    /// A sync-token's bytes, in a request or a reply.
    pub max_token: usize,
    /// A text value's bytes (a name, a status line).
    pub max_text: usize,
    /// One `calendar-data` or `address-data` value's bytes.
    pub max_data: usize,
    /// Items a [`SyncState`] keeps.
    pub max_items: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_body: 16 << 20,
            max_depth: 32,
            max_responses: 20_000,
            max_elements: 400_000,
            max_propstats: 16,
            max_set: 16,
            max_href: 2048,
            max_etag: 256,
            max_token: 2048,
            max_text: 1024,
            max_data: 4 << 20,
            max_items: 100_000,
        }
    }
}

/// Why a request was not built, or a reply was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The XML was refused by `kaidoc::xml` (`Doctype`, `BadEntity`,
    /// `Truncated`, `Mismatched`, `TooBig("depth")`, `BadUtf8`, `Malformed`).
    Xml(kaidoc::Error),
    /// The body is XML, but its root is not `DAV:multistatus`.
    NotMultistatus,
    /// The reply's HTTP status is not the one this reply is read for.
    Status(u16),
    /// A `propstat` or `response` status that is not `HTTP/1.x NNN [reason]`.
    BadStatusLine,
    /// An href the server may not point to; see [`Fault`].
    Href(Fault),
    /// More than the limit of this: `what`.
    TooMany { what: &'static str, max: usize },
    /// A value over its limit: `what`.
    TooLong { what: &'static str, max: usize },
    /// A reply that is XML but not what the protocol says (the reason).
    Malformed(&'static str),
    /// A write with no entity tag to be conditional on.
    NoEtag,
    /// An entity tag that is not a strong `"..."` (or, in a reply, not one).
    BadEtag,
    /// A sync-token that is empty, over the cap or has a control character.
    BadToken,
    /// A time range that is empty or backwards, or outside years 0 to 9999.
    BadRange,
    /// A name, header value or text that cannot go into a request.
    BadValue(&'static str),
    /// In a full listing, a member deleted or changed here (`local`) that the
    /// listing leaves out but lists under another spelling (`listed`: the
    /// same bytes once every escape is decoded, `a+b.ics` and `a%2Bb.ics`).
    /// Taken for gone, the change here would be lost and `listed` fetched as
    /// a new member. A server that decodes paths (Radicale) keeps the two as
    /// one member: move the device's member to `listed` and plan again.
    Twin { local: String, listed: String },
    /// A `calendar-data` or `address-data` body kaical refused.
    Data(kaical::Error),
}

impl From<kaidoc::Error> for Error {
    fn from(e: kaidoc::Error) -> Self {
        Error::Xml(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Xml(e) => write!(f, "the reply's XML: {e}"),
            Error::NotMultistatus => f.write_str("the reply is not a DAV:multistatus"),
            Error::Status(s) => write!(f, "the server answered {s}"),
            Error::BadStatusLine => f.write_str("a status line that is not HTTP/1.x NNN"),
            Error::Href(why) => write!(f, "an href that may not be followed ({why:?})"),
            Error::TooMany { what, max } => write!(f, "more than {max} {what}"),
            Error::TooLong { what, max } => write!(f, "{what} longer than {max} bytes"),
            Error::Malformed(why) => write!(f, "malformed reply: {why}"),
            Error::NoEtag => f.write_str("a write needs the entity tag it replaces"),
            Error::BadEtag => f.write_str("an entity tag that is not a strong quoted string"),
            Error::BadToken => f.write_str("a sync-token that cannot be used"),
            Error::BadRange => f.write_str("a time range that is empty or out of range"),
            Error::BadValue(what) => write!(f, "{what} cannot go into a request"),
            Error::Twin { local, listed } => {
                write!(f, "{local}, changed or deleted here, is listed as {listed}")
            }
            Error::Data(e) => write!(f, "calendar or contact data: {e}"),
        }
    }
}

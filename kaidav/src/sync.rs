//! What a collection looked like at the last sync: its sync-token and the
//! entity tag of each member, and what a `sync-collection` reply changed
//! (RFC 6578). A reply is applied whole or not at all. With the device's own
//! members, a reply gives a [`Plan`] of steps, and the token is kept only once
//! every step succeeded.
//!
//! A state is used in one of two modes, not both:
//! - **apply** ([`SyncState::apply`], [`SyncState::items`]): the state keeps
//!   each member's entity tag and says what a reply changed. It never infers
//!   a member gone from a reply leaving it out.
//! - **plan** ([`SyncState::plan`], [`SyncState::advance`]): the device holds
//!   the members and their tags, and the state keeps only the token and, while
//!   a full listing comes in pages, what its pages listed. `advance` does not
//!   change `items`.
//!
//! `apply` ends a listing `plan` began, so a later reply is read as a delta.
//!
//! Hrefs are compared in the normal form [`crate::Base::resolve`] writes
//! (`uid%40h.ics` and `uid@h.ics` are one member; see there for what that
//! relies on), and requests go to the server's own spelling
//! ([`Changes::spelled`], [`Plan::spelled`]).

mod plan;
pub use plan::{Local, Outcome, Plan, Server, Step};

use crate::multistatus::Multistatus;
use crate::precondition::{Failed, precondition};
use crate::request::{self, Prop, Request, check_token};
use crate::url::Base;
use crate::{Error, Limits};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// One collection's sync state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncState {
    /// The collection's path, with a trailing `/`.
    collection: String,
    token: Option<String>,
    items: BTreeMap<String, String>,
    /// While a full listing (the first sync, or after a reset) comes in
    /// pages cut short by `507`: the members its pages so far listed.
    listing: Option<BTreeSet<String>>,
}

/// What one reply changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Members new or with a new entity tag (fetch these with a multiget).
    pub changed: Vec<String>,
    /// For each member in `changed` that the reply spells otherwise than its
    /// href: the href and the server's own spelling, which the multiget sends
    /// ([`crate::Response::spelled`]). The state keeps no spelling
    /// ([`SyncState::items`] is keyed by the href): a caller that later PUTs
    /// or DELETEs the member keeps this, or the multiget reply's
    /// [`crate::Response::spelled`], and sends that. Sent to the href, the
    /// request goes to a path a server keying by its own bytes does not know.
    pub spelled: Vec<(String, String)>,
    /// Members that are gone.
    pub removed: Vec<String>,
    /// Members in `changed` whose entity tag is weak (`W/"..."`): they cannot
    /// be used in an `If-Match`, so a write to one fetches it first.
    pub weak: Vec<String>,
    /// The server stopped early (`507` on the collection): ask again with the
    /// new token.
    pub truncated: bool,
}

impl SyncState {
    /// Nothing synced yet: the first request has no token. `collection` is
    /// resolved against `base` like any href (so it is on the origin, and its
    /// escapes are written as the replies' are, in upper case).
    pub fn new(base: &Base, collection: &str, limits: &Limits) -> Result<SyncState, Error> {
        let mut c = base.resolve(collection, limits.max_href)?;
        if !c.ends_with('/') {
            c.push('/');
        }
        Ok(SyncState {
            collection: c,
            token: None,
            items: BTreeMap::new(),
            listing: None,
        })
    }

    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Path to entity tag of each member known. The path is the normal form,
    /// not the server's spelling: a write to a member goes to the spelling the
    /// caller kept from [`Changes::spelled`] or [`crate::Response::spelled`].
    pub fn items(&self) -> &BTreeMap<String, String> {
        &self.items
    }

    /// Start over (the server said the token is not valid): the next request
    /// has no token, and the next reply lists every member.
    pub fn reset(&mut self) {
        self.token = None;
        self.items.clear();
        self.listing = None;
    }

    /// The next REPORT.
    pub fn request(
        &self,
        base: &Base,
        limit: Option<u32>,
        limits: &Limits,
    ) -> Result<Request, Error> {
        request::sync_collection(
            base,
            &self.collection,
            self.token(),
            limit,
            &[Prop::GetEtag, Prop::ResourceType],
            limits,
        )
    }

    /// The server refused a request made with this state's token. If it is
    /// the `DAV:valid-sync-token` refusal (`403`, or `409` or `412` from a
    /// server that differs), the state is reset (the next request has no
    /// token and the reply lists everything) and this says `true`; any other
    /// reply is `false` and nothing changes.
    pub fn token_rejected(
        &mut self,
        status: u16,
        body: &[u8],
        limits: &Limits,
    ) -> Result<bool, Error> {
        if !matches!(status, 403 | 409 | 412) {
            return Ok(false);
        }
        match precondition(body, limits)? {
            Some(Failed::ValidSyncToken) => {
                self.reset();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Apply a `sync-collection` reply. The reply must carry a sync-token. A
    /// reply cut short (`507`) at the token it was asked from makes no
    /// progress, and is refused. It ends any full listing in pages that
    /// [`SyncState::plan`] began (the modes do not mix; see the module doc).
    pub fn apply(&mut self, ms: &Multistatus, limits: &Limits) -> Result<Changes, Error> {
        let token = ms
            .sync_token
            .as_deref()
            .ok_or(Error::Malformed("no sync-token"))?;
        check_token(token, limits)?;
        // Path to Some(etag), or None for gone, as this reply left it; and
        // the server's spelling of those it spells otherwise.
        let mut delta: BTreeMap<&str, Option<&str>> = BTreeMap::new();
        let mut spelled: BTreeMap<&str, &str> = BTreeMap::new();
        let mut truncated = false;
        for r in &ms.responses {
            if r.href.trim_end_matches('/') == self.collection.trim_end_matches('/') {
                truncated |= r.status == Some(507) || r.propstats.iter().any(|p| p.status == 507);
                continue;
            }
            if !r.href.starts_with(&self.collection) {
                return Err(Error::Malformed("a member outside the collection"));
            }
            match r.status {
                Some(404) => {
                    delta.insert(&r.href, None);
                    continue;
                }
                Some(s) if !(200..300).contains(&s) => return Err(Error::Status(s)),
                _ => {}
            }
            if r.found().any(|p| p.collection) {
                continue;
            }
            let etag = r.etag().ok_or(Error::NoEtag)?;
            delta.insert(&r.href, Some(etag));
            match r.spelling() {
                Some(s) => spelled.insert(&r.href, s),
                None => spelled.remove(r.href.as_str()),
            };
        }
        if truncated && self.token.as_deref() == Some(token) {
            return Err(Error::Malformed("cut short at the token it was asked from"));
        }
        let mut changes = Changes {
            truncated,
            ..Changes::default()
        };
        let mut size = self.items.len();
        for (path, etag) in &delta {
            match (etag, self.items.get(*path)) {
                (Some(e), Some(old)) if old == e => {}
                (Some(e), old) => {
                    size += usize::from(old.is_none());
                    if e.starts_with("W/") {
                        changes.weak.push(String::from(*path));
                    }
                    if let Some(s) = spelled.get(path) {
                        changes
                            .spelled
                            .push((String::from(*path), String::from(*s)));
                    }
                    changes.changed.push(String::from(*path));
                }
                (None, Some(_)) => {
                    size -= 1;
                    changes.removed.push(String::from(*path));
                }
                (None, None) => {}
            }
        }
        if size > limits.max_items {
            return Err(Error::TooMany {
                what: "synced items",
                max: limits.max_items,
            });
        }
        for (path, etag) in delta {
            match etag {
                Some(e) if self.items.get(path).is_some_and(|old| old == e) => {}
                Some(e) => {
                    self.items.insert(String::from(path), String::from(e));
                }
                None => {
                    self.items.remove(path);
                }
            }
        }
        self.token = Some(String::from(token));
        self.listing = None;
        Ok(changes)
    }
}

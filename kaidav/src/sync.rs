//! What a collection looked like at the last sync: its sync-token and the
//! entity tag of each member, and what a `sync-collection` reply changed
//! (RFC 6578). A reply is applied whole or not at all.

use crate::multistatus::Multistatus;
use crate::request::{self, Prop, Request, check_token};
use crate::url::Base;
use crate::{Error, Limits};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// One collection's sync state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncState {
    /// The collection's path, with a trailing `/`.
    collection: String,
    token: Option<String>,
    items: BTreeMap<String, String>,
}

/// What one reply changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Members new or with a new entity tag (fetch these with a multiget).
    pub changed: Vec<String>,
    /// Members that are gone.
    pub removed: Vec<String>,
    /// The server stopped early (`507` on the collection): ask again with the
    /// new token.
    pub truncated: bool,
}

impl SyncState {
    /// Nothing synced yet: the first request has no token.
    pub fn new(collection: &str) -> SyncState {
        let mut c = String::from(collection);
        if !c.ends_with('/') {
            c.push('/');
        }
        SyncState {
            collection: c,
            token: None,
            items: BTreeMap::new(),
        }
    }

    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    /// Path to entity tag of each member known.
    pub fn items(&self) -> &BTreeMap<String, String> {
        &self.items
    }

    /// Start over (the server said the token is not valid): the next request
    /// has no token, and the next reply lists every member.
    pub fn reset(&mut self) {
        self.token = None;
        self.items.clear();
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
            &[Prop::GetEtag],
            limits,
        )
    }

    /// Apply a `sync-collection` reply. The reply must carry a sync-token.
    pub fn apply(&mut self, ms: &Multistatus, limits: &Limits) -> Result<Changes, Error> {
        let token = ms
            .sync_token
            .as_deref()
            .ok_or(Error::Malformed("no sync-token"))?;
        check_token(token, limits)?;
        // Path to Some(etag), or None for gone, as this reply left it.
        let mut delta: BTreeMap<&str, Option<&str>> = BTreeMap::new();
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
        }
        let mut changes = Changes {
            truncated,
            ..Changes::default()
        };
        let mut size = self.items.len();
        for (path, etag) in &delta {
            match (etag, self.items.get(*path)) {
                (Some(e), Some(old)) if old == e => {}
                (Some(_), old) => {
                    size += usize::from(old.is_none());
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
        Ok(changes)
    }
}

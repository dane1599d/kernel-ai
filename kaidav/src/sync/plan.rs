//! The sync plan: given the device's members and a `sync-collection` (or
//! multistatus) reply, what to fetch, what to delete locally, what to upload
//! and what is in conflict; then, step by step, how each went. The new
//! sync-token is kept only once every step succeeded ([`SyncState::advance`]).
//!
//! A reply to a request with no token (the first sync, or after a reset) is
//! a full listing: a member the device holds at a tag that it leaves out is
//! gone from the server. Cut short (`507`), the listing goes on in the pages
//! after it, and what none of them listed is gone once the last is in. Each
//! page is asked from the token of the one before, so it also carries what
//! changed since (RFC 6578 section 3.6): a member uploaded while the listing
//! is in pages is on none of the pages before, and the server must list it
//! on a later one, which is what keeps it from being taken for gone. A
//! member a later page answers `404` leaves the listing.
//!
//! A conflict (changed on both sides) keeps the server's copy and has the
//! caller save the local one as a copy first: nothing local is lost without
//! the caller having been told to keep it. An upload the server refuses as a
//! conflict (`403`, `409`, `412`) becomes one of these.

use super::SyncState;
use crate::multistatus::Multistatus;
use crate::request::check_token;
use crate::url::is_normal_path;
use crate::{Error, Limits};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// A member as the device holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Local<'a> {
    /// Its path in the collection, spelled as [`crate::Base::resolve`]
    /// writes one, and so as the replies' hrefs are: no `.` or `..` segment,
    /// escapes in upper case, and letters, digits, `-._~`, `:` and `@`
    /// unescaped (`uid@h.ics`, not `uid%40h.ics`). Pass a stored href
    /// through `resolve` first: one spelled otherwise refuses the plan.
    pub href: &'a str,
    /// The server's entity tag it was last fetched or written at; `None` if
    /// it was made here and never uploaded (a change, whatever `dirty` says).
    pub etag: Option<&'a str>,
    /// Changed here since that tag.
    pub dirty: bool,
    /// Deleted here (and not yet on the server).
    pub deleted: bool,
}

/// What the server holds of a member in conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Server {
    /// Changed, at this entity tag: fetch it.
    Changed(String),
    /// Gone from the server: the local original goes.
    Gone,
    /// Not known (an upload was refused as a conflict): fetch it.
    Unknown,
}

/// One thing to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Fetch the server's copy (a multiget): new, or changed there.
    Fetch { href: String, weak: bool },
    /// Remove the local copy: the server removed it.
    DeleteLocal { href: String },
    /// PUT the local copy: `If-Match` its tag, or `If-None-Match: *` (`None`)
    /// for one never uploaded.
    Put {
        href: String,
        if_match: Option<String>,
    },
    /// DELETE it on the server, `If-Match` its tag.
    Delete { href: String, if_match: String },
    /// Changed on both sides. Save the local copy as a new member first
    /// (unless it was a deletion, which has nothing to save), then take the
    /// server's: fetch it, or remove the original if it is gone.
    Conflict {
        href: String,
        server: Server,
        local_deleted: bool,
    },
}

impl Step {
    pub fn href(&self) -> &str {
        match self {
            Step::Fetch { href, .. }
            | Step::DeleteLocal { href }
            | Step::Put { href, .. }
            | Step::Delete { href, .. }
            | Step::Conflict { href, .. } => href,
        }
    }
}

/// How a step went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Done,
    Failed,
}

/// What a reply and the device's members say to do, and how far it got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    steps: Vec<Step>,
    outcomes: Vec<Outcome>,
    token: String,
    /// The reply is a full listing, or a page of one.
    full: bool,
    /// On a page of a full listing cut short: the members it listed that no
    /// page before it did, for [`SyncState::advance`] to keep.
    listed: Vec<String>,
    /// On a page of a full listing cut short: the members a page before
    /// listed that it says are gone, for [`SyncState::advance`] to drop.
    unlisted: Vec<String>,
    /// The server stopped early (`507` on the collection): more to fetch.
    /// Once the token is kept, ask again from it at once (RFC 6578 section
    /// 3.6).
    pub truncated: bool,
    /// Members of a delta outside the collection, left out (in a full
    /// listing, one refuses the plan).
    pub dropped: usize,
}

/// The server's word on one member in the reply.
#[derive(Clone, Copy)]
enum Said<'r> {
    At(&'r str),
    Gone,
}

impl SyncState {
    /// The plan for `reply` against the device's members `local`.
    ///
    /// With no token held (or a full listing cut short before), `reply` is a
    /// full listing: a member held at a tag that it leaves out is gone, or,
    /// on a page cut short, waits for the pages after it. This is the plan
    /// mode (see [`crate::sync`]): [`SyncState::apply`] ends a listing.
    ///
    /// Refused whole: a reply with no token or an unusable one, a member
    /// twice, a member status other than `2xx` or `404`, a member with no
    /// entity tag, a member outside the collection in a full listing, a page
    /// cut short at the token it was asked from; local members twice, outside
    /// the collection or not spelled as the replies are ([`Local::href`]), or
    /// more of them (or of both together) than [`Limits::max_items`]; and, on
    /// a page of a full listing cut short, more members listed by its pages
    /// so far (less those since gone) than [`Limits::max_items`].
    pub fn plan(
        &self,
        local: &[Local<'_>],
        reply: &Multistatus,
        limits: &Limits,
    ) -> Result<Plan, Error> {
        let token = reply
            .sync_token
            .as_deref()
            .ok_or(Error::Malformed("no sync-token"))?;
        check_token(token, limits)?;
        let too_many = Error::TooMany {
            what: "synced items",
            max: limits.max_items,
        };
        if local.len() > limits.max_items {
            return Err(too_many);
        }
        let full = self.token.is_none() || self.listing.is_some();
        let collection = self.collection.trim_end_matches('/');
        let mut said: BTreeMap<&str, Said<'_>> = BTreeMap::new();
        let (mut truncated, mut dropped) = (false, 0);
        for r in &reply.responses {
            if r.href.trim_end_matches('/') == collection {
                truncated |= r.status == Some(507) || r.propstats.iter().any(|p| p.status == 507);
                continue;
            }
            if !r.href.starts_with(&self.collection) {
                // What a full listing drops it would take for gone.
                if full {
                    return Err(Error::Malformed("a member outside the collection"));
                }
                dropped += 1;
                continue;
            }
            let word = match r.status {
                Some(404) => Said::Gone,
                Some(s) if !(200..300).contains(&s) => return Err(Error::Status(s)),
                _ if r.found().any(|p| p.collection) => continue,
                _ => Said::At(r.etag().ok_or(Error::NoEtag)?),
            };
            if said.insert(&r.href, word).is_some() {
                return Err(Error::Malformed("the same member twice"));
            }
        }
        // A server that cuts a reply short at the token it was asked from
        // would be asked the same again, for ever.
        if truncated && self.token.as_deref() == Some(token) {
            return Err(Error::Malformed("cut short at the token it was asked from"));
        }
        let listed_before = |href: &str| self.listing.as_ref().is_some_and(|l| l.contains(href));
        let (mut listed, mut unlisted) = (Vec::new(), Vec::new());
        if full && truncated {
            let new = |(h, w): &(&&str, &Said<'_>)| matches!(w, Said::At(_)) && !listed_before(h);
            let left = |(h, w): &(&&str, &Said<'_>)| matches!(w, Said::Gone) && listed_before(h);
            let before = self.listing.as_ref().map_or(0, BTreeSet::len);
            let after = before.saturating_sub(said.iter().filter(left).count());
            if after + said.iter().filter(new).count() > limits.max_items {
                return Err(too_many);
            }
            let href = |(h, _): (&&str, &Said<'_>)| String::from(*h);
            listed = said.iter().filter(new).map(href).collect();
            unlisted = said.iter().filter(left).map(href).collect();
        }
        let mut plan = Plan {
            steps: Vec::new(),
            outcomes: Vec::new(),
            token: String::from(token),
            full,
            listed,
            unlisted,
            truncated,
            dropped,
        };
        let mut seen: BTreeMap<&str, ()> = BTreeMap::new();
        for item in local {
            if !item.href.starts_with(&self.collection) || item.href.len() == self.collection.len()
            {
                return Err(Error::BadValue("a local member outside the collection"));
            }
            if !is_normal_path(item.href) {
                return Err(Error::BadValue("a local href not spelled as replies are"));
            }
            if seen.insert(item.href, ()).is_some() {
                return Err(Error::Malformed("the same local member twice"));
            }
            let word = match said.remove(item.href) {
                // Left out of a full listing: gone, or on a page still to come.
                None if full && item.etag.is_some() && !listed_before(item.href) => {
                    if truncated {
                        continue;
                    }
                    Some(Said::Gone)
                }
                word => word,
            };
            if let Some(step) = decide(item, word) {
                plan.steps.push(step);
            }
        }
        // What the server has that the device does not.
        if local.len() + said.len() > limits.max_items {
            return Err(too_many);
        }
        for (href, word) in said {
            if let Said::At(etag) = word {
                plan.steps.push(Step::Fetch {
                    href: String::from(href),
                    weak: etag.starts_with("W/"),
                });
            }
        }
        plan.outcomes = alloc::vec![Outcome::Pending; plan.steps.len()];
        Ok(plan)
    }

    /// Keep `plan`'s sync-token: only once every step is done. Says whether
    /// it was kept. A page cut short (`507`) is kept too, and the next REPORT
    /// goes from it (RFC 6578 section 3.6); on a full listing, the members it
    /// listed join the listing, and those it said are gone leave it.
    pub fn advance(&mut self, plan: &Plan) -> bool {
        let Some(token) = plan.token() else {
            return false;
        };
        self.token = Some(String::from(token));
        if plan.full && plan.truncated {
            let listing = self.listing.get_or_insert_with(BTreeSet::new);
            listing.extend(plan.listed.iter().cloned());
            for href in &plan.unlisted {
                listing.remove(href);
            }
        } else {
            self.listing = None;
        }
        true
    }
}

/// The step for one local member, given what the reply said of it.
fn decide(item: &Local<'_>, said: Option<Said<'_>>) -> Option<Step> {
    let href = String::from(item.href);
    let local_tag = item.etag;
    // The server changed it: a tag other than the one held here.
    let changed = match said {
        Some(Said::At(e)) if local_tag != Some(e) => Some(e),
        _ => None,
    };
    let gone = matches!(said, Some(Said::Gone));
    let weak = local_tag.is_some_and(|e| e.starts_with("W/"));
    let conflict = |server| Step::Conflict {
        href: String::from(item.href),
        server,
        local_deleted: item.deleted,
    };
    if item.deleted {
        return match (changed, gone, local_tag) {
            (Some(e), ..) => Some(conflict(Server::Changed(String::from(e)))),
            // Both sides removed it, or it never reached the server.
            (None, true, _) | (None, false, None) => Some(Step::DeleteLocal { href }),
            // A weak tag cannot be in an `If-Match`: take the server's.
            (None, false, Some(_)) if weak => Some(conflict(Server::Unknown)),
            (None, false, Some(e)) => Some(Step::Delete {
                href,
                if_match: String::from(e),
            }),
        };
    }
    // Never uploaded is a change here, whatever `dirty` says.
    if item.dirty || local_tag.is_none() {
        return match (changed, gone) {
            (Some(e), _) => Some(conflict(Server::Changed(String::from(e)))),
            (None, true) if local_tag.is_some() => Some(conflict(Server::Gone)),
            (None, false) if weak => Some(conflict(Server::Unknown)),
            // Never uploaded, against a tombstone: nothing there to lose.
            (None, _) => Some(Step::Put {
                href,
                if_match: local_tag.map(String::from),
            }),
        };
    }
    match (changed, gone) {
        (Some(e), _) => Some(Step::Fetch {
            href,
            weak: e.starts_with("W/"),
        }),
        (None, true) => Some(Step::DeleteLocal { href }),
        (None, false) => None,
    }
}

impl Plan {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn outcomes(&self) -> &[Outcome] {
        &self.outcomes
    }

    /// The reply's sync-token, once every step is done; `None` before. A
    /// reply cut short has one too: the next REPORT goes from it.
    pub fn token(&self) -> Option<&str> {
        let done = self.outcomes.iter().all(|o| *o == Outcome::Done);
        done.then_some(self.token.as_str())
    }

    /// How step `step` went: the HTTP status of its request (a fetch's
    /// multiget, a PUT, a DELETE), or for a step done here (a local delete,
    /// a conflict saved), `200` if it was done and any other status if not.
    ///
    /// A PUT or DELETE refused with `403`, `409` or `412` changed on the
    /// server meanwhile: the step becomes a [`Step::Conflict`], pending again,
    /// and this returns it. A DELETE answered `404` is done: the member is
    /// gone, as asked. Anything else that is not `2xx` fails the step (and so
    /// the token). A step already reported is [`Error::BadValue`].
    pub fn report(&mut self, step: usize, status: u16) -> Result<Option<&Step>, Error> {
        let (Some(s), Some(Outcome::Pending)) = (self.steps.get(step), self.outcomes.get(step))
        else {
            return Err(Error::BadValue("a step not pending"));
        };
        let delete = matches!(s, Step::Delete { .. });
        let upload = delete || matches!(s, Step::Put { .. });
        if upload && matches!(status, 403 | 409 | 412) {
            let local_deleted = delete;
            let href = String::from(s.href());
            self.steps[step] = Step::Conflict {
                href,
                server: Server::Unknown,
                local_deleted,
            };
            return Ok(Some(&self.steps[step]));
        }
        self.outcomes[step] = match status {
            200..=299 => Outcome::Done,
            404 if delete => Outcome::Done,
            _ => Outcome::Failed,
        };
        Ok(None)
    }
}

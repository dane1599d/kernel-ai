//! Installs from a mirror (ADR 0011 §8; P4 task 2): the fixed `pkgrepo=`
//! destination, which serves the repository's layout, `metadata/` and
//! `targets/<sha256>.<name>-<version>.kpkg` (consistent snapshots).
//!
//! Everything goes through one [`Exchange`]: PKG_FETCH in the OS, a socket in
//! the host tests. Each request is `kabi::pkgrepo::request`, a GET of at most
//! [`PIECE`] bytes of one file, so each response stays under the kernel's 256
//! KiB limit; a longer file comes in pieces. The transport is never trusted:
//! metadata is checked with `kaituf` against the root the device holds
//! ([`TufCache`]), and a package by its length and SHA-256 when the store has
//! fetched it, then by its own header (`store`'s rule).

use crate::index::Index;
use crate::resolve::Entry;
use crate::store::{PIECE, Source, Volume};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use kaituf::meta::TargetFile;
use kaituf::updater::{Cache, Remote, Updater};

/// The role that lists every package (ADR 0011 §3), delegated by `targets`.
pub const ROLE: &str = "packages";
/// Where the device keeps verified metadata in its store, by role.
pub const TUF_DIR: &str = "pkg/tuf";

/// One HTTP/1.1 request to the mirror and its whole response.
pub trait Exchange {
    fn exchange(&mut self, request: &[u8]) -> Result<Vec<u8>, String>;
}

/// The mirror, through `E`.
pub struct Mirror<E> {
    exchange: E,
    /// Requests sent so far.
    pub requests: usize,
}

impl<E: Exchange> Mirror<E> {
    pub fn new(exchange: E) -> Self {
        Mirror {
            exchange,
            requests: 0,
        }
    }

    /// Up to `len` bytes of `path` from `offset`: fewer at its end, none past
    /// it, and None when the mirror has no such file.
    pub fn range(
        &mut self,
        path: &str,
        offset: u64,
        len: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let len = len.min(PIECE);
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        let request = kabi::pkgrepo::request(path, offset, offset + len as u64 - 1)?;
        self.requests += 1;
        let response = self.exchange.exchange(request.as_bytes())?;
        let response = llmproto::http::parse_response(&response, true)
            .map_err(|why| format!("the mirror's answer for {path}: {why:?}"))?;
        let body = match response.status {
            206 => response.body,
            // A whole file, from a server that ignores ranges.
            200 => {
                let start = usize::try_from(offset).unwrap_or(usize::MAX);
                response.body.get(start..).unwrap_or_default().to_vec()
            }
            416 => Vec::new(),
            403 | 404 => return Ok(None),
            status => return Err(format!("the mirror answered {status} for {path}")),
        };
        if body.len() > len && response.status == 206 {
            return Err(format!("the mirror sent more of {path} than was asked"));
        }
        Ok(Some(body.into_iter().take(len).collect()))
    }

    /// The whole of `path`, at most `max` bytes and one more to show it is too
    /// long; None when the mirror has no such file.
    pub fn whole(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
        let cap = usize::try_from(max).unwrap_or(usize::MAX).saturating_add(1);
        let mut out = Vec::new();
        loop {
            let want = PIECE.min(cap - out.len());
            let Some(piece) = self.range(path, out.len() as u64, want)? else {
                return match out.is_empty() {
                    true => Ok(None),
                    false => Err(format!("{path} went away while it was read")),
                };
            };
            let short = piece.len() < want;
            out.extend_from_slice(&piece);
            if short || out.len() >= cap {
                return Ok(Some(out));
            }
        }
    }
}

impl<E: Exchange> Remote for Mirror<E> {
    fn fetch(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>, kaituf::Error> {
        self.whole(&format!("/metadata/{name}"), max)
            .map_err(kaituf::Error::Io)
    }
}

impl<E: Exchange> Source for Mirror<E> {
    fn fetch(&mut self, entry: &Entry, offset: u64, len: usize) -> Result<Vec<u8>, String> {
        let path = format!(
            "/targets/{}.{}-{}.kpkg",
            crate::hex(&entry.sha),
            entry.name,
            entry.version
        );
        // A target the index lists but the mirror doesn't serve (403 or 404,
        // say while it syncs) is a fetch error, so the store keeps what it has
        // of it; an empty piece would end the object short, as a tampered one.
        self.range(&path, offset, len)?
            .ok_or_else(|| format!("the mirror has no {path}"))
    }
}

/// The device's trusted metadata, kept in its store under [`TUF_DIR`], one file
/// a role, as the repository served it. `root` starts as the root the image
/// carries.
pub struct TufCache<'a> {
    pub vol: &'a mut dyn Volume,
}

/// The action a save is (ADR 0004 §4): the cache's own, no logged action's
/// (ADR 0002), so undoing one never takes the cache back with it.
pub const SAVE_ACTION: u64 = 0;

impl Cache for TufCache<'_> {
    fn load(&mut self, role: &str) -> Result<Option<Vec<u8>>, kaituf::Error> {
        self.vol
            .read(&format!("{TUF_DIR}/{role}.json"))
            .map_err(kaituf::Error::Io)
    }

    /// One action, so one kaifs commit with its undo record: outside an
    /// action `fs` makes the truncate durable before the new bytes, and a
    /// crash between them would leave the root or the rollback floor empty.
    fn save(&mut self, role: &str, bytes: &[u8]) -> Result<(), kaituf::Error> {
        let path = format!("{TUF_DIR}/{role}.json");
        // `in_action` aborts on any failure: an action `fs` keeps open (a
        // NoSpace or NotDir from a create) would answer every other writer of
        // the volume Busy.
        crate::store::in_action(self.vol, SAVE_ACTION, |vol| vol.write(&path, bytes))
            .map_err(kaituf::Error::Io)
    }
}

/// What a mirror's index holds, and what of it was refused.
#[derive(Debug, Default)]
pub struct Listing {
    /// Each package's entry, in the order its role lists them.
    pub entries: Vec<Entry>,
    /// Each refused target's path, and why.
    pub refused: Vec<(String, String)>,
    /// Each listed package's index entry, for the catalogue (`crate::catalog`).
    pub indexes: Vec<Index>,
    /// Each agent's target, as the role lists it: never in `entries` nor
    /// `indexes`, so no app install takes one. Only the newest version of
    /// each name that is not yanked, the catalogue's rule
    /// (`crate::catalog::rows`); the rest are in `refused`. `pkg` fetches
    /// each once with [`pin_agent`] and offers only what checks as an agent.
    pub agents: Vec<TargetFile>,
    /// The earliest expiry of the metadata the listing was verified under,
    /// in seconds since 1970 UTC: an offer from it is not taken after.
    pub expires: u64,
}

/// The repository's packages at `now` (seconds since 1970 UTC): its metadata
/// refreshed from `cache`, which must hold a trusted root, then every target of
/// [`ROLE`] as an index entry. An error means the metadata did not verify, and
/// nothing is listed; a target whose entry does not parse is refused by name,
/// and an agent's is listed apart ([`Listing::agents`]).
/// `remote` is a [`Mirror`], or the online repository (`crate::online`).
pub fn index(remote: &mut dyn Remote, cache: &mut dyn Cache, now: u64) -> Result<Listing, String> {
    let tuf = |e: kaituf::Error| e.to_string();
    let mut updater = Updater::new(remote, cache, now).map_err(tuf)?;
    updater.refresh().map_err(tuf)?;
    let mut listing = Listing::default();
    let mut agents = Vec::new();
    // [`ROLE`]'s own entries, never TUF's search, which asks the top-level
    // `targets` first: what another role says of a package never stands in.
    for (path, found) in updater.own_targets(ROLE, "targets").map_err(tuf)? {
        let parsed = found.and_then(|target| {
            Index::parse(&target).and_then(|index| {
                index.check_path(&target)?;
                Ok((index.entry()?, index, target))
            })
        });
        match parsed {
            // An agent is never an app install's (P4b): `pkg` checks it as an
            // agent from bytes it pins first.
            Ok((_, index, target)) if index.kind == crate::header::Kind::Agent.name() => {
                agents.push((path, index, target));
            }
            Ok((entry, index, _)) => {
                listing.entries.push(entry);
                listing.indexes.push(index);
            }
            Err(why) => listing.refused.push((path, why)),
        }
    }
    let (newest, passed) = newest(agents);
    listing.agents = newest;
    listing.refused.extend(passed);
    let trusted = updater.trusted();
    listing.expires = [
        Some(trusted.root().expires),
        trusted.timestamp().map(|m| m.expires),
        trusted.snapshot().map(|m| m.expires),
        trusted.targets("targets").map(|m| m.expires),
        trusted.targets(ROLE).map(|m| m.expires),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(0);
    Ok(listing)
}

/// Of `found`, each agent's path, index entry and target, the newest version
/// of each name that is not yanked, in the order listed; and each other one,
/// by its path, with why it is not offered. Decided from the signed metadata
/// alone, before any of their bytes is fetched.
fn newest<T>(found: Vec<(String, Index, T)>) -> (Vec<T>, Vec<(String, String)>) {
    let mut passed = Vec::new();
    let mut kept: Vec<(String, Index, T)> = Vec::new();
    for (path, index, target) in found {
        if index.yanked {
            passed.push((path, format!("{} {} is yanked", index.name, index.version)));
            continue;
        }
        match kept.iter().position(|(_, k, _)| k.name == index.name) {
            Some(at) if index.version > kept[at].1.version => {
                let said = format!("{} {} is listed too", index.name, index.version);
                let (old, _, _) = core::mem::replace(&mut kept[at], (path, index, target));
                passed.push((old, said));
            }
            Some(at) => {
                let newer = &kept[at].1;
                passed.push((
                    path,
                    format!("{} {} is listed too", newer.name, newer.version),
                ));
            }
            None => kept.push((path, index, target)),
        }
    }
    (kept.into_iter().map(|(_, _, t)| t).collect(), passed)
}

/// Agent `target`, as [`index`] listed it under metadata verified then, fetched
/// whole from `source` and checked: at most `max` bytes, which is refused
/// before a byte is asked for; its length and SHA-256 the target's; its
/// header the index entry's ([`crate::image::entry_and_index`]). The bytes
/// are what an install takes later, so a listing changed since can change
/// nothing (P4b). Its manifest is the caller's to check, as hostile.
pub fn pin_agent(
    source: &mut dyn Source,
    target: &TargetFile,
    max: u64,
) -> Result<(Entry, Vec<u8>, Index), String> {
    if target.length > max {
        return Err(format!(
            "it is {} bytes, past the {max} an agent package may be",
            target.length
        ));
    }
    let entry = Index::parse(target)?.entry()?;
    let mut bytes = Vec::with_capacity(usize::try_from(target.length).unwrap_or(0));
    while (bytes.len() as u64) < target.length {
        let want = PIECE.min(usize::try_from(target.length - bytes.len() as u64).unwrap_or(PIECE));
        let piece = source.fetch(&entry, bytes.len() as u64, want)?;
        if piece.is_empty() {
            break;
        }
        bytes.extend_from_slice(&piece[..piece.len().min(want)]);
    }
    kaituf::updater::check_target(target, &bytes).map_err(|e| e.to_string())?;
    let (entry, index) = crate::image::entry_and_index(target, &bytes)?;
    if index.kind != crate::header::Kind::Agent.name() {
        return Err(format!("its header says {}, not agent", index.kind));
    }
    Ok((entry, bytes, index))
}

/// The package names the mirror's [`ROLE`] listed when this device last
/// trusted it: its copy in [`TUF_DIR`], verified when it was saved. None before
/// the device first lists the mirror. Unlike a listing, it needs no network, so
/// `local` can refuse a mirror package's name while the mirror is away.
pub fn cached_names(vol: &mut dyn Volume) -> Result<Vec<String>, String> {
    let Some(bytes) = vol.read(&format!("{TUF_DIR}/{ROLE}.json"))? else {
        return Ok(Vec::new());
    };
    let role: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| "the mirror's cached role is not JSON")?;
    let targets = role["signed"]["targets"]
        .as_object()
        .ok_or("the mirror's cached role lists no targets")?;
    targets
        .values()
        .map(|target| {
            target["custom"]["kai"]["name"]
                .as_str()
                .map(String::from)
                .ok_or_else(|| String::from("a cached target names no package"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memvol::MemVolume;

    fn agent(name: &str, version: &str, yanked: bool) -> (String, Index, ()) {
        let index = Index {
            name: name.into(),
            version: crate::version::Version::parse(version).unwrap(),
            kind: "agent".into(),
            summary: String::new(),
            licence: "MPL-2.0".into(),
            world: None,
            depends: Vec::new(),
            grants: Vec::new(),
            actions: Vec::new(),
            effects: Vec::new(),
            yanked,
            sha: [0; 32],
            size: 0,
        };
        (format!("{name}-{version}.kpkg"), index, ())
    }

    /// A yanked agent is passed over by name, and of a name's versions only
    /// the newest is kept, whatever order they are listed in.
    #[test]
    fn only_the_newest_agent_not_yanked_is_offered() {
        let found = alloc::vec![
            agent("agentx", "1.0.0", false),
            agent("agentx", "1.2.0", true),
            agent("agentx", "1.1.0", false),
            agent("agenty", "2.0.0", false),
            agent("agenty", "1.0.0", false),
        ];
        let (kept, passed) = newest(found);
        assert_eq!(kept.len(), 2);
        let passed: Vec<(&str, &str)> = passed
            .iter()
            .map(|(p, w)| (p.as_str(), w.as_str()))
            .collect();
        assert_eq!(
            passed,
            [
                ("agentx-1.2.0.kpkg", "agentx 1.2.0 is yanked"),
                ("agentx-1.0.0.kpkg", "agentx 1.1.0 is listed too"),
                ("agenty-1.0.0.kpkg", "agenty 2.0.0 is listed too"),
            ]
        );
    }

    #[test]
    fn the_names_the_mirror_last_listed_are_read_from_its_cached_role() {
        let mut vol = MemVolume::default();
        assert_eq!(cached_names(&mut vol), Ok(Vec::new()), "never listed");
        let role = r#"{"signed":{"targets":{
            "big-1.0.0.kpkg":{"custom":{"kai":{"name":"big"}}},
            "extra-1.0.0.kpkg":{"custom":{"kai":{"name":"extra"}}}}}}"#;
        vol.write(&format!("{TUF_DIR}/{ROLE}.json"), role.as_bytes())
            .unwrap();
        assert_eq!(
            cached_names(&mut vol),
            Ok(alloc::vec![String::from("big"), String::from("extra")])
        );
        vol.write(&format!("{TUF_DIR}/{ROLE}.json"), b"{").unwrap();
        assert!(cached_names(&mut vol).is_err());
    }
}

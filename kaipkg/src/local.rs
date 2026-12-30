//! `local` (ADR 0011 §11, ADR 0012 D7; P4 task 13): the device's own
//! repository, for apps built in the OS with `cc build`. It is a TUF repository
//! like the image's ([`crate::sign`]), kept under [`DIR`] in the store's
//! volume, and one Ed25519 device key made at first use signs every role of it
//! ([`device_key`]). `pkg` checks it as it checks the image's, pinned to that
//! key ([`check`]), and installs from it into a new generation, so `undo` takes
//! a build back out.
//!
//! - **The key** never leaves `pkg`: its seed lies at [`KEY`], which only the
//!   holder of `/system/pkg` reads, and nothing prints it.
//! - **The pin:** `local`'s root must hold the device key itself, not just its
//!   id, and that same root is the one checked.
//! - **Only what verified is signed again:** a publish carries forward the
//!   builds the current metadata verifies, never a file merely lying there.
//! - **Names:** a build cannot take a name another repository offers or that
//!   is installed from one (the caller says which), so it never stands in for
//!   a signed package.
//! - **Versions:** the artifact's own, from its manifest's world
//!   (`app:<name>/<world>@<version>`, as the packer reads one), newer than the
//!   build it replaces; [`next`] proposes one. The very build `local` holds is
//!   published already, so an undone install can be made again. The manifest's
//!   label carries the same version with dashes (`0-0-3`), so the two cannot
//!   disagree. `local` holds the newest build of each name only, and remembers
//!   the SHA-256 of those it let go of ([`shas`]): an undo can bring one back.
//! - **Only apps that ask for nothing:** an app's artifact has a `kai.app`
//!   naming it (ADR 0001 D9) with no `use` or `expose`, and a `kai.actions` with
//!   no rows and no `effects` (ADR 0012 D7). A build on plain `kai:app/component`
//!   has no `kai.app` and is an artifact only. Nothing a build could call goes
//!   unshown: an app that asks for more needs a card first, which v0.1 lacks.
//! - **Bounds:** at most [`MAX_BUILDS`] builds and [`MAX_BYTES`] in all, so a
//!   publish fits `pkg`'s heap.

use crate::bundle::{self, ARTIFACT, HEADER};
use crate::generation::{Generation, Installed, Time};
use crate::header::{Header, valid_name};
use crate::image::{self, Checked, Files, ROOT};
use crate::mirror::SAVE_ACTION;
use crate::resolve::{Entry, Want};
use crate::sign::{self, Key, Keys, Periods, Target};
use crate::store::{self, Ctx, Source, Store, Volume};
use crate::version::{Range, Version};
use crate::{Sha, hex, sha256, unhex};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde_json::{Value, json};

/// Where `local` lies in the store's volume.
pub const DIR: &str = "pkg/local";
/// The device key's 32-byte seed.
pub const KEY: &str = "pkg/local/key";
/// The SHA-256 of each build `local` let go of, one a line, oldest first.
const LET_GO: &str = "pkg/local/let-go";
/// Most of those it remembers, beside any that is installed.
const MAX_LET_GO: usize = 64;
/// The world every app built in the OS is on (ADR 0012 D7).
pub const WORLD: &str = "kai:app@0.1";
/// An app's ADR 0001 D9 section, which a plain component lacks.
pub const APP_SECTION: &str = "kai.app";
/// Every build's summary: data, as any summary is.
pub const SUMMARY: &str = "Built in the OS with cc";
/// Most builds `local` holds.
pub const MAX_BUILDS: usize = 8;
/// Most bytes its builds hold in all: a publish holds them several times over
/// while it signs, within `pkg`'s heap.
pub const MAX_BYTES: usize = 1 << 20;
/// Its metadata comes from no network, and its check, the image's, reads no
/// expiry; the periods are there because TUF needs them.
const PERIODS: Periods = Periods {
    root: 3650,
    targets: 3650,
    snapshot: 3650,
    timestamp: 3650,
};

/// The device key: its seed from [`KEY`], or, at first use, from `entropy`,
/// kept there in one action.
pub fn device_key(
    vol: &mut dyn Volume,
    entropy: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<Key, String> {
    if let Some(key) = saved_key(vol)? {
        return Ok(key);
    }
    let seed = entropy()?;
    store::in_action(vol, SAVE_ACTION, |vol| vol.write(KEY, &seed))?;
    Ok(Key::from_seed(seed))
}

/// The device key if one was made, read and never made: a question such as
/// [`next`] writes nothing.
pub fn saved_key(vol: &mut dyn Volume) -> Result<Option<Key>, String> {
    let Some(seed) = vol.read(KEY)? else {
        return Ok(None);
    };
    let seed: [u8; 32] = seed
        .as_slice()
        .try_into()
        .map_err(|_| "the device key is not 32 bytes")?;
    Ok(Some(Key::from_seed(seed)))
}

/// A build put in `local`.
#[derive(Debug, PartialEq, Eq)]
pub struct Published {
    pub name: String,
    pub version: Version,
}

/// One build `local` holds that verified: its header, header text and bytes.
type Build = (Header, String, Vec<u8>);

/// The version the next build of `name` takes unless the user names one: one
/// patch past the newest of the build `local` holds and the one installed,
/// which `local` may have dropped for room, or `0.0.1`. `key` is the device
/// key ([`saved_key`]); with none, `local` holds nothing yet.
pub fn next(
    vol: &mut dyn Volume,
    key: Option<&Key>,
    provided: &[(&str, Version)],
    name: &str,
) -> Result<Version, String> {
    let held = match key {
        Some(key) => verified(vol, key, provided)?,
        None => Vec::new(),
    };
    let current = store::current(vol).and_then(|n| store::generation(vol, n));
    let installed = current.map_or_else(|_| Vec::new(), |g| g.packages);
    let held = held
        .iter()
        .map(|(header, ..)| (&header.name, header.version));
    let newest = held
        .chain(installed.iter().map(|p| (&p.name, p.version)))
        .filter(|(held, _)| *held == name)
        .map(|(_, version)| version)
        .max();
    Ok(newest.map_or(Version::new(0, 0, 1), |v| {
        Version::new(v.major, v.minor, v.patch + 1)
    }))
}

/// `artifact`, an app `cc build` wrote, as a package in `local`, signed by
/// `key`: named and versioned by its manifest, refused if `taken` holds that
/// name, the version is not newer than the build it replaces, or it asks for
/// anything. The very build `local` holds is left as it is. The builds that
/// verified are written again with a new one, in one action, so a crash leaves
/// the old repository or the new.
pub fn publish(
    vol: &mut dyn Volume,
    key: &Key,
    artifact: &[u8],
    taken: &[&str],
    provided: &[(&str, Version)],
    now: Time,
) -> Result<Published, String> {
    let parsed = livecore::artifact::parse(artifact)?;
    let manifest = parsed.manifest;
    let name = manifest.component;
    valid_name(&name)?;
    if taken.contains(&name.as_str()) {
        return Err(format!(
            "{name} is another repository's package: a build cannot take its name"
        ));
    }
    let version = manifest
        .world
        .strip_prefix(&format!("app:{name}/"))
        .and_then(|rest| rest.split_once('@'))
        .map(|(_, version)| version)
        .ok_or_else(|| format!("{name}'s world {} is not its own app's", manifest.world))?;
    let version = Version::parse(version).map_err(|why| format!("{name}'s version: {why}"))?;
    let label = format!("{}-{}-{}", version.major, version.minor, version.patch);
    if manifest.version != label {
        return Err(format!(
            "{name}'s manifest is version {}, not {label} as its world says",
            manifest.version
        ));
    }
    is_app(artifact, &name)?;
    declares_nothing(parsed.actions, &name)?;
    let text = format!(
        "kai-package 1\nname {name}\nversion {version}\nkind app\nsummary {SUMMARY}\n\
         licence {}\nworld {WORLD}\ndepends kai:app ^0.1\n",
        manifest.licence
    );
    let header = Header::parse(&text)?;
    let bytes = bundle::build(&[(HEADER, text.as_bytes()), (ARTIFACT, artifact)]);
    let mut held = verified(vol, key, provided)?;
    let mut gone = Vec::new();
    if let Some(at) = held.iter().position(|(header, _, _)| header.name == name) {
        // The same bytes again: an undo or a remove took it out, and only the
        // install is made again.
        if held[at].2 == bytes {
            return Ok(Published { name, version });
        }
        let old = held[at].0.version;
        if version <= old {
            return Err(format!(
                "{name} {version} is not newer than local's {name} {old}"
            ));
        }
        gone.push(sha256(&held.remove(at).2));
    }
    let full = |held: &[Build]| {
        let total: usize = held.iter().map(|(_, _, bytes)| bytes.len()).sum();
        held.len() >= MAX_BUILDS || total + bytes.len() > MAX_BYTES
    };
    let current = store::current(vol)
        .and_then(|n| store::generation(vol, n))
        .ok();
    // Room comes first from builds no longer installed.
    if full(&held)
        && let Some(current) = &current
    {
        held.retain(|(_, _, bytes)| {
            let sha = sha256(bytes);
            let installed = current.packages.iter().any(|p| p.sha == sha);
            if !installed {
                gone.push(sha);
            }
            installed
        });
    }
    if full(&held) {
        return Err(format!(
            "local holds at most {MAX_BUILDS} builds and {} KiB: remove one first",
            MAX_BYTES >> 10
        ));
    }
    held.push((header, text, bytes));
    let mut let_go = past(vol)?;
    let_go.extend(gone);
    // The oldest are forgotten first, but never one that is installed: it
    // would no longer start, nor could it be removed.
    let mut over = let_go.len().saturating_sub(MAX_LET_GO);
    let_go.retain(|sha| {
        let installed = |g: &Generation| g.packages.iter().any(|p| p.sha == *sha);
        let forget = over > 0 && !current.as_ref().is_some_and(installed);
        over -= usize::from(forget);
        !forget
    });
    write(vol, key, &held, &let_go, now)?;
    Ok(Published { name, version })
}

/// Whether `artifact` is an app's that asks for nothing: its `kai.app` section
/// (ADR 0001 D9's `kai-app 1`) names it `name` once and holds only `id` and
/// `abi` lines, no `use` or `expose`. A build on plain `kai:app/component` has
/// none, and is an artifact only.
pub fn is_app(artifact: &[u8], name: &str) -> Result<(), String> {
    let section = livecore::artifact::custom_section(artifact, APP_SECTION)?
        .ok_or_else(|| format!("{name} has no {APP_SECTION}: only apps install from local"))?;
    let text = core::str::from_utf8(section).map_err(|_| "its kai.app is not text")?;
    let mut lines = text.lines();
    let wrong = || format!("its {APP_SECTION} is not a kai-app 1 for {name} that asks for nothing");
    if lines.next() != Some("kai-app 1") {
        return Err(wrong());
    }
    let mut ids = 0;
    for line in lines {
        match line.split_once(' ') {
            Some(("id", id)) if id == name => ids += 1,
            Some(("abi", _)) => {}
            _ => return Err(wrong()),
        }
    }
    match ids {
        1 => Ok(()),
        _ => Err(wrong()),
    }
}

/// Whether the artifact's `kai.actions` declares no action rows and no
/// `effects` line: an app built in the OS has an empty `actions` (ADR 0012 D7),
/// and any row its effects could call would need showing first.
fn declares_nothing(actions: Option<&str>, name: &str) -> Result<(), String> {
    let Some(text) = actions else {
        return Ok(());
    };
    if text.lines().any(|line| line.starts_with("effects")) {
        return Err(format!(
            "{name} declares effects: an app built in the OS declares none"
        ));
    }
    let rows = livecore::actions::parse(text)?.rows;
    match rows.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "{name} declares actions: an app built in the OS has an empty actions"
        )),
    }
}

/// The builds `local`'s metadata verifies, pinned to `key` ([`check`]); none
/// before the first publish. Metadata that does not verify is an error, so a
/// publish never signs again what it could not check.
fn verified(
    vol: &mut dyn Volume,
    key: &Key,
    provided: &[(&str, Version)],
) -> Result<Vec<Build>, String> {
    if vol.read(&format!("{DIR}/{ROOT}"))?.is_none() {
        return Ok(Vec::new());
    }
    let checked =
        check(vol, key, provided).map_err(|why| format!("local does not verify: {why}"))?;
    let mut held = Vec::new();
    for (_, bytes) in checked.packages {
        let files = bundle::files(&bytes)?;
        let text = files
            .first()
            .filter(|(path, _)| *path == HEADER)
            .and_then(|(_, text)| core::str::from_utf8(text).ok())
            .ok_or("a build has no header")?
            .to_string();
        held.push((Header::parse(&text)?, text, bytes));
    }
    Ok(held)
}

/// `local` as `held` says, signed by `key`, in one action: its metadata, each
/// build at `targets/<name>-<version>.kpkg` (the image's layout), and no other
/// target; `let_go` is what it remembers of builds it no longer holds, kept in
/// the same action.
fn write(
    vol: &mut dyn Volume,
    key: &Key,
    held: &[Build],
    let_go: &[Sha],
    now: Time,
) -> Result<(), String> {
    let past: Vec<String> = let_go.iter().map(hex).collect();
    let targets: Vec<Target> = held
        .iter()
        .map(|(header, text, bytes)| Target {
            path: format!("{}-{}.kpkg", header.name, header.version),
            bytes: bytes.clone(),
            kai: kai(header, text),
        })
        .collect();
    let files = sign::build(&targets, &Keys::one(key), now, PERIODS)?;
    let gone: Vec<String> = vol
        .list(&format!("{DIR}/targets"))?
        .into_iter()
        .filter(|file| !targets.iter().any(|t| t.path == *file))
        .collect();
    store::in_action(vol, SAVE_ACTION, |vol| {
        for file in gone {
            vol.remove(&format!("{DIR}/targets/{file}"))?;
        }
        for (path, bytes) in files {
            // The image's layout: a target's path without the SHA-256 before it.
            let path = match path.strip_prefix("targets/") {
                Some(rest) => format!("targets/{}", rest.split_once('.').map_or(rest, |(_, p)| p)),
                None => path,
            };
            vol.write(&format!("{DIR}/{path}"), &bytes)?;
        }
        vol.write(LET_GO, past.join("\n").as_bytes())
    })
}

/// A build's `custom.kai` fields: its header's, no grants or actions of its own
/// (ADR 0012 D7), never yanked.
fn kai(header: &Header, text: &str) -> Value {
    let depends: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("depends "))
        .collect();
    json!({
        "name": header.name,
        "version": header.version.to_string(),
        "kind": header.kind.name(),
        "summary": header.summary,
        "licence": header.licence,
        "depends": depends,
        "grants": [],
        "actions": [],
        "yanked": false,
        "world": WORLD,
    })
}

/// `local` checked as the image's repository is ([`image::check`]), once its
/// root holds `key` itself and no other key: what it holds that verified, as a
/// closure over `provided`. The root pinned is the one checked.
pub fn check(
    vol: &mut dyn Volume,
    key: &Key,
    provided: &[(&str, Version)],
) -> Result<Checked, String> {
    let root = vol
        .read(&format!("{DIR}/{ROOT}"))?
        .ok_or("local holds no build yet")?;
    let parsed: Value = serde_json::from_slice(&root).map_err(|_| "local's root is not JSON")?;
    let keys = parsed["signed"]["keys"]
        .as_object()
        .ok_or("local's root names no keys")?;
    // The key itself, not its id: kaituf takes a key's id as the root writes it.
    if keys.len() != 1 || keys.get(&key.id()) != Some(&key.public()) {
        return Err("local's root is not the device key's".into());
    }
    image::check(&mut Pinned { vol, root }, provided)
}

/// The builds [`LET_GO`] names.
fn past(vol: &mut dyn Volume) -> Result<Vec<Sha>, String> {
    let text = vol.read(LET_GO)?.unwrap_or_default();
    let text = core::str::from_utf8(&text).map_err(|_| "local's past builds are not text")?;
    Ok(text.lines().filter_map(unhex).collect())
}

/// The SHA-256 of each build made on this device: those `local`'s metadata
/// verifies, and those it let go of. A package is `local`'s by this alone,
/// never by its name.
pub fn shas(
    vol: &mut dyn Volume,
    key: &Key,
    provided: &[(&str, Version)],
) -> Result<Vec<Sha>, String> {
    let held = verified(vol, key, provided)?;
    let mut ours: Vec<Sha> = held.iter().map(|(_, _, bytes)| sha256(bytes)).collect();
    ours.extend(past(vol)?);
    Ok(ours)
}

/// The installed packages whose names a build cannot take: those not among
/// `built` ([`shas`]). The image's and the mirror's names are taken apart
/// from this.
pub fn foreign(installed: &[Installed], built: &[Sha]) -> Vec<String> {
    installed
        .iter()
        .filter(|p| !built.contains(&p.sha))
        .map(|p| p.name.clone())
        .collect()
}

/// `published` installed from `checked`, what [`check`] kept of `local`, into
/// a new generation: exactly its version, so a rebuild replaces the build
/// installed before it. The generation's number.
pub fn install(
    store: &Store,
    cx: &mut Ctx<'_>,
    checked: &Checked,
    published: &Published,
    provided: &[(&str, Version)],
) -> Result<u64, store::Error> {
    let entries: Vec<Entry> = checked.packages.iter().map(|(e, _)| e.clone()).collect();
    let exactly = Range::parse(&format!("={}", published.version))
        .map_err(|why| store::Error::Store(why.into()))?;
    let want = [Want {
        name: &published.name,
        range: Some(exactly),
    }];
    let mut source = Held(&checked.packages);
    store.install(cx, &mut source, &entries, provided, &want, false)
}

/// `local`'s files, from the store's volume, its root the one [`check`] pinned.
struct Pinned<'a> {
    vol: &'a mut dyn Volume,
    root: Vec<u8>,
}

impl Files for Pinned<'_> {
    fn file(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
        let found = match path == ROOT {
            true => Some(self.root.clone()),
            false => self.vol.read(&format!("{DIR}/{path}"))?,
        };
        match found {
            Some(bytes) if bytes.len() as u64 > max => Err(format!("local's {path} is too long")),
            found => Ok(found),
        }
    }
}

/// The builds a [`check`] kept, as the store's source: each one by its SHA-256.
pub struct Held<'a>(pub &'a [(Entry, Vec<u8>)]);

impl Source for Held<'_> {
    fn fetch(&mut self, entry: &Entry, offset: u64, len: usize) -> Result<Vec<u8>, String> {
        let (_, bytes) = self
            .0
            .iter()
            .find(|(held, _)| held.sha == entry.sha)
            .ok_or_else(|| format!("local does not hold {}", entry.name))?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        Ok(bytes[start..(start + len).min(bytes.len())].to_vec())
    }
}

/// The longest request `pkg` takes on its endpoint, `local`'s included: a
/// longer one is refused whole, never cut short (C on #626).
pub const MAX_REQUEST: usize = 128;

/// Whether `pkg` serves on after a receive on its endpoint failed with
/// `error`. Only NotFound (no RECV_H) and Permission (no `serve` in its plan
/// line) mean there is nothing to serve; any other failure, NoMemory copying
/// a queued request say, is one receive gone wrong (H3-12).
pub fn serves_on(error: kabi::Error) -> bool {
    !matches!(error, kabi::Error::NotFound | kabi::Error::Permission)
}

/// `local <component> sha256 <hex>`: the shell's ask to install the artifact
/// it moves, only if its bytes have that SHA-256.
pub fn install_request(component: &str, sha256: &str) -> String {
    format!("local {component} sha256 {sha256}")
}

#[cfg(test)]
mod tests;

//! Agents the online catalogue offers (P4b's follow-up), held between its
//! listing and an install ([`kaipkg::offers`]). The listing fetches each
//! agent's target once, by its signed length and SHA-256, and reads it as
//! hostile (`kaiagent::package::offered`, as the image's offers are read);
//! one refused is said by name once and never offered. An install takes the
//! held bytes at the sha256 the person's card named, and nothing is fetched
//! again, so a listing changed after the card asked changes nothing.
//!
//! Before a byte of an agent is fetched, it is refused by name when the
//! image has a package of that name, whose offer would win, or when the offers
//! have no room for it by its signed length ([`kaipkg::offers::Offers::room`]):
//! a refused one costs no request. An offer goes once the metadata it was
//! listed under expires, by PKG_TIME, and is said so once.
//!
//! Memory: the offers are at most [`kaipkg::offers::MAX_OFFERS`] and [`HELD_BYTES`] in all,
//! two of the biggest agent packages: four would be 4.25 MiB of the 8 MiB
//! `pkg`'s shipped line (`pages=2048`) gives, beside the listing's TLS client
//! and an install's own buffers. Held in memory alone, an offer dies with
//! `pkg` and goes once it is taken.

use super::super::{IMAGE_NAMES, KNOWN};
use super::agent::MAX_PACKAGE;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaipkg::index::Index;
use kaipkg::offers::{Offer, Offers};
use kaipkg::resolve::Entry;
use kaipkg::store::Source;
use kaituf::meta::TargetFile;
use user::{println, sys};

/// The most bytes the offers hold in all.
pub(crate) const HELD_BYTES: u64 = 2 * MAX_PACKAGE;

static OFFERS: spin::Mutex<Offers> = spin::Mutex::new(Offers::new(HELD_BYTES));

/// Each of `targets`, `what`'s agents as its listing named them under
/// metadata that expires at `expires`, fetched from `source`, checked and held
/// as an offer, or refused by name: how many are offered.
pub(crate) fn pin(
    source: &mut dyn Source,
    targets: &[TargetFile],
    expires: u64,
    what: &str,
) -> usize {
    let mut offered = 0;
    for target in targets {
        let pinned =
            room(target).and_then(|()| kaipkg::mirror::pin_agent(source, target, MAX_PACKAGE));
        let held = pinned.and_then(|(entry, bytes, index)| {
            kaiagent::package::offered(&bytes, &index.grants)?;
            let said = format!("{} sha256={}", index.name, kaipkg::hex(&index.sha));
            KNOWN.lock().1.push(index.clone());
            let held = OFFERS.lock().hold(Offer {
                index,
                entry,
                bytes,
                expires,
            });
            if held.is_err() {
                KNOWN.lock().1.pop();
            }
            held.map(|()| said)
        });
        match held {
            Ok(said) => {
                offered += 1;
                println!("pkg: {what} offers agent {said}");
            }
            Err(why) => println!("pkg: {what}'s agent {} is refused: {why}", target.path),
        }
    }
    offered
}

/// Whether `target` may be fetched at all, from its signed fields alone: not
/// named as the image's package, and with room among the offers.
fn room(target: &TargetFile) -> Result<(), String> {
    let name = Index::parse(target)?.name;
    if IMAGE_NAMES.lock().contains(&name) {
        return Err(format!("the image has a package called {name}"));
    }
    OFFERS.lock().room(&name, target.length)
}

/// The offers held, each whose listing has expired by PKG_TIME dropped
/// first, said once and taken out of the catalogue; with no date, all.
fn live() -> spin::MutexGuard<'static, Offers> {
    let now = sys::pkg_time().unwrap_or(u64::MAX);
    let mut offers = OFFERS.lock();
    for name in offers.expire(now) {
        KNOWN
            .lock()
            .1
            .retain(|i| !(i.name == name && i.kind == "agent"));
        println!("pkg: agent {name}'s offer expired with the metadata it was listed under");
    }
    offers
}

/// Agent `name`'s held bytes, for its manifest: a copy, the offer kept.
pub(crate) fn bytes(name: &str) -> Option<Vec<u8>> {
    live().get(name).map(|offer| offer.bytes.clone())
}

/// Agent `name`'s offer at `sha`, no longer held nor in the catalogue,
/// whatever its install then does.
pub(crate) fn take(name: &str, sha: &kaipkg::Sha) -> Result<(Entry, Vec<u8>), String> {
    let taken = live().take(name, sha);
    KNOWN
        .lock()
        .1
        .retain(|i| !(i.name == name && i.kind == "agent"));
    let offer = taken?;
    println!(
        "pkg: agent {name} installs from the bytes held since the listing, sha256={}",
        kaipkg::hex(&offer.index.sha)
    );
    Ok((offer.entry, offer.bytes))
}

/// Whether agent `name` is held as an offer.
pub(crate) fn holds(name: &str) -> bool {
    live().get(name).is_some()
}

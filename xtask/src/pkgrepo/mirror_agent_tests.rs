//! A mirror's agents (P4b's follow-up): listed apart from the packages an
//! install resolves, fetched once and pinned by length and SHA-256 under the
//! metadata verified then, and held as offers whose bytes, and only those, an
//! install takes. xtask's server over TCP, `kaipkg::mirror`'s client.

use super::mirror_tests::{Tcp, device, listing, serve};
use super::mirrors::tampered;
use super::tests::{NOW, keys, notes};
use super::{Package, Repository, tuf};
use kaipkg::mirror::{Mirror, pin_agent};
use kaipkg::offers::{MAX_OFFERS, Offer, Offers};

/// Big enough for any agent here.
const MAX: u64 = 1 << 20;

/// The offered fixture's package, as `pkgrepo::agents` offers it, with a
/// stand-in component.
fn agent() -> Package {
    let root = crate::workspace_root();
    let manifest = std::fs::read_to_string(root.join("apps/agent-fixture/ask.manifest")).unwrap();
    let component = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let bytes = crate::components::agents::bundle("agentask", component, &manifest).unwrap();
    super::agents::offer(&bytes).unwrap()
}

/// `repo` with notes and [`agent`], and its agent's target path in it.
fn repo() -> (Repository, String) {
    let agent = agent();
    let path = format!(
        "targets/{}.agentask-1.0.0.kpkg",
        crate::sha256_hex(&agent.bytes)
    );
    (tuf::build(&[notes(), agent], &keys(1), NOW).unwrap(), path)
}

/// The agent's offer from `repo` served on its own port: its bytes pinned.
fn pinned(repo: &Repository, max: u64) -> (Result<Offer, String>, usize) {
    let port = serve(repo);
    let mut vol = device(repo);
    let listed = listing(&mut vol, port, NOW).0.unwrap();
    let [target] = listed.agents.as_slice() else {
        panic!("one agent listed: {:?}", listed.agents);
    };
    let mut mirror = Mirror::new(Tcp(port));
    let got = pin_agent(&mut mirror, target, max).map(|(entry, bytes, index)| Offer {
        index,
        entry,
        bytes,
        expires: listed.expires,
    });
    (got, mirror.requests)
}

/// An agent is listed apart, its target as signed, and never among the
/// entries an install resolves nor the catalogue's indexes.
#[test]
fn a_mirrors_agent_is_listed_apart_and_never_as_an_entry() {
    let (repo, _) = repo();
    let port = serve(&repo);
    let mut vol = device(&repo);
    let listed = listing(&mut vol, port, NOW).0.unwrap();
    let names: Vec<&str> = listed.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["notes"]);
    assert!(listed.indexes.iter().all(|i| i.kind != "agent"));
    assert!(listed.refused.is_empty(), "{:?}", listed.refused);
    let paths: Vec<&str> = listed.agents.iter().map(|t| t.path.as_str()).collect();
    assert_eq!(paths, ["agentask-1.0.0.kpkg"]);
}

/// Pinned, the bytes are the target's; the mirror then serving other bytes
/// for it changes nothing held, and an install takes the held bytes at the
/// sha256 the listing named. The changed bytes, asked for again, are refused.
#[test]
fn bytes_changed_on_the_mirror_after_listing_change_nothing_held() {
    let (repo, path) = repo();
    let offer = pinned(&repo, MAX).0.unwrap();
    let listed_sha = offer.index.sha;
    assert_eq!(kaipkg::sha256(&offer.bytes), listed_sha);
    let mut offers = Offers::new(MAX);
    offers.hold(offer.clone()).unwrap();
    // The mirror now flips a byte of it, under the same signed metadata.
    let changed = tampered(&repo, &path, |b| {
        let last = b.len() - 1;
        b[last] ^= 1;
    });
    let refetched = pinned(&changed, MAX).0.unwrap_err();
    assert!(refetched.contains("hash"), "{refetched}");
    let taken = offers.take("agentask", &listed_sha).unwrap();
    assert_eq!(taken.bytes, offer.bytes);
    assert!(offers.get("agentask").is_none(), "taken, it is gone");
}

/// A target served wrong at listing is refused: a flipped byte by its hash,
/// one byte short by its length.
#[test]
fn an_agent_served_wrong_is_refused_by_hash_or_length() {
    let (repo, path) = repo();
    let flipped = tampered(&repo, &path, |b| b[0] ^= 1);
    let why = pinned(&flipped, MAX).0.unwrap_err();
    assert!(why.contains("hash"), "{why}");
    let short = tampered(&repo, &path, |b| {
        b.pop();
    });
    let why = pinned(&short, MAX).0.unwrap_err();
    assert!(why.contains("bytes, not"), "{why}");
}

/// An agent longer than an agent package may be is refused from its signed
/// length, before a byte of it is asked for.
#[test]
fn an_agent_past_the_most_is_refused_before_a_byte_is_asked() {
    let (repo, _) = repo();
    let (got, requests) = pinned(&repo, 8);
    let why = got.unwrap_err();
    assert!(why.contains("past the 8"), "{why}");
    assert_eq!(requests, 0);
}

/// Taken at another sha256 than the one listed, an offer installs nothing,
/// and it is gone all the same.
#[test]
fn an_offer_taken_at_another_sha_gives_nothing_and_goes() {
    let (repo, _) = repo();
    let offer = pinned(&repo, MAX).0.unwrap();
    let mut offers = Offers::new(MAX);
    offers.hold(offer).unwrap();
    let why = offers.take("agentask", &[0u8; 32]).unwrap_err();
    assert!(why.contains("another sha256"), "{why}");
    assert!(offers.get("agentask").is_none());
}

/// At most [`MAX_OFFERS`], at most the bytes given, and one a name.
#[test]
fn offers_are_capped_by_count_and_bytes_and_one_a_name() {
    let (repo, _) = repo();
    let offer = pinned(&repo, MAX).0.unwrap();
    let named = |n: usize| {
        let mut o = offer.clone();
        o.index.name = format!("agent{n}");
        o
    };
    let mut offers = Offers::new(MAX);
    for n in 0..MAX_OFFERS {
        offers.hold(named(n)).unwrap();
    }
    let why = offers.hold(named(MAX_OFFERS)).unwrap_err();
    assert!(why.contains("offered already"), "{why}");
    let mut small = Offers::new(offer.bytes.len() as u64);
    small.hold(named(0)).unwrap();
    assert!(small.hold(named(0)).unwrap_err().contains("agent0"));
    assert!(small.hold(named(1)).unwrap_err().contains("past"));
    assert_eq!(small.indexes().len(), 1);
}

/// The listing's offers expire with the first of the metadata it was
/// verified under to expire: the timestamp's, ADR 0008's seven days.
#[test]
fn a_listing_expires_with_its_first_metadata_to_expire() {
    let (repo, _) = repo();
    let port = serve(&repo);
    let mut vol = device(&repo);
    let listed = listing(&mut vol, port, NOW).0.unwrap();
    let week = kaipkg::sign::ADR_0008.timestamp * 86_400;
    assert_eq!(listed.expires, NOW.0 + week);
}

/// Whether there is room is asked from the signed name and length alone:
/// with none, the agent is refused and nothing of it is fetched.
#[test]
fn room_for_an_offer_is_judged_from_its_signed_length() {
    let (repo, _) = repo();
    let port = serve(&repo);
    let mut vol = device(&repo);
    let listed = listing(&mut vol, port, NOW).0.unwrap();
    let [target] = listed.agents.as_slice() else {
        panic!("one agent listed");
    };
    let name = kaipkg::index::Index::parse(target).unwrap().name;
    assert!(
        Offers::new(target.length)
            .room(&name, target.length)
            .is_ok()
    );
    let why = Offers::new(target.length - 1)
        .room(&name, target.length)
        .unwrap_err();
    assert!(why.contains("past"), "{why}");
}

/// An offer goes once its listing's metadata expires, and no sooner.
#[test]
fn an_offer_goes_when_its_listing_expires() {
    let (repo, _) = repo();
    let offer = pinned(&repo, MAX).0.unwrap();
    let expires = offer.expires;
    let mut offers = Offers::new(MAX);
    offers.hold(offer).unwrap();
    assert!(offers.expire(expires - 1).is_empty());
    assert!(offers.get("agentask").is_some());
    assert_eq!(offers.expire(expires), ["agentask"]);
    assert!(offers.get("agentask").is_none());
}

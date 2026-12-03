//! Agent packages in kaipkg (agents plan P4b; ADR 0013 §6): the image offers
//! one and never seeds it, an install fetches it again by its SHA-256, the
//! store takes its object, and the catalogue's agent rows carry a count of
//! actions and nothing else.

mod common;

use common::*;
use kaifs::{Fs, MemDisk};
use kaipkg::bundle;
use kaipkg::catalog::{self, AGENT_ACTIONS, MAX_AGENT_ACTIONS, agent_actions, agent_grant};
use kaipkg::generation::Time;
use kaipkg::image::{self, Files};
use kaipkg::resolve::Want;
use kaipkg::sign::{self, ADR_0008, Key, Keys, Target};
use kaipkg::store::{self, Ctx, Error, Policy, Refused, Store};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const NOW: &str = "2026-11-02T10:31:00Z";

fn header(name: &str, kind: &str) -> String {
    format!(
        "kai-package 1\nname {name}\nversion 1.0.0\nkind {kind}\nsummary A test package\nlicence MIT\n"
    )
}

/// `agentfix`: a header and `agent.wasm`; kaipkg never reads the component.
fn agent() -> Vec<u8> {
    let header = header("agentfix", "agent");
    bundle::build(&[
        (bundle::HEADER, header.as_bytes()),
        (bundle::AGENT, b"\0asm"),
    ])
}

fn words() -> Vec<u8> {
    let header = header("words", "data");
    bundle::build(&[(bundle::HEADER, header.as_bytes()), ("words.txt", b"kai\n")])
}

fn kai(name: &str, kind: &str, grants: Value) -> Value {
    json!({
        "name": name, "version": "1.0.0", "kind": kind, "summary": "A test package",
        "licence": "MIT", "depends": [], "grants": grants, "actions": [], "yanked": false,
    })
}

struct Image(BTreeMap<String, Vec<u8>>);

impl Files for Image {
    fn file(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
        match self.0.get(path) {
            Some(bytes) if bytes.len() as u64 > max => Err(format!("{path} is too long")),
            other => Ok(other.cloned()),
        }
    }
}

/// The image's signed repository: `words` (data) and `agentfix` (agent).
fn image() -> Image {
    signed(&[
        Target {
            path: "words-1.0.0.kpkg".into(),
            bytes: words(),
            kai: kai("words", "data", json!([])),
        },
        Target {
            path: "agentfix-1.0.0.kpkg".into(),
            bytes: agent(),
            kai: kai("agentfix", "agent", json!([agent_grant(1)])),
        },
    ])
}

/// `targets` as an image's signed repository.
fn signed(targets: &[Target]) -> Image {
    let key = Key::from_seed([7; 32]);
    let now = Time::parse(NOW).unwrap();
    let files = sign::build(targets, &Keys::one(&key), now, ADR_0008).unwrap();
    let mut by_path: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    for target in targets {
        let path = format!("{}/{}", image::TARGETS, target.path);
        by_path.insert(path, target.bytes.clone());
    }
    Image(by_path)
}

/// The image offers its agent and never makes it part of generation 1: an
/// agent installs only when asked.
#[test]
fn the_image_offers_an_agent_and_never_seeds_it() {
    let checked = image::check(&mut image(), OS).unwrap();
    let seeded: Vec<&str> = checked
        .packages
        .iter()
        .map(|(e, _)| e.name.as_str())
        .collect();
    assert_eq!(seeded, ["words"]);
    let offered: Vec<&str> = checked
        .agents
        .iter()
        .map(|(e, ..)| e.name.as_str())
        .collect();
    assert_eq!(offered, ["agentfix"]);
    assert!(checked.refused.is_empty(), "{:?}", checked.refused);
    assert!(image::names(&checked).contains(&String::from("agentfix")));
}

/// An install fetches the agent again by name and SHA-256, under metadata
/// verified now; another hash, another name or a non-agent is refused.
#[test]
fn an_agent_is_fetched_again_by_its_hash() {
    let sha = kaipkg::sha256(&agent());
    let (entry, bytes) = image::fetch(&mut image(), "agentfix", &sha).unwrap();
    assert_eq!((entry.name.as_str(), bytes), ("agentfix", agent()));
    let mut other = sha;
    other[0] ^= 1;
    assert!(image::fetch(&mut image(), "agentfix", &other).is_err());
    assert!(image::fetch(&mut image(), "notes", &sha).is_err());
    let data = kaipkg::sha256(&words());
    let refused = image::fetch(&mut image(), "words", &data).unwrap_err();
    assert!(refused.contains("not agent"), "{refused}");
}

/// The store takes an agent's object through `install_agent` alone, which
/// `pkg` calls with the bytes it checked as an agent's (r237).
#[test]
fn the_store_installs_an_agent_object() {
    let fs = Fs::mkfs(MemDisk::new(4096), *b"kaipkg store tst", "store").unwrap();
    let mut vol = KaifsVol::new(fs);
    let mut ledger = TestLedger;
    let store = Store {
        policy: Policy::default(),
    };
    let now = Time::parse(NOW).unwrap();
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut ledger,
        now,
        action: 1,
    };
    store.setup(&mut cx, Vec::new()).unwrap();
    let sha = kaipkg::sha256(&agent());
    let (entry, bytes) = image::fetch(&mut image(), "agentfix", &sha).unwrap();
    let mut repo = Repo {
        objects: vec![(sha, bytes)],
        piece: 0,
        fetched: 0,
    };
    let want = [Want {
        name: "agentfix",
        range: None,
    }];
    cx.action = 2;
    // Any other install refuses an agent's header: only the agent path's.
    let strict = store.install(
        &mut cx,
        &mut repo,
        std::slice::from_ref(&entry),
        OS,
        &want,
        false,
    );
    let refused = Error::Refused(Refused::HeaderDiffers("agentfix".into()));
    assert_eq!(strict, Err(refused));
    let n = store.install_agent(&mut cx, &mut repo, entry, OS);
    assert_eq!(n, Ok(2));
    let installed = store::generation(cx.vol, 2).unwrap().packages;
    assert_eq!(installed[0].grants, [agent_grant(1)]);
}

/// An agent row's grants are one count of actions: never the patterns, never
/// more than kaiagent's cap, and never another app's grants.
#[test]
fn an_agent_rows_grant_is_its_count_of_actions() {
    let row = |grants: &str| {
        format!(
            "kai-catalog 1\nimage\tagentfix\t1.0.0\tagent\t900\tMIT\t{grants}\t-\tA test agent\n"
        )
    };
    let text = row("actions:3");
    let rows = catalog::parse(&text).unwrap();
    assert_eq!(agent_actions(&rows[0].grants), Some(3));
    assert_eq!(catalog::format(&rows), text);
    let max = format!("{AGENT_ACTIONS}{MAX_AGENT_ACTIONS}");
    assert!(catalog::parse(&row(&max)).is_ok());
    for bad in [
        "-",
        "files",
        "actions:3,files",
        "actions:33",
        "actions:03",
        "actions:",
        "actions:-1",
        "notes_*",
    ] {
        assert!(catalog::parse(&row(bad)).is_err(), "{bad} was taken");
    }
}

/// An image row whose kind is not its package's header's is refused by name:
/// agent indexed over a data header, and data indexed over an agent's (r237).
#[test]
fn an_image_row_of_another_kind_than_its_header_is_refused() {
    let targets = [
        Target {
            path: "words-1.0.0.kpkg".into(),
            bytes: words(),
            kai: kai("words", "agent", json!([agent_grant(1)])),
        },
        Target {
            path: "agentfix-1.0.0.kpkg".into(),
            bytes: agent(),
            kai: kai("agentfix", "data", json!([])),
        },
    ];
    let checked = image::check(&mut signed(&targets), OS).unwrap();
    assert!(checked.packages.is_empty() && checked.agents.is_empty());
    let mut refused: Vec<&str> = checked.refused.iter().map(|(p, _)| p.as_str()).collect();
    refused.sort_unstable();
    assert_eq!(refused, ["agentfix-1.0.0.kpkg", "words-1.0.0.kpkg"]);
}

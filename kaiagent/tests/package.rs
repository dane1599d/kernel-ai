//! An agent package at install (ADR 0013 section 6): good, with a bad manifest,
//! over budget, naming another agent, with no manifest, and in the shapes a
//! package may not have. The check reads a package's own bytes, so each case is
//! one an attacker could publish.

use kaiagent::package::{MANIFEST_SECTION, check};
use kaipkg::bundle;
use kaipkg::header::{Header, Kind};
use livecore::artifact::append_custom_section;

const MANIFEST: &str = "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
    model tokens/day=50000 kv=1024 pool=64m\nactions fs_list fs_read notes_*\n\
    memory read write\nnet none\n";

fn header(name: &str, kind: &str) -> String {
    format!(
        "kai-package 1\nname {name}\nversion 1.0.0\nkind {kind}\nsummary An agent\nlicence MPL-2.0\n"
    )
}

fn component(section: &str, text: &str) -> Vec<u8> {
    let mut module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    append_custom_section(&mut module, section, text.as_bytes());
    module
}

fn package(header: &str, component: &[u8]) -> Vec<u8> {
    bundle::build(&[
        (bundle::HEADER, header.as_bytes()),
        (bundle::AGENT, component),
    ])
}

fn good() -> Vec<u8> {
    package(
        &header("notes-agent", "agent"),
        &component(MANIFEST_SECTION, MANIFEST),
    )
}

fn why(package: &[u8]) -> String {
    check(package).expect_err("refused")
}

#[test]
fn a_good_agent_package_is_read_with_its_manifest() {
    let checked = check(&good()).unwrap();
    assert_eq!(checked.header.kind, Kind::Agent);
    assert_eq!(checked.header.name, "notes-agent");
    assert_eq!(
        checked.manifest,
        kaiagent::Manifest::parse(MANIFEST).unwrap()
    );
    assert!(checked.manifest.asks_at_install());
}

#[test]
fn a_manifest_the_parser_refuses_refuses_the_package() {
    let name = header("notes-agent", "agent");
    for (from, to) in [
        ("actions fs_list", "actions fs_nope"),
        ("class background", "class daemon"),
        ("agent 1", "agent 2"),
        ("net none", "net none\nextra 1"),
        ("id notes-agent", "id kai"),
    ] {
        let text = MANIFEST.replacen(from, to, 1);
        let bad = package(&name, &component(MANIFEST_SECTION, &text));
        let why = why(&bad);
        let own = kaiagent::Manifest::parse(&text).unwrap_err().to_string();
        assert_eq!(why, own, "{from}");
    }
}

#[test]
fn a_manifest_over_budget_is_refused_by_the_budgets_that_are_the_crates_own() {
    for over in [
        "tokens/day=2000001 kv=1024 pool=64m",
        "tokens/day=50000 kv=2049 pool=64m",
        "tokens/day=50000 kv=1024 pool=513m",
        "tokens/day=0 kv=1024 pool=64m",
    ] {
        let text = MANIFEST.replacen("tokens/day=50000 kv=1024 pool=64m", over, 1);
        assert!(kaiagent::Manifest::parse(&text).is_err(), "{over}");
        let bad = package(
            &header("notes-agent", "agent"),
            &component(MANIFEST_SECTION, &text),
        );
        assert!(check(&bad).is_err(), "{over}");
    }
}

#[test]
fn the_manifest_must_be_for_the_package_that_carries_it() {
    let other = package(
        &header("other-agent", "agent"),
        &component(MANIFEST_SECTION, MANIFEST),
    );
    assert_eq!(
        why(&other),
        "the manifest's id notes-agent is not the package's name other-agent"
    );
}

#[test]
fn a_component_without_the_section_or_with_another_is_refused() {
    let name = header("notes-agent", "agent");
    let none = package(&name, b"\0asm\x01\0\0\0");
    assert_eq!(why(&none), "the component has no kai.app section");
    let other = package(&name, &component("kai.manifest", MANIFEST));
    assert_eq!(why(&other), "the component has no kai.app section");
    let text = package(&name, b"not a module");
    assert_eq!(why(&text), "not a WebAssembly module");
    let mut twice = component(MANIFEST_SECTION, MANIFEST);
    append_custom_section(&mut twice, MANIFEST_SECTION, MANIFEST.as_bytes());
    assert!(check(&package(&name, &twice)).is_err());
    let big = vec![0; kabi::live::MAX_ARTIFACT + 1];
    assert_eq!(why(&package(&name, &big)), "the component is over 1 MiB");
}

#[test]
fn only_the_two_files_of_an_agent_package_are_taken() {
    let name = header("notes-agent", "agent");
    let module = component(MANIFEST_SECTION, MANIFEST);
    let three = bundle::build(&[
        (bundle::HEADER, name.as_bytes()),
        (bundle::AGENT, &module),
        ("extra", b"x"),
    ]);
    assert!(why(&three).contains("exactly"));
    let one = bundle::build(&[(bundle::HEADER, name.as_bytes())]);
    assert!(why(&one).contains("exactly"));
    let app_file = bundle::build(&[
        (bundle::HEADER, name.as_bytes()),
        (bundle::ARTIFACT, &module),
    ]);
    assert!(why(&app_file).contains("agent.wasm"));
}

#[test]
fn another_kind_is_not_an_agent_and_a_format_one_install_still_refuses_agents() {
    let module = component(MANIFEST_SECTION, MANIFEST);
    let data = package(&header("notes-agent", "data"), &module);
    assert_eq!(why(&data), "a data package is not an agent");
    let app = package(&header("notes-agent", "app"), &module);
    assert!(check(&app).is_err());
    // The parse every install path uses names `kind agent` and refuses it, so an
    // agent package that skips `check` installs nowhere.
    assert_eq!(
        Header::parse(&header("notes-agent", "agent")).unwrap_err(),
        "kind agent is reserved in format 1 (ADR 0013)"
    );
    // Format 2 is not a thing: the header stays `kai-package 1`.
    let two = header("notes-agent", "agent").replacen("kai-package 1", "kai-package 2", 1);
    assert!(check(&package(&two, &module)).is_err());
    // An agent has no world line.
    let world = header("notes-agent", "agent") + "world kai:app@0.1\n";
    assert!(check(&package(&world, &module)).is_err());
}

#[test]
fn cut_or_bent_at_every_byte_a_package_is_read_or_refused_never_a_panic() {
    let bytes = good();
    for cut in 0..bytes.len() {
        let _ = check(&bytes[..cut]);
    }
    for at in 0..bytes.len() {
        let mut bent = bytes.clone();
        bent[at] ^= 0x55;
        let _ = check(&bent);
    }
}

/// An image's offer lists the agent only when its index grant is its own
/// count of actions, so the catalogue's row and the card agree (P4b).
#[test]
fn an_offer_names_its_count_of_actions() {
    let grant = |text: &str| [String::from(text)];
    assert!(kaiagent::package::offered(&good(), &grant("actions:3")).is_ok());
    for bad in [&grant("actions:2")[..], &grant("files")[..], &[]] {
        assert!(kaiagent::package::offered(&good(), bad).is_err(), "{bad:?}");
    }
}

/// The catalogue's agent rows carry a count of actions up to kaipkg's cap,
/// which must be the manifest's own (P4b).
#[test]
fn the_catalogues_cap_on_actions_is_the_manifests() {
    assert_eq!(kaipkg::catalog::MAX_AGENT_ACTIONS, kaiagent::MAX_ACTIONS);
}

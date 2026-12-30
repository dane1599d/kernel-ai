//! The repository that offers the test agents (P4d), which only the case
//! that installs one boots with: every other case's catalogue is the image's
//! apps alone (#1913's first CI run, where desk-default, desk-no-memory,
//! pkg-install and pkg-install-rollback each found agentask in theirs).

use super::tests::{NOW, keys};
use super::*;
use crate::cases::{TestCase, test_cases};

fn module(path: &str, bytes: &[u8]) -> Module {
    Module {
        path: path.into(),
        bytes: bytes.to_vec(),
    }
}

/// A drive: a boot file, the shared repository, then a case's own file.
fn drive() -> Vec<Module> {
    vec![
        module("kernel.cfg", b"k"),
        module("pkgrepo/1.root.json", b"root"),
        module("pkgrepo/targets/editor-1.0.0.kpkg", b"editor"),
        module("case.der", b"ca"),
    ]
}

/// An image whose offering repository adds agentask's target.
fn image() -> Image {
    Image {
        modules: Vec::new(),
        offering: vec![
            module("pkgrepo/1.root.json", b"root"),
            module("pkgrepo/targets/editor-1.0.0.kpkg", b"editor"),
            module("pkgrepo/targets/agentask-1.0.0.kpkg", b"agent"),
        ],
        keys: keys(1),
        packages: Vec::new(),
        mirrored: Vec::new(),
        now: NOW,
    }
}

fn listed(modules: &[Module]) -> Vec<(String, Vec<u8>)> {
    modules
        .iter()
        .map(|m| (m.path.clone(), m.bytes.clone()))
        .collect()
}

fn named(name: &str) -> &'static TestCase {
    test_cases().into_iter().find(|c| c.name == name).unwrap()
}

/// Only `agent-pkg-install` boots with the test agents offered.
#[test]
fn only_the_install_case_offers_agents() {
    let offering: Vec<&str> = test_cases()
        .into_iter()
        .filter(|c| c.offers_agents)
        .map(|c| c.name)
        .collect();
    assert_eq!(offering, ["agent-pkg-install"]);
}

/// The install case's drive holds the offering repository in the shared
/// one's place, and the next case's drive the shared one again.
#[test]
fn the_install_case_boots_with_the_offer_and_puts_the_shared_one_back() {
    let (mut modules, mut image) = (drive(), image());
    let shared = listed(&modules);
    let case = named("agent-pkg-install");
    for_case(&mut modules, &mut image, case).unwrap();
    let paths: Vec<&str> = modules.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "kernel.cfg",
            "pkgrepo/1.root.json",
            "pkgrepo/targets/editor-1.0.0.kpkg",
            "pkgrepo/targets/agentask-1.0.0.kpkg",
            "case.der",
        ]
    );
    for_case(&mut modules, &mut image, case).unwrap();
    assert_eq!(listed(&modules), shared);
}

/// Every other case's drive keeps the shared repository, which offers no
/// agent.
#[test]
fn another_case_boots_with_no_agent_offered() {
    let (mut modules, mut image) = (drive(), image());
    let shared = listed(&modules);
    for_case(&mut modules, &mut image, named("desk-default")).unwrap();
    assert_eq!(listed(&modules), shared);
    assert!(!modules.iter().any(|m| m.path.contains("agentask")));
}

/// A repository split by another file is refused, not swapped in part.
#[test]
fn a_repository_in_two_runs_is_refused() {
    let mut modules = drive();
    modules.push(module("pkgrepo/late.json", b"late"));
    let mut image = image();
    let case = named("agent-pkg-install");
    assert!(for_case(&mut modules, &mut image, case).is_err());
}

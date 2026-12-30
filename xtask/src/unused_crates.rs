//! A crate lands in the pull request that makes something shipped use it: every
//! workspace crate must be reached, by normal, build or dev dependencies, from
//! what is built for its own sake ([`is_root`]). `fuzz/` is outside the
//! workspace, so a fuzz target alone keeps no crate here.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Crates nothing reaches yet, each with why it may stay.
const ALLOW: [&str; 1] = [
    // Being wired into net_fetch, whose pages Kai reads as raw HTML until then.
    "webtext",
];

/// A crate's name to its directory and the workspace crates it depends on.
type Graph = BTreeMap<String, (String, Vec<String>)>;

fn is_root(dir: &str) -> bool {
    matches!(dir, "kernel" | "user" | "xtask" | "installer")
        || dir.starts_with("apps/")
        || dir.starts_with("components/")
}

fn unreached(graph: &Graph) -> BTreeSet<&str> {
    let mut left: BTreeSet<&str> = graph.keys().map(String::as_str).collect();
    let roots = graph.iter().filter(|(_, (dir, _))| is_root(dir));
    let mut next: Vec<&str> = roots.map(|(name, _)| name.as_str()).collect();
    while let Some(name) = next.pop() {
        if left.remove(name) {
            next.extend(graph[name].1.iter().map(String::as_str));
        }
    }
    left
}

fn workspace() -> Graph {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        .current_dir(crate::workspace_root())
        .args(["metadata", "--no-deps", "--offline", "--format-version=1"])
        .output()
        .expect("cargo metadata runs");
    assert!(out.status.success(), "cargo metadata: {out:?}");
    let meta: Value = serde_json::from_slice(&out.stdout).expect("cargo metadata's JSON");
    let text = |v: &Value| v.as_str().expect("a string").replace('\\', "/");
    let root = text(&meta["workspace_root"]) + "/";
    let mut graph = Graph::new();
    for package in meta["packages"].as_array().expect("packages") {
        let dir = text(&package["manifest_path"]).replace(&root, "");
        let dir = dir.trim_end_matches("/Cargo.toml").to_string();
        let deps = package["dependencies"].as_array().expect("dependencies");
        let ours = deps.iter().filter(|d| d["path"].is_string());
        let ours = ours.map(|d| text(&d["name"])).collect();
        graph.insert(text(&package["name"]), (dir, ours));
    }
    graph
}

#[test]
fn every_workspace_crate_is_used_by_something_built() {
    let graph = workspace();
    let wrong = &unreached(&graph) ^ &BTreeSet::from(ALLOW);
    let rule = "a crate lands with its first user, and comes off ALLOW once used or gone";
    assert!(wrong.is_empty(), "{wrong:?}: {rule}");
}

#[test]
fn only_a_path_from_a_root_counts_as_use() {
    let graph: Graph = [
        ("kernel", "kernel", "driver"),
        ("driver", "driver", "kernel"),
        ("comp-notes", "apps/notes", "notes"),
        ("notes", "notes", "driver"),
        ("idle", "idle", "idle-dep"),
        ("idle-dep", "idle-dep", "idle"),
    ]
    .map(|(name, dir, dep)| (name.into(), (dir.into(), vec![dep.into()])))
    .into();
    assert_eq!(unreached(&graph), BTreeSet::from(["idle", "idle-dep"]));
}

//! Agent packages the test images carry (row P3), never shipped: each a
//! `kind agent` bundle, its component built for wasm32 with the `component`
//! profile and its manifest in the `kai.app` section, as
//! `kaiagent::package::check` reads one. A test image carries it as boot file
//! `test/<name>.kpkg`, which the `agent-pkg-run` case's kernel writes into
//! `/home/user`; [`super::check_no_test_only`] refuses an image that has one.
//! An [`AgentFixture::offered`] one a second signed repository of the test
//! image's also offers (P4d, `pkgrepo::agents`), which only the
//! `agent-pkg-install` case boots with (`TestCase::offers_agents`).

use crate::esp::Module;
use std::fs;
use std::path::Path;

/// One agent package the tests carry.
pub struct AgentFixture {
    /// Its package's name, its agent's id and its plan line's name.
    pub name: &'static str,
    pub krate: &'static str,
    /// The crate's directory, which holds its manifest.
    pub dir: &'static str,
    /// Its manifest's file in `dir`.
    pub manifest: &'static str,
    /// The repository a case that `offers_agents` boots with offers it, for
    /// an install that asks.
    pub offered: bool,
}

/// - `agentfix`, the `agent-pkg-run` case's: it asks for `process_stop`,
///   which its manifest's `actions fs_list` does not hold.
/// - `agentask`, the `agent-pkg-install` case's: the same component under a
///   manifest whose `actions` holds `process_stop`, so its one effect is
///   admitted and asks on the person's card, and waits there.
pub const AGENTS: &[AgentFixture] = &[
    AgentFixture {
        name: "agentfix",
        krate: "comp-agent-fixture",
        dir: "apps/agent-fixture",
        manifest: "agent.manifest",
        offered: false,
    },
    AgentFixture {
        name: "agentask",
        krate: "comp-agent-fixture",
        dir: "apps/agent-fixture",
        manifest: "ask.manifest",
        offered: true,
    },
];

/// Where an agent package sits on a test image's boot drive.
pub fn module_path(agent: &AgentFixture) -> String {
    format!("test/{}.kpkg", agent.name)
}

/// Whether `path` is an offered fixture's boot file, which `pkgrepo` packs
/// into the image's repository: the image carries it there alone, not as a
/// boot file too (r252).
pub fn is_offer_file(path: &str) -> bool {
    AGENTS.iter().any(|a| a.offered && module_path(a) == path)
}

/// The agent package for `component`, a built module, with `manifest` in its
/// `kai.app` section, checked as `pkg` and the shell will check it.
pub fn bundle(name: &str, mut component: Vec<u8>, manifest: &str) -> Result<Vec<u8>, String> {
    livecore::artifact::append_custom_section(
        &mut component,
        kaiagent::package::MANIFEST_SECTION,
        manifest.as_bytes(),
    );
    let header = format!(
        "kai-package 1\nname {name}\nversion 1.0.0\nkind agent\nsummary A test agent, never shipped\nlicence MPL-2.0\n"
    );
    let bytes = kaipkg::bundle::build(&[
        (kaipkg::bundle::HEADER, header.as_bytes()),
        (kaipkg::bundle::AGENT, &component),
    ]);
    kaiagent::package::check(&bytes).map_err(|why| format!("{name}: {why}"))?;
    Ok(bytes)
}

/// Builds every agent package the tests carry, each crate once.
pub fn build(root: &Path) -> Result<Vec<Module>, String> {
    let mut built: Vec<(&str, Vec<u8>)> = Vec::new();
    AGENTS
        .iter()
        .map(|agent| {
            let module = match built.iter().find(|(krate, _)| *krate == agent.krate) {
                Some((_, module)) => module.clone(),
                None => {
                    let module = super::compile(root, agent.krate, "1", None)?;
                    built.push((agent.krate, module.clone()));
                    module
                }
            };
            let path = root.join(agent.dir).join(agent.manifest);
            let manifest = fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let bytes = bundle(agent.name, module, &manifest)?;
            println!(
                "xtask: agent package {} {} KiB",
                agent.name,
                bytes.len() / 1024
            );
            Ok(Module {
                path: module_path(agent),
                bytes,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture's package reads as an agent package whose manifest names
    /// its one row, and its path is a test file's.
    #[test]
    fn the_fixture_packs_as_an_agent_package() {
        let root = crate::workspace_root();
        let agent = &AGENTS[0];
        let manifest = fs::read_to_string(root.join(agent.dir).join(agent.manifest)).unwrap();
        let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
        let bytes = bundle(agent.name, module, &manifest).unwrap();
        let checked = kaiagent::package::check(&bytes).unwrap();
        assert_eq!(checked.header.name, "agentfix");
        assert!(checked.manifest.allows("fs_list"));
        assert!(!checked.manifest.allows("process_stop"));
        assert_eq!(module_path(agent), "test/agentfix.kpkg");
        assert!(bundle("other", Vec::from(&b"\0asm\x01\0\0\0"[..]), &manifest).is_err());
    }

    /// `agentask` is the same component under a manifest that holds the row
    /// it asks for, so its step is admitted and asks; only it is offered.
    #[test]
    fn the_offered_fixture_holds_the_row_it_asks_for() {
        let root = crate::workspace_root();
        let offered: Vec<&AgentFixture> = AGENTS.iter().filter(|a| a.offered).collect();
        let [agent] = offered.as_slice() else {
            panic!("one offered fixture");
        };
        let manifest = fs::read_to_string(root.join(agent.dir).join(agent.manifest)).unwrap();
        let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
        let checked =
            kaiagent::package::check(&bundle(agent.name, module, &manifest).unwrap()).unwrap();
        assert_eq!(checked.header.name, "agentask");
        assert!(checked.manifest.allows("process_stop"));
        assert_eq!(checked.manifest.actions.len(), 1); // It rides in the repository alone; agentfix stays a boot file.
        assert!(is_offer_file("test/agentask.kpkg"));
        assert!(!is_offer_file("test/agentfix.kpkg"));
    }
}

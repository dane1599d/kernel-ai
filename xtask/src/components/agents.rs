//! Agent packages the test images carry (row P3), never shipped: each a
//! `kind agent` bundle, its component built for wasm32 with the `component`
//! profile and its manifest in the `kai.app` section, as
//! `kaiagent::package::check` reads one. A test image carries it as boot file
//! `test/<name>.kpkg`, which the `agent-pkg-run` case's kernel writes into
//! `/home/user`; [`super::check_no_test_only`] refuses an image that has one.

use crate::esp::Module;
use std::fs;
use std::path::Path;

/// One agent package the tests carry.
pub struct AgentFixture {
    /// Its package's name, its agent's id and its plan line's name.
    pub name: &'static str,
    pub krate: &'static str,
    /// The crate's directory, which holds `agent.manifest`.
    pub dir: &'static str,
}

/// The `agent-pkg-run` case's agent: it asks for `process_stop`, which its
/// manifest's `actions fs_list` does not hold.
pub const AGENTS: &[AgentFixture] = &[AgentFixture {
    name: "agentfix",
    krate: "comp-agent-fixture",
    dir: "apps/agent-fixture",
}];

/// Where an agent package sits on a test image's boot drive.
pub fn module_path(agent: &AgentFixture) -> String {
    format!("test/{}.kpkg", agent.name)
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

/// Builds every agent package the tests carry.
pub fn build(root: &Path) -> Result<Vec<Module>, String> {
    AGENTS
        .iter()
        .map(|agent| {
            let module = super::compile(root, agent.krate, "1", None)?;
            let path = root.join(agent.dir).join("agent.manifest");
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
        let manifest = fs::read_to_string(root.join(agent.dir).join("agent.manifest")).unwrap();
        let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
        let bytes = bundle(agent.name, module, &manifest).unwrap();
        let checked = kaiagent::package::check(&bytes).unwrap();
        assert_eq!(checked.header.name, "agentfix");
        assert!(checked.manifest.allows("fs_list"));
        assert!(!checked.manifest.allows("process_stop"));
        assert_eq!(module_path(agent), "test/agentfix.kpkg");
        assert!(bundle("other", Vec::from(&b"\0asm\x01\0\0\0"[..]), &manifest).is_err());
    }
}

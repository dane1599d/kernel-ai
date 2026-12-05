//! The agents a test image's offering repository offers (P4d), which only
//! a case that `offers_agents` boots with: each
//! [`AgentFixture::offered`](crate::components::agents::AgentFixture) package
//! the boot drive carries, as a `kind agent` target whose index grant is its
//! manifest's action count, as `kaiagent::package::offered` checks it. `pkg`
//! offers it and never seeds it into generation 1 (`kaipkg::image`). A
//! shipping image's versions carry no test agent, so its repository offers
//! none, and `components::check_no_test_only` refuses one that did.

use super::Package;
use crate::components::agents::{AGENTS, module_path};
use crate::esp::Module;

/// The offered test agents among `versions`, the boot drive's modules.
pub fn offers(versions: &[Module]) -> Result<Vec<Package>, String> {
    AGENTS
        .iter()
        .filter(|agent| agent.offered)
        .filter_map(|agent| {
            let path = module_path(agent);
            let module = versions.iter().find(|m| m.path == path)?;
            Some(offer(&module.bytes).map_err(|why| format!("{path}: {why}")))
        })
        .collect()
}

/// `bytes`, an agent package, as the repository's target.
pub(super) fn offer(bytes: &[u8]) -> Result<Package, String> {
    let checked = kaiagent::package::check(bytes)?;
    let files = kaipkg::bundle::files(bytes)?;
    let header = files.first().map(|(_, header)| *header).unwrap_or_default();
    let header_text = String::from_utf8(header.to_vec()).map_err(|e| e.to_string())?;
    Ok(Package {
        header: checked.header,
        header_text,
        actions: Vec::new(),
        grants: vec![kaipkg::catalog::agent_grant(checked.manifest.actions.len())],
        effects: Vec::new(),
        bytes: bytes.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module for `name`'s path holding its package, as `build` makes it.
    fn carried(name: &str, manifest: &str) -> Module {
        let agent = AGENTS.iter().find(|a| a.name == name).unwrap();
        let root = crate::workspace_root();
        let text = std::fs::read_to_string(root.join(agent.dir).join(manifest)).unwrap();
        let component = Vec::from(&b"\0asm\x01\0\0\0"[..]);
        Module {
            path: module_path(agent),
            bytes: crate::components::agents::bundle(name, component, &text).unwrap(),
        }
    }

    /// Only the offered fixture is offered, with the grant `pkg` checks it by;
    /// versions with none (a shipping image's) offer none.
    #[test]
    fn the_offered_fixture_alone_is_offered_as_pkg_checks_it() {
        let versions = [
            carried("agentfix", "agent.manifest"),
            carried("agentask", "ask.manifest"),
        ];
        let offered = offers(&versions).unwrap();
        let [agent] = offered.as_slice() else {
            panic!("one offer, not {}", offered.len());
        };
        assert_eq!(agent.header.name, "agentask");
        assert_eq!(agent.target(), "agentask-1.0.0.kpkg");
        assert!(kaiagent::package::offered(&agent.bytes, &agent.grants).is_ok());
        assert!(offers(&versions[..1]).unwrap().is_empty());
        assert!(offers(&[]).unwrap().is_empty());
    }
}

//! The agents the online catalogue's test repository offers (P4b's
//! follow-up), which only `agent-mirror-install` boots with
//! ([`super::mirrors::MirrorKind::Agents`]). Each is the offered fixture's
//! component (`apps/agent-fixture`, as the boot drive carries it) under a
//! manifest of its own, signed by the image's test keys:
//!
//! - `agentnet`: asks for `process_stop`, with a `net` line its plan line's
//!   `netdest=` holds, so it installs and runs with that network;
//! - `agentwide`: the same with a `net` line wider than its plan line's, so
//!   its line would run it only without that network;
//! - `agentbad`: a manifest that names another agent, which `pkg` reads as
//!   hostile and refuses by name at the listing;
//! - `agentflip`: signed as it is, and served with a byte flipped, so its
//!   fetch at the listing is refused by its hash.

use super::Package;
use crate::components::agents::{AGENTS, bundle, module_path};
use crate::esp::Module;

/// `agentnet`'s network, within its plan line's.
pub const NET_DEST: &str = "proto:tcp,ports:443,hosts:kai.test";
/// `agentwide`'s network, which its plan line's does not hold.
pub const WIDE_DEST: &str = "proto:tcp,ports:443,hosts:example.org";
/// The agent served with a byte flipped.
pub const FLIPPED: &str = "agentflip";

/// The fixture's manifest for agent `id` with network `net`.
fn manifest(id: &str, net: &str) -> String {
    format!(
        "kai-app 1\nid {id}\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=1000 kv=256 pool=16m\nactions process_stop\nmemory none\n\
         net {net} bytes/day=1m\n"
    )
}

/// The catalogue's four agents, from `versions`, the boot drive's modules;
/// none when they carry no offered fixture.
pub fn mirrored(versions: &[Module]) -> Result<Vec<Package>, String> {
    let Some(offered) = AGENTS.iter().find(|a| a.offered) else {
        return Ok(Vec::new());
    };
    let path = module_path(offered);
    let Some(module) = versions.iter().find(|m| m.path == path) else {
        return Ok(Vec::new());
    };
    let files = kaipkg::bundle::files(&module.bytes)?;
    let (_, component) = files.get(1).ok_or("the fixture has no component")?;
    let component = without(component, kaiagent::package::MANIFEST_SECTION)?;
    let checked = |name: &str, net: &str| {
        let bytes = bundle(name, component.clone(), &manifest(name, net))?;
        super::agents::offer(&bytes)
    };
    Ok(vec![
        checked("agentnet", NET_DEST)?,
        checked("agentwide", WIDE_DEST)?,
        hostile(component.clone())?,
        checked(FLIPPED, NET_DEST)?,
    ])
}

/// `agentbad`: its manifest names `agentnet`, which `kaiagent` refuses for
/// a package of another name. Packed without the check [`bundle`] makes.
fn hostile(mut component: Vec<u8>) -> Result<Package, String> {
    livecore::artifact::append_custom_section(
        &mut component,
        kaiagent::package::MANIFEST_SECTION,
        manifest("agentnet", NET_DEST).as_bytes(),
    );
    let header_text = "kai-package 1\nname agentbad\nversion 1.0.0\nkind agent\n\
        summary A test agent, never shipped\nlicence MPL-2.0\n"
        .to_string();
    let bytes = kaipkg::bundle::build(&[
        (kaipkg::bundle::HEADER, header_text.as_bytes()),
        (kaipkg::bundle::AGENT, &component),
    ]);
    if kaiagent::package::check(&bytes).is_ok() {
        return Err("agentbad checks as an agent".into());
    }
    Ok(Package {
        header: kaipkg::header::Header::parse_with(&header_text, true)?,
        header_text,
        actions: Vec::new(),
        grants: vec![kaipkg::catalog::agent_grant(1)],
        effects: Vec::new(),
        bytes,
    })
}

/// `wasm` without its custom sections named `name`.
fn without(wasm: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let short = || String::from("the component ends inside a section");
    let head = wasm.get(..8).ok_or_else(short)?;
    let mut out = head.to_vec();
    let mut at = 8;
    while at < wasm.len() {
        let id = wasm[at];
        let (size, len) = leb128(&wasm[at + 1..]).ok_or_else(short)?;
        let end = at + 1 + len + size;
        let section = wasm.get(at..end).ok_or_else(short)?;
        let body = &wasm[at + 1 + len..end];
        let named = id == 0
            && leb128(body).is_some_and(|(n, l)| body.get(l..l + n) == Some(name.as_bytes()));
        if !named {
            out.extend_from_slice(section);
        }
        at = end;
    }
    Ok(out)
}

/// An unsigned LEB128 at the start of `bytes`: its value and its length.
fn leb128(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0usize;
    for (i, byte) in bytes.iter().take(5).enumerate() {
        value |= usize::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offered fixture's module with a stand-in component.
    fn versions() -> Vec<Module> {
        let root = crate::workspace_root();
        let text = std::fs::read_to_string(root.join("apps/agent-fixture/ask.manifest")).unwrap();
        let bytes = bundle("agentask", Vec::from(&b"\0asm\x01\0\0\0"[..]), &text).unwrap();
        vec![Module {
            path: "test/agentask.kpkg".into(),
            bytes,
        }]
    }

    /// Three check as agents with the networks they name; agentbad does not;
    /// and with no fixture there are none.
    #[test]
    fn the_catalogues_agents_are_the_fixture_under_their_own_manifests() {
        let agents = mirrored(&versions()).unwrap();
        let names: Vec<&str> = agents.iter().map(|a| a.header.name.as_str()).collect();
        assert_eq!(names, ["agentnet", "agentwide", "agentbad", FLIPPED]);
        for (agent, dest) in [(&agents[0], NET_DEST), (&agents[1], WIDE_DEST)] {
            let checked = kaiagent::package::offered(&agent.bytes, &agent.grants).unwrap();
            let net = checked.manifest.net.unwrap().to_string();
            assert!(net.ends_with(dest.rsplit(',').next().unwrap()), "{net}");
        }
        assert!(kaiagent::package::offered(&agents[2].bytes, &agents[2].grants).is_err());
        assert!(mirrored(&[]).unwrap().is_empty());
    }

    /// The manifest section goes, and every other section stays.
    #[test]
    fn a_named_custom_section_is_taken_out_and_no_other() {
        let mut wasm = Vec::from(&b"\0asm\x01\0\0\0"[..]);
        livecore::artifact::append_custom_section(&mut wasm, "keep", b"k");
        let kept = wasm.clone();
        livecore::artifact::append_custom_section(&mut wasm, "kai.app", b"manifest");
        assert_eq!(without(&wasm, "kai.app").unwrap(), kept);
        assert!(without(&wasm[..wasm.len() - 1], "kai.app").is_err());
    }
}

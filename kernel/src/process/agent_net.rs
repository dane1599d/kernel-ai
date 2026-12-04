//! A packaged agent's network at SPAWN (ABI 1.8, P5 task 14): the manifest's
//! `net` line the supervisor passes, `<dest> <mib>`, checked here again on
//! the kernel's own plan copy (`supervise::agentnet`, the one authority, ADR
//! 0011 §12) before it becomes the line's `NetDest`, counted at `mib` MiB a
//! day. A wrong or compromised supervisor can widen nothing: not past the
//! line's `netdest=`, not to a shared suffix, not past its `net_mib=` or 512.

use super::uaccess::copy_from_user;
use crate::log;
use kabi::Error;
use supervise::agentnet::{self, AgentNet};

/// Sets `grants`' destination and bytes a day for line `name` from the
/// caller's network text at `ptr`, `len` (0: none): on an `agent=pkg` line,
/// that network and no other, or none at all; on any other line, nothing may
/// be passed. Refused (Permission) by name when the check fails.
pub(super) fn apply(
    slot: usize,
    name: &str,
    grants: &mut supervise::Grants,
    ptr: u64,
    len: u64,
) -> Result<(), Error> {
    let len = usize::try_from(len).map_err(|_| Error::Invalid)?;
    if len > agentnet::MAX_TEXT {
        return Err(Error::TooBig);
    }
    if len == 0 {
        // An agent=pkg line's own netdest= is only its ceiling: with no
        // network passed, the agent gets none.
        if grants.agent_pkg {
            grants.netdest = None;
            grants.net_mib = None;
        }
        return Ok(());
    }
    let mut text = [0u8; agentnet::MAX_TEXT];
    copy_from_user(slot, ptr, &mut text[..len])?;
    let text = core::str::from_utf8(&text[..len]).map_err(|_| Error::Invalid)?;
    let net = AgentNet::parse(text).ok_or(Error::Invalid)?;
    let dest = agentnet::check(
        net,
        grants.agent_pkg,
        grants.netdest.as_ref(),
        grants.net_mib,
    )
    .map_err(|why| {
        log!("supervision: {name}: agent net refused: {why}");
        Error::Permission
    })?;
    grants.netdest = Some(dest);
    grants.net_mib = Some(net.mib);
    Ok(())
}

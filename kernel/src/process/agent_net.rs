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
    let mut text = [0u8; agentnet::MAX_TEXT];
    let net = match len {
        0 => None,
        _ => {
            copy_from_user(slot, ptr, &mut text[..len])?;
            Some(core::str::from_utf8(&text[..len]).map_err(|_| Error::Invalid)?)
        }
    };
    grant(name, grants, net)
}

/// [`apply`] once the caller's text `net` is read (`agent-net-wide` runs it
/// as SPAWN would).
pub fn grant(name: &str, grants: &mut supervise::Grants, net: Option<&str>) -> Result<(), Error> {
    let net = match net {
        None => None,
        Some(text) => Some(AgentNet::parse(text).ok_or(Error::Invalid)?),
    };
    agentnet::grant(grants, net).map_err(|why| {
        log!("supervision: {name}: agent net refused: {why}");
        Error::Permission
    })
}

/// Line `name`'s own `netdest=` record for process `pid`, as its startup
/// handle, counted at `net_mib` MiB a day when the line says (an agent's,
/// P5 task 14). A counted record goes under a grant node `pid` owns, which
/// the kernel revokes when it ends (`grant::revoke_owned`), so what it
/// narrowed and moved on, `fetch`'s request in flight, and the streams
/// connected on those end with it (r268). None when the table or the tree
/// is full.
pub(super) fn record(
    name: &str,
    dest: &netdest::Dest,
    net_mib: Option<u32>,
    pid: u64,
) -> Option<captable::Entry> {
    let live = |object| crate::handle::names(kabi::handle::Kind::NetDest, object);
    let meter = net_mib.map(|mib| crate::net::dest::meter_for(name, mib));
    let counted = meter.is_some();
    // The record first: one no handle names is swept, while a node made for
    // a spawn that then fails would have no owner to end it.
    let object = crate::net::dest::create_metered(dest.clone(), live, meter)?;
    let grant = match counted {
        true => Some(
            crate::handle::grant::create(
                crate::handle::grant::root(captable::grant::SYSTEM),
                pid,
                captable::grant::Life::Session,
                b"agent net",
            )
            .ok()?,
        ),
        false => None,
    };
    Some(captable::Entry {
        grant,
        ..captable::Entry::new(
            kabi::handle::Kind::NetDest,
            crate::handle::NETDEST_RIGHTS,
            object,
        )
    })
}

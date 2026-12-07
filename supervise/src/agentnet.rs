//! A packaged agent's network (P5 task 14, ADR 0013 section 6): its manifest's
//! `net` line becomes the agent's own `NetDest`, counted by the kernel at the
//! manifest's bytes a day. `pkg` tells the supervisor the line with the
//! agent's badge (`installed-agent … net=<dest> mib=<n>`), the supervisor
//! checks it and passes it at SPAWN (ABI 1.8), and the kernel checks it again
//! on its own plan copy before it makes the record: a wrong supervisor can
//! widen nothing. Both run [`check`]; the host tests hold it.
//!
//! - **Only an `agent=pkg` line takes one**, and only within that line's own
//!   `netdest=`, which is the ceiling the plan sets ([`Dest::within`]).
//! - **No shared suffix** (P5 question 3, Q5): a host that is a top-level
//!   domain or one of `netdest::SHARED_SUFFIXES` is anyone's, so it is
//!   refused as `kaiagent` refuses it in the manifest; and never `hosts:any`.
//! - **The bytes a day**: 1 MiB at least, and at most the line's `net_mib=`
//!   when it gives one, and never past [`crate::MAX_NET_MIB`] (512, decided
//!   2026-11-18). A manifest that names none was given
//!   [`DEFAULT_MIB`] by `kaiagent`.
//! - **No net, no handle.** A manifest of `net none` passes nothing, and an
//!   `agent=pkg` line spawned with nothing gets no `NetDest`, whatever its
//!   `netdest=` says, as every SPAWN before 1.8 did.

use crate::MAX_NET_MIB;
use alloc::format;
use alloc::string::{String, ToString};
use core::fmt;
use netdest::Dest;

/// The bytes a day of a manifest that names none (`kaiagent`'s
/// `DEFAULT_NET_MIB_PER_DAY`, which a test holds this to), and of an agent's
/// plan line with a `netdest=` and no `net_mib=`.
pub const DEFAULT_MIB: u32 = 10;

/// The longest `<dest> <mib>` SPAWN carries: a destination at
/// `netdest::MAX_TEXT`, a space and the number.
pub const MAX_TEXT: usize = netdest::MAX_TEXT + 1 + 10;

/// A manifest's `net` line as the supervisor and the kernel pass it on: the
/// destination's text and the MiB a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentNet<'a> {
    pub dest: &'a str,
    pub mib: u32,
}

impl<'a> AgentNet<'a> {
    /// `<dest> <mib>`, as [`AgentNet::encode`] writes it and SPAWN carries it.
    pub fn parse(text: &'a str) -> Option<Self> {
        let mut words = text.split(' ');
        let (Some(dest), Some(mib), None) = (words.next(), words.next(), words.next()) else {
            return None;
        };
        Some(Self {
            dest,
            mib: number(mib)?,
        })
    }

    pub fn encode(self) -> String {
        format!("{} {}", self.dest, self.mib)
    }
}

/// A MiB count as it is written: ASCII digits only, no leading zero.
pub(crate) fn number(word: &str) -> Option<u32> {
    let plain = !word.is_empty()
        && word.len() <= 10
        && word.bytes().all(|b| b.is_ascii_digit())
        && (word == "0" || !word.starts_with('0'));
    plain.then(|| word.parse().ok()).flatten()
}

/// Why an agent's network was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The line's plan does not say `agent=pkg`.
    NotPackagedLine,
    /// The line has no `netdest=`: nothing to hold the destination within.
    NoCeiling,
    /// The destination's text does not read.
    Unreadable(&'static str),
    /// `hosts:any`, the shell's alone.
    AnyHost,
    /// A host that is a shared suffix.
    Shared(String),
    /// A destination the line's `netdest=` does not cover.
    Wider,
    /// MiB a day of 0, or over the line's ceiling.
    Budget { asked: u32, most: u32 },
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPackagedLine => f.write_str("its line is not agent=pkg"),
            Self::NoCeiling => f.write_str("its line names no netdest="),
            Self::Unreadable(why) => write!(f, "the destination does not read: {why}"),
            Self::AnyHost => f.write_str("hosts:any is the shell's alone"),
            Self::Shared(host) => write!(f, "{host} is a shared suffix"),
            Self::Wider => f.write_str("the destination is wider than its line's netdest="),
            Self::Budget { asked, most } => {
                write!(f, "{asked} MiB a day is not 1 to {most}")
            }
        }
    }
}

/// The most MiB a day an agent on a line with `net_mib=` `line_mib` may ask
/// for: the line's, never past [`MAX_NET_MIB`]; [`MAX_NET_MIB`] when the line
/// gives none.
pub fn ceiling(line_mib: Option<u32>) -> u32 {
    line_mib.map_or(MAX_NET_MIB, |mib| mib.min(MAX_NET_MIB))
}

/// Sets `grants`, a line's from the plan, for a SPAWN that passed agent
/// network `net` (none: `net none`, or a caller from before 1.8): on an
/// `agent=pkg` line, that network and no other, or none at all, since the
/// line's own `netdest=` is only its ceiling; on any other line, `net` must
/// be none and the line keeps its own.
pub fn grant(grants: &mut crate::Grants, net: Option<AgentNet>) -> Result<(), Refused> {
    let Some(net) = net else {
        if grants.agent_pkg {
            grants.netdest = None;
            grants.net_mib = None;
        }
        return Ok(());
    };
    let dest = check(
        net,
        grants.agent_pkg,
        grants.netdest.as_ref(),
        grants.net_mib,
    )?;
    grants.netdest = Some(dest);
    grants.net_mib = Some(net.mib);
    Ok(())
}

/// The destination agent network `net` makes on a line that is or is not
/// `agent=pkg`, with `netdest=` `line` and `net_mib=` `line_mib`, or why not.
pub fn check(
    net: AgentNet,
    agent_pkg: bool,
    line: Option<&Dest>,
    line_mib: Option<u32>,
) -> Result<Dest, Refused> {
    if !agent_pkg {
        return Err(Refused::NotPackagedLine);
    }
    let line = line.ok_or(Refused::NoCeiling)?;
    let most = ceiling(line_mib);
    if net.mib == 0 || net.mib > most {
        return Err(Refused::Budget {
            asked: net.mib,
            most,
        });
    }
    let dest = Dest::parse(net.dest).map_err(Refused::Unreadable)?;
    if dest.any_host {
        return Err(Refused::AnyHost);
    }
    if let Some(host) = dest.hosts.iter().find(|host| netdest::is_shared(host)) {
        return Err(Refused::Shared(host.to_string()));
    }
    if !dest.within(line) {
        return Err(Refused::Wider);
    }
    Ok(dest)
}

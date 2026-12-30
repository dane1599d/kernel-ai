//! The `run`, `withdraw` and `may-run` requests: how the holder of
//! `/system/pkg` starts and ends `start=pkg` apps on package versions, and
//! the order a withdraw takes so a supervisor that dies between its steps
//! never restarts a withdrawn version.

use crate::agentnet::AgentNet;
use crate::{Folder, Record, ServiceSpec, Start, valid_name};
use alloc::format;
use alloc::string::String;

/// `run <name> version=<label> [agent=<badge>]`: the holder of `/system/pkg`
/// asks for `start=pkg` service `name` on package version `label` (`p-` and 12
/// hex digits), which it added with COMP_ADD. The supervisor takes it from no
/// one else ([`check_run`]). `agent=` is a packaged agent's badge, for a line
/// whose plan says `agent=pkg`, and only one `pkg` told it of
/// ([`InstalledAgent`], [`check_run_agent`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub agent: Option<u64>,
}

impl<'a> Run<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        Self::parse_verb(text, "run")
    }

    pub fn encode(self) -> String {
        match self.agent {
            Some(badge) => format!("run {} version={} agent={badge}", self.name, self.version),
            None => format!("run {} version={}", self.name, self.version),
        }
    }

    /// `run-local <name> version=<label>`: a [`Run`] of a package `pkg` holds
    /// from its `local` repository ([`check_run_local`]).
    pub fn parse_local(text: &'a str) -> Option<Self> {
        Self::parse_verb(text, "run-local")
    }

    pub fn encode_local(self) -> String {
        format!("run-local {} version={}", self.name, self.version)
    }

    /// `withdraw <name> version=<label>`: the holder of `/system/pkg` took
    /// package version `label` of `start=pkg` service `name` back out of the
    /// current generation (an undo), so the app ends if it runs that version,
    /// and waits until `pkg` names one again. Gated as a `run` is
    /// ([`check_run`]).
    pub fn parse_withdraw(text: &'a str) -> Option<Self> {
        Self::parse_verb(text, "withdraw")
    }

    pub fn encode_withdraw(self) -> String {
        format!("withdraw {} version={}", self.name, self.version)
    }

    fn parse_verb(text: &'a str, verb: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let (Some(said), Some(name), Some(version), agent, None) = (
            words.next(),
            words.next(),
            words.next(),
            words.next(),
            words.next(),
        ) else {
            return None;
        };
        let version = version.strip_prefix("version=")?;
        // Only a `run` names an agent's badge.
        let agent = match agent {
            None => None,
            Some(word) if verb == "run" => Some(badge(word.strip_prefix("agent=")?)?),
            Some(_) => return None,
        };
        (said == verb && valid_name(name) && kabi::live::is_package_label(version)).then_some(Run {
            name,
            version,
            agent,
        })
    }
}

/// A badge as `pkg` writes one: digits only, no leading zero, within `u32`.
fn badge(word: &str) -> Option<u64> {
    let plain = !word.is_empty()
        && word.bytes().all(|b| b.is_ascii_digit())
        && (word == "0" || !word.starts_with('0'));
    plain
        .then(|| word.parse::<u32>().ok())
        .flatten()
        .map(u64::from)
}

/// `installed-agent <name> badge=<n> [net=<dest> mib=<n>]`: the holder of
/// `/system/pkg` installed packaged agent `name` (row P3), whose badge the
/// shell's roster minted, with its manifest's network, if any (P5 task 14,
/// [`crate::agentnet`]). A later `run` of `name` may carry that badge, and no
/// other, and runs with that network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstalledAgent<'a> {
    pub name: &'a str,
    pub badge: u64,
    pub net: Option<AgentNet<'a>>,
}

impl<'a> InstalledAgent<'a> {
    pub const VERB: &'static str = "installed-agent";

    pub fn parse(text: &'a str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let (Some(Self::VERB), Some(name), Some(badge_word)) =
            (words.next(), words.next(), words.next())
        else {
            return None;
        };
        let badge = badge(badge_word.strip_prefix("badge=")?)?;
        let net = match (words.next(), words.next(), words.next()) {
            (None, _, _) => None,
            (Some(dest), Some(mib), None) => Some(AgentNet {
                dest: dest.strip_prefix("net=")?,
                mib: crate::agentnet::number(mib.strip_prefix("mib=")?)?,
            }),
            _ => return None,
        };
        valid_name(name).then_some(Self { name, badge, net })
    }

    pub fn encode(self) -> String {
        match self.net {
            Some(net) => format!(
                "{} {} badge={} net={} mib={}",
                Self::VERB,
                self.name,
                self.badge,
                net.dest,
                net.mib
            ),
            None => format!("{} {} badge={}", Self::VERB, self.name, self.badge),
        }
    }
}

/// The most agents' lines the supervisor keeps a newest badge for.
pub const MAX_SEEN: usize = 64;
/// The most badges it keeps in all, every one a line has had this boot.
pub const MAX_EVER: usize = 256;

/// The packaged agents' badges `pkg` told the supervisor of: each line's
/// newest, which a `run` may carry, and every one each line has had, so a
/// badge is never a second line's though its first moved on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Each line's newest badge, with the network `pkg` told of with it, as
    /// [`AgentNet::encode`] writes it.
    newest: alloc::vec::Vec<(String, u64, Option<String>)>,
    ever: alloc::vec::Vec<(String, u64)>,
}

impl Seen {
    /// Answers `installed-agent` for `installed`, whose line is `spec`, from a
    /// caller already held to be `/system/pkg`'s ([`check_run_name`]).
    pub fn install(
        &mut self,
        installed: InstalledAgent,
        spec: &ServiceSpec,
    ) -> Result<(), &'static str> {
        if !spec.agent_pkg {
            return Err(NOT_AGENT_LINE);
        }
        let first = kabi::handle::agent::FIRST_PACKAGED;
        if installed.badge < first {
            return Err("err not a packaged agent's badge");
        }
        // Its network only within the line's, as the kernel holds it again.
        if let Some(net) = installed.net {
            crate::agentnet::check(net, spec.agent_pkg, spec.netdest.as_ref(), spec.net_mib)
                .map_err(|_| AGENT_NET_REFUSED)?;
        }
        let net = installed.net.map(AgentNet::encode);
        // The supervisor saves each line's network in its state, which must
        // still fit `kabi::MAX_STATE` for a later remove to be saved.
        let others: usize = self
            .newest
            .iter()
            .filter(|(n, _, _)| n != installed.name)
            .filter_map(|(_, _, net)| net.as_ref().map(String::len))
            .sum();
        if others + net.as_ref().map_or(0, String::len) > MAX_NETS {
            return Err(AGENT_NETS_FULL);
        }
        self.keep(installed.name, installed.badge, net)
    }

    /// Line `name`'s badge `badge` as its newest: never one another line has
    /// had.
    fn keep(&mut self, name: &str, badge: u64, net: Option<String>) -> Result<(), &'static str> {
        if self.ever.iter().any(|(n, b)| *b == badge && n != name) {
            return Err("err that badge is another agent's");
        }
        let new_line = !self.newest.iter().any(|(n, _, _)| n == name);
        let new_badge = !self.ever.iter().any(|(n, b)| n == name && *b == badge);
        if (new_line && self.newest.len() >= MAX_SEEN) || (new_badge && self.ever.len() >= MAX_EVER)
        {
            return Err("err too many agents");
        }
        match self.newest.iter_mut().find(|(n, _, _)| n == name) {
            Some(entry) => (entry.1, entry.2) = (badge, net),
            None => self.newest.push((String::from(name), badge, net)),
        }
        if new_badge {
            self.ever.push((String::from(name), badge));
        }
        Ok(())
    }

    /// What a restarted supervisor knew: each saved record's badge, which
    /// `pkg` told its predecessor of, as that line's newest (the records are
    /// the supervisor's own state, never a caller's).
    pub fn restore(records: &[Record]) -> Self {
        let mut seen = Self::default();
        for record in records {
            if let Some(badge) = record.agent {
                let _ = seen.keep(&record.name, badge, record.net.clone());
            }
        }
        seen
    }

    /// Whether `pkg` told of `badge` as line `name`'s newest.
    pub fn holds(&self, name: &str, badge: u64) -> bool {
        self.newest.iter().any(|(n, b, _)| n == name && *b == badge)
    }

    /// The network `pkg` told of with line `name`'s newest badge `badge`, as
    /// [`AgentNet::encode`] wrote it: none for `net none`.
    pub fn net(&self, name: &str, badge: u64) -> Option<&str> {
        self.newest
            .iter()
            .find(|(n, b, _)| n == name && *b == badge)
            .and_then(|(_, _, net)| net.as_deref())
    }
}

/// The most bytes of agents' networks the supervisor keeps, all lines
/// together: their text is saved in its state, which leaves room for them
/// beside every line's record within `kabi::MAX_STATE` (16 KiB).
pub const MAX_NETS: usize = 6 * 1024;

/// The answer to an `installed-agent` whose network would pass [`MAX_NETS`].
pub const AGENT_NETS_FULL: &str = "err too much agent network to keep";

/// The answer to an `installed-agent` whose network its line does not allow
/// ([`crate::agentnet::check`]).
pub const AGENT_NET_REFUSED: &str = "err the agent's net is not within its line";

/// The answer to an `installed-agent` or a `run … agent=` for a line whose
/// plan does not say `agent=pkg`.
pub const NOT_AGENT_LINE: &str = "err not an agent=pkg service";

/// Whether `run`'s badge fits its line `spec`: a line with `agent=pkg` runs
/// only with a badge `seen` holds for it; any other line, with none.
pub fn check_run_agent(run: &Run, spec: &ServiceSpec, seen: &Seen) -> Result<(), &'static str> {
    match (spec.agent_pkg, run.agent) {
        (false, None) => Ok(()),
        (false, Some(_)) => Err(NOT_AGENT_LINE),
        (true, None) => Err("err an agent=pkg service runs with agent=<badge>"),
        (true, Some(badge)) if seen.holds(run.name, badge) => Ok(()),
        (true, Some(_)) => Err("err pkg installed no agent with that badge"),
    }
}

/// The answer to a `run` for a service whose plan line is not `start=pkg`, as a
/// local override's is: `pkg` shows it as shadowed, not as a failure.
pub const NOT_FROM_PKG: &str = "err not a start=pkg service";
/// The answer to a `run` for an app that already serves another version.
pub const RUNS_ANOTHER: &str = "err it runs another version";
/// The answer to a `run` for an app the plan has no line for: the image's
/// repository holds it, but this system does not run it (the v0.1 system has
/// no headless `notes` without a build service). `pkg` shows it, not a failure.
pub const NOT_PLANNED: &str = "err unknown service";

/// `may-run <name>`: whether `pkg` may start service `name` on a package version,
/// asked before it adds one (COMP_ADD), so an app whose plan line runs the
/// image's own version, as every built-in window does in v0.1, is never loaded
/// a second time. Gated as a [`Run`] is ([`check_run_name`]), and it starts
/// nothing: the answer is `ok`, [`NOT_FROM_PKG`] or why not.
pub const MAY_RUN: &str = "may-run";

pub fn parse_may_run(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(MAY_RUN), Some(name), None) if valid_name(name) => Some(name),
        _ => None,
    }
}

pub fn encode_may_run(name: &str) -> String {
    format!("{MAY_RUN} {name}")
}

/// `may-run-agent <name> [net=<dest> mib=<n>]`: [`MAY_RUN`] for a packaged
/// agent, asked before the shell shows its install card (agents plan P4b):
/// `ok` only for a `start=pkg` line whose plan also says `agent=pkg`, and
/// whose `netdest=` and `net_mib=` hold the manifest's network, if any (P5
/// task 14), else [`NOT_AGENT_LINE`], [`AGENT_NET_REFUSED`] or why not.
pub const MAY_RUN_AGENT: &str = "may-run-agent";

pub fn parse_may_run_agent(text: &str) -> Option<(&str, Option<AgentNet<'_>>)> {
    let rest = text.strip_prefix(MAY_RUN_AGENT)?.strip_prefix(' ')?;
    // The network in `installed-agent`'s words.
    let (name, net) = match rest.split_once(' ') {
        Some((name, net)) => (name, Some(net)),
        None => (rest, None),
    };
    let net = match net {
        None => None,
        Some(words) => {
            let mut words = words.split(' ');
            let (Some(dest), Some(mib), None) = (words.next(), words.next(), words.next()) else {
                return None;
            };
            Some(AgentNet {
                dest: dest.strip_prefix("net=")?,
                mib: crate::agentnet::number(mib.strip_prefix("mib=")?)?,
            })
        }
    };
    valid_name(name).then_some((name, net))
}

pub fn encode_may_run_agent(name: &str, net: Option<AgentNet>) -> String {
    match net {
        Some(net) => format!("{MAY_RUN_AGENT} {name} net={} mib={}", net.dest, net.mib),
        None => format!("{MAY_RUN_AGENT} {name}"),
    }
}

/// The answer to `may-run-agent <name>` with the manifest's network `net`,
/// gated as a [`Run`] is.
pub fn may_run_agent(
    name: &str,
    net: Option<AgentNet>,
    services: &[(&ServiceSpec, Option<u64>)],
    caller: u64,
) -> Result<(), &'static str> {
    let at = check_run_name(name, services, caller)?;
    let spec = services[at].0;
    if !spec.agent_pkg {
        return Err(NOT_AGENT_LINE);
    }
    match net {
        Some(net) => crate::agentnet::check(net, true, spec.netdest.as_ref(), spec.net_mib)
            .map(drop)
            .map_err(|_| AGENT_NET_REFUSED),
        None => Ok(()),
    }
}

/// Why [`withdraw_saving_first`] left the app running.
#[derive(Debug, PartialEq, Eq)]
pub enum WithdrawError<E> {
    /// The cleared version could not be saved, so the version was put back and
    /// the app was not ended: ending it would let a supervisor that dies later
    /// restart the withdrawn version from the older saved state.
    NotSaved(E),
    /// The app could not be ended; the version was put back and saved again.
    NotEnded(E),
}

/// The answer to a withdraw whose cleared version could not be saved
/// ([`WithdrawError::NotSaved`]), before `: <error>`.
pub const NOT_SAVED: &str = "err cannot save it";
/// The answer to a withdraw whose app could not be ended
/// ([`WithdrawError::NotEnded`]), before `: <error>`.
pub const NOT_ENDED: &str = "err cannot end it";

/// How many times `pkg` sends one withdraw while the supervisor answers
/// [`NOT_SAVED`] or [`NOT_ENDED`] ([`withdraw_may_retry`]).
pub const WITHDRAW_TRIES: u32 = 3;
/// How long `pkg` waits between those tries.
pub const WITHDRAW_RETRY_MS: u64 = 250;

impl<E: core::fmt::Debug> WithdrawError<E> {
    /// The supervisor's line for service `name`, kept on package `version`
    /// with its `pid` if it runs, and its answer to `pkg`. A failed save
    /// ends nothing, so an app that was not running (crashed and waiting for
    /// its restart, or stopped) is not said to keep running.
    pub fn report(&self, name: &str, version: &str, pid: Option<u64>) -> (String, String) {
        match (self, pid) {
            (Self::NotSaved(error), Some(pid)) => (
                format!(
                    "{name} keeps running package version {version} (pid {pid}): \
                     cannot save it withdrawn: {error:?}"
                ),
                format!("{NOT_SAVED}: {error:?}"),
            ),
            (Self::NotSaved(error), None) => (
                format!(
                    "{name} keeps package version {version}, not running now: \
                     cannot save it withdrawn: {error:?}"
                ),
                format!("{NOT_SAVED}: {error:?}"),
            ),
            (Self::NotEnded(error), pid) => (
                format!(
                    "cannot end {name} (pid {}) on package version {version}: {error:?}",
                    pid.unwrap_or(0)
                ),
                format!("{NOT_ENDED}: {error:?}"),
            ),
        }
    }
}

/// Whether `pkg` may send a withdraw again after `reply`: only after
/// [`NOT_SAVED`] or [`NOT_ENDED`], which leave the record as it was before
/// the withdraw, so the same withdraw takes the same path; never after a
/// refusal or an `ok`.
pub fn withdraw_may_retry(reply: &str) -> bool {
    [NOT_SAVED, NOT_ENDED].iter().any(|said| {
        reply
            .strip_prefix(said)
            .is_some_and(|rest| rest.starts_with(": "))
    })
}

/// Takes a package version back out in the order that survives a supervisor
/// that dies between the steps: the cleared version is saved *before* the app
/// is ended, so a restart never finds the withdrawn version recorded. If that
/// save fails, the version is put back and nothing is ended. If the kill
/// fails, the version is put back and saved again; a failure of that second
/// save is left to `save` to report, as the kill's error is the answer.
/// `clear` returns what it took out; `restore` puts it back.
pub fn withdraw_saving_first<C: ?Sized, V, E>(
    cx: &mut C,
    clear: impl FnOnce(&mut C) -> V,
    restore: impl FnOnce(&mut C, V),
    save: impl Fn(&C) -> Result<(), E>,
    kill: impl FnOnce(&C) -> Result<(), E>,
) -> Result<(), WithdrawError<E>> {
    let taken = clear(cx);
    if let Err(error) = save(cx) {
        restore(cx, taken);
        return Err(WithdrawError::NotSaved(error));
    }
    match kill(cx) {
        Ok(()) => Ok(()),
        Err(error) => {
            restore(cx, taken);
            let _ = save(cx);
            Err(WithdrawError::NotEnded(error))
        }
    }
}

/// [`check_run_name`] for the service `run` names.
pub fn check_run(
    run: Run,
    services: &[(&ServiceSpec, Option<u64>)],
    caller: u64,
) -> Result<usize, &'static str> {
    check_run_name(run.name, services, caller)
}

/// The index among `services` (each spec with its running pid) of service
/// `name`, if `caller` may run a package version of it: the running instance of
/// a service whose plan line grants `/system/pkg` (`dir=pkg`), and only for a
/// `start=pkg` service. The kernel checks the holder's program when it spawns
/// it.
pub fn check_run_name(
    name: &str,
    services: &[(&ServiceSpec, Option<u64>)],
    caller: u64,
) -> Result<usize, &'static str> {
    let holds = services
        .iter()
        .any(|(spec, pid)| *pid == Some(caller) && spec.dirs.contains(&Folder::Pkg));
    if !holds {
        return Err("err only the holder of /system/pkg may run a package");
    }
    let index = services
        .iter()
        .position(|(spec, _)| spec.name == name)
        .ok_or(NOT_PLANNED)?;
    match services[index].0.start {
        Start::Pkg => Ok(index),
        // Only for what `pkg` says is `local`'s ([`check_run_local`]).
        Start::Local => Err(NOT_PLANNED),
        Start::Boot | Start::Demand => Err(NOT_FROM_PKG),
    }
}

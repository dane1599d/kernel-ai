//! Installing a packaged agent (agents plan P4c-2; ADR 0013 §6; P4 design
//! check decisions 1 to 3).
//!
//! `install <name>` typed, or the act model's `pkg_install`, for a name the
//! image's P1 repository does not hold, asks `pkg` for `agent-manifest
//! <name>`: an agent package's verified manifest and its SHA-256. Then:
//!
//! - **It always asks**, whoever named it: nothing yet confines an
//!   `interactive` agent to an open window. An agent's own step may not
//!   install an agent at all.
//! - **The card** is made here, never from the manifest's words: the call,
//!   that it acts while you are away, and the counts of its actions, its
//!   memory and its network, with the highlight on Deny. The full patterns
//!   and budgets are `show` on the card, or `show agent <name>`.
//! - **Nothing before the Allow**: no badge, no file line, no llm, no
//!   generation. A Deny leaves one `declined` line in the log.
//! - **After the Allow**, bound to the SHA-256 the card was made from: the
//!   manifest is fetched again and the install refused if its package
//!   changed or may not run here. Then the badge is minted with the file
//!   saved first ([`Shell::install_agent`]), llm is told (`agent-add`), and
//!   `pkg` installs that package by its SHA-256 and runs it under the badge
//!   (`agent-install`). A step that fails takes the badge back off the
//!   roster ([`Shell::retire_agent`]), never leaving it half installed.
//!
//! The log entry's change is the generation switch, under the agent's name
//! and badge; its undo retires the agent and switches back (`agentremove`).

use crate::actions::Pending;
use crate::actlog::{Change, Entry, Form, State};
use crate::goalrows::Asked;
use crate::tiers::Tier;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use kaiagent::Manifest;

/// Why an agent's step is refused an agent install.
const NOT_BY_AGENTS: &str = "an agent may not install or remove agents";
/// Why the card asks.
const WHY: &str = "an agent's install always asks";

/// What an agent install's card waits on: the package its Allow is for.
#[derive(Clone, Debug)]
pub(crate) struct AgentAsk {
    pub(crate) name: String,
    pub(crate) sha: [u8; 32],
}

/// `pkg`'s `agent-manifest` answer, read as hostile.
pub(crate) struct Offer {
    pub(crate) manifest: Manifest,
    pub(crate) sha: [u8; 32],
    installed: bool,
    may_run: bool,
}

impl Shell {
    /// An install of `names` when it is one agent package: `None` for anything
    /// else, which installs as P1's packages do.
    pub(crate) fn agent_install(
        &mut self,
        id: u64,
        request: &str,
        names: &[String],
    ) -> Option<Reply> {
        let [name] = names else {
            return None;
        };
        if crate::pkg::REPOSITORY.iter().any(|p| p.name == name) {
            return None;
        }
        let offer = match self.offered_agent(name) {
            Ok(Some(offer)) => offer,
            Ok(None) => return None,
            Err(why) => return Some(Reply::err(why)),
        };
        if self.acting.is_some() {
            return Some(Reply::err(NOT_BY_AGENTS));
        }
        if let Err(why) = self.agent_installable(name, &offer) {
            return Some(Reply::err(format!("Not asked: {why}")));
        }
        let call = crate::packages::call("pkg_install", names);
        let manifest = &offer.manifest;
        let question = format!(
            "{call}? It acts while you are away: {} actions, memory {}, {}.",
            manifest.actions.len(),
            memory(manifest.memory),
            match manifest.net {
                None => "net none",
                Some(_) => "net out",
            }
        );
        self.host.audit(&format!(
            "request {id}: {call} asks (agent, sha256 {})",
            hex(&offer.sha)
        ));
        let asked = Asked {
            call: &call,
            note: detail(name, &offer),
            question,
            why: WHY,
        };
        let ask = AgentAsk {
            name: name.clone(),
            sha: offer.sha,
        };
        Some(self.card_ask(id, request, asked, |pending| pending.agent = Some(ask)))
    }

    /// `show agent <name>`: what its install's card counts, in full.
    pub(crate) fn show_agent(&mut self, name: &str) -> Reply {
        match self.offered_agent(name) {
            Ok(Some(offer)) => Reply::ok(detail(name, &offer)),
            Ok(None) => Reply::err(format!("no agent called {name} is installed or offered")),
            Err(why) => Reply::err(why),
        }
    }

    /// `show` on an agent install's card.
    pub(crate) fn show_agent_ask(&mut self, pending: Pending) -> Reply {
        let id = pending.id;
        let shown = crate::script::shown(id, &pending.checked);
        self.pending = Some(pending);
        Reply {
            ok: true,
            text: format!("agent install {id}: answer it on its card, Allow or Deny\n{shown}"),
            confirm: Some(id),
            more: false,
        }
    }

    /// The answer to an agent install's card: an Allow whose ONCE checks
    /// installs the package it was made from, and no other.
    pub(crate) fn answer_agent(&mut self, pending: Pending, text: &str) -> Reply {
        let Some(ask) = pending.agent.clone() else {
            return Reply::err("nothing to confirm");
        };
        if let Err(reply) = self.allowed(&pending, text) {
            return reply;
        }
        let reply = match self.install_allowed(pending.id, &pending.request, &ask) {
            Ok(reply) => reply,
            Err(why) => {
                self.record(pending.id, &pending.request, &pending.checked.script, &why);
                Reply::err(format!("Not installed: {why}"))
            }
        };
        self.remember(&pending, &reply.text);
        reply
    }

    /// The install the card's Allow was for, once its package is seen
    /// unchanged.
    fn install_allowed(&mut self, id: u64, request: &str, ask: &AgentAsk) -> Result<Reply, String> {
        let name = &ask.name;
        let offer = self
            .offered_agent(name)?
            .ok_or_else(|| format!("{name} is no longer offered"))?;
        if offer.sha != ask.sha {
            return Err(format!("{name}'s package changed after you were asked"));
        }
        self.agent_installable(name, &offer)?;
        let manifest = offer.manifest.format();
        let agent = self.install_agent(offer.manifest, offer.sha)?;
        let badge = agent.badge();
        let told = self
            .host
            .agent_llm(&format!("agent-add {badge}\n{manifest}"));
        if told.as_deref() != Ok("ok") {
            let _ = self.retire_agent(agent);
            return Err(format!("llm did not take it: {told:?}"));
        }
        let hex = hex(&offer.sha);
        let said = self
            .host
            .agent_pkg(&format!("agent-install {name} sha256={hex} badge={badge}"));
        let (to, from) = match said.as_ref().map(|said| said.as_deref().map(generations)) {
            Ok(Ok(Some(switch))) => switch,
            _ => {
                let _ = self.retire_agent(agent);
                return Err(format!("pkg did not install it: {said:?}"));
            }
        };
        let call = crate::packages::call("pkg_install", core::slice::from_ref(name));
        self.host
            .audit(&format!("request {id}: packages generation {from} -> {to}"));
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Ask),
            pack: None,
            consent: String::from("yes"),
            state: State::Done,
            request: String::from(request),
            script: call,
            outcome: String::from("ran"),
            changes: alloc::vec![Change {
                action: String::from("pkg_install"),
                owner: String::from("pkg"),
                res: format!("agent {name} badge {badge}"),
                before: format!("{from}"),
                after: format!("{to}"),
                inverse: crate::undo::Name::new(name).map(|n| crate::undo::Inverse::Agent {
                    name: n,
                    badge,
                    sha: offer.sha,
                    from: to,
                    to: from,
                    removed: false,
                }),
            }],
        });
        self.save_log();
        Ok(Reply::ok(format!(
            "Installed agent {name} (badge {badge}); it runs now."
        )))
    }

    /// `pkg`'s verified manifest for agent `name`: `None` when `pkg` has no
    /// agent of that name to offer.
    pub(crate) fn offered_agent(&mut self, name: &str) -> Result<Option<Offer>, String> {
        let text = match self.host.agent_pkg(&format!("agent-manifest {name}")) {
            Ok(Ok(text)) => text,
            // Not an agent pkg will install: P1's packages say what it is.
            Ok(Err(why)) => {
                if !why.starts_with("no agent called") {
                    self.host
                        .audit(&format!("agents: pkg has no agent {name} to offer: {why}"));
                }
                return Ok(None);
            }
            Err(why) => {
                return Err(format!(
                    "{name} is not in the image's repository, and pkg did not say \
                     whether it is an agent: {why}"
                ));
            }
        };
        offer(name, &text).map(Some)
    }

    /// Why agent `name`, as `offer` has it, may not be installed now.
    pub(crate) fn agent_installable(&self, name: &str, offer: &Offer) -> Result<(), String> {
        if offer.installed {
            return Err(format!("{name} is installed already"));
        }
        if !offer.may_run {
            return Err(format!(
                "{name} may not run on this system: no plan line runs it from a package"
            ));
        }
        self.may_install_agent(&offer.manifest)
    }
}

/// `ok <name> sha256=<hex> place=<installed|image> may-run=<yes|no>` and the
/// manifest after it, every word checked.
fn offer(name: &str, text: &str) -> Result<Offer, String> {
    let shape = || format!("pkg's manifest answer for {name} is out of shape");
    let (head, manifest) = text.split_once('\n').ok_or_else(shape)?;
    let words: alloc::vec::Vec<&str> = head.split(' ').collect();
    let [named, sha, place, runs] = words.as_slice() else {
        return Err(shape());
    };
    let sha = sha
        .strip_prefix("sha256=")
        .and_then(crate::agentrestore::unhex)
        .ok_or_else(shape)?;
    let installed = match *place {
        "place=installed" => true,
        "place=image" => false,
        _ => return Err(shape()),
    };
    let may_run = match *runs {
        "may-run=yes" => true,
        "may-run=no" => false,
        _ => return Err(shape()),
    };
    let manifest =
        Manifest::parse(manifest).map_err(|why| format!("{name}'s manifest is refused: {why}"))?;
    if *named != name || manifest.id != name {
        return Err(format!("pkg's answer for {name} names another agent"));
    }
    Ok(Offer {
        manifest,
        sha,
        installed,
        may_run,
    })
}

/// `agent-install`'s `<name> generation <n> from <parent> as <label>`: the
/// generation it made, and its parent.
fn generations(text: &str) -> Option<(u64, u64)> {
    let words: alloc::vec::Vec<&str> = text.split(' ').collect();
    match words.as_slice() {
        [_, "generation", to, "from", from, "as", _] => {
            Some((to.parse().ok()?, from.parse().ok()?))
        }
        _ => None,
    }
}

/// An agent package's manifest in full, as data: what its card counts.
fn detail(name: &str, offer: &Offer) -> String {
    let manifest = &offer.manifest;
    let actions: alloc::vec::Vec<String> = manifest
        .actions
        .iter()
        .map(kaiagent::Pattern::format)
        .collect();
    format!(
        "agent {name}, sha256 {}\nclass {}\nactions {}\nmodel {}\nmemory {} (its own memories only)\nnet {}",
        hex(&offer.sha),
        manifest.class.name(),
        actions.join(" "),
        manifest.budgets.format(),
        memory(manifest.memory),
        kaiagent::net::format(&manifest.net, manifest.net_budget),
    )
}

/// A manifest's `memory` line's words.
fn memory(memory: kaiagent::Memory) -> &'static str {
    match (memory.read, memory.write) {
        (false, false) => "none",
        (true, false) => "read",
        (false, true) => "write",
        (true, true) => "read write",
    }
}

/// `sha` in lowercase hex.
pub(crate) fn hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

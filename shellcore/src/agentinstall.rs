//! Installing a packaged agent (agents plan P4c-2; ADR 0013 §6; P4 design
//! check decisions 1 to 3).
//!
//! `install <name>` typed, or the act model's `pkg_install`, asks `pkg` for
//! `agent-manifest <name>`: an agent package's verified manifest and its
//! SHA-256. Then:
//!
//! - **It always asks**, whoever named it: nothing yet confines an
//!   `interactive` agent to an open window. An agent's own step may not
//!   install an agent at all.
//! - **The card** is made here, never from the manifest's words: the call,
//!   "from the online catalogue" when `pkg` holds it from that listing
//!   (`place=mirror`) rather than the image,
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
use crate::planned::Need;
use crate::tiers::Tier;
use crate::{Reply, Shell};
use agentabi::consent::{Decision, Why};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaiagent::Manifest;

/// Why an agent's step is refused an agent install.
const NOT_BY_AGENTS: &str = "an agent may not install or remove agents";
/// Where the card says an agent the online catalogue offers comes from.
const FROM_CATALOGUE: &str = "from the online catalogue";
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
    pub(crate) installed: bool,
    /// Offered by the online catalogue, not the image: its card says so.
    mirrored: bool,
    may_run: bool,
    /// Its line would run it, but its manifest's network is wider than the
    /// line allows (P5 task 14): nothing is asked.
    net_wider: bool,
}

impl Shell {
    /// An install of `names` when it is one agent package: `None` for anything
    /// else, which nothing here installs (`packages`).
    /// `decision` is the model's call's consent, `None` for a typed line.
    pub(crate) fn agent_install(
        &mut self,
        id: u64,
        request: &str,
        names: &[String],
        decision: Option<Decision>,
    ) -> Option<Reply> {
        let [name] = names else {
            return None;
        };
        // An agent is asked for by its name alone, never a version (r242).
        if name.contains('@') {
            return None;
        }
        let offer = match self.offered_agent(name) {
            Ok(Some(offer)) => offer,
            Ok(None) => return None,
            Err(why) => return Some(Reply::err(format!("Not asked: {why}"))),
        };
        if self.acting.is_some() {
            return Some(Reply::err(NOT_BY_AGENTS));
        }
        if let Err(why) = self.agent_installable(name, &offer) {
            return Some(Reply::err(format!("Not asked: {why}")));
        }
        let call = crate::packages::call("pkg_install", names);
        let asks = match offer.mirrored {
            true => format!("{call} {FROM_CATALOGUE}"),
            false => call.clone(),
        };
        let question = match question(&asks, &offer.manifest, decision) {
            Ok(question) => question,
            Err(Unasked::Network) => {
                return Some(Reply::err(format!("Not asked: {name}{TOO_LONG}")));
            }
            Err(Unasked::Reason) => {
                return Some(Reply::err(format!(
                    "Not asked: the card can't show why Kai picked {name} with its network; type install {name} to be asked"
                )));
            }
        };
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
        let switch = match said.as_ref().map(|said| said.as_deref().map(generations)) {
            Ok(Ok(Some(switch))) => Some(switch),
            Ok(Err(_)) => {
                let _ = self.retire_agent(agent);
                return Err(format!("pkg did not install it: {said:?}"));
            }
            // No answer, or one out of shape: pkg may have installed it.
            // Asked once; never the roster saying one thing and pkg another.
            _ => match self.offered_agent(name) {
                Ok(Some(now)) if now.installed && now.sha == offer.sha => None,
                Ok(_) => {
                    let _ = self.retire_agent(agent);
                    return Err(format!("pkg did not install it: {said:?}"));
                }
                Err(why) => {
                    self.keep_unsettled(agent, offer.sha);
                    return Err(format!(
                        "pkg did not say whether it installed {name} ({why}); it is \
                         settled at the next start, from what pkg holds then"
                    ));
                }
            },
        };
        // A switch pkg did not name is logged as such.
        let (to, from) = match switch {
            Some((to, from)) => (format!("{to}"), format!("{from}")),
            None => (String::from("installed"), String::from("?")),
        };
        let call = crate::packages::call("pkg_install", core::slice::from_ref(name));
        self.host.audit(&format!(
            "request {id}: packages generation {from} -> {to}; agent {name} is badge {badge}"
        ));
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
                before: from,
                after: to,
                // A switch pkg did not name has no undo: P4c-3's remove.
                inverse: switch.and_then(|(to, from)| {
                    let name = crate::undo::Name::new(name)?;
                    Some(crate::undo::Inverse::Agent {
                        name,
                        badge,
                        sha: offer.sha,
                        from: to,
                        to: from,
                        removed: false,
                    })
                }),
            }],
        });
        self.save_log_marking(id);
        Ok(Reply::ok(format!(
            "Installed agent {name} (badge {badge}); it runs now."
        )))
    }

    /// `pkg`'s verified manifest for agent `name`: `None` when `pkg` has no
    /// agent of that name to offer.
    pub(crate) fn offered_agent(&mut self, name: &str) -> Result<Option<Offer>, String> {
        self.agent_manifest(name, &format!("agent-manifest {name}"))
    }

    /// [`Shell::offered_agent`], or its package at `sha` that the store still
    /// holds from an earlier generation (`place=stored`): what an undo of a
    /// remove switches back to, though no image nor catalogue offers it now.
    pub(crate) fn offered_agent_at(
        &mut self,
        name: &str,
        sha: &[u8; 32],
    ) -> Result<Option<Offer>, String> {
        let ask = format!("agent-manifest {name} sha256={}", hex(sha));
        self.agent_manifest(name, &ask)
    }

    /// `pkg`'s answer to `ask`, agent `name`'s manifest.
    fn agent_manifest(&mut self, name: &str, ask: &str) -> Result<Option<Offer>, String> {
        let text = match self.host.agent_pkg(ask) {
            Ok(Ok(text)) => text,
            // Not an agent. Any other refusal is pkg's to tell (r242).
            Ok(Err(why)) if why.starts_with("no agent called") => return Ok(None),
            Ok(Err(why)) => return Err(why),
            // No `pkg` in the plan (no data disk): nothing is installed here.
            Err(_) if matches!(self.host.planned(Need::Service("pkg")), Ok(Some(_))) => {
                return Ok(None);
            }
            Err(why) => {
                return Err(format!(
                    "this version of Kernel AI installs no packages but agents, and pkg did not \
                     say whether {name} is one: {why}"
                ));
            }
        };
        offer(name, &text).map(Some)
    }

    /// Agent `agent`, minted for package `sha`, that `pkg` may or may not have
    /// installed: off the roster, so the door refuses it, but kept in the
    /// file, so the next start's reconcile decides from what `pkg` holds.
    pub(crate) fn keep_unsettled(&mut self, agent: agentid::AgentId, sha: [u8; 32]) {
        let Ok(gone) = self.roster.retire(agent) else {
            return;
        };
        let badge = agent.badge();
        self.badges.shas.retain(|(b, _)| *b != badge);
        self.badges.kept.push(agentid::badgefile::Saved {
            badge,
            name: String::from(gone.name().as_str()),
            sha,
        });
        self.save_badges();
    }

    /// Why agent `name`, as `offer` has it, may not be installed now.
    pub(crate) fn agent_installable(&self, name: &str, offer: &Offer) -> Result<(), String> {
        if offer.installed {
            return Err(format!("{name} is installed already"));
        }
        if offer.net_wider {
            return Err(format!(
                "{name} may not run on this system: its network is wider than its plan line allows"
            ));
        }
        if !offer.may_run {
            return Err(format!(
                "{name} may not run on this system: no plan line runs it from a package"
            ));
        }
        self.may_install_agent(&offer.manifest)
    }
}

/// Why an install is refused whose network the card cannot name in full.
pub(crate) const TOO_LONG: &str =
    "'s network is too long to show on the card, so it can't be installed";

/// Why a card was not asked (r268): its network alone is past the menu's
/// limit, or it fits only without Kai's reason, which is never dropped.
#[derive(Debug, PartialEq, Eq)]
enum Unasked {
    Network,
    Reason,
}

/// The reason's short form, when the model picked the call that the request
/// did not ask for (`Why::Added`): it says no less. A reason that names
/// where Kai read the call from is never shortened.
const SHORT_ADDED: &str = "Kai picked this: ";

/// The card's question: P1's reason first when the call was the model's
/// pick or data chose it (ADR 0002 D6), then the call and what the agent
/// may do in counts, and the hosts its network may reach with its bytes a
/// day; the counts go to `show` when they do not fit, never the network.
/// Not asked when the network alone does not fit: the card would name less
/// than the agent's record lets it reach (P5 plan question 10: the card is
/// the install's ask for its hosts). When it fits only without the reason,
/// the reason "the request did not ask for it" takes its short form, and any
/// other is never cut: then nothing is asked, and a typed install is.
fn question(
    call: &str,
    manifest: &Manifest,
    decision: Option<Decision>,
) -> Result<String, Unasked> {
    let why = match decision {
        Some(d) if d.why == Why::TakenAs => Some(Why::Added),
        Some(d) if d.tier != Tier::Run => Some(d.why),
        _ => None,
    };
    let reason = why.map_or_else(String::new, |why| {
        let reason = crate::agentcore::reason_of(why);
        let mut first = reason.chars();
        let up: String = first
            .next()
            .map(|c| c.to_ascii_uppercase())
            .into_iter()
            .collect();
        format!("{up}{}: ", first.as_str())
    });
    let (rows, groups) = rows(manifest);
    let actions = match (rows, groups) {
        (1, 0) => String::from("1 action"),
        (n, 0) => format!("{n} actions"),
        (n, 1) => format!("{n} actions (1 whole group)"),
        (n, g) => format!("{n} actions ({g} whole groups)"),
    };
    let tokens = format!("{} tokens a day", manifest.budgets.tokens_per_day);
    let memory = format!("memory {}", memory(manifest.memory));
    let ask_with = |reason: &str, parts: &[&String]| {
        let parts: Vec<&str> = parts.iter().map(|p| p.as_str()).collect();
        format!(
            "{reason}{call}? It acts while you are away: {}.",
            parts.join(", ")
        )
    };
    let ask = |parts: &[&String]| ask_with(&reason, parts);
    let fits = |q: &String| q.len() <= termcore::menu::MAX_TEXT;
    let Some(dest) = &manifest.net else {
        // No network: `net none` goes to `show` first, never the actions or
        // the budget alone.
        let none = String::from("net none");
        let parts = [&actions, &tokens, &memory, &none];
        return Ok((2..=parts.len())
            .rev()
            .map(|n| ask(&parts[..n]))
            .find(fits)
            .unwrap_or_else(|| {
                format!("{reason}{call}? It acts while you are away; show lists what it may do.")
            }));
    };
    // A network is a grant the person reads here (P5 task 14; P5 plan
    // question 10): the card names it as the agent's record enforces it,
    // every host, whether the names under them are reached too, and the
    // bytes a day, and never shortens it. The memory, the tokens and the
    // actions go to `show` first. Whether it fits is judged on the network
    // alone, so a long reason is never blamed on it (r268).
    let full = net_part(dest, manifest.net_budget.mib_per_day);
    if !fits(&ask_with("", &[&full])) {
        return Err(Unasked::Network);
    }
    let tries: [&[&String]; 4] = [
        &[&actions, &tokens, &memory, &full],
        &[&actions, &tokens, &full],
        &[&actions, &full],
        &[&full],
    ];
    if let Some(question) = tries.iter().map(|parts| ask(parts)).find(fits) {
        return Ok(question);
    }
    match why {
        Some(Why::Added) => tries
            .iter()
            .map(|parts| ask_with(SHORT_ADDED, parts))
            .find(fits)
            .ok_or(Unasked::Reason),
        _ => Err(Unasked::Reason),
    }
}

/// A network as the card names it, in full: `net kai.test and subdomains 1
/// MiB/day`, `net a.test, b.test and subdomains …`. Its hosts name the names
/// under them too unless the destination is `match:exact`, which holds for
/// all its hosts or none (`netdest::Dest::exact`), so a card never mixes the
/// two: exact hosts read as they always did, joined by `+`. Its port is
/// HTTPS's alone (`kaiagent::net::PORT`), so the card need not name it.
fn net_part(dest: &netdest::Dest, mib: u32) -> String {
    let hosts = match dest.exact {
        true => dest.hosts.join("+"),
        false => format!("{} and subdomains", dest.hosts.join(", ")),
    };
    format!("net {hosts} {mib} MiB/day")
}

/// The rows `manifest`'s actions hold, each once: the OS rows its patterns
/// name, and each package row it names alone (r243); and how many of its
/// groups name no OS row: a package's, whose rows are not known yet.
fn rows(manifest: &Manifest) -> (usize, usize) {
    let os = |name: &str| agentabi::ROWS.iter().any(|row| row.name == name);
    let held = agentabi::ROWS
        .iter()
        .filter(|row| manifest.actions.iter().any(|p| p.allows(row.name)))
        .count();
    let packaged = manifest
        .actions
        .iter()
        .filter(|p| matches!(p, kaiagent::Pattern::Row(name) if !os(name)));
    let held = held + packaged.count();
    let groups = manifest.actions.iter().filter(|p| {
        matches!(p, kaiagent::Pattern::Group(_))
            && !agentabi::ROWS.iter().any(|row| p.allows(row.name))
    });
    (held, groups.count())
}

/// `ok <name> sha256=<hex> place=<installed|image|mirror|stored>
/// may-run=<yes|no|net>` and the manifest after it, every word checked.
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
    let (installed, mirrored) = match *place {
        "place=installed" => (true, false),
        "place=image" => (false, false),
        "place=mirror" => (false, true),
        "place=stored" => (false, false),
        _ => return Err(shape()),
    };
    let (may_run, net_wider) = match *runs {
        "may-run=yes" => (true, false),
        "may-run=no" => (false, false),
        "may-run=net" => (false, true),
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
        mirrored,
        may_run,
        net_wider,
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

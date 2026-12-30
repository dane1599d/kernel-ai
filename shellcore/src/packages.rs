//! Typed package lines (ADR 0011 §9) and the `pkg_*` rows the AI calls. What
//! is installed or offered is `pkg`'s own catalogue. A packaged agent installs
//! and is removed by its own ask (`agentinstall`, `agentremove`), and an app
//! Kai built is removed (`appinstall`); any other install or remove is refused
//! with why, before anything is asked, because nothing here can do it yet.

use crate::actions::Pending;
use crate::pkg::Package;
use crate::pkg::line::Command;
use crate::planned::NO_PACKAGES;
use crate::tiers::Tier;
use crate::{Reply, Shell};
use agentabi::consent::{Decision, Why};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use termcore::menu::read_answer;

impl Shell {
    /// A typed package line.
    pub(crate) fn pkg_line(&mut self, request: &str, parsed: Result<Command, String>) -> Reply {
        let command = match parsed {
            Ok(command) => command,
            Err(why) => return Reply::err(why),
        };
        let agent = match &command {
            Command::List => return self.pkg_list(),
            Command::Search(text) => return self.pkg_search(text),
            Command::Info(name) => return self.pkg_info(name),
            Command::Upgrade => None,
            Command::Install(names) => self.agent_install(self.next_id, request, names, None),
            Command::Remove(names) => self
                .agent_remove(self.next_id, request, names, "typed", true)
                .or_else(|| self.app_remove(self.next_id, request, names, "typed", true)),
        };
        match agent {
            Some(reply) => {
                self.next_id += 1;
                reply
            }
            None => Reply::err(NO_PACKAGES),
        }
    }

    /// A `pkg_*` row the AI called, after consent.
    pub(crate) fn pkg_call(
        &mut self,
        id: u64,
        request: &str,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        let arg = |name: &str| {
            values
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let names = [arg("name")];
        let agent = match row {
            "pkg_list" => return self.pkg_list(),
            "pkg_search" => return self.pkg_search(&arg("text")),
            "pkg_install" => self.agent_install(id, request, &names, Some(decision)),
            // A remove runs only where one may run (`agentremove`).
            "pkg_remove" => {
                let consent = match decision.why {
                    Why::TakenAs => "taken-as",
                    _ => "asked",
                };
                let runs = decision.tier == Tier::Run;
                self.agent_remove(id, request, &names, consent, runs)
                    .or_else(|| self.app_remove(id, request, &names, consent, runs))
            }
            other => return Reply::err(format!("{other} is typed at the prompt for now")),
        };
        agent.unwrap_or_else(|| {
            let outcome = format!("refused: {NO_PACKAGES}");
            self.record(id, request, &call(row, &names), &outcome);
            Reply::err(NO_PACKAGES)
        })
    }

    fn pkg_list(&self) -> Reply {
        self.listed("no packages are installed", |p| p.installed)
    }

    fn pkg_search(&self, text: &str) -> Reply {
        let wanted = text.trim().to_lowercase();
        self.listed(&format!("no package matches {text:?}"), |p| {
            p.name.contains(&wanted) || p.summary.to_lowercase().contains(&wanted)
        })
    }

    /// `pkg info <name>`: the one read that shows a package's own words.
    fn pkg_info(&self, name: &str) -> Reply {
        match self.host.packages() {
            Ok(all) => match all.iter().find(|p| p.name == name) {
                Some(package) => Reply::ok(format!("{}: {}", shown(package), package.summary)),
                None => Reply::err(format!("no package is called {name}")),
            },
            Err(why) => unlisted(&why),
        }
    }

    /// The packages `wanted` picks, one a line, or `none`. Names and versions
    /// only: a summary is a stranger's words, and what the AI's call shows it
    /// reads again.
    fn listed(&self, none: &str, wanted: impl Fn(&Package) -> bool) -> Reply {
        let all = match self.host.packages() {
            Ok(all) => all,
            Err(why) => return unlisted(&why),
        };
        let lines: Vec<String> = all.iter().filter(|p| wanted(p)).map(shown).collect();
        match lines.is_empty() {
            true => Reply::ok(none),
            false => Reply::ok(lines.join("\n")),
        }
    }

    /// Whether `text` answers `pending`'s Allow / Deny menu with an Allow whose
    /// ONCE checks; otherwise the call is recorded as declined, and the reply
    /// says so.
    pub(crate) fn allowed(&mut self, pending: &Pending, text: &str) -> Result<(), Reply> {
        let id = pending.id;
        let checked = match (read_answer(text.trim()), &pending.menu) {
            (Some((answer, granted)), Some(call)) if answer != termcore::menu::Answer::Deny => {
                granted
                    .once
                    .ok_or(String::from("the Allow came without its ONCE"))
                    .and_then(|badge| {
                        self.host
                            .once_check(badge, &termcore::once::digest_call(id, call))
                            .map_err(|why| format!("its Allow did not check ({why})"))
                    })
            }
            _ => Err(String::new()),
        };
        let Err(why) = checked else {
            return Ok(());
        };
        self.record(id, &pending.request, &pending.checked.script, "declined");
        self.remember(pending, "Not run: declined");
        let why = if why.is_empty() {
            why
        } else {
            format!(": {why}")
        };
        Err(Reply::ok(format!("script {id} not run{why}")))
    }
}

/// `notes 1.0.0, installed`.
fn shown(package: &Package) -> String {
    let state = match package.installed {
        true => "installed",
        false => "not installed",
    };
    format!("{} {}, {state}", package.name, package.version)
}

fn unlisted(why: &str) -> Reply {
    Reply::err(format!("the packages could not be listed: {why}"))
}

/// The canonical call a package line stands for: `pkg_install("notes")`.
pub(crate) fn call(action: &str, names: &[String]) -> String {
    let args: Vec<termcore::once::CallArg> = names
        .iter()
        .map(|n| termcore::once::CallArg::Text(n))
        .collect();
    termcore::once::call_text(action, &args).unwrap_or_else(|| String::from(action))
}

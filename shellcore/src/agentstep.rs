//! An agent's step through the one door (ADR 0013 §1): `agent-step <call>`
//! on the agent's own route to the shell, which the kernel badges (#1047).
//!
//! - **The gate.** A request from a route with an agent's badge may be only
//!   `agent-step …`; every other request an agent sends (`undo`, `net
//!   denied`, a panel or Terminal line, an `answer`) is refused. The kernel's
//!   own requests come with badge 0, and kai's badge is the person's shell:
//!   neither is an agent's step.
//! - **Who.** The caller is the roster's answer for the badge the kernel
//!   delivered, never a pid and never the request's text.
//! - **The ceiling.** The agent's own grants decide whether it may call the
//!   row at all (`agentid::Roster::admit`); the tiers decide below that.
//! - **No borrowed consent.** The step is decided on the empty line: the
//!   person's words never cue an agent's call, so every change asks and a
//!   read runs.
//! - **Its log entry** is stamped with the agent's name (`actlog 2`).
//! - **An ask** goes to the person's card, as a desktop line's does, and the
//!   step waits: `agent-step wait <id>` says what it came to, and `err unknown
//!   step` for an id it never asked.
//! - **A goal's step** (the `goals` agent, G2): `agent-step goal=<id> <call>`
//!   is admitted under that goal's ceiling (`agentid::Roster::
//!   admit_for_goal_in`), never `goals`' own grants, and refused once the
//!   goal ended or its ceiling was revoked; `agent-step goal=<id> end` drops
//!   the ceiling when the goal ends.
//! - **A packaged agent's effect** (row P3): `agent-step effect <row> <WAVE
//!   arguments>`, a `kai:app` effect as its component made it. The door
//!   admits the row by its name before the arguments are read, so a row
//!   outside the manifest's `actions` is refused however they are written;
//!   then the arguments become the row's call, and the step goes on as any.

use crate::deskask::Asker;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::{String, ToString};

/// The one request an agent's route may send.
pub const STEP: &str = "agent-step ";
/// What a packaged agent's `kai:app` effect is stepped as, after [`STEP`].
pub const EFFECT: &str = "effect ";
/// What a card's answers to agents are kept for, every agent together.
pub(crate) const MAX_TOLD: usize = 16;
/// What an agent's step is told while the person's own question waits.
pub const PERSON_ASKED: &str = "busy: a question waits for the person; step again later";
/// What every other request from an agent's route is told.
pub const AGENTS_ONLY_STEP: &str = "an agent may send only agent-step";
/// What a step that carried handles is told: a step moves none.
pub const STEP_NO_HANDLES: &str = "an agent's step carries no handles";

/// What came of an agent's asked step on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Told {
    pub(crate) agent: String,
    pub(crate) id: u64,
    pub(crate) ran: bool,
    /// The person allowed it and the run failed: an error, not a no (H6-26).
    pub(crate) failed: bool,
    pub(crate) line: String,
}

/// Each live packaged agent on `roster`, its badge and its manifest's text,
/// in rising badge order: how an llm that restarted is told of them again,
/// since llm refuses a badge below the highest it was given (row P3).
pub fn packaged_in_order(roster: &agentid::Roster) -> alloc::vec::Vec<(u64, String)> {
    let mut agents: alloc::vec::Vec<(u64, String)> = roster
        .iter()
        .filter_map(|agent| Some((u64::from(agent.id().badge()), agent.manifest()?.format())))
        .collect();
    agents.sort_by_key(|(badge, _)| *badge);
    agents
}

impl Shell {
    /// The gate for a request that came through a route with badge `badge`
    /// and moved `handles` handles (which the caller has closed): `None` for
    /// the kernel's own (badge 0), which the caller answers as before; for
    /// any other, the agent's step's wire, or a refusal.
    pub fn from_route(&mut self, badge: u64, handles: usize, text: &str) -> Option<String> {
        if badge == 0 {
            return None;
        }
        if handles > 0 {
            return Some(Reply::err(STEP_NO_HANDLES).to_wire());
        }
        let reply = match text.strip_prefix(STEP) {
            Some(rest) => self.agent_step(badge, rest.trim()),
            None => Reply::err(AGENTS_ONLY_STEP),
        };
        Some(reply.to_wire())
    }

    /// A packaged agent's effect `<row> <WAVE arguments>` as the row's call:
    /// the door first, by the row's name alone, then the arguments.
    fn effect_call(
        &mut self,
        caller: &agentid::Caller,
        name: &str,
        effect: &str,
    ) -> Result<llmproto::act::Call, Reply> {
        let (row, args) = effect.split_once(' ').unwrap_or((effect, ""));
        // Only a row's name in shape is named, in the audit too: a token that
        // ran into its arguments holds no row, and its words stay out.
        let shaped = !row.is_empty()
            && row.len() <= agentabi::MAX_NAME
            && row
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !shaped {
            self.host
                .audit(&format!("{name}'s step a malformed row refused"));
            return Err(Reply::err("refused: no such action"));
        }
        let admission = match self.roster.admit(caller, row) {
            Ok(admission) => admission,
            Err(denied) => {
                self.host
                    .audit(&format!("{name}'s step {row} refused: {denied}"));
                return Err(Reply::err(format!("refused: {denied}")));
            }
        };
        // The registry's own name: a renamed row's old one admits as the new.
        let action = agentabi::find(&agentabi::ROWS, admission.row())
            .ok_or_else(|| Reply::err(format!("not a call: no row {row}")))?;
        crate::effects::call_of(action, args.trim())
            .map_err(|why| Reply::err(format!("not a call: {why}")))
    }

    /// Agent `badge`'s step: `<call>` as the act model writes one, or
    /// `wait <id>` for an asked step's answer.
    pub fn agent_step(&mut self, badge: u64, text: &str) -> Reply {
        let caller = match u32::try_from(badge).map(|b| self.roster.caller(b)) {
            Ok(Ok(caller)) if !caller.is_kai() => caller,
            Ok(Ok(_)) => return Reply::err("kai's lines are typed, not stepped"),
            _ => return Reply::err("that route is no agent's"),
        };
        let name = caller.name().as_str().to_string();
        if let Some(reply) = self.maint_step(&caller, text) {
            return reply;
        }
        if let Some(reply) = self.goal_queue_step(&caller, text) {
            return reply;
        }
        if let Some(id) = text.strip_prefix("wait ") {
            return self.agent_waits(&name, id.trim());
        }
        let (goal, text) = match text.strip_prefix("goal=") {
            Some(rest) => {
                let (goal, call) = rest.split_once(' ').unwrap_or((rest, ""));
                match goal.parse::<u64>() {
                    Ok(goal) => (Some(goal), call.trim()),
                    Err(_) => return Reply::err("usage: agent-step goal=<id> <call>|end"),
                }
            }
            None => (None, text),
        };
        if let (Some(goal), "end") = (goal, text) {
            return self.goal_end(&caller, goal);
        }
        if let (Some(goal), Some(words)) = (goal, text.strip_prefix("stopped ")) {
            return self.goal_stopped(&caller, goal, words);
        }
        let call = match (text.strip_prefix(EFFECT), goal) {
            (Some(effect), None) => match self.effect_call(&caller, &name, effect) {
                Ok(call) => call,
                Err(reply) => return reply,
            },
            (Some(_), Some(_)) => return Reply::err("a goal's step is a call, not an effect"),
            (None, _) => match llmproto::act::parse(text) {
                Ok(call) => call,
                Err(why) => return Reply::err(format!("not a call: {why:?}")),
            },
        };
        let admitted = match goal {
            Some(goal) => self
                .roster
                .admit_for_goal_in(&caller, goal, &call.name, &agentabi::ROWS),
            None => self.roster.admit(&caller, &call.name),
        };
        // A goal's step acts only inside the folders the person approved.
        if let Some(goal) = goal
            && let Err(why) = self.goal_paths(goal, &call)
        {
            self.host.audit(&format!(
                "{name}'s step {} for goal {goal} refused: {why}",
                call.name
            ));
            return Reply::err(format!("refused: {why}"));
        }
        let admission = match admitted {
            Ok(admission) => admission,
            Err(denied) => {
                self.host
                    .audit(&format!("{name}'s step {} refused: {denied}", call.name));
                return Reply::err(format!("refused: {denied}"));
            }
        };
        // A question at the console waits for its answer: an agent's step
        // never takes its place. Only an admitted step learns that.
        if self.pending.is_some() || self.clarifying.is_some() {
            self.host.audit(&format!(
                "{name}'s step {} waits: a question is up",
                call.name
            ));
            return Reply::err(PERSON_ASKED);
        }
        let stamp = admission.stamp();
        let id = self.take_id();
        // What cancel offers to undo is this goal's own steps (`goalundo`).
        if let Some(goal) = goal {
            self.goal_book.stepped(goal, id);
        }
        // The words the door gives an agent's line: none, so an agent
        // borrows no consent (ADR 0013 §1), and no rule of the person's
        // covers it while it runs (`agentconsent`). `acting` stays set for
        // the whole step, so every entry it logs is the agent's.
        let line = agentid::Line::new(text, agentid::Source::agent(caller.id()));
        let words = admission.consent_words(&line);
        self.acting = Some(admission);
        self.acting_from = id;
        // `show` and `why` stay about the person's last script.
        let shown = self.shown.take();
        // A memory row's line and call may hold a memory's words: its entry
        // names the row alone, refused or not, as the person's does (M2).
        self.memory_book.scrub = crate::memrows::scrubbed(&call.name).map(|row| (id, row));
        let reply = self.agent_runs(id, words, &call, name);
        self.memory_book.scrub = None;
        // Nor is the agent's entry the person's next memory turn.
        self.memory_book.logged = None;
        self.shown = shown;
        self.acting = None;
        self.stamp_entries(id, id, stamp.name());
        match self.save_log_told_from(id, self.log.last_id().max(id)) {
            // A step that ran is not told it was saved on a guess. An ask, a
            // refusal or an error says what it did already: its words stay.
            Some(why) if reply.ok && !reply.text.starts_with("asked ") => Reply::ok(format!(
                "{}; {}",
                reply.text,
                Shell::unlanded_note(id, &why)
            )),
            _ => reply,
        }
    }

    /// The rest of an admitted step `id`, while `acting` holds its admission.
    fn agent_runs(
        &mut self,
        id: u64,
        words: &str,
        call: &llmproto::act::Call,
        name: String,
    ) -> Reply {
        let outcome = self.execute(id, words, call);
        // A "which one?" is the agent's to answer, never the person's next
        // line: the console's own clarifying was empty when the step began.
        if self.clarifying.take().is_some() {
            return Reply::err(format!("unclear #{id}: {}", outcome.reply.text));
        }
        if self.pending.as_ref().is_some_and(|p| p.id == id) {
            // The admission of the row that will run, which `call_row`
            // re-admitted if the row changed.
            let Some(admission) = self.acting.clone() else {
                return Reply::err("not asked: no admission");
            };
            if let Err(why) = self.open_agent_ask(id, &admission) {
                return Reply::err(format!("not asked: {why}"));
            }
            return match self.wait_for_card(&outcome.reply, Asker::Agent(name)) {
                Ok(_) => Reply::ok(format!("asked {id}: on the person's card")),
                Err(why) => {
                    self.close_agent_ask(id);
                    Reply::err(format!("not asked: {why}"))
                }
            };
        }
        // An agent's own memory row runs within its manifest's `memory`
        // line, never on a card (`agentmem`).
        let tier = match (crate::memrows::scrubbed(&call.name), outcome.reply.ok) {
            (Some(_), true) => "run",
            (Some(_), false) => "not run",
            (None, _) => outcome.tier.name(),
        };
        match outcome.reply.ok {
            true => Reply::ok(format!("{tier} #{id}: {}", outcome.reply.text)),
            false => Reply::err(format!("{tier} #{id}: {}", outcome.reply.text)),
        }
    }

    /// Stamps log entry `id` and every entry from `since` on with agent
    /// `name`. Every one of them is the step's (or its yes's run): the shell
    /// runs one request at a time on one thread, so no other line's entry
    /// can land between `since` being read and here. Entries between `id`
    /// and `since`, the person's lines while a card waited, stay theirs.
    pub(crate) fn stamp_entries(&mut self, id: u64, since: u64, name: &agentid::Name) {
        let stamped: alloc::vec::Vec<u64> = self
            .log
            .entries()
            .filter(|e| e.id == id || e.id >= since)
            .map(|e| e.id)
            .collect();
        for entry in stamped {
            if let Some(e) = self.log.get_mut(entry) {
                e.agent = name.clone();
            }
        }
    }

    /// Every path argument of goal `goal`'s step `call` lies inside one of
    /// the goal's approved folders.
    fn goal_paths(&self, goal: u64, call: &llmproto::act::Call) -> Result<(), String> {
        let folders = self.roster.goal_folders(goal).unwrap_or(&[]);
        let Some(row) = self.row(&call.name) else {
            return Ok(());
        };
        // A row that reaches past the folders is never a goal's, whatever a
        // ceiling holds.
        if crate::goalscope::reaches_past_folders(row) {
            return Err(format!(
                "{} reaches past the folders a goal may use",
                row.name
            ));
        }
        // Only a file row's `path`, `from` and `to` are home-folder paths: a
        // net_fetch's `path` is a URL's (H6-27).
        if !agentabi::FS_ROWS.iter().any(|r| r.name == row.name) {
            return Ok(());
        }
        for arg in row
            .args
            .iter()
            .filter(|arg| crate::goalscope::is_path(arg.name))
        {
            let Some(value) = call.arguments.get(arg.name).filter(|v| !v.is_null()) else {
                continue;
            };
            let path = value.as_str().unwrap_or("");
            if !crate::goalscope::path_inside(folders, path) {
                return Err(format!("{path} is outside the folders this goal may use"));
            }
        }
        Ok(())
    }

    /// `agent-step goal=<id> end`: goal `goal` ended, so its ceiling goes.
    /// Only `goals` ends a goal.
    fn goal_end(&mut self, caller: &agentid::Caller, goal: u64) -> Reply {
        if caller.name().as_str() != "goals" {
            return Reply::err(crate::goalrows::GOALS_ONLY);
        }
        let held = self.roster.revoke_goal(goal);
        self.goal_ended_by_goals(goal);
        self.host.audit(&format!(
            "goals ended goal {goal}; its ceiling went: {held}"
        ));
        Reply::ok(format!("ended goal {goal}"))
    }

    /// What agent `name`'s asked step `id` came to on the card, once.
    fn agent_waits(&mut self, name: &str, id: &str) -> Reply {
        let Ok(id) = id.trim_start_matches('#').parse::<u64>() else {
            return Reply::err("usage: agent-step wait <id>");
        };
        let at = self
            .agents_told
            .iter()
            .position(|t| t.id == id && t.agent == name);
        match at {
            Some(at) => {
                let told = self.agents_told.remove(at);
                match (told.ran, told.failed) {
                    (true, _) => Reply::ok(format!("ran #{id}: {}", told.line)),
                    // Allowed, then failed: the goals agent reads it as a failed
                    // step (billed, with its entry), not as the person's no.
                    (false, true) => {
                        // Billed as run and failed: not "it did not run".
                        let why = match told.line == crate::panel::FAILED {
                            true => String::from("it failed: `show` in the terminal says why"),
                            false => told.line,
                        };
                        Reply::err(format!("failed #{id}: {why}"))
                    }
                    // A card nobody answered in two minutes is no no: the goals
                    // agent keeps it apart from the person's Don't.
                    (false, false) if crate::deskask::is_lapse(&told.line) => {
                        Reply::err(format!("lapsed #{id}: {}", told.line))
                    }
                    (false, false) => Reply::err(format!("not run #{id}: {}", told.line)),
                }
            }
            // Still on the card, or waiting for its place there.
            None if self.agent_asked(name, id) => Reply::ok(format!("waiting #{id}")),
            None => Reply::err(format!("unknown step #{id}")),
        }
    }

    /// Whether agent `name` asked step `id` and it waits for an answer.
    fn agent_asked(&self, name: &str, id: u64) -> bool {
        self.agent_admissions
            .iter()
            .any(|(entry, admission)| *entry == id && admission.caller().name().as_str() == name)
    }

    /// The card's answer to agent `agent`'s step `id`, kept for its wait.
    pub(crate) fn agent_told(
        &mut self,
        agent: String,
        id: u64,
        (ran, failed): (bool, bool),
        line: String,
    ) {
        self.close_agent_ask(id);
        if self.agents_told.len() >= MAX_TOLD {
            self.agents_told.remove(0);
        }
        self.agents_told.push(Told {
            agent,
            id,
            ran,
            failed,
            line,
        });
    }

    /// The agents the shell knows, to install a packaged one into.
    pub fn roster_mut(&mut self) -> &mut agentid::Roster {
        &mut self.roster
    }
}

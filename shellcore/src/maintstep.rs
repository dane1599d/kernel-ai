//! What the `maint` agent may ask the shell (ADR 0013 section 7, row X1): to read
//! the supervisor's records of the services, the CPUs' load, and the local model's
//! state, and to post a line for the panel. It reads and proposes; it has no step
//! that changes anything.
//!
//! The load and the model's state are summaries (`ok stats busy=<permille>
//! cpus=<n>`, `ok health state=<word>`): no process, pid or service in them, so the
//! protected services stay out of what `maint` sees. Reading the load watches the
//! scheduler for [`STATS_WINDOW_MS`], during which the shell serves nothing else,
//! so it is given no more often than every [`MIN_STATS_GAP_NS`], and the model's
//! state no more often than every [`MIN_HEALTH_GAP_NS`]. Neither is read while a
//! card waits for the person. A reading not due answers `ok stats later` (or
//! `waiting`), which is no error. The shell also keeps when each line was posted, so
//! a `maint` that starts again does not say it again within [`SAME_LINE_NS`].
//!
//! The lines it posts have a queue of their own, small, so they never push out a
//! goal's. The shell gives them to `desktop` under `maint`'s name
//! ([`Shell::take_maint_posts`]).

use crate::goalqueue::one_line;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What any other agent is told.
pub const MAINT_ONLY: &str = "only the maint agent reads the services";
/// How long the scheduler is watched for one reading of the load.
const STATS_WINDOW_MS: u64 = 200;
/// The least time between two readings of the load: the shell is held for a
/// window each, so one in ten seconds is a fiftieth of its time at most.
pub const MIN_STATS_GAP_NS: u64 = 10_000_000_000;
/// The least time between two reads of the model's state (llm may be busy, and the
/// shell waits for it).
pub const MIN_HEALTH_GAP_NS: u64 = 60_000_000_000;
/// How long a line is not posted again: an hour, `maint`'s own cooldown kept
/// where a `maint` that starts again cannot lose it.
pub const SAME_LINE_NS: u64 = 3_600_000_000_000;
/// `maint` shows as working in the panel's header while it has made a step this
/// recently (it reads twice a second), and as paused after.
pub const ALIVE_NS: u64 = 10_000_000_000;
/// The most system events given in one answer.
const MAX_EVENTS: usize = 8;
/// The most of an event's text given.
const EVENT_CHARS: usize = 80;
/// The most lines remembered for it.
const MAX_SAID: usize = 32;
/// The most of `maint`'s lines waiting for the panel.
const MAX_MAINT_POSTS: usize = 4;

/// `maint`'s lines for the panel, not yet given to `desktop`.
#[derive(Default)]
pub(crate) struct MaintBook {
    posts: Vec<String>,
    /// The scheduler's clock at the last reading of the load, and of `health`.
    stats_at_ns: Option<u64>,
    health_at_ns: Option<u64>,
    /// When `maint` last made a step, and how the header last showed it.
    last_step_ns: Option<u64>,
    /// When the header was last worked out: a shell that was away longer than
    /// `maint` may be quiet for is not `maint`'s doing.
    checked_ns: Option<u64>,
    told: Option<goalcore::AgentState>,
    /// Each line posted lately, and when.
    said: Vec<(String, u64)>,
}

impl Shell {
    /// `agent-step services` and `agent-step post <line>`, for `maint`'s badge
    /// only: `None` for any other step. `services` answers `ok services` and then
    /// the supervisor's own records, `name:pid:flags:times ...`, which `maint`
    /// reads; the shell does not look inside.
    pub(crate) fn maint_step(&mut self, caller: &agentid::Caller, text: &str) -> Option<Reply> {
        let post = text.strip_prefix("post ");
        let is_maint = caller.name().as_str() == "maint";
        // `post` is `goals`' door's for everyone else (`goalqueue` refuses it).
        let events = text == "events" || text.starts_with("events ");
        let reads = events || matches!(text, "services" | "stats" | "health");
        if !reads && !(post.is_some() && is_maint) {
            return None;
        }
        if !is_maint {
            return Some(Reply::err(MAINT_ONLY));
        }
        self.maint_book.last_step_ns = Some(self.host.now_ns());
        Some(match post {
            Some(line) => self.maint_post(line),
            None if events => self.maint_events(text.strip_prefix("events").unwrap_or("").trim()),
            None if text == "stats" => self.maint_stats(),
            None if text == "health" => self.maint_health(),
            None => match self.host.service_health() {
                Err(why) => Reply::err(why),
                Ok(text) => match text.strip_prefix("ok") {
                    Some(rest) => Reply::ok(format!("services{rest}")),
                    None => Reply::err(one_line(&text)),
                },
            },
        })
    }

    /// `ok stats busy=<permille> cpus=<n>`: how busy the CPUs were over the last
    /// second, in thousandths of all of them.
    fn maint_stats(&mut self) -> Reply {
        if self.desk_ask_waiting() {
            return Reply::ok("stats waiting");
        }
        let now = match self.host.sched_stats(0) {
            Ok(header) => header.now_ns,
            Err(error) => return Reply::err(format!("the scheduler cannot be read: {error:?}")),
        };
        if self
            .maint_book
            .stats_at_ns
            .is_some_and(|last| now.saturating_sub(last) < MIN_STATS_GAP_NS)
        {
            return Reply::ok("stats later");
        }
        self.maint_book.stats_at_ns = Some(now);
        match self.host.sched_stats(STATS_WINDOW_MS) {
            Err(error) => Reply::err(format!("the scheduler cannot be read: {error:?}")),
            Ok(stats) => {
                let cpus = stats.cpus.max(1);
                let window = stats.window_ns.max(1);
                let busy =
                    (stats.busy_ns.saturating_mul(1000) / window.saturating_mul(cpus)).min(1000);
                Reply::ok(format!("stats busy={busy} cpus={cpus}"))
            }
        }
    }

    /// `ok health state=<word>`: the local model's state, as llm's `health`
    /// says it, and nothing of the words around it.
    fn maint_health(&mut self) -> Reply {
        if self.desk_ask_waiting() {
            return Reply::ok("health waiting");
        }
        let now = self.host.now_ns();
        let book = &mut self.maint_book;
        if book
            .health_at_ns
            .is_some_and(|last| now.saturating_sub(last) < MIN_HEALTH_GAP_NS)
        {
            return Reply::ok("health later");
        }
        book.health_at_ns = Some(now);
        match self.host.model_status() {
            Err(why) => Reply::err(one_line(&why)),
            // `ok status state=<word> tps10=<n>`, or `err ...` for no model.
            Ok(text) => match llmproto::health::state_of(text.strip_prefix("ok ").unwrap_or(&text))
            {
                Some(state) => Reply::ok(format!("health state={}", state.word())),
                None => Reply::err("the model's state was not in health's shape"),
            },
        }
    }

    /// `agent-step events [<after>]`: the system events (`S` records) of the action
    /// log after record `<after>`, as `ok events <upto>` and a line `<id> <owner>
    /// <text>` for each. Only `S` records: the entries are the person's requests,
    /// not `maint`'s to read. With no `<after>` it gives the newest record number
    /// and no lines, so `maint` starts from now and does not read the log's past.
    /// `<upto>` is the last record given, or the newest number when none is, so the
    /// next call goes on from there.
    fn maint_events(&mut self, after: &str) -> Reply {
        let newest = self.log.last_id();
        if after.is_empty() {
            return Reply::ok(format!("events {newest}"));
        }
        let Ok(after) = after.parse::<u64>() else {
            return Reply::err("usage: agent-step events [<after>]");
        };
        // A cursor ahead of the log (the log was cleared or read back shorter):
        // start again from its end rather than wait for it to catch up.
        if after > newest {
            return Reply::ok(format!("events {newest}"));
        }
        let found = self.log.systems_after(after, MAX_EVENTS);
        let upto = found.last().map_or(newest.max(after), |s| s.id);
        let mut told = format!("events {upto}");
        for event in found {
            let owner: String = event
                .owner
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .collect();
            let text: String = one_line(&event.text).chars().take(EVENT_CHARS).collect();
            told.push_str(&format!("\n{} {owner} {text}", event.id));
        }
        Reply::ok(told)
    }

    /// How the panel's header shows the agents, when it changed since the last
    /// call: `goals` as it says (`agent-step state`) and `maint` as working while it
    /// is making steps and paused when it stopped (nothing before its first). An
    /// empty list clears the header.
    pub fn take_agent_header(&mut self) -> Option<Vec<(&'static str, goalcore::AgentState)>> {
        let now = self.host.now_ns();
        // The shell itself was away (a long turn of its own): `maint`'s calls
        // waited for it, so they are not late. It gets the time over again.
        let away = self
            .maint_book
            .checked_ns
            .is_some_and(|before| now.saturating_sub(before) >= ALIVE_NS / 2);
        self.maint_book.checked_ns = Some(now);
        if away && self.maint_book.last_step_ns.is_some() {
            self.maint_book.last_step_ns = Some(now);
        }
        let maint =
            self.maint_book
                .last_step_ns
                .map(|at| match now.saturating_sub(at) < ALIVE_NS {
                    true => goalcore::AgentState::Working,
                    false => goalcore::AgentState::Paused,
                });
        let goals = self.goal_book.agent_state;
        if goals == self.goal_book.told && maint == self.maint_book.told {
            return None;
        }
        self.goal_book.told = goals;
        self.maint_book.told = maint;
        let mut shown = Vec::new();
        shown.extend(goals.map(|state| ("goals", state)));
        shown.extend(maint.map(|state| ("maint", state)));
        Some(shown)
    }

    /// A `desktop` that has just started knows nothing of the header: the next
    /// [`take_agent_header`](Self::take_agent_header) gives it again, though
    /// nothing changed. Also for a header the shell took but could not give.
    pub fn tell_agent_header_again(&mut self) {
        self.goal_book.told = None;
        self.maint_book.told = None;
    }

    /// One line, kept as one printable line; the oldest goes when
    /// [`MAX_MAINT_POSTS`] wait.
    fn maint_post(&mut self, line: &str) -> Reply {
        let line = one_line(line);
        if line.is_empty() {
            return Reply::err("usage: agent-step post <line>");
        }
        let now = self.host.now_ns();
        let said = &mut self.maint_book.said;
        said.retain(|(_, at)| now.saturating_sub(*at) < SAME_LINE_NS);
        if said.iter().any(|(was, _)| *was == line) {
            return Reply::ok("posted already");
        }
        if said.len() >= MAX_SAID {
            said.remove(0);
        }
        said.push((line.clone(), now));
        let posts = &mut self.maint_book.posts;
        if posts.len() >= MAX_MAINT_POSTS {
            posts.remove(0);
        }
        posts.push(line);
        Reply::ok("posted")
    }

    /// The lines `maint` posted since the last call, oldest first.
    pub fn take_maint_posts(&mut self) -> Vec<String> {
        core::mem::take(&mut self.maint_book.posts)
    }
}

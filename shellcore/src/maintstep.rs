//! What the `maint` agent may ask the shell (ADR 0013 section 7, row X1): to read
//! the supervisor's records of the services, the CPUs' load, and the local model's
//! state, and to post a line for the panel. It reads and proposes; it has no step
//! that changes anything.
//!
//! The load and the model's state are summaries (`ok stats busy=<permille>
//! cpus=<n>`, `ok health state=<word>`): no process, pid or service in them, so the
//! protected services stay out of what `maint` sees. Reading the load watches the
//! scheduler for a second, during which the shell serves nothing else, so it is
//! given no more often than every [`MIN_STATS_GAP_NS`].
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
const STATS_WINDOW_MS: u64 = 1_000;
/// The least time between two readings of the load: the shell is held for a
/// window each, so one in ten seconds is a tenth of its time at most.
pub const MIN_STATS_GAP_NS: u64 = 10_000_000_000;
/// The most of `maint`'s lines waiting for the panel.
const MAX_MAINT_POSTS: usize = 4;

/// `maint`'s lines for the panel, not yet given to `desktop`.
#[derive(Default)]
pub(crate) struct MaintBook {
    posts: Vec<String>,
    /// The scheduler's clock at the last reading of the load.
    stats_at_ns: Option<u64>,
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
        let reads = matches!(text, "services" | "stats" | "health");
        if !reads && !(post.is_some() && is_maint) {
            return None;
        }
        if !is_maint {
            return Some(Reply::err(MAINT_ONLY));
        }
        Some(match post {
            Some(line) => self.maint_post(line),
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
        let now = match self.host.sched_stats(0) {
            Ok(header) => header.now_ns,
            Err(error) => return Reply::err(format!("the scheduler cannot be read: {error:?}")),
        };
        if self
            .maint_book
            .stats_at_ns
            .is_some_and(|last| now.saturating_sub(last) < MIN_STATS_GAP_NS)
        {
            return Reply::err("the load was read a moment ago");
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
        match self.host.model_health() {
            Err(why) => Reply::err(one_line(&why)),
            Ok(text) => match llmproto::health::state_of(&text) {
                Some(state) => Reply::ok(format!("health state={}", state.word())),
                None => Reply::err("the model's state was not in health's shape"),
            },
        }
    }

    /// One line, kept as one printable line; the oldest goes when
    /// [`MAX_MAINT_POSTS`] wait.
    fn maint_post(&mut self, line: &str) -> Reply {
        let line = one_line(line);
        if line.is_empty() {
            return Reply::err("usage: agent-step post <line>");
        }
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

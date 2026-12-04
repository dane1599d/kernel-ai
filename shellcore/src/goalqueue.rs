//! The queue from the shell to `goals` (G2): routes form no cycle (ADR
//! 0001), so the shell never calls `goals`. `goals` takes each queued command
//! with `agent-step next` (`ok #<n> <command>`, or `ok none`) and answers it
//! with `agent-step report <n> <result>`. Only `goals`'s badge may take the
//! queue; the goal rows (`goalrows`) fill it.

use crate::goalrows::GOALS_ONLY;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use goalcore::report::Report;

impl Shell {
    /// `agent-step next` and `agent-step report <n> <result>`, for `goals`'s
    /// badge only: `None` for any other step.
    pub(crate) fn goal_queue_step(
        &mut self,
        caller: &agentid::Caller,
        text: &str,
    ) -> Option<Reply> {
        let report = text.strip_prefix("report ");
        let post = text.strip_prefix("post ");
        let state = text.strip_prefix("state ");
        if text != "next" && report.is_none() && post.is_none() && state.is_none() {
            return None;
        }
        if caller.name().as_str() != "goals" {
            return Some(Reply::err(GOALS_ONLY));
        }
        Some(match (report, post, state) {
            (Some(rest), ..) => self.goal_report(rest),
            (_, Some(line), _) => self.goal_post(line),
            (.., Some(word)) => self.goal_state(word.trim()),
            _ => self.goal_next(),
        })
    }

    /// `agent-step post <line>`: one line for the panel's history, a goal's check-in
    /// or "waiting for you". It is kept as one printable line (the words are the
    /// goal's, never run), and the shell gives it to `desktop`
    /// ([`Shell::take_goal_posts`]).
    fn goal_post(&mut self, line: &str) -> Reply {
        let line = one_line(line);
        if line.is_empty() {
            return Reply::err("usage: agent-step post <line>");
        }
        if speaks_as_maint(&line) {
            return Reply::err("a goal's line may not begin as maint's lines do");
        }
        self.goal_book.post(line);
        Reply::ok("posted")
    }

    /// `agent-step state working|waiting|paused|none`: how the panel shows the
    /// goals agent.
    fn goal_state(&mut self, word: &str) -> Reply {
        let state = match word {
            "none" => None,
            word => match goalcore::AgentState::from_word(word) {
                Some(state) => Some(state),
                None => return Reply::err("usage: agent-step state working|waiting|paused|none"),
            },
        };
        self.goal_book.agent_state = state;
        Reply::ok("noted")
    }

    /// The lines `goals` posted for the panel since the last call, oldest first.
    pub fn take_goal_posts(&mut self) -> Vec<String> {
        core::mem::take(&mut self.goal_book.posts)
    }

    /// The goals agent's state for the panel when it changed since the last call:
    /// `Some(state)` to tell (`None` inside: nothing to show), `None` for no change.
    pub fn take_goal_agent_state(&mut self) -> Option<Option<goalcore::AgentState>> {
        let book = &mut self.goal_book;
        (book.agent_state != book.told).then(|| {
            book.told = book.agent_state;
            book.agent_state
        })
    }

    /// A `desktop` that has just started knows nothing of the agent's state: the
    /// next [`take_goal_agent_state`](Self::take_goal_agent_state) gives it
    /// again, though it has not changed. Also for a state the shell took but
    /// could not give.
    pub fn tell_goal_agent_state_again(&mut self) {
        self.goal_book.told = None;
    }

    /// The oldest command not taken yet, now taken.
    fn goal_next(&mut self) -> Reply {
        match self.goal_book.queue.iter_mut().find(|q| !q.taken) {
            Some(queued) => {
                queued.taken = true;
                Reply::ok(format!("#{} {}", queued.n, queued.command))
            }
            None => Reply::ok("none"),
        }
    }

    /// What came of taken command `<n>`: kept for `goal_list`, and its place
    /// freed. The report is read only in the shape `goalcore::report` writes
    /// (`ok` and a status line a goal, `gone <id>`, `err <why>`), and an `err`'s
    /// words never as a state. A goal reported in a final state (done,
    /// failed, cancelled) or gone loses its ceiling; so does a goal `goals` did
    /// not report added.
    fn goal_report(&mut self, rest: &str) -> Reply {
        let (n, result) = rest.split_once(' ').unwrap_or((rest, ""));
        let Ok(n) = n.trim_start_matches('#').parse::<u64>() else {
            return Reply::err("usage: agent-step report <n> <result>");
        };
        let at = self
            .goal_book
            .queue
            .iter()
            .position(|q| q.n == n && q.taken);
        let Some(at) = at else {
            return Reply::err(format!("no taken command #{n}"));
        };
        let queued = self.goal_book.queue.remove(at);
        let report = Report::parse(result);
        match &report {
            Some(Report::Ok(statuses)) => {
                for status in statuses.iter().filter(|s| s.state.is_final()) {
                    self.goal_ended(status.goal, status.state.word());
                }
                for status in statuses.iter().filter(|s| !s.state.is_final()) {
                    self.goal_stands(status.goal, status.state);
                }
            }
            Some(Report::Gone(goal)) if *goal == queued.goal => {
                self.goal_ended(queued.goal, "forgotten");
            }
            _ => {}
        }
        let result = one_line(result);
        self.host
            .audit(&format!("goals reports #{n} ({}): {result}", queued.goal));
        // An add `goals` did not report done, in any shape, gives its
        // ceiling back: the safe way round.
        let refused_add =
            queued.command.starts_with("goal-add ") && !matches!(report, Some(Report::Ok(_)));
        // An extend goals did not give: the goal is as it was before the yes.
        if let (Some(before), false) = (&queued.before, matches!(report, Some(Report::Ok(_))))
            && let Ok(kept) = self.goal_book.goal(queued.goal)
        {
            kept.budget = before.budget;
            kept.by_ms = before.by_ms;
            kept.stop.clone_from(&before.stop);
        }
        if refused_add {
            self.roster.revoke_goal(queued.goal);
        }
        if let Ok(kept) = self.goal_book.goal(queued.goal) {
            if refused_add {
                kept.state = "not started";
            }
            kept.last = result;
        }
        Reply::ok(format!("reported #{n}"))
    }

    /// Goal `goal` was ended by `goals` itself (`agent-step goal=<id> end`).
    pub(crate) fn goal_ended_by_goals(&mut self, goal: u64) {
        if let Ok(kept) = self.goal_book.goal(goal)
            && matches!(kept.state, "running" | "paused")
        {
            kept.state = "ended";
        }
    }

    /// Goal `goal` stands at `state`, as `goals` reported it: one going again
    /// was given what it lacked, and one still stopped (an extend that gave
    /// something else) is again for its resume (`goalresume`).
    fn goal_stands(&mut self, goal: u64, state: goalcore::State) {
        let Ok(kept) = self.goal_book.goal(goal) else {
            return;
        };
        match state {
            goalcore::State::Paused(stop) if goalcore::queue::STOPS.contains(&stop) => {
                // In `STOPS`' order, as `goals`' own word gives them.
                let held = core::mem::take(&mut kept.stop);
                kept.stop = goalcore::queue::STOPS
                    .into_iter()
                    .filter(|s| *s == stop || held.contains(s))
                    .collect();
            }
            _ => kept.stop.clear(),
        }
    }

    /// Goal `goal` takes no more steps (`word` says why): its ceiling goes.
    fn goal_ended(&mut self, goal: u64, word: &'static str) {
        self.roster.revoke_goal(goal);
        if let Ok(kept) = self.goal_book.goal(goal) {
            kept.state = word;
        }
    }
}

/// What goals reported, as one printable line for `goal_list` and the audit:
/// every character but printable ASCII (a newline, a control) a space, runs of spaces one, at
/// most `goalcore::MAX_TEXT` characters.
/// Whether `line` begins "maint:", as the panel shows `maint`'s lines (it names
/// the agent that way): a goal's words must not pass for them.
fn speaks_as_maint(line: &str) -> bool {
    let name = line.trim_start().split(':').next().unwrap_or("");
    line.contains(':') && name.trim_end().eq_ignore_ascii_case("maint")
}

pub(crate) fn one_line(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if (' '..='~').contains(&c) { c } else { ' ' };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        if out.chars().count() >= goalcore::MAX_TEXT {
            break;
        }
        out.push(c);
    }
    String::from(out.trim_end())
}

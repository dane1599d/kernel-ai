//! The person's quotas on the built-in agents (row F5 of
//! `docs/plans/agents-os.md`; ADR 0013 section 2): the shell's
//! `agent_quota_set` and `agent_list` reach llm as
//!
//! - `quota-set <agent> <tokens|none>`: the agent's tokens a day from now
//!   (`none` lifts it), `ok <before>` with what it was, so the shell can tell
//!   a raise from a lowering and put it back on undo;
//! - `quota-list`: `ok` and one line an agent, `<agent> <class> <used today>
//!   <tokens a day|none> <working|waiting|idle>`.
//!
//! **Only `kai`'s badge sends them** ([`ONLY_KAI`]): the shell, which is the
//! person. They are not `agent-*` words, which every agent's badge may send,
//! so no agent lifts its own quota or another's, and badge 0's services
//! (`updated`, the Monitor) set none either. A lowering below what the agent
//! used today refuses its next request at once with `Over quota: …`.

use super::{BUILTIN, Jobs, KAI};
use crate::{AgentId, Class, Now};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaiagent::Budgets;

/// What any badge but `kai`'s is told.
pub const ONLY_KAI: &str = "err only the person sets or lists agents' quotas";

/// A quota command, read from a request's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quota<'a> {
    /// The agent's tokens a day; `None` lifts the quota.
    Set {
        agent: &'a str,
        tokens: Option<u32>,
    },
    List,
}

/// The quota command `text` is, `Ok(None)` when it is none, or why it is one
/// out of shape.
pub fn parse_quota(text: &str) -> Result<Option<Quota<'_>>, String> {
    let (command, rest) = text.split_once(' ').unwrap_or((text, ""));
    match command {
        "quota-list" if rest.is_empty() => Ok(Some(Quota::List)),
        "quota-list" => Err(String::from("quota-list takes nothing")),
        "quota-set" => {
            let (agent, tokens) = rest
                .split_once(' ')
                .ok_or_else(|| String::from("quota-set takes an agent and its tokens a day"))?;
            let tokens = match tokens {
                "none" => None,
                n if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => Some(
                    n.parse::<u32>()
                        .map_err(|_| format!("{n} tokens is too many"))?,
                ),
                n => {
                    return Err(format!(
                        "quota-set takes a number of tokens or none, not {n:?}"
                    ));
                }
            };
            Ok(Some(Quota::Set { agent, tokens }))
        }
        _ => Ok(None),
    }
}

/// `class` as `quota-list` names it.
fn class_word(class: Class) -> &'static str {
    match class {
        Class::Foreground => "foreground",
        Class::Interactive => "interactive",
        Class::Background => "background",
        Class::Index => "index",
    }
}

impl Jobs {
    /// Answers quota command `quota` from the route with `badge` at `now`:
    /// a new day starts the counts again before they are listed.
    pub fn quota(&mut self, badge: u64, quota: Quota<'_>, now: Now) -> String {
        if badge != KAI {
            return String::from(ONLY_KAI);
        }
        self.sched.roll_day(now.day);
        match quota {
            Quota::List => {
                let lines: Vec<String> = BUILTIN
                    .iter()
                    .map(|&(b, name, _)| self.quota_line(b, name))
                    .collect();
                format!("ok\n{}", lines.join("\n"))
            }
            Quota::Set { agent, tokens } => {
                let Some(&(b, ..)) = BUILTIN.iter().find(|(_, name, _)| *name == agent) else {
                    return format!("err {agent} is not an agent llm knows");
                };
                let Some(mut set) = self.sched.agent(AgentId(b as u32)).copied() else {
                    return format!("err {agent} is not an agent llm knows");
                };
                let before = set.budgets.map(|budgets| budgets.tokens_per_day);
                // A built-in agent has no other budget: only its tokens a day
                // are held to, as a packaged agent's are.
                set.budgets = tokens.map(|tokens_per_day| Budgets {
                    tokens_per_day,
                    ..set.budgets.unwrap_or(Budgets {
                        tokens_per_day,
                        kv_positions: u32::MAX,
                        pool_mib: u32::MAX,
                    })
                });
                self.sched.set_agent(set);
                format!("ok {}", tokens_word(before))
            }
        }
    }

    /// `quota-list`'s line for built-in agent `name` on `badge`.
    fn quota_line(&self, badge: u64, name: &str) -> String {
        let id = AgentId(badge as u32);
        let agent = self.sched.agent(id);
        let class = agent.map_or("unknown", |a| class_word(a.class));
        let quota = tokens_word(agent.and_then(|a| a.budgets).map(|b| b.tokens_per_day));
        let used = self.sched.used_today(id).unwrap_or(0);
        let state = if self.running.is_some_and(|(_, owner, _)| owner == badge) {
            "working"
        } else if self
            .jobs
            .values()
            .any(|job| job.badge == badge && job.queued.is_some())
        {
            "waiting"
        } else {
            "idle"
        };
        format!("{name} {class} {used} {quota} {state}")
    }
}

/// A quota as llm says it: the tokens, or `none`.
fn tokens_word(tokens: Option<u32>) -> String {
    tokens.map_or_else(|| String::from("none"), |t| format!("{t}"))
}

#[cfg(test)]
mod tests {
    /// A new day lists no use.
    #[test]
    fn a_new_day_lists_no_use() {
        let mut jobs = jobs();
        jobs.charge(0, 0, NOW);
        let goals = crate::AgentId(2);
        jobs.scheduler().charge_whole(goals, 40, NOW);
        let today = jobs.quota(KAI, Quota::List, NOW);
        assert!(today.contains("goals background 40 none"), "{today}");
        let tomorrow = Now { ms: 0, day: 2 };
        let listed = jobs.quota(KAI, Quota::List, tomorrow);
        assert!(listed.contains("goals background 0 none"), "{listed}");
    }

    use super::*;
    use crate::jobs::{Caller, Command, Kind};
    use crate::{Config, Now};

    fn jobs() -> Jobs {
        Jobs::new(Config::default(), 0)
    }

    const GOALS: Caller = Caller { pid: 7, badge: 2 };
    const NOW: Now = Now { ms: 0, day: 1 };

    fn start(jobs: &mut Jobs) -> String {
        let ask = Command::Start {
            kind: Kind::Ask,
            request: "hi",
            max: None,
        };
        jobs.handle(GOALS, ask, 4, 16, NOW)
    }

    #[test]
    fn only_kai_sets_or_lists_a_quota() {
        let mut jobs = jobs();
        let set = parse_quota("quota-set goals 0").unwrap().unwrap();
        for badge in [0, 2, 3, 4, 99] {
            assert_eq!(jobs.quota(badge, set, NOW), ONLY_KAI, "{badge}");
            assert_eq!(jobs.quota(badge, Quota::List, NOW), ONLY_KAI, "{badge}");
        }
        assert!(start(&mut jobs).starts_with("ok "));
    }

    #[test]
    fn a_quota_of_none_left_refuses_the_agent_by_name_and_none_lifts_it() {
        let mut jobs = jobs();
        let zero = parse_quota("quota-set goals 0").unwrap().unwrap();
        assert_eq!(jobs.quota(KAI, zero, NOW), "ok none");
        assert_eq!(
            start(&mut jobs),
            "err Over quota: goals used 0 tokens today"
        );
        let lift = parse_quota("quota-set goals none").unwrap().unwrap();
        assert_eq!(jobs.quota(KAI, lift, NOW), "ok 0");
        assert!(start(&mut jobs).starts_with("ok "));
        let list = jobs.quota(KAI, Quota::List, NOW);
        assert_eq!(
            list,
            "ok\ngoals background 0 none waiting\nindex index 0 none idle\nmaint background 0 none idle"
        );
    }

    #[test]
    fn quota_commands_out_of_shape_are_refused() {
        assert_eq!(parse_quota("hi"), Ok(None));
        assert_eq!(parse_quota("agent-start ask hi"), Ok(None));
        for bad in [
            "quota-set",
            "quota-set goals",
            "quota-set goals -1",
            "quota-set goals lots",
            "quota-set goals 99999999999",
            "quota-list now",
        ] {
            assert!(parse_quota(bad).is_err(), "{bad}");
        }
        // An agent's badge never reaches them: llm refuses it at the gate.
        for badge in [2, 3, 4] {
            for text in ["quota-list", "quota-set goals none"] {
                assert!(!crate::jobs::may_serve(badge, text), "{badge} {text}");
            }
        }
        // Answered beside an agent's running job, which goes on.
        for text in ["quota-list", "quota-set goals 5"] {
            assert_eq!(
                crate::jobs::while_job(KAI, text, 9, 2),
                crate::jobs::WhileJob::Answer
            );
        }
        let mut jobs = jobs();
        let kai = parse_quota("quota-set kai 5").unwrap().unwrap();
        assert_eq!(
            jobs.quota(KAI, kai, NOW),
            "err kai is not an agent llm knows"
        );
    }
}

//! Packaged agents in llm (row P3): only the shell adds one, never on a
//! built-in's badge, with a manifest read as at install; then its jobs are
//! held to that manifest's budgets and refused in its name.

use super::*;
use crate::Config;
use std::string::ToString;

const NOW: Now = Now { ms: 0, day: 1 };
const AGENT: u64 = 5;

fn manifest(id: &str, tokens: u32, kv: u32) -> String {
    format!(
        "kai-app 1\nid {id}\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day={tokens} kv={kv} pool=64m\nactions fs_list\nmemory none\nnet none\n"
    )
}

fn by(badge: u64) -> Caller {
    Caller {
        pid: 1_000 + badge,
        badge,
    }
}

fn add(jobs: &mut Jobs, from: u64, badge: u64, text: &str) -> String {
    let text = format!("agent-add {badge}\n{text}");
    let command = parse(&text).unwrap().unwrap();
    jobs.handle(by(from), command, 0, 0, NOW)
}

fn start(jobs: &mut Jobs, badge: u64, prompt: u32, max_new: u32) -> String {
    let command = parse("agent-start ask hello").unwrap().unwrap();
    jobs.handle(by(badge), command, prompt, max_new, NOW)
}

#[test]
fn agent_add_parses_a_badge_and_the_manifest_after_it() {
    let text = manifest("helper", 100, 64);
    let line = format!("agent-add 5\n{text}");
    assert_eq!(
        parse(&line),
        Ok(Some(Command::Add {
            badge: 5,
            manifest: &text
        }))
    );
    for bad in [
        "agent-add",
        "agent-add x\nkai-app 1\n",
        "agent-add -5\n",
        "agent-add 5 \n",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn only_the_shell_adds_an_agent() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let text = manifest("helper", 100_000, 512);
    for from in [NO_AGENT, 2, 3, 4, AGENT, 9] {
        assert_eq!(
            add(&mut jobs, from, AGENT, &text),
            "err only the shell adds agents",
            "from {from}"
        );
    }
    // Still unknown: an agent cannot add itself to get served.
    assert_eq!(
        start(&mut jobs, AGENT, 10, 10),
        "err this agent is not an agent llm knows"
    );
    assert_eq!(add(&mut jobs, KAI, AGENT, &text), "ok");
    assert!(start(&mut jobs, AGENT, 10, 10).starts_with("ok "));
}

#[test]
fn no_builtins_badge_and_no_bad_manifest_is_added() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let text = manifest("helper", 100_000, 512);
    for badge in [0, 1, 2, 3, 4, u64::from(u32::MAX) + 1] {
        assert_eq!(
            add(&mut jobs, KAI, badge, &text),
            format!("err badge {badge} is not a packaged agent's")
        );
    }
    // A built-in keeps llm's own class and budgets: goals has no day's budget.
    let goals = Caller { pid: 2, badge: 2 };
    let command = parse("agent-start ask hello").unwrap().unwrap();
    assert!(jobs.handle(goals, command, 10, 10, NOW).starts_with("ok "));
    for (bad, why) in [
        (manifest("goals", 100, 64), "err the manifest: "),
        (manifest("helper", 0, 64), "err the manifest: "),
        (
            text.replace("net none\n", "net none\nuse fs\n"),
            "err the manifest: ",
        ),
        (String::new(), "err the manifest: "),
    ] {
        let reply = add(&mut jobs, KAI, AGENT, &bad);
        assert!(reply.starts_with(why), "{bad:?}: {reply}");
    }
    assert_eq!(
        start(&mut jobs, AGENT, 10, 10),
        "err this agent is not an agent llm knows"
    );
}

#[test]
fn an_added_agents_jobs_keep_to_its_budgets_in_its_name() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 64)),
        "ok"
    );
    // Past its KV positions, refused before prefill.
    let reply = start(&mut jobs, AGENT, 60, 20);
    assert!(
        reply.starts_with("err the request from helper needs 80 positions; it may hold 64"),
        "{reply}"
    );
    // Past its day.
    let reply = start(&mut jobs, AGENT, 40, 20);
    let ticket: u64 = reply.strip_prefix("ok ").unwrap().parse().unwrap();
    let (next, _) = jobs.next_job(NOW).unwrap();
    assert_eq!(next, ticket);
    jobs.ran(ticket, 100, NOW, Some("done".to_string()));
    let reply = start(&mut jobs, AGENT, 10, 10);
    assert!(
        reply.starts_with("err Over quota: helper used 100 tokens today"),
        "{reply}"
    );
}

#[test]
fn one_agent_one_badge_one_name_and_again_is_an_upgrade() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 64)),
        "ok"
    );
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("other", 100, 64)),
        "err badge 5 is helper's"
    );
    // The same agent again: its budgets are the new manifest's.
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 512)),
        "ok"
    );
    assert!(start(&mut jobs, AGENT, 60, 20).starts_with("ok "));
    for n in 0..packaged::MAX_PACKAGED as u64 - 1 {
        let reply = add(
            &mut jobs,
            KAI,
            10 + n,
            &manifest(&format!("agent{n}"), 100, 64),
        );
        assert_eq!(reply, "ok");
    }
    assert_eq!(
        add(&mut jobs, KAI, 100, &manifest("onemore", 100, 64)),
        "err 32 agents are added already"
    );
}

#[test]
fn a_name_on_a_newer_badge_retires_the_old_one() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(add(&mut jobs, KAI, 6, &manifest("helper", 100, 64)), "ok");
    let old = start(&mut jobs, 6, 10, 10);
    assert!(old.starts_with("ok "), "{old}");
    // An older badge never takes a name back.
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 64)),
        "err helper is badge 6's"
    );
    // Installed again after the roster retired it: a newer badge.
    assert_eq!(add(&mut jobs, KAI, 9, &manifest("helper", 100, 64)), "ok");
    assert_eq!(
        start(&mut jobs, 6, 10, 10),
        "err this agent is not an agent llm knows"
    );
    let ticket: u64 = old.strip_prefix("ok ").unwrap().parse().unwrap();
    let take = Command::Take(ticket);
    assert_eq!(jobs.handle(by(6), take, 0, 0, NOW), "ended unknown ticket");
    assert!(
        jobs.next_job(NOW).is_none(),
        "the retired badge's job is gone"
    );
    assert!(start(&mut jobs, 9, 10, 10).starts_with("ok "));
}

#[test]
fn a_reinstall_at_the_cap_takes_the_old_badges_place() {
    let mut jobs = Jobs::new(Config::default(), 7);
    for n in 0..packaged::MAX_PACKAGED as u64 {
        let reply = add(
            &mut jobs,
            KAI,
            AGENT + n,
            &manifest(&format!("agent{n}"), 100, 64),
        );
        assert_eq!(reply, "ok", "{n}");
    }
    let next = AGENT + packaged::MAX_PACKAGED as u64;
    // agent0 removed and installed again: a newer badge, the same place.
    assert_eq!(
        add(&mut jobs, KAI, next, &manifest("agent0", 100, 64)),
        "ok"
    );
    assert_eq!(
        start(&mut jobs, AGENT, 10, 10),
        "err this agent is not an agent llm knows"
    );
    assert!(start(&mut jobs, next, 10, 10).starts_with("ok "));
    // Still full for a new name.
    assert_eq!(
        add(&mut jobs, KAI, next + 1, &manifest("newcomer", 100, 64)),
        "err 32 agents are added already"
    );
}

#[test]
fn a_retired_badge_is_never_added_again() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(add(&mut jobs, KAI, 6, &manifest("helper", 100, 64)), "ok");
    assert_eq!(add(&mut jobs, KAI, 9, &manifest("helper", 100, 64)), "ok");
    // Badge 6 is gone; no name brings it back, nor one below the highest.
    assert_eq!(
        add(&mut jobs, KAI, 6, &manifest("other", 100, 64)),
        "err badge 6 was retired"
    );
    assert_eq!(
        add(&mut jobs, KAI, 7, &manifest("other", 100, 64)),
        "err badge 7 was retired"
    );
    assert_eq!(add(&mut jobs, KAI, 10, &manifest("other", 100, 64)), "ok");
}

#[test]
fn an_interactive_agent_runs_in_the_background_until_watching_is_told() {
    let mut jobs = Jobs::new(Config::default(), 7);
    let text = manifest("helper", 100, 64).replace("class background", "class interactive");
    assert_eq!(add(&mut jobs, KAI, AGENT, &text), "ok");
    assert_eq!(
        jobs.scheduler().class_of(AgentId(AGENT as u32)),
        Some(Class::Background)
    );
}

#[test]
fn the_cap_is_the_rosters() {
    assert_eq!(packaged::MAX_PACKAGED, agentid::MAX_PACKAGED);
}

#[test]
fn a_retired_badges_kept_state_is_let_go() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(add(&mut jobs, KAI, 6, &manifest("helper", 100, 512)), "ok");
    let reply = start(&mut jobs, 6, 10, 10);
    let ticket: u64 = reply.strip_prefix("ok ").unwrap().parse().unwrap();
    jobs.kept(ticket, crate::Place::Ram, 1 << 20, 0);
    assert_eq!(jobs.kept_at(ticket), Some(crate::Place::Ram));
    assert_eq!(add(&mut jobs, KAI, 9, &manifest("helper", 100, 512)), "ok");
    assert_eq!(jobs.let_go(0), [(ticket, crate::Place::Ram)]);
    assert_eq!(jobs.ram_bytes(None), 0);
}

/// Row P3, 2b-2: a route with no badge starts no agent job, so comphost's
/// agent mode on an unbadged line gets nothing from llm.
#[test]
fn no_badge_starts_no_agent_job() {
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(
        start(&mut jobs, NO_AGENT, 10, 10),
        "err the person's requests and services' are not agent jobs"
    );
    assert!(jobs.next_job(NOW).is_none());
}

fn retire(jobs: &mut Jobs, from: u64, badge: u64) -> String {
    let text = format!("agent-retire {badge}");
    let command = parse(&text).unwrap().unwrap();
    jobs.handle(by(from), command, 0, 0, NOW)
}

/// `agent-retire` (P4c-1): only the shell's, never a built-in's; the badge's
/// jobs, name and place go, and it is never served or added again.
#[test]
fn the_shell_retires_a_packaged_badge_for_good() {
    assert_eq!(parse("agent-retire 5"), Ok(Some(Command::Retire(5))));
    for bad in ["agent-retire", "agent-retire x", "agent-retire 5 "] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    let mut jobs = Jobs::new(Config::default(), 7);
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 64)),
        "ok"
    );
    assert!(start(&mut jobs, AGENT, 10, 10).starts_with("ok "));
    for from in [NO_AGENT, 2, AGENT, 9] {
        assert_eq!(
            retire(&mut jobs, from, AGENT),
            "err only the shell retires agents"
        );
    }
    for builtin in [0, KAI, 2, 3, 4] {
        assert!(retire(&mut jobs, KAI, builtin).starts_with("err badge"));
    }
    assert_eq!(retire(&mut jobs, KAI, AGENT), "ok");
    assert!(jobs.next_job(NOW).is_none(), "its job is gone");
    assert_eq!(
        start(&mut jobs, AGENT, 10, 10),
        "err this agent is not an agent llm knows"
    );
    assert_eq!(
        add(&mut jobs, KAI, AGENT, &manifest("helper", 100, 64)),
        "err badge 5 was retired"
    );
    assert_eq!(add(&mut jobs, KAI, 9, &manifest("helper", 100, 64)), "ok");
    // One llm never held, as a fresh llm hears at start: ok, and it changes
    // nothing, so a lower badge the shell adds back after it is still taken.
    let mut fresh = Jobs::new(Config::default(), 7);
    assert_eq!(retire(&mut fresh, KAI, 8), "ok");
    assert_eq!(add(&mut fresh, KAI, 6, &manifest("other", 100, 64)), "ok");
}

//! The shell's roster as llm's source of truth (row P3), under random
//! sequences: the shell installs, upgrades and retires packaged agents on a
//! real `agentid::Roster` and tells llm each install and upgrade with
//! `agent-add`, as it will on the shell's own route; other routes try the same.
//!
//! After every step llm serves every live packaged agent the roster holds, on
//! the badge the roster minted, and no other badge but a retired one whose
//! name has not come back (until P4 tells llm of a retire): never a built-in's
//! badge, never a retired one whose name came back on a newer badge, never one
//! the shell did not add, and never one another route claimed.
//!
//! The generator is splitmix64 on a seed, so a failure names the seed.

use agentid::{AgentId, Roster};
use agentsched::Config;
use agentsched::Now;
use agentsched::jobs::{Caller, Command, Jobs, KAI, NO_AGENT, parse};
use kaiagent::Manifest;
use std::collections::{BTreeMap, BTreeSet};

const SEEDS: u64 = 200;
const STEPS: usize = 120;
const NAMES: [&str; 6] = [
    "helper",
    "notes-agent",
    "mail-agent",
    "tidy",
    "photos-ag",
    "watch",
];
const NOW: Now = Now { ms: 0, day: 1 };
const UNKNOWN: &str = "err this agent is not an agent llm knows";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn manifest(id: &str, kv: u32) -> Manifest {
    let text = format!(
        "kai-app 1\nid {id}\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=100000 kv={kv} pool=64m\nactions fs_list\nmemory none\nnet none\n"
    );
    Manifest::parse(&text).unwrap()
}

fn add(jobs: &mut Jobs, from: u64, badge: u64, manifest: &Manifest) -> String {
    let text = format!("agent-add {badge}\n{}", manifest.format());
    let command = parse(&text).unwrap().unwrap();
    jobs.handle(
        Caller {
            pid: 100 + from,
            badge: from,
        },
        command,
        0,
        0,
        NOW,
    )
}

/// What llm answers a one-token job from `badge`, then stops it, so jobs
/// never pile up on the badge.
fn served(jobs: &mut Jobs, badge: u64) -> bool {
    let caller = Caller {
        pid: 100 + badge,
        badge,
    };
    let start = parse("agent-start ask hello").unwrap().unwrap();
    let reply = jobs.handle(caller, start, 1, 1, NOW);
    match reply.strip_prefix("ok ") {
        Some(ticket) => {
            let stop = Command::Stop(ticket.parse().unwrap());
            assert_eq!(jobs.handle(caller, stop, 0, 0, NOW), "ok");
            true
        }
        None => {
            assert_eq!(reply, UNKNOWN, "badge {badge}");
            false
        }
    }
}

fn run(seed: u64) {
    let mut rng = Rng(seed);
    let mut roster = Roster::new();
    let mut jobs = Jobs::new(Config::default(), seed);
    // Every badge the roster ever minted, and the name it was minted for.
    let mut minted: BTreeMap<u64, String> = BTreeMap::new();
    for _ in 0..STEPS {
        let live: Vec<AgentId> = roster
            .iter()
            .filter(|a| a.manifest().is_some())
            .map(|a| a.id())
            .collect();
        match rng.below(5) {
            0 | 1 => {
                let name = NAMES[rng.below(NAMES.len())];
                if let Ok(id) = roster.install(manifest(name, 512)) {
                    let badge = u64::from(id.badge());
                    assert!(badge >= 5, "seed {seed}: badge {badge}");
                    let again = minted.insert(badge, name.to_string());
                    assert!(again.is_none(), "seed {seed}: badge {badge} again");
                    let reply = add(
                        &mut jobs,
                        KAI,
                        badge,
                        roster.get(id).unwrap().manifest().unwrap(),
                    );
                    assert_eq!(reply, "ok", "seed {seed}: {name} on {badge}");
                }
            }
            2 if !live.is_empty() => {
                let id = live[rng.below(live.len())];
                let name = roster.get(id).unwrap().name().as_str().to_string();
                let upgraded = manifest(&name, 256 + rng.below(1024) as u32);
                roster.upgrade(id, upgraded.clone()).unwrap();
                let badge = u64::from(id.badge());
                assert_eq!(add(&mut jobs, KAI, badge, &upgraded), "ok", "seed {seed}");
            }
            3 if !live.is_empty() => {
                roster.retire(live[rng.below(live.len())]).unwrap();
            }
            _ => {
                // Another route claims a badge: a built-in's, badge 0's, or an
                // agent's own, for itself or another.
                let from = [NO_AGENT, 2, 3, 4, 5 + rng.below(40) as u64][rng.below(5)];
                let badge = 1 + rng.below(50) as u64;
                let name = NAMES[rng.below(NAMES.len())];
                let reply = add(&mut jobs, from, badge, &manifest(name, 512));
                assert_eq!(reply, "err only the shell adds agents", "seed {seed}");
            }
        }
        // llm serves every badge the roster holds live, and a badge only if
        // the shell added it and no newer badge has its name.
        let live: BTreeSet<u64> = roster
            .iter()
            .filter(|a| a.manifest().is_some())
            .map(|a| u64::from(a.id().badge()))
            .collect();
        for badge in 5..60 {
            let name = minted.get(&badge);
            let newest_of_name = name.is_some()
                && !minted
                    .range(badge + 1..)
                    .any(|(_, later)| Some(later) == name);
            let serves = served(&mut jobs, badge);
            if live.contains(&badge) {
                assert!(serves, "seed {seed}: live badge {badge} not served");
            }
            if name.is_none() {
                assert!(!serves, "seed {seed}: badge {badge} never minted, served");
            }
            if serves {
                assert!(
                    newest_of_name,
                    "seed {seed}: badge {badge} served past a newer one"
                );
            }
        }
    }
}

#[test]
fn llm_serves_the_rosters_live_agents_and_no_badge_it_was_not_given() {
    for seed in 0..SEEDS {
        let outcome = std::panic::catch_unwind(|| run(seed));
        if let Err(cause) = outcome {
            eprintln!("seed {seed} failed");
            std::panic::resume_unwind(cause);
        }
    }
}

#[test]
fn no_builtins_badge_is_added_whoever_sends_it() {
    let mut jobs = Jobs::new(Config::default(), 1);
    for badge in [0, 1, 2, 3, 4] {
        for from in [NO_AGENT, KAI, 2, 5] {
            let reply = add(&mut jobs, from, badge, &manifest("helper", 512));
            assert!(reply.starts_with("err "), "{badge} from {from}: {reply}");
        }
    }
}

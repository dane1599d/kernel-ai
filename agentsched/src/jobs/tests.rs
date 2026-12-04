//! Agents' jobs: the protocol, who may start and take what, and the scheduler's
//! refusals in the ADR's words.

use super::*;
use crate::{Budgets, Config};
use std::string::ToString;
use std::vec::Vec;

const GOALS: u64 = 2;
const INDEX: u64 = 3;
const NOW: Now = Now { ms: 0, day: 1 };

/// A caller on the route with `badge`, from a process whose pid is not it.
fn by(badge: u64) -> Caller {
    Caller {
        pid: 1_000 + badge,
        badge,
    }
}

fn jobs() -> Jobs {
    Jobs::new(Config::default(), 7)
}

fn start(jobs: &mut Jobs, badge: u64, text: &str) -> String {
    let command = parse(text).unwrap().unwrap();
    jobs.handle(by(badge), command, 40, 20, NOW)
}

fn ticket(reply: &str) -> u64 {
    reply.strip_prefix("ok ").unwrap().parse().unwrap()
}

#[test]
fn the_commands_parse_and_anything_else_is_no_agent_command() {
    assert_eq!(
        parse("agent-start act tidy the notes folder"),
        Ok(Some(Command::Start {
            kind: Kind::Act,
            request: "tidy the notes folder",
            max: None,
        }))
    );
    assert_eq!(parse("agent-take 12"), Ok(Some(Command::Take(12))));
    assert_eq!(parse("agent-stop 9"), Ok(Some(Command::Stop(9))));
    for other in [
        "act switch to round robin",
        "warm",
        "",
        "agent-started x",
        "agent",
    ] {
        assert_eq!(parse(other), Ok(None), "{other:?}");
    }
    for bad in [
        "agent-start",
        "agent-start act",
        "agent-start act   ",
        "agent-start tune go",
        "agent-start ACT go",
        "agent-take",
        "agent-take +1",
        "agent-take 1x",
        "agent-take -1",
        "agent-take 18446744073709551616",
        "agent-stop  1",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn act_and_script_are_grammar_shaped_and_ask_is_free() {
    assert_eq!(Kind::Act.shape(), Shape::Grammar);
    assert_eq!(Kind::Script.shape(), Shape::Grammar);
    assert_eq!(Kind::Ask.shape(), Shape::Free);
}

#[test]
fn the_person_and_services_start_no_job() {
    let mut jobs = jobs();
    for badge in [NO_AGENT, KAI] {
        let reply = start(&mut jobs, badge, "agent-start ask hello");
        assert!(reply.starts_with("err "), "{badge}: {reply}");
    }
    assert_eq!(jobs.scheduler().pending(), 0);
}

#[test]
fn a_job_waits_then_its_answer_is_taken_once() {
    let mut jobs = jobs();
    let t = ticket(&start(
        &mut jobs,
        GOALS,
        "agent-start script count the files",
    ));
    assert_eq!(
        jobs.handle(by(GOALS), Command::Take(t), 0, 0, NOW),
        "pending"
    );
    let request = jobs.job(t).unwrap().queued.unwrap();
    assert_eq!(jobs.ticket_of(request), Some(t));
    jobs.finish(request, "ok the answer".to_string());
    assert_eq!(jobs.scheduler().pending(), 0);
    assert_eq!(
        jobs.handle(by(GOALS), Command::Take(t), 0, 0, NOW),
        "ok the answer"
    );
    assert_eq!(
        jobs.handle(by(GOALS), Command::Take(t), 0, 0, NOW),
        "ended unknown ticket"
    );
}

#[test]
fn a_ticket_is_only_its_own_agents() {
    let mut jobs = jobs();
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask what is due"));
    // Another agent's take reads as a ticket that never was, and its stop does nothing.
    assert_eq!(
        jobs.handle(by(INDEX), Command::Take(t), 0, 0, NOW),
        jobs.handle(by(INDEX), Command::Take(t + 1000), 0, 0, NOW)
    );
    assert_eq!(jobs.handle(by(INDEX), Command::Stop(t), 0, 0, NOW), "ok");
    assert!(jobs.job(t).is_some());
    assert_eq!(jobs.scheduler().pending(), 1);
    // Its own stop drops it from the scheduler too.
    assert_eq!(jobs.handle(by(GOALS), Command::Stop(t), 0, 0, NOW), "ok");
    assert!(jobs.job(t).is_none());
    assert_eq!(jobs.scheduler().pending(), 0);
}

#[test]
fn tickets_of_another_run_of_llm_are_unknown() {
    let mut first = Jobs::new(Config::default(), 1);
    let mut second = Jobs::new(Config::default(), 2);
    let a = ticket(&start(&mut first, GOALS, "agent-start ask a"));
    let b = ticket(&start(&mut second, GOALS, "agent-start ask b"));
    assert_ne!(a, b);
    assert_eq!(
        second.handle(by(GOALS), Command::Take(a), 0, 0, NOW),
        "ended unknown ticket"
    );
}

#[test]
fn the_schedulers_refusals_are_in_the_adrs_words() {
    let mut known = jobs();
    // An agent llm does not know.
    let reply = start(&mut known, 99, "agent-start ask hello");
    assert_eq!(reply, "err this agent is not an agent llm knows");
    // Too long for the window.
    let command = parse("agent-start ask a long one").unwrap().unwrap();
    let reply = known.handle(by(GOALS), command, 3_000, 2_000, NOW);
    assert!(
        reply.starts_with("err the request from goals needs 5000 positions"),
        "{reply}"
    );
    // A packaged agent over its day.
    assert_eq!(
        refusal_words(
            Refusal::OverQuota {
                used: 100_000,
                budget: 100_000
            },
            "notes-agent"
        ),
        "Over quota: notes-agent used 100000 tokens today"
    );
    let mut over = jobs();
    let budgets = Budgets {
        tokens_per_day: 30,
        kv_positions: 2_048,
        pool_mib: 64,
    };
    over.scheduler().set_agent(Agent {
        id: AgentId(GOALS as u32),
        class: Class::Background,
        weight: 1,
        budgets: Some(budgets),
    });
    let t = ticket(&start(&mut over, GOALS, "agent-start ask first"));
    // Its prompt takes the day's 30 tokens.
    while over.job(t).unwrap().queued.is_some() {
        match over.scheduler().next(NOW) {
            crate::Decision::End { request, .. } => over.ended(request, "over quota"),
            crate::Decision::Idle => break,
            _ => {}
        }
    }
    assert_eq!(
        over.handle(by(GOALS), Command::Take(t), 0, 0, NOW),
        "ended over quota"
    );
    let reply = start(&mut over, GOALS, "agent-start ask second");
    assert_eq!(reply, "err Over quota: goals used 30 tokens today");
}

#[test]
fn an_agent_keeps_at_most_so_many_jobs() {
    let mut jobs = jobs();
    let tickets: Vec<u64> = (0..MAX_JOBS)
        .map(|_| ticket(&start(&mut jobs, GOALS, "agent-start ask one more")))
        .collect();
    let reply = start(&mut jobs, GOALS, "agent-start ask one too many");
    assert_eq!(
        reply,
        format!("err goals has {MAX_QUEUED} requests waiting")
    );
    // Another agent is not held by it.
    assert!(start(&mut jobs, INDEX, "agent-start ask mine").starts_with("ok "));
    // A done answer not yet taken still counts; once taken, there is room.
    let request = jobs.job(tickets[0]).unwrap().queued.unwrap();
    jobs.finish(request, "ok done".to_string());
    assert!(start(&mut jobs, GOALS, "agent-start ask again").starts_with("err "));
    jobs.handle(by(GOALS), Command::Take(tickets[0]), 0, 0, NOW);
    assert!(start(&mut jobs, GOALS, "agent-start ask again").starts_with("ok "));
}

#[test]
fn the_built_ins_are_agentids_in_badge_order() {
    use agentid::Builtin;
    let others: Vec<(u64, &str)> = Builtin::ALL[1..]
        .iter()
        .map(|b| (*b as u64 + 1, b.name()))
        .collect();
    let ours: Vec<(u64, &str)> = BUILTIN.iter().map(|(b, n, _)| (*b, *n)).collect();
    assert_eq!(ours, others);
    assert_eq!(Builtin::Kai as u64 + 1, KAI);
}

#[test]
fn the_next_job_is_the_highest_class_then_the_oldest() {
    let mut jobs = jobs();
    let index = ticket(&start(&mut jobs, INDEX, "agent-start ask embed this"));
    let first = ticket(&start(&mut jobs, GOALS, "agent-start script one"));
    let second = ticket(&start(&mut jobs, GOALS, "agent-start script two"));
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(first));
    let request = jobs.job(first).unwrap().queued.unwrap();
    jobs.finish(request, "ok".to_string());
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(second));
    let request = jobs.job(second).unwrap().queued.unwrap();
    jobs.finish(request, "ok".to_string());
    // Embedding work only when no background job waits.
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(index));
    jobs.handle(by(INDEX), Command::Stop(index), 0, 0, NOW);
    assert!(jobs.next_job(NOW).is_none());
}

#[test]
fn a_job_run_whole_is_charged_to_its_agent_whole_even_past_its_day() {
    let mut jobs = jobs();
    jobs.scheduler().set_agent(Agent {
        id: AgentId(GOALS as u32),
        class: Class::Background,
        weight: 1,
        budgets: Some(Budgets {
            tokens_per_day: 100,
            kv_positions: 2_048,
            pool_mib: 64,
        }),
    });
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask what is due"));
    jobs.charge(t, 70, NOW);
    assert_eq!(jobs.scheduler().used_today(AgentId(GOALS as u32)), Some(70));
    // A run that went past the day is counted whole: it ran (F5's r226).
    jobs.charge(t, 70, NOW);
    assert_eq!(
        jobs.scheduler().used_today(AgentId(GOALS as u32)),
        Some(140)
    );
    let reply = start(&mut jobs, GOALS, "agent-start ask another");
    assert_eq!(reply, "err Over quota: goals used 140 tokens today");
    // A new day starts the count again.
    let tomorrow = Now { ms: 0, day: 2 };
    jobs.charge(t, 5, tomorrow);
    assert_eq!(jobs.scheduler().used_today(AgentId(GOALS as u32)), Some(5));
}

/// The manager's HIGH on #1008: the kernel's pid is no identity. A process whose pid
/// is a built-in agent's badge number, on a route with no badge, starts nothing and
/// takes nothing; the badge alone names the agent, whatever the pid.
#[test]
fn a_pid_that_equals_a_badge_number_is_no_agent() {
    let mut jobs = jobs();
    let command = parse("agent-start ask am I goals").unwrap().unwrap();
    for pid in [1, 2, 3, 4] {
        let reply = jobs.handle(
            Caller {
                pid,
                badge: NO_AGENT,
            },
            command,
            10,
            10,
            NOW,
        );
        assert!(reply.starts_with("err "), "pid {pid}: {reply}");
    }
    assert_eq!(jobs.scheduler().pending(), 0);
    // goals' job, by its badge, from any pid; the take from pid 2 with no badge is
    // a ticket that never was.
    let t = ticket(&jobs.handle(
        Caller {
            pid: 77,
            badge: GOALS,
        },
        command,
        10,
        10,
        NOW,
    ));
    let pid_two = Caller {
        pid: GOALS,
        badge: NO_AGENT,
    };
    assert_eq!(
        jobs.handle(pid_two, Command::Take(t), 0, 0, NOW),
        "ended unknown ticket"
    );
    assert_eq!(jobs.handle(pid_two, Command::Stop(t), 0, 0, NOW), "ok");
    assert!(jobs.job(t).is_some());
    let other_pid = Caller {
        pid: 9,
        badge: GOALS,
    };
    assert_eq!(
        jobs.handle(other_pid, Command::Take(t), 0, 0, NOW),
        "pending"
    );
}

/// The manager's audit: only the person (and badge 0's services) get the person's
/// commands. An agent's badge may send `agent-*` alone, so it can neither read nor
/// change the person's conversation: llm refuses before it reads the request.
#[test]
fn only_the_person_gets_the_persons_commands() {
    let persons = [
        "act 120000 5 0 0\nhello",
        "remember 1 2\nab",
        "new",
        "app-start x",
        "app-take 1",
        "app-stop 1",
        "explain facts",
        "query q",
        "tune t",
        "warm-lang c",
        "ask what is up",
        "script x",
        "health",
        "status",
        "warm",
    ];
    for badge in [GOALS, INDEX, 4, 99] {
        for command in persons {
            assert!(!may_serve(badge, command), "badge {badge}: {command:?}");
        }
        assert!(may_serve(badge, "agent-start ask hi"));
        assert!(may_serve(badge, "agent-take 1"));
    }
    for badge in [NO_AGENT, KAI] {
        for command in persons {
            assert!(may_serve(badge, command), "badge {badge}: {command:?}");
        }
    }
}

/// Bug hunt #19: a running job stops only for the person and for its own
/// agent's `agent-stop`; every poll that came while it ran stopped it before.
#[test]
fn a_running_job_stops_only_for_the_person_or_its_own_stop() {
    let running = (7 << 32) | 1;
    let answer = |badge: u64, text: &str| while_job(badge, text, running, GOALS);
    // The planner's own poll, every runner turn, and its other commands.
    assert_eq!(
        answer(GOALS, &format!("agent-take {running}")),
        WhileJob::Answer
    );
    assert_eq!(answer(GOALS, "agent-take 12"), WhileJob::Answer);
    assert_eq!(answer(GOALS, "agent-stop 12"), WhileJob::Answer);
    assert_eq!(answer(GOALS, "agent-start act {}"), WhileJob::Answer);
    assert_eq!(
        answer(INDEX, &format!("agent-stop {running}")),
        WhileJob::Answer
    );
    assert_eq!(answer(GOALS, "agent-take x"), WhileJob::Answer);
    // The Monitor's health, the panel's warm, and what an agent may not send.
    assert_eq!(answer(NO_AGENT, "health"), WhileJob::Answer);
    assert_eq!(answer(KAI, "status"), WhileJob::Answer);
    assert_eq!(answer(KAI, "warm"), WhileJob::Answer);
    assert_eq!(answer(GOALS, "act {}"), WhileJob::Answer);
    // No other agent stops it, with any agent-* word, known or not.
    for other in [INDEX, 4, 99] {
        for text in [
            std::format!("agent-stop {running}"),
            std::format!("agent-take {running}"),
            String::from("agent-bogus"),
            String::from("agent-"),
            String::from("agent-stop"),
            String::from("health"),
            String::from("act {}"),
        ] {
            assert_eq!(answer(other, &text), WhileJob::Answer, "{other}: {text}");
        }
    }
    assert_eq!(answer(GOALS, "agent-bogus"), WhileJob::Answer);
    // Its own stop, and the person's requests, stop it.
    assert_eq!(
        answer(GOALS, &format!("agent-stop {running}")),
        WhileJob::Stop
    );
    assert_eq!(answer(KAI, "act {}"), WhileJob::Stop);
    assert_eq!(answer(KAI, "ask why"), WhileJob::Stop);
    assert_eq!(answer(NO_AGENT, "model"), WhileJob::Stop);
}

/// bug-hunt-4 H4-15: what a job used comes back with its answer, so the agent
/// can charge its own budget; a job that used nothing reads as before.
#[test]
fn a_taken_answer_says_what_its_job_used() {
    let mut jobs = jobs();
    let t = ticket(&start(&mut jobs, GOALS, "agent-start act plan a step"));
    jobs.charge(t, 70, NOW);
    jobs.charge(t, 5, NOW);
    let request = jobs.job(t).unwrap().queued.unwrap();
    jobs.finish(request, "ok ok say".to_string());
    let taken = jobs.handle(by(GOALS), Command::Take(t), 0, 0, NOW);
    assert_eq!(taken, "used 75 ok ok say");
}

/// `goals` with a day of `tokens`.
fn budget(jobs: &mut Jobs, tokens: u32) {
    jobs.scheduler().set_agent(Agent {
        id: AgentId(GOALS as u32),
        class: Class::Background,
        weight: 1,
        budgets: Some(Budgets {
            tokens_per_day: tokens,
            kv_positions: 2_048,
            pool_mib: 64,
        }),
    });
}

/// Bug hunt 8, H8-9: a run that gave way to the person's request decoded its
/// tokens too. They are charged, and told with the answer of the run that ends it.
#[test]
fn an_interrupted_run_is_charged_and_told_with_the_answer() {
    let mut jobs = jobs();
    budget(&mut jobs, 10_000);
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask what is due"));
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(t));
    jobs.ran(t, 300, NOW, None);
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(t), "it runs again");
    jobs.ran(t, 200, NOW, Some("ok x".to_string()));
    assert_eq!(
        jobs.scheduler().used_today(AgentId(GOALS as u32)),
        Some(500)
    );
    let take = jobs.handle(by(GOALS), Command::Take(t), 0, 0, NOW);
    assert_eq!(take, "used 500 ok x");
    // Its own agent-stop while it runs ends it, and the run is still charged.
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask again"));
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(t));
    jobs.handle(by(GOALS), Command::Stop(t), 0, 0, NOW);
    jobs.ran(t, 100, NOW, None);
    assert_eq!(
        jobs.scheduler().used_today(AgentId(GOALS as u32)),
        Some(600)
    );
    assert!(jobs.next_job(NOW).is_none());
}

/// Bug hunt 8, H8-10: jobs taken while the day had room do not run once a run
/// has spent it; they end in the scheduler's words, and a new day runs again.
#[test]
fn an_agents_waiting_jobs_end_once_its_day_is_spent() {
    let mut jobs = jobs();
    budget(&mut jobs, 100);
    let a = ticket(&start(&mut jobs, GOALS, "agent-start ask one"));
    let b = ticket(&start(&mut jobs, GOALS, "agent-start ask two"));
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(a));
    jobs.ran(a, 5_000, NOW, Some("ok".to_string()));
    assert!(jobs.next_job(NOW).is_none());
    let take = jobs.handle(by(GOALS), Command::Take(b), 0, 0, NOW);
    // The run is counted whole, past the day (F5's r226).
    assert_eq!(take, "ended Over quota: goals used 5000 tokens today");
    let tomorrow = Now { ms: 0, day: 2 };
    let c = ticket(&jobs.handle(
        by(GOALS),
        parse("agent-start ask three").unwrap().unwrap(),
        40,
        20,
        tomorrow,
    ));
    assert_eq!(jobs.next_job(tomorrow).map(|(t, _)| t), Some(c));
}

/// Bug hunt 8, H8-11: a restarted agent (the same badge, a new pid) does not
/// find its places held by the jobs of the run that died, and answers nobody
/// takes are dropped after a while.
#[test]
fn a_new_run_of_an_agent_ends_the_old_runs_jobs() {
    let mut jobs = jobs();
    let old = Caller {
        pid: 40,
        badge: GOALS,
    };
    let mut tickets = Vec::new();
    for _ in 0..MAX_JOBS {
        let reply = jobs.handle(
            old,
            parse("agent-start ask x").unwrap().unwrap(),
            40,
            20,
            NOW,
        );
        tickets.push(ticket(&reply));
    }
    let new = Caller {
        pid: 41,
        badge: GOALS,
    };
    let reply = jobs.handle(
        new,
        parse("agent-start ask y").unwrap().unwrap(),
        40,
        20,
        NOW,
    );
    assert!(reply.starts_with("ok "), "{reply}");
    let y = ticket(&reply);
    for t in tickets {
        assert!(jobs.job(t).is_none(), "{t}");
    }
    assert_eq!(jobs.next_job(NOW).map(|(t, _)| t), Some(y));
    // The same run's answers, left untaken: the badge fills, then frees.
    jobs.ran(y, 0, NOW, Some("ok y".to_string()));
    for _ in 1..MAX_JOBS {
        let t = ticket(&jobs.handle(
            new,
            parse("agent-start ask z").unwrap().unwrap(),
            40,
            20,
            NOW,
        ));
        jobs.next_job(NOW);
        jobs.ran(t, 0, NOW, Some("ok z".to_string()));
    }
    let full = jobs.handle(
        new,
        parse("agent-start ask w").unwrap().unwrap(),
        40,
        20,
        NOW,
    );
    assert_eq!(full, "err goals has 64 requests waiting");
    let later = Now {
        ms: NOW.ms + UNTAKEN_MS,
        day: NOW.day,
    };
    let reply = jobs.handle(
        new,
        parse("agent-start ask w").unwrap().unwrap(),
        40,
        20,
        later,
    );
    assert!(reply.starts_with("ok "), "{reply}");
}

/// F3: a job's time per request counts over all its runs, so one that gave way
/// to the person and carried on is not given 120 s again each time. Once it has
/// run [`REQUEST_MS`], it ends in the ADR's words, by name.
#[test]
fn a_jobs_time_counts_over_its_runs_and_ends_it_by_name() {
    let mut jobs = jobs();
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask what is due"));
    let at = |ms| Now { ms, day: 1 };
    assert_eq!(jobs.next_job(at(1_000)).map(|(t, _)| t), Some(t));
    assert_eq!(jobs.time_left_ms(t), REQUEST_MS);
    jobs.ran(t, 10, at(91_000), None);
    assert_eq!(jobs.job(t).map(|job| job.ran_ms), Some(90_000));
    assert_eq!(jobs.time_left_ms(t), 30_000);
    // The person's request took 50 s: no time of the job's.
    assert_eq!(jobs.next_job(at(141_000)).map(|(t, _)| t), Some(t));
    jobs.ran(t, 10, at(161_000), None);
    assert_eq!(jobs.time_left_ms(t), 10_000);
    assert_eq!(jobs.next_job(at(200_000)).map(|(t, _)| t), Some(t));
    jobs.ran(t, 10, at(210_000), None);
    assert_eq!(jobs.time_left_ms(t), 0);
    assert!(jobs.next_job(at(211_000)).is_none());
    let take = jobs.handle(by(GOALS), Command::Take(t), 0, 0, at(211_000));
    assert_eq!(
        take,
        "used 30 ended Timed out: the request from goals ran over 120 s"
    );
    // A run under the time carries on.
    let t = ticket(&start(&mut jobs, GOALS, "agent-start ask again"));
    assert_eq!(jobs.next_job(at(300_000)).map(|(t, _)| t), Some(t));
    jobs.ran(t, 1, at(419_999), None);
    assert_eq!(jobs.next_job(at(420_000)).map(|(t, _)| t), Some(t));
}

/// F3: a job that starts again from its prompt each time the person's request
/// stops it (an `act`, or an `ask` whose slot was taken) keeps none of what it
/// ran: a run every 25 s, stopped ten times, still finishes, as it does alone.
/// The day's tokens count every run.
#[test]
fn a_job_preempted_again_and_again_still_finishes() {
    let mut jobs = jobs();
    budget(&mut jobs, 10_000);
    let t = ticket(&start(&mut jobs, GOALS, "agent-start act {}"));
    let at = |ms| Now { ms, day: 1 };
    for run in 0..10 {
        let began = run * 30_000;
        assert_eq!(
            jobs.next_job(at(began)).map(|(t, _)| t),
            Some(t),
            "run {run}"
        );
        jobs.from_prompt(t);
        assert_eq!(jobs.time_left_ms(t), REQUEST_MS, "run {run}");
        jobs.ran(t, 10, at(began + 25_000), None);
    }
    assert_eq!(jobs.next_job(at(300_000)).map(|(t, _)| t), Some(t));
    jobs.from_prompt(t);
    jobs.ran(t, 10, at(330_000), Some("ok done".to_string()));
    let take = jobs.handle(by(GOALS), Command::Take(t), 0, 0, at(330_000));
    assert_eq!(take, "used 110 ok done");
}

/// Row P3: an ask may name its most tokens, which the job keeps and the
/// scheduler counts; no other kind takes one, and a bad one is refused.
#[test]
fn an_ask_names_its_most_tokens() {
    assert_eq!(
        parse("agent-start ask max=16 how tidy?"),
        Ok(Some(Command::Start {
            kind: Kind::Ask,
            request: "how tidy?",
            max: Some(16)
        }))
    );
    // Not an ask's: the words are the request.
    assert_eq!(
        parse("agent-start act max=16 tidy"),
        Ok(Some(Command::Start {
            kind: Kind::Act,
            request: "max=16 tidy",
            max: None
        }))
    );
    for bad in [
        "agent-start ask max=0 x",
        "agent-start ask max=x y",
        "agent-start ask max=+3 y",
        "agent-start ask max=16",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let mut jobs = jobs();
    let reply = start(&mut jobs, GOALS, "agent-start ask max=16 how tidy?");
    let job = jobs.job(ticket(&reply)).unwrap();
    assert_eq!((job.max, job.request.as_str()), (Some(16), "how tidy?"));
}

/// rc47: an ask's answer stops at `max` tokens, not `max + 1`: the engine has
/// added the token when its step comes.
#[test]
fn an_answer_stops_at_its_max_tokens() {
    for max in [1u32, 16] {
        let max_ = max as usize;
        assert!(!answer_full(max_ - 1, Some(max)), "{max}");
        assert!(answer_full(max_, Some(max)), "{max}");
    }
    assert!(!answer_full(10_000, None));
}

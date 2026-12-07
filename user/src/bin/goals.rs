//! The `goals` agent (ADR 0013 section 5; row G1 of `docs/plans/agents-os.md`):
//! the built-in agent whose routes carry badge 2. It runs `goalcore::runner` over
//! the goals the person approved. It serves nothing: routes form no cycle (ADR
//! 0001), so the shell never calls it, and everything goes one way, from here to
//! the shell over the badged route (#1047), and to llm.
//!
//! - **Goals come from the shell's queue** (A-core's G2, #1092). The shell runs
//!   `goal_set`, takes the person's one yes, sets the goal's grant ceiling and
//!   queues `goal-add <id>` with the goal's `kai-goals 1` file; the goal rows queue
//!   `goal-pause`, `goal-resume`, `goal-extend` (`goalcore::queue`), `goal-cancel`
//!   and `goal-list`. This agent takes each with `agent-step next` and says what
//!   came of it with `agent-step report <n> <result>`, the result in
//!   `goalcore::report`'s one shape (#1124): `ok` with the named goals' status
//!   lines, `gone <id>`, or `err <why>`.
//! - **The planner** asks llm for each goal's next step as an agent `act` job
//!   (`agent-start act`, then `agent-take`), with the goal, what is done and what
//!   is next as the line (S13-5's form). The call it answers is a step; `say` is
//!   the goal met. A `clarify` makes the goal wait for the person: the panel says
//!   "Goal '...' is waiting for you: <the question>", and this agent tells the shell
//!   the question (`agent-step asking`), so the person can answer it (`goal_answer
//!   <goal> <words>`, typed, or Kai's call on a card). The shell queues `goal-answer`;
//!   the goal goes on, and its next planning line tells the planner the question
//!   and the person's words.
//! - **The steps** go to the shell as `agent-step goal=<id> <call>` (#1134). The
//!   shell admits them under that goal's ceiling only and decides the tier on the
//!   empty line: it runs what may run and puts any ask on the person's card. The
//!   step then stays in flight (`Outcome::Later`) and this agent asks `agent-step
//!   wait <entry>` once a turn, about once a second, until `ok ran #n`, `err failed
//!   #n` (the person allowed it and it failed: a failed step), `err not run #n` (a
//!   no), `err lapsed #n` (not answered in time: held, no no; the same step
//!   lapsing twice in a row pauses the goal) or `err unknown step #n` (a no).
//!   Meanwhile the other goals go on, and the person's queued pause or cancel
//!   comes through: a card left open holds nothing else. The person answers
//!   once, on the card; this agent answers no question itself. A step the shell
//!   was too busy to take (`err busy`, a question up at the console) never
//!   reached the door: it is sent again after a wait that doubles up to a
//!   minute, not past the goal's deadline or wall time, and a cancel meanwhile
//!   logs it as held, not as run.
//! - **A refusal at the ceiling** (`err refused`: the shell restarted and its
//!   grants are gone, or the goal was revoked) pauses the goal: it is not tried
//!   again until resumed.
//! - **A goal that ends** (met, given up) is told to the shell with `agent-step
//!   goal=<id> end`, which drops its ceiling.
//!
//! Goals are kept in RAM for now; `kai-goals 1` on the state volume is a
//! follow-up.
//!
//! `test=agent-job` is the `agent-job` boot case's client: an `ask` and an `act`
//! job on its own route, each answer taken, and a stranger's ticket refused.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use goalcore::planner::{self, JobPlanner, Llm, Taken};
use goalcore::reply::{self, Reply};
use goalcore::report::Report;
use goalcore::runner::{Event, Outcome, Parts, Plan, Runner, Steps};
use goalcore::{Door, Goal, Goals, Presence, State, Step, Tier};
use llmproto::act::ActRequest;
use user::{arg, args, println, route, sys};

user::entry!(main);

/// How long one call to `llm` may take: an answer is taken later, so a call only
/// queues or reads.
const CALL_MS: u64 = 10_000;
/// How long the shell may take with a step, the person's card aside.
const STEP_MS: u64 = 120_000;
/// How long an agent-job answer is waited for in the boot case, and how often.
const ANSWER_MS: u64 = 300_000;
const POLL_MS: u64 = 200;
/// A turn: the shell's queue is read and the runner turns once, about once a
/// second (background class).
const TURN_MS: u64 = 1_000;
/// The routes, in the plan line's `uses=` order.
const LLM: usize = 0;
const SHELL: usize = 1;

fn main() -> i32 {
    let args = args();
    match arg(&args, "test") {
        Some("agent-job") => match agent_job() {
            Ok(()) => {
                println!("goals: agent-job ok");
                0
            }
            Err(why) => {
                println!("goals: agent-job failed: {why}");
                1
            }
        },
        _ => run(),
    }
}

/// The agent's loop: the shell's queued commands, then a turn of the runner.
fn run() -> i32 {
    println!("up; goals agent");
    let mut agent = Agent::default();
    // How the panel was last told the agent stands; the shell starts with none.
    let mut told: Option<goalcore::AgentState> = None;
    loop {
        agent.take_queued();
        let now = now_ms();
        let mut parts = Parts {
            planner: &mut agent.planner,
            door: &InCeiling,
            steps: &mut agent.steps,
        };
        let events = agent
            .runner
            .turn(&mut agent.goals, now, Presence::Here, &mut parts);
        // A goal that ended with its plan job in flight stops that job in llm.
        agent.planner.drop_ended(&agent.goals);
        // A card whose goal ended (a cancel) is no longer polled.
        let goals = &agent.goals;
        agent
            .steps
            .on_card
            .retain(|goal, _| goals.get(*goal).is_some_and(|goal| !goal.state.is_final()));
        // A goal the ceiling refused waits, untried, until it is resumed.
        for goal in core::mem::take(&mut agent.steps.refused) {
            if let Some(goal) = agent.goals.get_mut(goal)
                && goal.state == State::Active
            {
                let _ = goal.pause();
                println!("goals: goal {} paused: the shell refused its step", goal.id);
            }
        }
        for event in &events {
            report(event);
            post(event);
            match event {
                Event::Done { goal } | Event::Failed { goal } => end(*goal),
                Event::Waiting { goal, .. } => agent.waits(*goal),
                _ => {}
            }
        }
        // What stopped a goal by itself, for the person's resume: a stop the
        // turn made or the deadline's tick, told once each time it changes.
        agent.tell_stops(now);
        agent.tell_asks();
        // A finished goal's log goes once its end is told: the heap stays bounded.
        agent.goals.shed_finished();
        // A step on the person's card waits for them as a question does, though
        // goalcore sees the goal as active with a step in flight.
        for goal in core::mem::take(&mut agent.steps.carded) {
            if let Some(goal) = agent.goals.get(goal) {
                let line = format!(
                    "Goal '{}' is waiting for you: its next step is on your card",
                    goal.text
                );
                println!("goals: {line}");
                post_line(&line);
            }
        }
        // How the agent stands, for the panel's header, when it changed.
        let state = if agent.steps.on_card.is_empty() {
            agent.goals.agent_state()
        } else {
            Some(goalcore::AgentState::Waiting)
        };
        if state != told {
            let word = state.map_or("none", goalcore::AgentState::word);
            match call_shell(&format!("agent-step state {word}")) {
                Ok(reply) if reply.starts_with("ok") => told = state,
                Ok(reply) => println!("goals: the panel's state was not set: {reply}"),
                Err(why) => println!("goals: the panel's state was not set: {why}"),
            }
        }
        sys::sleep_ms(TURN_MS);
    }
}

/// A check-in and a goal that waits for the person are the panel's lines: the shell
/// gives them to `desktop` (G3). The words are the goal's, shown, never run.
fn post(event: &Event) {
    let line = match event {
        Event::CheckIn { check, .. } => &check.line,
        Event::Waiting { line, .. } => line,
        _ => return,
    };
    post_line(line);
}

/// One line for the panel's history, through the shell.
fn post_line(line: &str) {
    match call_shell(&format!("agent-step post {line}")) {
        Ok(reply) if reply.starts_with("ok") => {}
        Ok(reply) => println!("goals: the panel's line was not posted: {reply}"),
        Err(why) => println!("goals: the panel's line was not posted: {why}"),
    }
}

/// The goals, the planner's llm jobs, and the steps on the person's card.
struct Agent {
    goals: Goals,
    planner: JobPlanner<RouteLlm, String>,
    steps: ShellSteps,
    /// What the shell was told, or is being told, of each stopped goal.
    told_stops: BTreeMap<u64, Told>,
    /// The questions goals wait on, not yet told to the shell.
    asks: BTreeMap<u64, Asked>,
    runner: Runner<String>,
}

/// Tries before goals stops telling the shell a goal's stop: the shell refused
/// it (after its restart, say), and asking every second would never end.
const STOP_TRIES: u32 = 4;

/// A question not yet told to the shell, and how often it was tried.
struct Asked {
    question: String,
    tries: u32,
    /// Turns to wait before the next try, as for [`Told`].
    wait: u32,
}

/// One goal's stop words, and how telling the shell went.
#[derive(Clone, PartialEq, Eq)]
struct Told {
    words: String,
    taken: bool,
    tries: u32,
    /// Turns to wait before the next try: 2, 4, 8 after each refusal.
    wait: u32,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            goals: Goals::new(),
            planner: JobPlanner::new(RouteLlm, plan_request, plan_of),
            steps: ShellSteps::default(),
            told_stops: BTreeMap::new(),
            asks: BTreeMap::new(),
            runner: Runner::new(),
        }
    }
}

impl Agent {
    /// The shell's queued commands, one call each, until it has none.
    fn take_queued(&mut self) {
        for _ in 0..goalcore::MAX_GOALS {
            let taken = match call_shell("agent-step next") {
                Ok(taken) => taken,
                Err(why) => {
                    println!("goals: the shell's queue: {why}");
                    return;
                }
            };
            let Some(queued) = taken.strip_prefix("ok ") else {
                println!("goals: the shell's queue: {taken}");
                return;
            };
            if queued.trim() == "none" {
                return;
            }
            // `#<n> <command>`, the goal-add file on the lines after it; the report
            // names the bare `<n>`.
            let (id, command) = queued.split_once(' ').unwrap_or((queued, ""));
            let id = id.trim_start_matches('#');
            let result = self.handle(command).encode();
            if let Err(why) = call_shell(&format!("agent-step report {id} {result}")) {
                println!("goals: report {id}: {why}");
            }
        }
    }

    /// Tells the shell what stopped each goal its budget or its deadline paused
    /// (`goalcore::queue`'s closed set of words, every one that holds it back at
    /// `now`), so the person's resume asks with the reason. Once per change: a
    /// goal that goes on, or that the person paused, is forgotten here.
    fn tell_stops(&mut self, now: u64) {
        let mut stopped = BTreeMap::new();
        for goal in self.goals.list() {
            let goalcore::State::Paused(pause) = goal.state else {
                continue;
            };
            if !goalcore::queue::STOPS.contains(&pause) {
                continue;
            }
            let mut stops = goal.stops(now);
            stops.push(pause);
            stopped.insert(goal.id, goalcore::queue::stopped(&stops));
        }
        // Told once the shell took it. A refusal is tried again after 2, 4 and
        // 8 turns, then no more, said once.
        let mut told = core::mem::take(&mut self.told_stops);
        for (goal, words) in stopped {
            let mut now_told = match told.remove(&goal) {
                Some(was) if was.words == words => was,
                _ => Told {
                    words,
                    taken: false,
                    tries: 0,
                    wait: 0,
                },
            };
            if now_told.taken || now_told.tries >= STOP_TRIES {
                self.told_stops.insert(goal, now_told);
                continue;
            }
            if now_told.wait > 0 {
                now_told.wait -= 1;
                self.told_stops.insert(goal, now_told);
                continue;
            }
            let words = &now_told.words;
            match call_shell(&format!("agent-step goal={goal} stopped {words}")) {
                Ok(reply) if reply.starts_with("ok") => {
                    println!("goals: goal {goal} stopped ({words})");
                    now_told.taken = true;
                }
                answer => {
                    now_told.tries += 1;
                    now_told.wait = 1 << now_told.tries;
                    if now_told.tries == STOP_TRIES {
                        let why = answer.unwrap_or_else(|why| why);
                        println!(
                            "goals: goal {goal} stopped ({words}); the shell did not take it: {why}"
                        );
                    }
                }
            }
            self.told_stops.insert(goal, now_told);
        }
    }

    /// One queued `goal-*` command, and what came of it.
    fn handle(&mut self, text: &str) -> Report {
        let (command, rest) = text.split_once([' ', '\n']).unwrap_or((text, ""));
        let now = now_ms();
        let id = rest.trim().parse::<u64>();
        match (command, id) {
            ("goal-add", _) => self.add(rest),
            ("goal-list", _) => Report::list(&self.goals),
            ("goal-pause", Ok(id)) => self.with(id, |goals| goals.get_mut(id)?.pause().ok()),
            ("goal-resume", Ok(id)) => self.with(id, |goals| goals.resume(id).ok()),
            ("goal-cancel", Ok(id)) => {
                self.planner.forget(id);
                // A step the shell was too busy to take never ran: it is not
                // counted as run and failed by the end.
                if let Some(goal) = self.goals.get_mut(id) {
                    self.runner.withdraw_unsent(goal);
                }
                self.with(id, |goals| goals.get_mut(id)?.cancel(now).ok())
            }
            ("goal-pause" | "goal-resume" | "goal-cancel", Err(_)) => {
                Report::Err(format!("{command} takes a goal id"))
            }
            ("goal-extend", _) => self.give(rest, now),
            ("goal-answer", _) => self.answer(rest),
            _ => Report::Err(format!("unknown command {command:?}")),
        }
    }

    /// `goal-add <id>` and the `kai-goals 1` file of the one goal the person
    /// approved, kept under the shell's id.
    fn add(&mut self, rest: &str) -> Report {
        let Some((_, file)) = rest.split_once('\n') else {
            return Report::Err(String::from("goal-add takes the goal's file"));
        };
        let file = match Goals::parse(file) {
            Ok(file) => file,
            Err(why) => return Report::Err(format!("not a kai-goals 1 file: {why}")),
        };
        let [goal] = file.list() else {
            return Report::Err(String::from("goal-add takes one goal"));
        };
        let id = goal.id;
        match self.goals.adopt(goal.clone()) {
            Ok(()) => self.status(id),
            Err(why) => Report::Err(why.words()),
        }
    }

    /// `goal-answer <id> <words>`, as the shell wrote it from the person's answer
    /// ([`goalcore::queue::answer`]): the goal's question answered, so it plans
    /// again with the words.
    fn answer(&mut self, rest: &str) -> Report {
        let Some((id, text)) = goalcore::queue::parse_answer(rest) else {
            return Report::Err(String::from("goal-answer takes <id> <words>"));
        };
        self.asks.remove(&id);
        self.with(id, |goals| goals.get_mut(id)?.answered(text).ok())
    }

    /// `goal-extend <id> <steps> <tokens> <wall_ms> <by_ms|->`, the numbers the
    /// shell wrote from the person's yes ([`goalcore::queue::extend`]): more
    /// budget and/or a later deadline, all or nothing.
    fn give(&mut self, rest: &str, now: u64) -> Report {
        let Some((id, more, by)) = goalcore::queue::parse_extend(rest) else {
            return Report::Err(String::from(
                "goal-extend takes <id> <steps> <tokens> <wall_ms> <by_ms|->",
            ));
        };
        if self.goals.get(id).is_none() {
            return Report::Gone(id);
        }
        match self.goals.give(id, now, more, by) {
            Ok(_) => self.status(id),
            Err(why) => Report::Err(why.words()),
        }
    }

    /// Changes goal `id` with `change`: its status after, `gone` when there is no
    /// such goal, or why the change was refused.
    fn with(&mut self, id: u64, change: impl FnOnce(&mut Goals) -> Option<()>) -> Report {
        if self.goals.get(id).is_none() {
            return Report::Gone(id);
        }
        let before = self.goals.get(id).map(|goal| goal.state);
        match change(&mut self.goals) {
            Some(()) => self.status(id),
            None => Report::Err(format!(
                "goal {id} is {}; that does not apply",
                before.map_or("gone", State::word)
            )),
        }
    }

    fn status(&self, id: u64) -> Report {
        match self.goals.get(id) {
            Some(goal) => Report::of(goal),
            None => Report::Gone(id),
        }
    }

    /// A goal goalcore made wait. The planner's question stays asked: the shell is
    /// told it ([`Agent::tell_asks`]) so the person can answer it. Anything else
    /// has no answer path here but the shell's card, and is parked ([`Agent::park_ask`]).
    fn waits(&mut self, id: u64) {
        let question = self
            .goals
            .get(id)
            .and_then(|goal| goal.waiting.as_ref())
            .filter(|ask| ask.kind == goalcore::AskKind::Question)
            .map(|ask| ask.why.clone());
        match question {
            Some(question) => {
                self.asks.insert(
                    id,
                    Asked {
                        question,
                        tries: 0,
                        wait: 0,
                    },
                );
            }
            None => self.park_ask(id),
        }
    }

    /// Tells the shell each question the person has not been asked yet, once it
    /// takes it, as `tell_stops` does: a refusal is tried again after 2, 4 and 8
    /// turns, then no more, said once. One whose goal no longer waits is dropped.
    fn tell_asks(&mut self) {
        let goals = &self.goals;
        self.asks.retain(|goal, _| {
            goals
                .get(*goal)
                .is_some_and(|goal| goal.state == State::Waiting)
        });
        let mut told = Vec::new();
        for (goal, ask) in &mut self.asks {
            if ask.tries >= STOP_TRIES {
                continue;
            }
            if ask.wait > 0 {
                ask.wait -= 1;
                continue;
            }
            match call_shell(&format!("agent-step asking {goal} {}", ask.question)) {
                Ok(reply) if reply.starts_with("ok") => told.push(*goal),
                answer => {
                    ask.tries += 1;
                    ask.wait = 1 << ask.tries;
                    if ask.tries == STOP_TRIES {
                        let why = answer.unwrap_or_else(|why| why);
                        println!("goals: goal {goal}'s question was not told: {why}");
                    }
                }
            }
        }
        for goal in told {
            self.asks.remove(&goal);
        }
    }

    /// A goal goalcore made wait has no answer path here but the shell's card:
    /// a step outside the scope (H2-8). It pauses,
    /// with why as what comes next, the step never run, and the person's resume
    /// plans it again ([`Goal::park_ask`]).
    fn park_ask(&mut self, id: u64) {
        if let Some(next) = self.goals.get_mut(id).and_then(Goal::park_ask) {
            println!("goals: goal {id} paused: {next}");
        }
    }
}

/// Tells the shell that goal `goal` ended, so it drops the goal's ceiling.
fn end(goal: u64) {
    match call_shell(&format!("agent-step goal={goal} end")) {
        Ok(reply) => println!("goals: goal {goal} end: {reply}"),
        Err(why) => println!("goals: goal {goal} end: {why}"),
    }
}

/// The goals agent's door: inside the ceiling the person approved, every step goes
/// to the shell, whose own door decides its tier on the empty line and asks the
/// person on the card, so the person answers once. goalcore still asks on its own
/// for a step outside the goal's scope; that ask is parked ([`Agent::park_ask`]),
/// never run.
struct InCeiling;

impl Door<String> for InCeiling {
    fn tier(&self, _step: &Step<String>) -> Tier {
        Tier::Run
    }
}

/// llm on this agent's route, for the planner (`goalcore::planner`).
struct RouteLlm;

impl Llm for RouteLlm {
    fn call(&mut self, text: &str) -> Result<String, String> {
        call_llm(text)
    }

    fn note(&mut self, line: &str) {
        println!("goals: {line}");
    }
}

/// The `agent-start act` request that plans `goal`'s next step, without its
/// command word, which llm puts back from the kind.
fn plan_request(goal: &Goal) -> Result<String, String> {
    let request = ActRequest {
        line: planner::plan_line(goal),
        state: String::new(),
        timeout_ms: STEP_MS,
        read: None,
        apps: String::new(),
    };
    let encoded = request.encode();
    encoded
        .strip_prefix("act ")
        .map(String::from)
        .ok_or_else(|| String::from("an act request without act"))
}

/// What llm's answer to a planning job says the goal does next.
fn plan_of(taken: &str) -> Plan<String> {
    let Some(answer) = taken.strip_prefix("ok ") else {
        return Plan::Fail(format!("the planner failed: {taken}"));
    };
    let call = match llmproto::act::decode_answer(answer) {
        Ok(call) => call,
        Err(why) => return Plan::Fail(format!("the planner gave no call: {why:?}")),
    };
    let text = |key: &str| {
        call.arguments
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    match call.name.as_str() {
        "say" => Plan::Done(text("text")),
        "clarify" => Plan::Clarify(text("question")),
        _ => Plan::Step(Step {
            targets: targets(&call),
            row: call.name.clone(),
            tokens_est: 0,
            call: call.text(),
        }),
    }
}

/// Every path a file row's call acts on, from the home folder, for goalcore's scope
/// check: the row's target arguments.
fn targets(call: &llmproto::act::Call) -> Vec<String> {
    let Some(row) = agentabi::find(&agentabi::ROWS, &call.name) else {
        return Vec::new();
    };
    if !row.name.starts_with("fs_") {
        return Vec::new();
    }
    row.args
        .iter()
        .filter(|arg| matches!(arg.role, agentabi::Role::Target))
        .filter_map(|arg| call.arguments.get(arg.name)?.as_str())
        .map(|path| {
            path.strip_prefix("/home/user/")
                .or_else(|| path.strip_prefix("~/"))
                .unwrap_or(path)
                .to_string()
        })
        .collect()
}

/// The shell's door for this agent's steps: the goals its ceiling refused, and
/// each goal's step on the person's card, by the shell's entry.
#[derive(Default)]
struct ShellSteps {
    refused: Vec<u64>,
    on_card: BTreeMap<u64, u64>,
    /// Goals whose step went on the card since the last turn ended: the person is
    /// waited on, which the panel says (G3).
    carded: Vec<u64>,
}

impl Steps<String> for ShellSteps {
    fn run(&mut self, goal: u64, step: &Step<String>) -> Outcome {
        // A step on the card is asked about, once a turn; it is not sent again.
        let text = match self.on_card.get(&goal) {
            Some(entry) => format!("agent-step wait {entry}"),
            None => format!("agent-step goal={goal} {}", step.call),
        };
        let reply = match call_shell(&text) {
            Ok(reply) => reply,
            Err(why) => {
                self.on_card.remove(&goal);
                return Outcome::Done(reply::failed(None, why));
            }
        };
        let read = reply::read(&reply);
        if !matches!(read, Reply::Asked(_) | Reply::Waiting) {
            self.on_card.remove(&goal);
        }
        match read {
            Reply::Asked(entry) => {
                self.on_card.insert(goal, entry);
                self.carded.push(goal);
                Outcome::Later
            }
            Reply::Waiting => Outcome::Later,
            // The person's no on the card: the step did not run.
            Reply::NotRun(why) => Outcome::Denied(why),
            // Left unanswered: held, not refused, and free to be asked again.
            Reply::Lapsed(_) => Outcome::Lapsed,
            // Refused at the ceiling: the shell restarted (its grants are not kept)
            // or the goal was revoked. The goal pauses; it is not tried again in a
            // loop.
            Reply::Refused(why) => {
                self.refused.push(goal);
                Outcome::Done(reply::failed(None, why))
            }
            // A question is up at the console: the step did not reach the
            // door. It stays in flight, billed as nothing (H2-9), and is sent
            // again after a wait that grows, not every turn.
            Reply::Busy(_) => Outcome::Busy,
            Reply::Done(done) => Outcome::Done(done),
        }
    }
}

/// One event, as the log says it ([`post`] gives the panel its lines).
fn report(event: &Event) {
    match event {
        Event::Ran { goal, step, entry } => {
            println!("goals: goal {goal} step {step} ran (entry {entry:?})");
        }
        Event::Denied { goal, step } => {
            println!("goals: goal {goal} step {step}: the person said no");
        }
        Event::Lapsed { goal, step } => {
            println!("goals: goal {goal} step {step}: its question was not answered in time");
        }
        Event::Repeated { goal, row } => {
            println!("goals: goal {goal} paused: {row} again, after the person said no to it");
        }
        Event::Waiting { line, .. } => println!("goals: {line}"),
        Event::Paused { goal, pause } => println!("goals: goal {goal} paused ({pause:?})"),
        Event::Done { goal } => println!("goals: goal {goal} done"),
        Event::Failed { goal } => println!("goals: goal {goal} failed"),
        Event::CheckIn { check, .. } => println!("goals: {}", check.line),
    }
}

/// The time goals count in, in ms: the boot's, as the shell stamps them
/// ([`goalcore::now_ms`], H2-7).
fn now_ms() -> u64 {
    goalcore::now_ms(sys::time_ns())
}

/// One request to the shell on this agent's badged route, and its reply.
fn call_shell(text: &str) -> Result<String, String> {
    let shell = route(SHELL).ok_or("no route to the shell (uses=llm+shell)")?;
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(shell, text.as_bytes(), &mut reply, STEP_MS)
        .map_err(|error| format!("shell: {error:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
}

/// One request to `llm` on this agent's route, and its reply.
fn call_llm(text: &str) -> Result<String, String> {
    let llm = route(LLM).ok_or("no route to llm (uses=llm)")?;
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(llm, text.as_bytes(), &mut reply, CALL_MS)
        .map_err(|error| format!("llm: {error:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
}

/// Starts a job of `kind` and waits for its answer (the boot case's client).
fn job(kind: &str, request: &str) -> Result<String, String> {
    let started = call_llm(&format!("agent-start {kind} {request}"))?;
    let ticket: String = started
        .strip_prefix("ok ")
        .ok_or_else(|| format!("agent-start {kind}: {started}"))?
        .trim()
        .into();
    println!("goals: {kind} job {ticket} queued");
    let began = sys::time_ns();
    loop {
        let reply = call_llm(&format!("agent-take {ticket}"))?;
        // The answer without llm's `used <n> ` count, as the planner reads it.
        let answer = match planner::taken(Ok(&reply)) {
            Taken::Wait => None,
            Taken::Replan => Some(reply.as_str()),
            Taken::Answer { text, .. } => Some(text),
        };
        if let Some(answer) = answer {
            let ms = (sys::time_ns() - began) / 1_000_000;
            println!("goals: {kind} job {ticket} answered in {ms} ms");
            return Ok(String::from(answer));
        }
        if sys::time_ns() - began > ANSWER_MS * 1_000_000 {
            return Err(format!(
                "{kind} job {ticket} not answered in {ANSWER_MS} ms"
            ));
        }
        sys::sleep_ms(POLL_MS);
    }
}

fn agent_job() -> Result<(), String> {
    let asked = job("ask", "what day comes after monday?")?;
    if !asked.starts_with("ok ") {
        return Err(format!("ask: {asked}"));
    }
    println!("goals: ask answer {}", asked.len());
    let request = ActRequest {
        // A line the mock server answers with a call (its `ACTS` table).
        line: String::from("how many processors do I have"),
        state: String::new(),
        timeout_ms: 120_000,
        read: None,
        apps: String::new(),
    };
    // `agent-start <kind> <request>` carries the request's own text without its
    // command word, which llm puts back from the kind.
    let encoded = request.encode();
    let body = encoded
        .strip_prefix("act ")
        .ok_or("an act request without act")?;
    let acted = job("act", body)?;
    if !acted.starts_with("ok ") {
        return Err(format!("act: {acted}"));
    }
    println!("goals: act answer {}", acted.len());
    // A ticket this agent never had is one that never was.
    let unknown = call_llm("agent-take 999999")?;
    if unknown != "ended unknown ticket" {
        return Err(format!("a stranger's ticket read {unknown:?}"));
    }
    println!("goals: unknown ticket refused");
    Ok(())
}

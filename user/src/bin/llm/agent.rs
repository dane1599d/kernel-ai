//! An agent's jobs on the LLM service (F3): the `agent-*` commands, and the next
//! job run in an idle turn, while the person's requests, `warm` and `health` are
//! answered as they come (ADR 0013 section 2).
//!
//! **Preemption.** The person's request stops the job at the end of the quantum in
//! flight: a prefill block of [`AGENT_PREFILL_TOKENS`], or a token of the answer.
//! It is answered next, and the job goes on in a later idle turn. A free answer
//! (`ask`) carries on from where it gave way: from the script slot while that
//! still holds it, else from the RAM pool or the spill region it was kept in
//! (F4, [`crate::kept`]), else again from its prompt; a grammar answer (`act`,
//! `script`) always starts again from its prompt, whose cache is kept (Q4, the
//! row `2026-11-18-agentsched-grammar-preemption`). Either way the answer is
//! the one the agent gets alone. Decode stays serial: one job at a time (S13-2).
//!
//! **Quotas, by name.** The scheduler refuses a job past its agent's tokens a
//! day or KV positions when it is started (`jobs::refusal_words`), and ends
//! one whose day is spent or that has run 120 s over all its runs
//! (`jobs::end_words`).

// `script` is the parent's function and, by its import, `llmproto::script`.
use super::{Backends, MAX_ERROR_CHARS, handle, local, recv, script};
use agentsched::Now;
use agentsched::jobs::drain::{self, Look};
use agentsched::jobs::stepwait::{Seen, StepClock, StepKind};
use agentsched::jobs::{self, Caller, Check, Gate, Jobs};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use infer::chat::Step;
use kabi::handle::RecvInfo;
use llmproto::act::{ActError, ActRequest, History};
use llmproto::chat::{self, NO_MODEL};
use llmproto::health::{State, Status};
use llmproto::http;
use llmproto::local::{Partway, Run};
use llmproto::script::ScriptRequest;
use llmproto::text::printable;
use user::{println, sys};

mod lease;

/// The time, as an agent's day counts it: the host's date when the firmware gave
/// one (days since 1970 UTC), else day 0 for the whole boot.
pub(super) fn now() -> Now {
    Now {
        ms: sys::time_ns() / 1_000_000,
        day: sys::clock_now().map_or(0, |secs| (secs / 86_400) as u32),
    }
}

/// Answers an `agent-*` command from the route with `badge` (F3 slice 2a). Its
/// prompt's tokens are estimated from its bytes, for the scheduler's checks; what
/// it really took is charged when it has run.
pub(super) fn agent_command(jobs: &mut Jobs, caller: Caller, text: &str) -> String {
    // The person's quotas on the agents (F5), `kai`'s badge only.
    match jobs::parse_quota(text) {
        Ok(Some(quota)) => return jobs.quota(caller.badge, quota, now()),
        Err(why) => return format!("err {}", printable(&why, MAX_ERROR_CHARS, 1)),
        Ok(None) => {}
    }
    let command = match jobs::parse(text) {
        Ok(Some(command)) => command,
        Ok(None) => return format!("err unknown request {text:?}"),
        Err(why) => return format!("err {}", printable(&why, MAX_ERROR_CHARS, 1)),
    };
    let (prompt, max_new) = match command {
        // A lease's tokens are the chunk's, as its holder counted them.
        jobs::Command::Start {
            kind: jobs::Kind::Lease,
            request,
            ..
        } => (jobs::lease_tokens(request).unwrap_or(0), 0),
        jobs::Command::Start { kind, request, .. } => (
            u32::try_from(request.len() / 3 + 1).unwrap_or(u32::MAX),
            match kind {
                jobs::Kind::Act => AGENT_ACT_TOKENS,
                jobs::Kind::Ask => AGENT_ASK_TOKENS,
                jobs::Kind::Script | jobs::Kind::Lease => AGENT_SCRIPT_TOKENS,
            },
        ),
        _ => (0, 0),
    };
    jobs.handle(caller, command, prompt, max_new, now())
}

/// The most an agent's `act`, `ask` and `script` answers are counted at before they
/// run.
const AGENT_ACT_TOKENS: u32 = 256;
const AGENT_ASK_TOKENS: u32 = 512;
const AGENT_SCRIPT_TOKENS: u32 = 1024;
/// How often, at most, an agent's job looks for a request that came, at a
/// step's end: under a quantum on the 4B model (a token takes 75 to 100 ms, an
/// [`AGENT_PREFILL_TOKENS`] block 100 ms or more), so it looks at each one's
/// end, and the person waits for the quantum in flight. A block's tokens come
/// as steps together at its end: the first looks, the rest do not. A look
/// waits 1 ms for a request.
const AGENT_POLL_NS: u64 = 20_000_000;
/// The prompt block an agent's job runs in, for llm's own engine: the person's
/// request waits for the block in flight, and a full block
/// (`infer::PREFILL_TOKENS`) took up to about 0.45 s on the 4B model, at about
/// 1k positions, in S13-1's shared-slot rerun (run 47662578231). The person's
/// requests run in full blocks.
const AGENT_PREFILL_TOKENS: usize = 8;
/// When the person's last request came or was answered, in ns of llm's clock:
/// agents' jobs hold off for [`jobs::hold::HOLD_NS`] from it (S13-1).
static PERSON_NS: AtomicU64 = AtomicU64::new(0);
/// When the person's last request was answered, 0 before the first: the start
/// of the gap [`person_came`] logs.
static ANSWERED_NS: AtomicU64 = AtomicU64::new(0);
/// Whether the request being served is the person's.
static SERVING: AtomicBool = AtomicBool::new(false);
/// Whether [`person_came`] logs follow-ups' gaps: a test boot's `hold_log=1`
/// (`xtask latency`), never a person's boot.
static HOLD_LOG: AtomicBool = AtomicBool::new(false);

/// Turns [`person_came`]'s gap lines on, from llm's arguments.
pub(super) fn log_holds(on: bool) {
    HOLD_LOG.store(on, Ordering::Relaxed);
}
/// The longest gap [`person_came`] logs: past it, the call is the person's
/// next request, typed, not the shell following up on the last one.
const FOLLOW_UP_LOG_NS: u64 = 3_000_000_000;
/// The commands whose name [`person_came`]'s line may carry: llm's own
/// words, never a word of what the person typed.
const COMMANDS: [&str; 14] = [
    "act",
    "app",
    "app-start",
    "app-stop",
    "app-take",
    "ask",
    "explain",
    "model",
    "program",
    "query",
    "remember",
    "script",
    "tune",
    "warm-lang",
];

/// A request that is not an agent's came: agents' jobs hold off for
/// [`jobs::hold::HOLD_NS`]. `warm`, `health` and `status` (the panel's, Monitor's and `maint`'s polls) do not count.
/// With [`HOLD_LOG`] on, one that comes within [`FOLLOW_UP_LOG_NS`] of the
/// person's last answer is logged with the gap, so a run shows how long the
/// hold must be: in the log only (serial and `:log`), never on the screen.
pub(super) fn person_came(command: Option<&str>) {
    if !matches!(command, Some("warm" | "health" | "status")) {
        let now = sys::time_ns();
        let answered = ANSWERED_NS.load(Ordering::Relaxed);
        let gap = now.saturating_sub(answered);
        if HOLD_LOG.load(Ordering::Relaxed) && answered != 0 && gap < FOLLOW_UP_LOG_NS {
            let name = command
                .filter(|c| COMMANDS.contains(c))
                .unwrap_or("another call");
            user::logln!(
                "hold: {name} came {} ms after the person's last answer",
                gap / 1_000_000
            );
        }
        PERSON_NS.store(now, Ordering::Relaxed);
        SERVING.store(true, Ordering::Relaxed);
    }
}

/// With [`HOLD_LOG`] on, where a request that stopped job `ticket` waited:
/// the step it was seen at the end of, and when the job had last looked and
/// found none (S13-1). Kinds and times only, in the log alone.
fn log_seen(ticket: u64, seen: Seen) {
    if HOLD_LOG.load(Ordering::Relaxed) {
        user::logln!(
            "hold: a request stopped job {ticket} after a {} of {} ms; the job looked last {} ms before",
            seen.kind.words(),
            seen.step_ns / 1_000_000,
            seen.since_look_ns / 1_000_000
        );
    }
}

/// llm's loop turned: the person's request, if it was one, is answered, and
/// the hold runs from now.
pub(super) fn turned() {
    if SERVING.swap(false, Ordering::Relaxed) {
        let now = sys::time_ns();
        PERSON_NS.store(now, Ordering::Relaxed);
        ANSWERED_NS.store(now, Ordering::Relaxed);
    }
}

/// Runs the next agent job while no request waits (F3). On the local model it
/// asks at a step's end, every [`AGENT_POLL_NS`] at most, whether a request
/// came. Agents' commands, `warm` and `health` are answered at once and the job
/// goes on; the person's request, or the job's own `agent-stop`, stops it, is
/// answered next, and the job goes on in a later idle turn, exactly (ADR 0013
/// section 2; [`jobs::while_job`]). A job of a higher class's that an agent
/// starts meanwhile stops it too, and runs in the next idle turn. A job that runs out of its time stops too,
/// and ends. `Some(len)` when such a request came. `saved`: the script prompt
/// comes back from its file, not prefilled at an idle turn.
pub(super) fn run_agent_job(
    backends: &mut Backends,
    request: &mut [u8],
    caller: &mut RecvInfo,
    cold: &mut bool,
    stale: &mut bool,
    saved: bool,
) -> Option<usize> {
    let person = PERSON_NS.load(Ordering::Relaxed);
    if !jobs::hold::may_run(sys::time_ns(), person, jobs::hold::HOLD_NS) && backends.jobs.waiting()
    {
        return None;
    }
    let (ticket, job) = backends.jobs.next_job(now())?;
    let (kind, owner, max) = (job.kind, job.badge, job.max);
    // The search service's turn on the CPU: llm's model stays off (S3a).
    if kind == jobs::Kind::Lease {
        return lease::run(backends, ticket, owner, request, caller);
    }
    let began = sys::time_ns();
    let text = format!("{} {}", kind.word(), job.request);
    // This job's answer that gave way carries on from its slot, or from where
    // it was kept (F4); another job's stays kept for its own turn.
    let own = matches!(&backends.local, Some(Ok(local)) if local.agent.slot.is_some());
    let from = match kind {
        jobs::Kind::Ask => {
            if let Some(Ok(local)) = &mut backends.local {
                local.use_agent_slot(ticket);
            }
            crate::kept::resume(backends, ticket, owner, &text)
        }
        _ => None,
    };
    // A run from its prompt keeps nothing of the job's earlier runs: their time
    // no longer counts toward its time per request (their tokens do, a day's).
    if from.is_none() {
        backends.jobs.from_prompt(ticket);
    }
    let until =
        sys::time_ns().saturating_add(backends.jobs.time_left_ms(ticket).saturating_mul(1_000_000));
    let quantum_ms = backends.quantum_ms;
    let local = matches!(backends.local, Some(Ok(_)));
    let mut response = vec![0u8; http::MAX_RESPONSE];
    // Only the local model polls. While it runs, a `health` is answered with the
    // last one's words and the engine's status now, nothing computed unless one
    // comes; agents' commands from the jobs, moved out of `backends` for the run.
    let tps10 = match &backends.local {
        Some(Ok(local)) => local.tps10(),
        _ => 0,
    };
    let said = backends.health_said.clone();
    let status_said = said.clone();
    let status_now =
        move || super::status::from_health(&health_while_job(status_said.as_deref(), tps10));
    let mut health_now = move || health_while_job(said.as_deref(), tps10);
    let mut jobs = core::mem::replace(
        &mut backends.jobs,
        Jobs::new(agentsched::Config::default(), 0),
    );
    let mut came = None;
    let mut gate = Gate::new(until, AGENT_POLL_NS);
    let mut timed_out = false;
    // A job of a higher class came: it runs next, and this run gives way.
    let mut outranked = false;
    // The step in flight when a request was seen: what it waited for.
    let mut clock = StepClock::new(sys::time_ns());
    let mut seen = None;
    let mut stop = |kind: StepKind| {
        let now = sys::time_ns();
        clock.ended(now, kind);
        match gate.check(now) {
            Check::Cut => {
                timed_out = true;
                return true;
            }
            Check::Poll if came.is_none() => {
                let mut running = Running {
                    ticket,
                    owner,
                    health: &mut health_now,
                    status: &status_now,
                    warm: "ok no",
                };
                job_poll(request, caller, &mut came, &mut jobs, &mut running, 1);
                outranked |= came.is_none() && jobs.outranked(ticket);
                match came {
                    Some(_) => seen = Some(clock.seen(now)),
                    None => clock.looked(now),
                }
            }
            _ => {}
        }
        came.is_some() || outranked
    };
    // What the job is charged, and told with its answer, is what it ran:
    // never the count left from the person's last request.
    if let Some(Ok(local)) = &mut backends.local {
        local.forget_used();
        local.prefill_block(AGENT_PREFILL_TOKENS);
    }
    let answer = match kind {
        jobs::Kind::Script => {
            agent_script(backends, &text, &mut response, &mut || stop(StepKind::Step)).into()
        }
        jobs::Kind::Ask => {
            // An ask that named its most tokens (`max=`, a packaged agent's,
            // row P3) ends there, as one the model cut off: never a stop that
            // gives way. Counted from where it carries on.
            let mut tokens = from.as_ref().map_or(0, |partway| partway.made());
            // A test boot's slower answer: each token waits, the prompt does not.
            let mut step = |step: &Step| {
                let kind = match step {
                    Step::Cached(_) => StepKind::Cache,
                    Step::Prompt => StepKind::Prompt,
                    Step::Token(_) => StepKind::Token,
                };
                if kind == StepKind::Token {
                    tokens += 1;
                    if jobs::answer_full(tokens, max) {
                        return true;
                    }
                    if quantum_ms > 0 {
                        sys::sleep_ms(quantum_ms);
                    }
                }
                stop(kind)
            };
            agent_ask(backends, ticket, &text, &mut response, from, &mut step)
        }
        jobs::Kind::Act => {
            agent_act(backends, &text, &mut response, &mut || stop(StepKind::Step)).into()
        }
        // Held by `lease::run` above, never decoded.
        jobs::Kind::Lease => Asked::Answer(Err(String::from("a lease has no answer"))),
    };
    backends.jobs = jobs;
    if let Some(Ok(local)) = &mut backends.local {
        local.prefill_block(infer::PREFILL_TOKENS);
    }
    if let Some(seen) = seen {
        log_seen(ticket, seen);
    }
    if outranked {
        println!("agent: job {ticket} gave way to a job of a higher class");
    }
    let gave_way = came.is_some() || timed_out || outranked;
    let answer = match answer {
        Asked::Partway(partway) if gave_way => {
            println!(
                "agent: job {ticket} gave way after {} tokens of its answer",
                partway.made()
            );
            // Out of time, it ends (`Jobs::next_job`): nothing to carry on.
            if !timed_out {
                crate::kept::keep(backends, ticket, owner, partway);
            }
            Err(String::from("gave way"))
        }
        // Only a stop of the job's own makes one partway: else, as cut off.
        Asked::Partway(partway) => chat::answer(&partway.cut_off()),
        Asked::Answer(answer) => {
            if came.is_some() || outranked {
                println!(
                    "agent: job {ticket} gave way; its {} answer starts again from its prompt",
                    kind.word()
                );
            }
            answer
        }
    };
    // The script slot held the agent's prompt: it is warmed again first. An agent's
    // call also took the act slot, with no conversation: the person's act prefix and
    // history are computed again before their next request.
    // An ask in agents' own slot leaves the script slot as it was.
    *cold |= local && !(own && kind == jobs::Kind::Ask);
    *stale |= local && kind == jobs::Kind::Act;
    // The request that stopped the job is served before the idle turn that
    // would mark the script prompt due: it is marked now, so a script stage of
    // that request brings it back, whether the job finished or gave way.
    if came.is_some()
        && *cold
        && saved
        && let Some(Ok(local)) = &mut backends.local
    {
        local.script_later();
    }
    // A finished ask's state in agents' own slot is wiped, as a snapshot is.
    if own
        && kind == jobs::Kind::Ask
        && !gave_way
        && let Some(Ok(local)) = &mut backends.local
    {
        local.wipe_agent_slot();
    }
    // Charged whether it finished or gave way to the request that came: an
    // interrupted run computed its tokens too, whether it carries on or starts
    // again from its prompt.
    let used = match &backends.local {
        Some(Ok(local)) => local.used(),
        _ => 0,
    };
    let reply = (!gave_way).then(|| match answer {
        Ok(text) => format!("ok {text}"),
        Err(error) => format!("err {}", printable(&error, MAX_ERROR_CHARS, 1)),
    });
    // One line a run, for S13-1's reading of where agents' time goes: never
    // a word of the ask or the answer.
    let why = match (came.is_some(), outranked, timed_out) {
        (true, ..) => "a request came",
        (_, true, _) => "outranked",
        (.., true) => "out of time",
        _ => "done",
    };
    let class = backends
        .jobs
        .scheduler()
        .class_of(agentsched::AgentId(owner as u32))
        .map_or_else(|| "no class".into(), |c| format!("{c:?}"));
    println!(
        "agent: run of job {ticket} ({class}, {}): {used} tokens in {} ms; {why}",
        kind.word(),
        (sys::time_ns() - began) / 1_000_000
    );
    backends.jobs.ran(ticket, used, now(), reply);
    // Let go now, before the request that stopped the job is served, so the
    // run and that request are never one stretch between two let-goes.
    crate::kept::sweep(backends);
    came
}

/// The question in an `ask` job's `text`.
pub(super) fn question(text: &str) -> &str {
    text.split_once(' ').map_or("", |(_, rest)| rest).trim()
}

/// An agent's `act` job: one tagged call, decoded with no conversation, never the
/// person's (on a server too), with `stop` on the local model.
fn agent_act(
    backends: &mut Backends,
    text: &str,
    response: &mut [u8],
    stop: &mut dyn FnMut() -> bool,
) -> Result<String, String> {
    let request = ActRequest::decode(text).ok_or("malformed act request")?;
    let answer = match (&mut backends.local, &backends.server) {
        (Some(Ok(local)), _) => local.act_until(&request, local::Whose::Agent, stop),
        (_, Some(server)) => server.act(&request, &History::new(), response),
        (Some(Err(why)), None) => Err(ActError::Unavailable(format!(
            "the model cannot run ({why})"
        ))),
        (None, None) => Err(ActError::Unavailable(String::from(NO_MODEL))),
    };
    Ok(llmproto::act::encode_answer(&answer))
}

/// An agent's `script` job: [`script`], with `stop` on the local model.
fn agent_script(
    backends: &mut Backends,
    text: &str,
    response: &mut [u8],
    stop: &mut dyn FnMut() -> bool,
) -> Result<String, String> {
    let request = ScriptRequest::decode(text).ok_or("malformed script request")?;
    match &mut backends.local {
        Some(Ok(local)) => local
            .script_until(&request, stop)
            .map(|answer| script::encode_answer(&answer))
            .map_err(|error| script::encode_error(&error)),
        _ => script(backends, text, response),
    }
}

/// What an agent's job gave: its answer, or an `ask` that gave way partway.
enum Asked {
    Answer(Result<String, String>),
    Partway(Partway),
}

impl From<Result<String, String>> for Asked {
    fn from(answer: Result<String, String>) -> Self {
        Self::Answer(answer)
    }
}

/// An agent's `ask` job: the answer, carried on `from` where it gave way, with
/// `stop` on the local model. An ask's `max=` holds on the local model only:
/// on a server back end the answer is the server's ask, within its own cap,
/// and `max=` counts in the scheduler alone.
fn agent_ask(
    backends: &mut Backends,
    ticket: u64,
    text: &str,
    response: &mut [u8],
    from: Option<Partway>,
    stop: &mut dyn FnMut(&Step) -> bool,
) -> Asked {
    let Some(Ok(local)) = &mut backends.local else {
        return handle(backends, text, response).into();
    };
    // In agents' slot (their own, else the script slot), wiped if another's.
    local.use_agent_slot(ticket);
    match local.complete_from(&chat::ask(question(text)), from, stop) {
        Ok(Run::Partway(partway)) => Asked::Partway(partway),
        Ok(Run::Resumed(made, done)) => {
            println!("agent: an ask carried on from token {made} in its slot");
            chat::answer(&done).into()
        }
        Ok(Run::Done(done)) => chat::answer(&done).into(),
        Err(error) => Asked::Answer(Err(error)),
    }
}

/// A `health` reply while an agent's job runs on the local model: the last
/// reply's words (`said`, `ok ...; status ...`), or a line of its own before
/// any, then the status now (both slots are warm while a job runs). Nothing
/// is asked of the engine, the model file or a server for it.
fn health_while_job(said: Option<&str>, tps10: u32) -> String {
    let words = said
        .filter(|said| said.starts_with("ok "))
        .and_then(|said| {
            said.rfind("; status ")
                .filter(|&at| at >= 3)
                .map(|at| &said[3..at])
        })
        .unwrap_or("the local model is running an agent's job");
    let status = Status {
        state: State::Ready,
        tps10,
    };
    format!("ok {words}; {}", status.line())
}

/// The agent job a request that came may stop, and what `health` says meanwhile.
struct Running<'a> {
    ticket: u64,
    owner: u64,
    /// The `health` reply, made only when one comes.
    health: &'a mut dyn FnMut() -> String,
    /// The `status` reply: the model's state alone, with no server asked.
    pub(super) status: &'a dyn Fn() -> String,
    /// The `warm` reply: a job's run may take the slots; a lease leaves them.
    warm: &'static str,
}

/// The requests queued while agent job `running` runs, the first within
/// `wait_ms`: each answered at once, up to [`drain::MAX_DRAINED`], unless
/// [`jobs::while_job`] says it stops the job, which then leaves it in
/// `request` (its length in `came`) for the main loop (bug hunt #19). So the
/// person's request waits only for the step in flight, not a step for each
/// agent's poll queued before it (S13-1).
fn job_poll(
    request: &mut [u8],
    caller: &mut RecvInfo,
    came: &mut Option<usize>,
    jobs: &mut Jobs,
    running: &mut Running<'_>,
    wait_ms: u64,
) {
    drain::drain(wait_ms, |wait| {
        look(request, caller, came, jobs, running, wait)
    });
}

/// One request, if any came within `wait_ms`, answered unless it stops the job.
fn look(
    request: &mut [u8],
    caller: &mut RecvInfo,
    came: &mut Option<usize>,
    jobs: &mut Jobs,
    running: &mut Running<'_>,
    wait_ms: u64,
) -> Look {
    *came = recv(request, wait_ms, caller).ok();
    let Some(len) = *came else {
        return Look::Nothing;
    };
    let text = core::str::from_utf8(&request[..len.min(request.len())]).unwrap_or("");
    if jobs::while_job(caller.badge, text, running.ticket, running.owner) == jobs::WhileJob::Stop {
        return Look::Stops;
    }
    let from = Caller {
        pid: caller.caller_pid,
        badge: caller.badge,
    };
    let mut reply = match text.split([' ', '\n']).next().unwrap_or("") {
        _ if !jobs::may_serve(caller.badge, text) => String::from(jobs::AGENTS_USE_JOBS),
        "warm" => String::from(running.warm),
        "health" => (running.health)(),
        "status" => (running.status)(),
        _ => agent_command(jobs, from, text),
    };
    reply.truncate(reply.floor_char_boundary(kabi::MAX_MESSAGE));
    if let Err(error) = sys::svc_reply(reply.as_bytes()) {
        println!("svc_reply failed: {error:?}");
    }
    *came = None;
    Look::Answered
}

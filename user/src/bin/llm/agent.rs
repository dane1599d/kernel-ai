//! An agent's jobs on the LLM service (F3): the `agent-*` commands, and the next
//! job run in an idle turn, while the person's requests, `warm` and `health` are
//! answered as they come (ADR 0013 section 2).
//!
//! **Preemption.** The person's request stops the job at the end of the quantum in
//! flight: a prefill block of `infer::PREFILL_TOKENS`, or a token of the answer.
//! It is answered next, and the job goes on in a later idle turn. A free answer
//! (`ask`) carries on from where it gave way while the script slot still holds
//! it, and starts again from its prompt otherwise; a grammar answer (`act`,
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
use agentsched::jobs::{self, Caller, Check, Gate, Jobs};
use alloc::format;
use alloc::string::String;
use alloc::vec;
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

/// The time, as an agent's day counts it: the host's date when the firmware gave
/// one (days since 1970 UTC), else day 0 for the whole boot.
fn now() -> Now {
    Now {
        ms: sys::time_ns() / 1_000_000,
        day: sys::clock_now().map_or(0, |secs| (secs / 86_400) as u32),
    }
}

/// Answers an `agent-*` command from the route with `badge` (F3 slice 2a). Its
/// prompt's tokens are estimated from its bytes, for the scheduler's checks; what
/// it really took is charged when it has run.
pub(super) fn agent_command(jobs: &mut Jobs, caller: Caller, text: &str) -> String {
    let command = match jobs::parse(text) {
        Ok(Some(command)) => command,
        Ok(None) => return format!("err unknown request {text:?}"),
        Err(why) => return format!("err {}", printable(&why, MAX_ERROR_CHARS, 1)),
    };
    let (prompt, max_new) = match command {
        jobs::Command::Start { kind, request } => (
            u32::try_from(request.len() / 3 + 1).unwrap_or(u32::MAX),
            match kind {
                jobs::Kind::Act => AGENT_ACT_TOKENS,
                jobs::Kind::Ask => AGENT_ASK_TOKENS,
                jobs::Kind::Script => AGENT_SCRIPT_TOKENS,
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
/// step's end: under a quantum on the 4B model (a token takes 75 to 100 ms, a
/// prefill block about 350 ms), so it looks after every one, and the person
/// waits for the quantum in flight. A look waits 1 ms for a request.
const AGENT_POLL_NS: u64 = 50_000_000;

/// Runs the next agent job while no request waits (F3). On the local model it
/// asks at a step's end, every [`AGENT_POLL_NS`] at most, whether a request
/// came. Agents' commands, `warm` and `health` are answered at once and the job
/// goes on; the person's request, or the job's own `agent-stop`, stops it, is
/// answered next, and the job goes on in a later idle turn, exactly (ADR 0013
/// section 2; [`jobs::while_job`]). A job that runs out of its time stops too,
/// and ends. `Some(len)` when such a request came.
pub(super) fn run_agent_job(
    backends: &mut Backends,
    request: &mut [u8],
    caller: &mut RecvInfo,
    cold: &mut bool,
    stale: &mut bool,
) -> Option<usize> {
    let Some((ticket, job)) = backends.jobs.next_job(now()) else {
        // Nothing to carry on: the script slot is the person's prompt's again.
        backends.partway = None;
        return None;
    };
    let (kind, owner) = (job.kind, job.badge);
    let text = format!("{} {}", kind.word(), job.request);
    // Another job's answer partway is lost to this one, which takes its slot;
    // this job's own carries on only while the slot still holds it.
    let from = match backends.partway.take() {
        Some((held, partway)) if held == ticket => held_still(backends, &text, partway),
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
    let health_now = move || health_while_job(said.as_deref(), tps10);
    let mut jobs = core::mem::replace(
        &mut backends.jobs,
        Jobs::new(agentsched::Config::default(), 0),
    );
    let mut came = None;
    let mut gate = Gate::new(until, AGENT_POLL_NS);
    let mut timed_out = false;
    let mut stop = || {
        match gate.check(sys::time_ns()) {
            Check::Cut => {
                timed_out = true;
                return true;
            }
            Check::Poll if came.is_none() => {
                let running = Running {
                    ticket,
                    owner,
                    health: &health_now,
                };
                job_poll(request, caller, &mut came, &mut jobs, &running);
            }
            _ => {}
        }
        came.is_some()
    };
    // What the job is charged, and told with its answer, is what it ran:
    // never the count left from the person's last request.
    if let Some(Ok(local)) = &mut backends.local {
        local.forget_used();
    }
    let answer = match kind {
        jobs::Kind::Script => agent_script(backends, &text, &mut response, &mut stop).into(),
        jobs::Kind::Ask => {
            // A test boot's slower answer: each token waits, the prompt does not.
            let mut step = |step: &Step| {
                if quantum_ms > 0 && matches!(step, Step::Token(_)) {
                    sys::sleep_ms(quantum_ms);
                }
                stop()
            };
            agent_ask(backends, &text, &mut response, from, &mut step)
        }
        jobs::Kind::Act => agent_act(backends, &text, &mut response, &mut stop).into(),
    };
    backends.jobs = jobs;
    let gave_way = came.is_some() || timed_out;
    let answer = match answer {
        Asked::Partway(partway) if gave_way => {
            println!(
                "agent: job {ticket} gave way after {} tokens of its answer",
                partway.made()
            );
            // Out of time, it ends (`Jobs::next_job`): nothing to carry on.
            if !timed_out {
                backends.partway = Some((ticket, partway));
            }
            Err(String::from("gave way"))
        }
        // Only a stop of the job's own makes one partway: else, as cut off.
        Asked::Partway(partway) => chat::answer(&partway.cut_off()),
        Asked::Answer(answer) => {
            if came.is_some() {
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
    *cold |= local;
    *stale |= local && kind == jobs::Kind::Act;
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
    backends.jobs.ran(ticket, used, now(), reply);
    // A partway answer is kept only while its job waits to carry it on: one
    // that timed out or that its agent stopped leaves the slot to be warmed.
    if backends
        .jobs
        .job(ticket)
        .is_none_or(|job| job.queued.is_none())
    {
        backends.partway = None;
    }
    came
}

/// `partway`, the answer job `text` gave way in, if the script slot still holds
/// it: else it starts again from its prompt, and says so.
fn held_still(backends: &mut Backends, text: &str, partway: Partway) -> Option<Partway> {
    let Some(Ok(local)) = &mut backends.local else {
        return None;
    };
    if local.holds(&partway, &chat::ask(question(text))) {
        return Some(partway);
    }
    if partway.made() > 0 {
        println!(
            "agent: an ask that gave way at token {} started again from its prompt: its slot was taken",
            partway.made()
        );
    }
    None
}

/// The question in an `ask` job's `text`.
fn question(text: &str) -> &str {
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
/// `stop` on the local model.
fn agent_ask(
    backends: &mut Backends,
    text: &str,
    response: &mut [u8],
    from: Option<Partway>,
    stop: &mut dyn FnMut(&Step) -> bool,
) -> Asked {
    let Some(Ok(local)) = &mut backends.local else {
        return handle(backends, text, response).into();
    };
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
    health: &'a dyn Fn() -> String,
}

/// One request, if any came, while agent job `running` runs: answered at once
/// unless [`jobs::while_job`] says it stops the job, which then leaves it in
/// `request` (its length in `came`) for the main loop (bug hunt #19).
fn job_poll(
    request: &mut [u8],
    caller: &mut RecvInfo,
    came: &mut Option<usize>,
    jobs: &mut Jobs,
    running: &Running<'_>,
) {
    *came = recv(request, 1, caller).ok();
    let Some(len) = *came else {
        return;
    };
    let text = core::str::from_utf8(&request[..len.min(request.len())]).unwrap_or("");
    if jobs::while_job(caller.badge, text, running.ticket, running.owner) == jobs::WhileJob::Stop {
        return;
    }
    let from = Caller {
        pid: caller.caller_pid,
        badge: caller.badge,
    };
    let mut reply = match text.split([' ', '\n']).next().unwrap_or("") {
        _ if !jobs::may_serve(caller.badge, text) => String::from(jobs::AGENTS_USE_JOBS),
        "warm" => String::from("ok no"),
        "health" => (running.health)(),
        _ => agent_command(jobs, from, text),
    };
    reply.truncate(reply.floor_char_boundary(kabi::MAX_MESSAGE));
    if let Err(error) = sys::svc_reply(reply.as_bytes()) {
        println!("svc_reply failed: {error:?}");
    }
    *came = None;
}

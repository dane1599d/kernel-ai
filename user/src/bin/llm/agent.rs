//! An agent's jobs on the LLM service (F3 slice 2a): the `agent-*` commands, and
//! the next job run whole in an idle turn, while the person's requests, `warm`
//! and `health` are answered as they come (ADR 0013 section 2).

// `script` is the parent's function and, by its import, `llmproto::script`.
use super::{Backends, MAX_ERROR_CHARS, handle, local, recv, script};
use agentsched::Now;
use agentsched::jobs::{self, Caller, Jobs};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use kabi::handle::RecvInfo;
use llmproto::act::{ActError, ActRequest, History};
use llmproto::chat::{self, NO_MODEL};
use llmproto::health::{State, Status};
use llmproto::http;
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
/// How often an agent's job looks for a request that came: the person waits at
/// most this, and the step in flight.
const AGENT_POLL_NS: u64 = 50_000_000;

/// Runs the next agent job, whole, while no request waits (F3 slice 2a). On the
/// local model it asks every [`AGENT_POLL_NS`] whether a request came. Agents'
/// commands, `warm` and `health` are answered at once and the job goes on; the
/// person's request, or the job's own `agent-stop`, stops it, is answered next,
/// and the job starts again from its prompt in a later idle turn, exactly (ADR
/// 0013 section 2; [`jobs::while_job`]). `Some(len)` when such a request came.
pub(super) fn run_agent_job(
    backends: &mut Backends,
    request: &mut [u8],
    caller: &mut RecvInfo,
    cold: &mut bool,
    stale: &mut bool,
) -> Option<usize> {
    let (ticket, job) = backends.jobs.next_job(now())?;
    let (kind, owner) = (job.kind, job.badge);
    let text = format!("{} {}", kind.word(), job.request);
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
    let mut polled = 0;
    let mut stop = || {
        let at = sys::time_ns();
        if came.is_none() && at.saturating_sub(polled) >= AGENT_POLL_NS {
            polled = at;
            let running = Running {
                ticket,
                owner,
                health: &health_now,
            };
            job_poll(request, caller, &mut came, &mut jobs, &running);
        }
        came.is_some()
    };
    // What the job is charged, and told with its answer, is what it ran:
    // never the count left from the person's last request.
    if let Some(Ok(local)) = &mut backends.local {
        local.forget_used();
    }
    let answer = match kind {
        jobs::Kind::Script => agent_script(backends, &text, &mut response, &mut stop),
        jobs::Kind::Ask => agent_ask(backends, &text, &mut response, &mut stop),
        jobs::Kind::Act => agent_act(backends, &text, &mut response, &mut stop),
    };
    backends.jobs = jobs;
    // The script slot held the agent's prompt: it is warmed again first. An agent's
    // call also took the act slot, with no conversation: the person's act prefix and
    // history are computed again before their next request.
    *cold |= local;
    *stale |= local && kind == jobs::Kind::Act;
    // Charged whether it finished or gave way to the request that came: an
    // interrupted run decoded its tokens too, and starts again from its prompt.
    let used = match &backends.local {
        Some(Ok(local)) => local.used(),
        _ => 0,
    };
    let reply = came.is_none().then(|| match answer {
        Ok(text) => format!("ok {text}"),
        Err(error) => format!("err {}", printable(&error, MAX_ERROR_CHARS, 1)),
    });
    backends.jobs.ran(ticket, used, now(), reply);
    came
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

/// An agent's `ask` job: the answer, with `stop` on the local model.
fn agent_ask(
    backends: &mut Backends,
    text: &str,
    response: &mut [u8],
    stop: &mut dyn FnMut() -> bool,
) -> Result<String, String> {
    let question = text.split_once(' ').map_or("", |(_, rest)| rest).trim();
    match &mut backends.local {
        Some(Ok(local)) => local
            .complete_until(&chat::ask(question), stop)
            .and_then(|done| chat::answer(&done)),
        _ => handle(backends, text, response),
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

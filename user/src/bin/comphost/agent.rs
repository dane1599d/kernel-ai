//! comphost's agent mode (ADR 0013 section 6; row P3): an agent package's
//! component, run on its two badged routes.
//!
//! - **When.** The plan line carries the word `agent`; the kernel's
//!   `agent=pkg` is the authority for the line's badge, and this word only
//!   says how to run what it fetched. On a line with no badge the routes are
//!   no agent's and fail closed: llm refuses an `agent-start` from badge 0,
//!   and a route to the shell exists only on an agent's line
//!   (`supervise`'s `AGENTS_CALL`), so with none this mode does nothing.
//! - **What.** The version `version=` names, loaded with the agent grant
//!   alone (`wasmhost::agent`): no `shell_line`, no window, no lifecycle or UI
//!   export is called. `run.start` once, then each answer through
//!   `run.on-event`, each call inside its own transaction so its `kai:app`
//!   effects are taken. `model.tokens-left` reads 0 until llm can be asked
//!   for an agent's day (P4): the budget itself holds in llm.
//! - **Which routes.** It does not check its badge or that route 1 is the
//!   shell, and need not: the kernel stamps the badge only on an
//!   `agent=pkg` line's `llm` and `shell` routes, `uses=` order gives the
//!   indexes, and supervise refuses a route to the shell on any other line,
//!   so an unbadged line has no second route and this mode stops.
//! - **Where.** `route(0)` is llm and `route(1)` the shell (`uses=llm+shell`),
//!   picked by `agentwire` from the request's kind. Every effect is an
//!   `agent-step effect`, so it meets the one door before any tier; a `Notify`
//!   is not shown as anyone's and is answered as refused.
//! - **Its network** (`kai:agent@0.1.1`, P5 task 14). On a line that names a
//!   ceiling (`netdest=`, `caps=` with net, `route(2)` to `fetch`) the kernel
//!   gave it its manifest's own `NetDest` record, and `kai:net` requests go
//!   on that alone, asking no one ([`crate::net::Net::for_agent`]). With no
//!   record or no route, each is refused by its host's name.

use crate::net::Net;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use livecore::Instance;
use livecore::txn::{Effect, Inputs, Storage};
use user::{println, sys};
use wasmhost::agent::{AgentRequest, Event};
use wasmhost::agentwire::{self, Route, Started, Stepped, Taken};
use wasmhost::{CoreInstance, Grants, Limits};

/// The plan word that runs a line's component as an agent.
pub const WORD: &str = livecore::settings::AGENT_WORD;
const CALL_MS: u64 = 10_000;
/// How long the loop waits when nothing came back.
const IDLE_MS: u64 = 100;

/// What waits for an answer.
enum Waiting {
    /// A prompt's llm job.
    Job { ticket: u32, job: u64 },
    /// A step on the person's card: what it is answered as.
    Asked { id: u64, answer: Answer },
    /// Not sent yet, or llm or the shell was busy: sent again.
    Request(AgentRequest),
    Effect {
        ticket: u32,
        name: String,
        args: String,
    },
}

/// What a shell step's words become for the agent.
#[derive(Clone, Copy)]
enum Answer {
    Found { ticket: u32, limit: u32 },
    Remembered(u32),
    Forgotten(u32),
    Effect(u32),
}

/// Whether the plan line runs its component as an agent.
pub fn wanted(args: &str) -> bool {
    args.split(' ').any(|word| word == WORD)
}

/// Runs the agent the line's `version=` names; returns the exit code.
pub fn run(args: &str, limits: Limits) -> i32 {
    let (Some(llm), Some(shell)) = (user::route(0), user::route(1)) else {
        println!("comphost: agent mode needs routes to llm and the shell; none ran");
        return livecore::host::EXIT_REFUSED;
    };
    let Some(label) = user::arg(args, "version") else {
        println!("comphost: agent mode needs a version");
        return livecore::host::EXIT_REFUSED;
    };
    let artifact = match fetch(label) {
        Ok(artifact) => artifact,
        Err(why) => {
            println!("comphost: agent {label} not fetched: {why:?}");
            return livecore::host::EXIT_REFUSED;
        }
    };
    let grants = Grants {
        agent: true,
        ..Grants::default()
    };
    let mut agent = match wasmhost::load_core_granted(&artifact, limits, Some(log), grants) {
        Ok(agent) => agent,
        Err(fault) => {
            println!("comphost: agent {label} did not load: {}", fault.detail);
            return livecore::host::EXIT_REFUSED;
        }
    };
    let net = Net::for_agent();
    if net.is_some() {
        println!("comphost: the agent's network is its own record, asking no one");
    }
    let mut host = Agent {
        llm,
        shell,
        net,
        waiting: VecDeque::new(),
        next_effect: 1,
    };
    // An agent that cannot start is refused, so the supervisor sees it end.
    if !host.call(&mut agent, |a| a.agent_start()) {
        return livecore::host::EXIT_REFUSED;
    }
    loop {
        let moved = host.turn(&mut agent);
        // The wait for a request is the idle wait: the shell's `kai-actions 1`
        // is answered at once, not after its call timeout on every Kai turn.
        serve(if moved { 1 } else { IDLE_MS });
    }
}

/// What an agent answers a `kai-actions 1` with: the shell remembers it for
/// that start of the agent (`shellcore::apps::wire`), so it asks once. An
/// agent declares no rows of its own.
pub const NO_ROWS: &[u8] = b"err no such app";
/// What it answers any other request an app would take.
const NOT_TAKEN: &[u8] = b"err an agent takes no calls";

/// Takes the one request waiting for up to `wait_ms` and answers it.
fn serve(wait_ms: u64) {
    let mut request = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let mut caller = u64::MAX;
    match sys::svc_recv(&mut request, wait_ms, &mut caller) {
        Ok(len) => {
            let rows = livecore::rows::is_request(&request[..len.min(request.len())]);
            let reply = if rows { NO_ROWS } else { NOT_TAKEN };
            if let Err(error) = sys::svc_reply(reply) {
                println!("svc_reply failed: {error:?}");
            }
        }
        Err(kabi::Error::TimedOut) => {}
        Err(error) => {
            println!("svc_recv failed: {error:?}");
            sys::sleep_ms(IDLE_MS);
        }
    }
}

fn log(line: &str) {
    println!("{line}");
}

fn fetch(label: &str) -> Result<Vec<u8>, kabi::Error> {
    let len = sys::comp_fetch(label, &mut [])?;
    if len > kabi::live::MAX_ARTIFACT {
        return Err(kabi::Error::TooBig);
    }
    let mut artifact = alloc::vec![0u8; len];
    match sys::comp_fetch(label, &mut artifact)? {
        fetched if fetched == len => Ok(artifact),
        _ => Err(kabi::Error::Invalid),
    }
}

struct Agent {
    llm: kabi::handle::Handle,
    shell: kabi::handle::Handle,
    /// Its `kai:net` side: none when its line gave it no network.
    net: Option<Net>,
    waiting: VecDeque<Waiting>,
    next_effect: u32,
}

impl Agent {
    /// One call of the agent's inside a transaction: what it asked for and
    /// the effects it made are queued.
    fn call(
        &mut self,
        agent: &mut CoreInstance,
        f: impl FnOnce(&mut CoreInstance) -> Result<(), livecore::Fault>,
    ) -> bool {
        let inputs = Inputs {
            now_ms: sys::time_ns() / 1_000_000,
            seed: 0,
            first_ticket: self.next_effect,
        };
        agent.begin(&Storage::new(), inputs);
        let done = f(agent);
        let txn = agent.finish();
        if let Err(fault) = done {
            println!("comphost: the agent faulted: {}", fault.detail);
            return false;
        }
        for request in agent.take_agent() {
            self.waiting.push_back(Waiting::Request(request));
        }
        for effect in txn.effects {
            let ticket = self.next_effect;
            self.next_effect = self.next_effect.wrapping_add(1);
            match effect {
                Effect::Call { name, args } => {
                    self.waiting
                        .push_back(Waiting::Effect { ticket, name, args })
                }
                Effect::Notify(_) => self.events_later(Event::EffectDone(
                    ticket,
                    Err(String::from("an agent's notify is shown to no one")),
                )),
            }
        }
        true
    }

    /// Delivers an event on the next turn.
    fn events_later(&mut self, event: Event) {
        PENDING.lock().push(event);
    }

    /// Sends what waits, polls what was sent, and gives the agent each
    /// answer: whether anything moved.
    fn turn(&mut self, agent: &mut CoreInstance) -> bool {
        let mut events: Vec<Event> = core::mem::take(&mut *PENDING.lock());
        let mut still = VecDeque::new();
        while let Some(waiting) = self.waiting.pop_front() {
            match self.step(waiting) {
                Ok(event) => events.push(event),
                Err(waiting) => still.push_back(waiting),
            }
        }
        self.waiting = still;
        let now_ms = sys::time_ns() / 1_000_000;
        let answers = match &mut self.net {
            Some(net) => net.pump_agent(agent, now_ms),
            None => crate::net::refuse_all(agent),
        };
        let moved = !events.is_empty() || !answers.is_empty();
        for event in events {
            if let Event::EffectDone(ticket, outcome) = &event {
                println!("comphost: agent effect {ticket}: {outcome:?}");
            }
            let _ = self.call(agent, |a| a.agent_event(event));
        }
        for (ticket, outcome) in answers {
            let _ = self.call(agent, |a| a.net_response(ticket, outcome));
        }
        moved
    }

    /// One waiting thing's next step: its event, or itself to wait on.
    fn step(&mut self, waiting: Waiting) -> Result<Event, Waiting> {
        match waiting {
            Waiting::Request(request) => self.send(request),
            Waiting::Effect { ticket, name, args } => {
                let Some(text) = agentwire::effect(&name, &args) else {
                    let why =
                        format!("refused: {name} is no row's name, or its arguments break a line");
                    return Ok(Event::EffectDone(ticket, Err(why)));
                };
                match stepped(self.shell, &text) {
                    Stepped::Done(outcome) => Ok(Event::EffectDone(ticket, outcome)),
                    Stepped::Asked(id) => Err(Waiting::Asked {
                        id,
                        answer: Answer::Effect(ticket),
                    }),
                    Stepped::Waiting | Stepped::Busy => Err(Waiting::Effect { ticket, name, args }),
                }
            }
            Waiting::Job { ticket, job } => match call(self.llm, &agentwire::take(job)) {
                Ok(reply) => match agentwire::taken(&reply) {
                    Taken::Pending => Err(Waiting::Job { ticket, job }),
                    Taken::Done(outcome) => Ok(Event::ModelDone(ticket, outcome)),
                },
                Err(why) => Ok(Event::ModelDone(ticket, Err(why))),
            },
            Waiting::Asked { id, answer } => match stepped(self.shell, &agentwire::wait(id)) {
                Stepped::Done(outcome) => Ok(answered(answer, outcome)),
                _ => Err(Waiting::Asked { id, answer }),
            },
        }
    }

    /// Sends request `request` on the route its kind picks.
    fn send(&mut self, request: AgentRequest) -> Result<Event, Waiting> {
        let answer = match &request {
            // A prompt's answer comes from its llm job, never the shell's.
            AgentRequest::Prompt { ticket, .. } => Answer::Effect(*ticket),
            AgentRequest::Search { ticket, limit, .. } => Answer::Found {
                ticket: *ticket,
                limit: *limit,
            },
            AgentRequest::Remember { ticket, .. } => Answer::Remembered(*ticket),
            AgentRequest::Forget { ticket, .. } => Answer::Forgotten(*ticket),
        };
        let (route, text) = match agentwire::send(&request) {
            Ok(sent) => sent,
            Err(why) => return Ok(refused(&request, why)),
        };
        match route {
            Route::Llm => match call(self.llm, &text).map(|reply| agentwire::started(&reply)) {
                Ok(Started::Ticket(job)) => Err(Waiting::Job {
                    ticket: request.ticket(),
                    job,
                }),
                Ok(Started::Busy) => Err(Waiting::Request(request)),
                Ok(Started::Refused(why)) | Err(why) => Ok(refused(&request, why)),
            },
            Route::Shell => match stepped(self.shell, &text) {
                Stepped::Done(outcome) => Ok(answered(answer, outcome)),
                Stepped::Asked(id) => Err(Waiting::Asked { id, answer }),
                Stepped::Waiting | Stepped::Busy => Err(Waiting::Request(request)),
            },
        }
    }
}

/// Events made outside a turn's sends (a `Notify`'s answer).
static PENDING: spin::Mutex<Vec<Event>> = spin::Mutex::new(Vec::new());

/// The event a refused request gets, by its kind.
fn refused(request: &AgentRequest, why: String) -> Event {
    let ticket = request.ticket();
    match request {
        AgentRequest::Prompt { .. } => Event::ModelDone(ticket, Err(why)),
        AgentRequest::Search { .. } => Event::MemoryFound(ticket, Err(why)),
        AgentRequest::Remember { .. } => Event::MemoryRemembered(ticket, Err(why)),
        AgentRequest::Forget { .. } => Event::MemoryForgotten(ticket, Err(why)),
    }
}

/// A shell step's outcome as the agent's event.
fn answered(answer: Answer, outcome: Result<String, String>) -> Event {
    match answer {
        Answer::Found { ticket, limit } => Event::MemoryFound(
            ticket,
            outcome.and_then(|words| agentwire::found(&words, limit)),
        ),
        Answer::Remembered(ticket) => Event::MemoryRemembered(
            ticket,
            outcome.and_then(|words| agentwire::remembered(&words)),
        ),
        Answer::Forgotten(ticket) => Event::MemoryForgotten(ticket, outcome.map(drop)),
        Answer::Effect(ticket) => Event::EffectDone(ticket, outcome),
    }
}

/// One request on `route`: its reply as text, or why none came.
fn call(route: kabi::handle::Handle, text: &str) -> Result<String, String> {
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    sys::call_route(route, text.as_bytes(), &mut reply, CALL_MS)
        .map(|len| String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
        .map_err(|e| format!("no answer ({e:?})"))
}

/// One `agent-step` on the shell's route.
fn stepped(shell: kabi::handle::Handle, text: &str) -> Stepped {
    match call(shell, text) {
        Ok(reply) => agentwire::stepped(&reply),
        Err(why) => Stepped::Done(Err(why)),
    }
}

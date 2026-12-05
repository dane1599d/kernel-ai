//! `kai:agent@0.1` for an agent package's component (ADR 0013 section 6; row
//! P3): the `agent` world's `model` and `memory` imports and its `run` exports.
//!
//! - **Only with the agent grant.** An instance loaded with [`Grants::agent`]
//!   links `kai:agent/model` and `kai:agent/memory`, and of the rest only
//!   `kai:app/log`, `kai:app/clock`, `kai:app/effects` and, from 0.1.1,
//!   `kai:net/http` ([`may_import`]): every other `kai:` import fails to
//!   link, so an agent reaches no storage, window, setting, model list or
//!   file. Without the grant, the `kai:agent` imports fail to link instead.
//! - **Its network is its manifest's.** `kai:net/http` links for every
//!   agent, as its world says, whatever its line: comphost's agent mode
//!   answers each request on the agent's own `NetDest` record (P5 task 14),
//!   and refuses every one when its line gave it none.
//! - **Nothing acts in the call.** `prompt`, `search`, `remember` and `forget`
//!   only queue, with a ticket; comphost takes the queue after the call
//!   ([`CoreInstance::take_agent`]), sends each on the agent's own badged
//!   routes (`agentwire`), and the answer comes back in a later `on-event`
//!   ([`CoreInstance::agent_event`]). A call that faults queues nothing.
//! - **The WIT's traps.** A prompt over [`MAX_PROMPT`] bytes or of 0 tokens, a
//!   memory text or query over [`MAX_MEMORY_TEXT`], a search limit of 0 or
//!   over [`MAX_LIMIT`], text that is not UTF-8, or a third request of a kind
//!   while [`MAX_WAITING`] wait for their answers, each trap.
//! - **What comphost closes (2b).** The grant closes the imports. What an
//!   agent's instance may do past them is comphost's agent mode: it loads an
//!   agent with the agent grant alone (no `shell_line`), calls none of its
//!   lifecycle or UI exports, and sends its effects only as `agent-step`, so a
//!   `Notify` effect is not shown as the person's.

use crate::canonical::CoreInstance;
use crate::effects::text;
use crate::grants::Grants;
use crate::instance::HostState;
use crate::settings::error_text;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use appabi::Val;
use livecore::{Fault, Reason};
use wasmi::{Caller, Error};

/// The interfaces this module serves, and the one it calls.
pub(crate) const MODEL: &str = "kai:agent/model";
pub(crate) const MEMORY: &str = "kai:agent/memory";
pub(crate) const RUN: &str = "kai:agent/run";

/// The longest prompt, in bytes: the frozen WIT's trap. A prompt that does
/// not fit in one message to llm is answered with an error, never sent
/// (`agentwire::send`).
pub const MAX_PROMPT: usize = 16_384;
/// The longest memory text or search query, in bytes.
pub const MAX_MEMORY_TEXT: usize = 1_024;
/// The most memories one search may ask for.
pub const MAX_LIMIT: u32 = 16;
/// The most prompts, and the most memory requests, waiting for their answers.
pub const MAX_WAITING: usize = 2;
/// The longest answer text an agent is given; a longer one is an error.
pub const MAX_REPLY: usize = kabi::MAX_MESSAGE;

/// Whether an agent may import `interface`: its world's own.
pub(crate) fn may_import(interface: &str) -> bool {
    matches!(
        interface,
        "kai:app/log" | "kai:app/clock" | "kai:app/effects" | MODEL | MEMORY | crate::net::NET
    )
}

/// Whether `grants` lets a component import `kai:agent`'s interfaces.
pub(crate) fn granted(grants: Grants) -> bool {
    grants.agent
}

/// What an agent asked for, with its ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentRequest {
    Prompt {
        ticket: u32,
        text: String,
        max_tokens: u32,
    },
    Search {
        ticket: u32,
        query: String,
        limit: u32,
    },
    Remember {
        ticket: u32,
        text: String,
    },
    Forget {
        ticket: u32,
        id: u64,
    },
}

impl AgentRequest {
    pub fn ticket(&self) -> u32 {
        match self {
            Self::Prompt { ticket, .. }
            | Self::Search { ticket, .. }
            | Self::Remember { ticket, .. }
            | Self::Forget { ticket, .. } => *ticket,
        }
    }
}

/// What the OS tells an agent: `kai:agent/run`'s `event`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    ModelDone(u32, Result<String, String>),
    MemoryFound(u32, Result<Vec<(u64, String)>, String>),
    MemoryRemembered(u32, Result<u64, String>),
    MemoryForgotten(u32, Result<(), String>),
    EffectDone(u32, Result<String, String>),
}

impl Event {
    fn ticket(&self) -> u32 {
        match self {
            Self::ModelDone(t, _)
            | Self::MemoryFound(t, _)
            | Self::MemoryRemembered(t, _)
            | Self::MemoryForgotten(t, _)
            | Self::EffectDone(t, _) => *t,
        }
    }

    /// The event as `appabi` lowers it: a variant of a record of the ticket
    /// and a result, text over [`MAX_REPLY`] an error, errors made printable.
    fn val(self) -> Val {
        let text = |s: String| Some(Box::new(Val::String(s)));
        let fail = |why: String| Err(text(error_text(&why)));
        let words = |outcome: Result<String, String>| match outcome {
            Ok(s) if s.len() <= MAX_REPLY => Ok(text(s)),
            Ok(_) => fail(String::from("the answer is too large")),
            Err(why) => fail(why),
        };
        let ticket = self.ticket();
        let (case, outcome) = match self {
            Self::ModelDone(_, o) => (0, words(o)),
            Self::MemoryFound(_, o) => (
                1,
                o.map(|found| {
                    let entries = found
                        .into_iter()
                        .map(|(id, s)| Val::Record(alloc::vec![Val::U64(id), Val::String(s)]))
                        .collect();
                    Some(Box::new(Val::List(entries)))
                })
                .or_else(fail),
            ),
            Self::MemoryRemembered(_, o) => {
                (2, o.map(|id| Some(Box::new(Val::U64(id)))).or_else(fail))
            }
            Self::MemoryForgotten(_, o) => (3, o.map(|()| None).or_else(fail)),
            Self::EffectDone(_, o) => (4, words(o)),
        };
        let record = Val::Record(alloc::vec![Val::U32(ticket), Val::Result(outcome)]);
        Val::Variant(case, Some(Box::new(record)))
    }
}

/// The requests not yet taken, those taken and not yet answered, and the
/// next ticket.
#[derive(Default)]
pub(crate) struct AgentHost {
    queue: Vec<AgentRequest>,
    /// Prompts, and memory requests, queued or taken and not yet answered.
    model_waiting: Vec<u32>,
    memory_waiting: Vec<u32>,
    next: u32,
    call_start: usize,
    tokens_left: u64,
}

impl AgentHost {
    fn push(
        &mut self,
        request: impl FnOnce(u32) -> AgentRequest,
        model: bool,
    ) -> Result<i32, Error> {
        let waiting = match model {
            true => &self.model_waiting,
            false => &self.memory_waiting,
        };
        if waiting.len() >= MAX_WAITING {
            let what = if model { "prompts" } else { "memory requests" };
            return Err(Error::new(format!(
                "{MAX_WAITING} {what} wait for the host already"
            )));
        }
        let ticket = self.next;
        self.next = ticket
            .checked_add(1)
            .ok_or_else(|| Error::new("the agent's tickets are used up"))?;
        match model {
            true => self.model_waiting.push(ticket),
            false => self.memory_waiting.push(ticket),
        }
        self.queue.push(request(ticket));
        Ok(ticket as i32)
    }
}

fn host<'a>(caller: &'a mut Caller<'_, HostState>) -> &'a mut AgentHost {
    &mut caller.data_mut().agent
}

/// `model.prompt(text, max-tokens) -> u32`.
pub(crate) fn prompt(
    mut caller: Caller<'_, HostState>,
    ptr: i32,
    len: i32,
    max: i32,
) -> Result<i32, Error> {
    let text = text(&caller, ptr, len, MAX_PROMPT)?;
    let max_tokens = max as u32;
    if max_tokens == 0 {
        return Err(Error::new(format!("{MODEL} prompt: max-tokens is 0")));
    }
    host(&mut caller).push(
        |ticket| AgentRequest::Prompt {
            ticket,
            text,
            max_tokens,
        },
        true,
    )
}

/// `model.tokens-left() -> u64`, as comphost last set it.
pub(crate) fn tokens_left(caller: Caller<'_, HostState>) -> i64 {
    caller.data().agent.tokens_left as i64
}

/// `memory.search(query, limit) -> u32`.
pub(crate) fn search(
    mut caller: Caller<'_, HostState>,
    ptr: i32,
    len: i32,
    limit: i32,
) -> Result<i32, Error> {
    let query = text(&caller, ptr, len, MAX_MEMORY_TEXT)?;
    let limit = limit as u32;
    if limit == 0 || limit > MAX_LIMIT {
        return Err(Error::new(format!(
            "{MEMORY} search: limit {limit}, not 1 to {MAX_LIMIT}"
        )));
    }
    host(&mut caller).push(
        |ticket| AgentRequest::Search {
            ticket,
            query,
            limit,
        },
        false,
    )
}

/// `memory.remember(text) -> u32`.
pub(crate) fn remember(
    mut caller: Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> Result<i32, Error> {
    let text = text(&caller, ptr, len, MAX_MEMORY_TEXT)?;
    host(&mut caller).push(|ticket| AgentRequest::Remember { ticket, text }, false)
}

/// `memory.forget(id) -> u32`.
pub(crate) fn forget(mut caller: Caller<'_, HostState>, id: i64) -> Result<i32, Error> {
    let id = id as u64;
    host(&mut caller).push(|ticket| AgentRequest::Forget { ticket, id }, false)
}

impl CoreInstance {
    /// Starts counting a call's requests.
    pub(crate) fn agent_call_begins(&mut self) {
        let agent = &mut self.store.data_mut().agent;
        agent.call_start = agent.queue.len();
    }

    /// A call faulted: what it queued is not sent, nor waited for.
    pub(crate) fn agent_call_faulted(&mut self) {
        let agent = &mut self.store.data_mut().agent;
        let start = agent.call_start.min(agent.queue.len());
        for dropped in agent.queue.drain(start..) {
            let ticket = dropped.ticket();
            agent.model_waiting.retain(|t| *t != ticket);
            agent.memory_waiting.retain(|t| *t != ticket);
        }
    }

    /// The requests the agent made since the last call here, oldest first.
    /// Each still waits for its answer ([`CoreInstance::agent_event`]).
    pub fn take_agent(&mut self) -> Vec<AgentRequest> {
        core::mem::take(&mut self.store.data_mut().agent.queue)
    }

    /// What `model.tokens-left` answers from now: the scheduler's word.
    pub fn set_tokens_left(&mut self, tokens: u64) {
        self.store.data_mut().agent.tokens_left = tokens;
    }

    /// `run.start`.
    pub fn agent_start(&mut self) -> Result<(), Fault> {
        self.run_export("start", &[])
    }

    /// `run.stop`: nothing it queues is run. Requests comphost took before
    /// stay counted as waiting, and their answers are not given: `stop` is an
    /// instance's last call, and comphost drops the instance after it (2b),
    /// with whatever was in flight.
    pub fn agent_stop(&mut self) -> Result<(), Fault> {
        let done = self.run_export("stop", &[]);
        let agent = &mut self.store.data_mut().agent;
        for dropped in core::mem::take(&mut agent.queue) {
            let ticket = dropped.ticket();
            agent.model_waiting.retain(|t| *t != ticket);
            agent.memory_waiting.retain(|t| *t != ticket);
        }
        done
    }

    /// `run.on-event`: the answer to one of its requests or effects. A
    /// request's answer frees its place among those waiting.
    pub fn agent_event(&mut self, event: Event) -> Result<(), Fault> {
        let ticket = event.ticket();
        let agent = &mut self.store.data_mut().agent;
        match &event {
            Event::ModelDone(..) => agent.model_waiting.retain(|t| *t != ticket),
            Event::EffectDone(..) => {}
            _ => agent.memory_waiting.retain(|t| *t != ticket),
        }
        self.run_export("on-event", &[event.val()])
    }

    fn run_export(&mut self, name: &str, args: &[Val]) -> Result<(), Fault> {
        let missing = || Fault::new(Reason::Abi, format!("{RUN} {name} is not exported"));
        let export = self
            .agent_run
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, e)| e.clone())
            .ok_or_else(missing)?;
        let entry = crate::agent_tables::AGENT_EXPORTS
            .iter()
            .find(|f| f.interface == RUN && f.name == name)
            .ok_or_else(|| Fault::new(Reason::Host, "no kai:agent/run table"))?;
        livecore::Instance::call(self, &entry.func(export), args)?;
        Ok(())
    }
}

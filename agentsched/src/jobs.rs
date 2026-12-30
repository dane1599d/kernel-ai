//! Agents' requests as llm jobs (ADR 0013 section 2; row F3 of
//! `docs/plans/agents-os.md`, slice 1). Here, not in `llmproto`, since
//! `llmproto` is below `kaipkg`, which `kaiagent` and so this crate use. The person's requests stay llm's
//! synchronous path; an agent's come in on its own route, whose badge the kernel
//! sets (`kabi::handle::agent`), and wait their turn in `agentsched`:
//!
//! - `agent-start <act|script|ask> <request>`: `ok <ticket>` once the scheduler
//!   takes it, or `err <why>` in the ADR's words (`Over quota: goals used 100000
//!   tokens today`, too long, too many waiting, not an agent);
//! - `agent-take <ticket>`: `pending`, the answer as its own request's reply
//!   (after `used <n> ` when llm charged the job `n` tokens, so the agent can
//!   charge its own budget, a goal's tokens), or `ended <why>`;
//! - an `ask` may say `max=<n>` before its request (row P3): its answer is
//!   at most `n` tokens, and the scheduler counts that, not the ask's cap;
//! - `agent-stop <ticket>`: `ok`, the request dropped;
//! - `agent-start lease <tokens>` and `agent-lease <ticket> <tokens>`: the
//!   search service's turn on the CPU for `tokens` of embedding, which it runs
//!   itself; llm's model stays off meanwhile ([`lease`], S3a);
//! - `agent-add <badge>` and a packaged agent's manifest on the lines after:
//!   `ok` once the scheduler holds that badge to the manifest's class and
//!   budgets ([`packaged`]). Only `kai`'s route, the shell's, which holds the
//!   roster that minted the badge, may send it;
//! - `agent-retire <badge>`, `kai`'s route too: `ok` once the badge's jobs,
//!   budgets and name are gone (P4c-1), never to be served or added again.
//!
//! **Only the route's badge names an agent** ([`Caller`]): the kernel puts it
//! on the route (`RECV_H`'s `RecvInfo::badge`), and no process can forge it. The
//! caller's pid is no identity: a process whose pid is 2 is not `goals`.
//!
//! A ticket is good only on the badge that started it: any other badge hears
//! `ended unknown ticket`, as for a ticket that never was, so a ticket says
//! nothing about another agent's work. Badge 0 (no agent) and `kai` (the
//! person) start no job: theirs is the foreground, which never waits for one.
//!
//! This is the state and the rules; llm's service loop runs the engine on the
//! scheduler's decisions (slice 2). `act` and `script` answers are grammar-shaped
//! ([`Shape::Grammar`]: interrupted, they start again from their prompt), `ask`
//! is free text.

use crate::{
    Agent, AgentId, Ask, Class, Config, End, MAX_QUEUED, Now, REQUEST_MS, Refusal, RequestId,
    Scheduler, Shape,
};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

pub mod drain;
mod gate;
pub mod hold;
mod kept;
mod lease;
mod packaged;
mod quota;
pub mod stepwait;
pub use gate::{Check, Gate};
pub use kept::{KEEP_MS, KEPT_MS, Park, TURN_MS};
pub use lease::{LEASE_UNUSED_MS, lease_tokens};
pub use quota::{ONLY_KAI, Quota, parse_quota};

/// The badge of a route that is no agent's.
pub const NO_AGENT: u64 = 0;
/// `kai`'s badge: the shell, which is the person.
pub const KAI: u64 = 1;
/// The built-in agents other than `kai`: each badge, name and class (ADR 0013
/// section 1; `agentid::Builtin`'s order, which a test holds this to).
pub const BUILTIN: [(u64, &str, Class); 3] = [
    (2, "goals", Class::Background),
    (3, "index", Class::Index),
    (4, "maint", Class::Background),
];
/// The most answers kept for one badge before it takes them: a badge with this many
/// jobs, waiting or done, starts no more.
pub const MAX_JOBS: usize = MAX_QUEUED;
/// How long a done answer waits to be taken before it is dropped, so a badge whose
/// answers nobody takes is not full for good (bug hunt 8, H8-11).
pub const UNTAKEN_MS: u64 = 10 * 60 * 1_000;

/// Which answer a job asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An `act` call: grammar-shaped.
    Act,
    /// A `script` program: grammar-shaped.
    Script,
    /// An `ask` answer: free text.
    Ask,
    /// The CPU for an embedding the search service runs itself ([`lease`]).
    Lease,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Act => "act",
            Kind::Script => "script",
            Kind::Ask => "ask",
            Kind::Lease => "lease",
        }
    }

    fn from_word(word: &str) -> Option<Kind> {
        [Kind::Act, Kind::Script, Kind::Ask, Kind::Lease]
            .into_iter()
            .find(|kind| kind.word() == word)
    }

    /// What the scheduler decodes it under.
    pub fn shape(self) -> Shape {
        match self {
            Kind::Act | Kind::Script => Shape::Grammar,
            Kind::Ask | Kind::Lease => Shape::Free,
        }
    }
}

/// An agent command, read from a request's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    Start {
        kind: Kind,
        request: &'a str,
        /// An ask's `max=<n>`: the most tokens of its answer.
        max: Option<u32>,
    },
    Take(u64),
    Stop(u64),
    /// "Still mine?" from a lease's holder, with the tokens it embedded since
    /// it last asked.
    Lease {
        ticket: u64,
        tokens: u32,
    },
    /// A packaged agent's badge and its manifest's text.
    Add {
        badge: u64,
        manifest: &'a str,
    },
    /// A packaged agent's badge, retired.
    Retire(u64),
}

/// The agent command `text` is, `Ok(None)` when it is no agent command, or why it
/// is one out of shape.
pub fn parse(text: &str) -> Result<Option<Command<'_>>, String> {
    let (command, rest) = text.split_once(' ').unwrap_or((text, ""));
    let ticket = |rest: &str| {
        rest.parse::<u64>()
            .ok()
            .filter(|_| rest.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| format!("{command} takes a ticket, not {rest:?}"))
    };
    match command {
        "agent-start" => {
            let (word, request) = rest.split_once(' ').unwrap_or((rest, ""));
            let kind = Kind::from_word(word).ok_or_else(|| {
                format!("agent-start takes act, script, ask or lease, not {word:?}")
            })?;
            // `max=<n>` before an ask's request: whole digits above 0.
            let (max, request) = match (kind, request.split_once(' ')) {
                (Kind::Ask, Some((word, rest))) if word.starts_with("max=") => {
                    let n = &word[4..];
                    let max = n
                        .parse::<u32>()
                        .ok()
                        .filter(|m| *m > 0 && n.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or_else(|| format!("max= takes a number of tokens, not {n:?}"))?;
                    (Some(max), rest)
                }
                // `max=<n>` alone names no request.
                (Kind::Ask, None) if request.starts_with("max=") => {
                    return Err(String::from("agent-start needs a request after max="));
                }
                _ => (None, request),
            };
            if request.trim().is_empty() {
                return Err(String::from("agent-start needs a request"));
            }
            if kind == Kind::Lease && lease_tokens(request).is_none() {
                return Err(format!("a lease takes its tokens, not {request:?}"));
            }
            Ok(Some(Command::Start { kind, request, max }))
        }
        "agent-take" => Ok(Some(Command::Take(ticket(rest)?))),
        "agent-add" => {
            let (badge, manifest) = rest.split_once('\n').unwrap_or((rest, ""));
            let badge =
                ticket(badge).map_err(|_| format!("agent-add takes a badge, not {badge:?}"))?;
            Ok(Some(Command::Add { badge, manifest }))
        }
        "agent-stop" => Ok(Some(Command::Stop(ticket(rest)?))),
        "agent-lease" => lease::parse(rest).map(Some),
        "agent-retire" => {
            let badge =
                ticket(rest).map_err(|_| format!("agent-retire takes a badge, not {rest:?}"))?;
            Ok(Some(Command::Retire(badge)))
        }
        _ => Ok(None),
    }
}

/// Whether an ask's answer of `tokens` tokens is as long as its `max=` lets
/// it be: the engine has added a token to the answer when its step comes,
/// so the answer stops at `max` tokens, never `max + 1`.
pub fn answer_full(tokens: usize, max: Option<u32>) -> bool {
    max.is_some_and(|max| tokens >= max as usize)
}

/// What llm says to an agent's request that is not an agent command.
pub const AGENTS_USE_JOBS: &str = "err agents use agent-start";

/// Whether llm serves `command` (a request's text) to the route with `badge`. The
/// person's commands (`act` with their conversation, `remember`, `new`, the app
/// rounds, `ask`, `script`, `tune` and the rest) are `kai`'s, and badge 0's: the
/// services that call llm with no agent's badge (`updated`, the Monitor window).
/// An agent's badge may send only `agent-*`, so no agent reads, plants or wipes the
/// person's conversation or stops their app round.
pub fn may_serve(badge: u64, command: &str) -> bool {
    badge == NO_AGENT || badge == KAI || command.starts_with("agent-")
}

/// What llm does with a request that comes while an agent's job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhileJob {
    /// Answered at once; the job goes on.
    Answer,
    /// The job stops, starts again from its prompt later, and the request is
    /// answered as any other.
    Stop,
}

/// What a request `text` on the route with `badge` does to agent job `running`,
/// which `owner`'s badge started (ADR 0013 section 2). Only the person's own
/// requests, and `agent-stop` of the running job by its own agent, stop it:
/// no agent's request stops another agent's job.
/// An agent's polls (`agent-take`, the 1 s planner turn), its other commands,
/// `warm`, `health` and `status` (the Monitor's, every second, and `maint`'s) are answered without
/// stopping it, as are requests an agent may not send: else each poll restarted
/// the job from its prompt and it never finished (bug hunt #19).
pub fn while_job(badge: u64, text: &str, running: u64, owner: u64) -> WhileJob {
    let command = text.split([' ', '\n']).next().unwrap_or("");
    // The person's quota commands ([`quota`]) are answered beside the job.
    if !may_serve(badge, text)
        || matches!(
            command,
            "warm" | "health" | "status" | "quota-set" | "quota-list"
        )
    {
        return WhileJob::Answer;
    }
    match parse(text) {
        Ok(Some(Command::Stop(ticket))) if ticket == running && badge == owner => WhileJob::Stop,
        Ok(Some(_)) | Err(_) => WhileJob::Answer,
        // Not an agent command: the person's, or badge 0's. An agent's badge
        // reaches here only with an unknown `agent-*` word, which is refused
        // without stopping another agent's job.
        Ok(None) if badge == NO_AGENT || badge == KAI => WhileJob::Stop,
        Ok(None) => WhileJob::Answer,
    }
}

/// The name of the agent with `badge`, if it is a built-in other than `kai`.
pub fn builtin_name(badge: u64) -> Option<&'static str> {
    BUILTIN
        .iter()
        .find(|(b, ..)| *b == badge)
        .map(|(_, name, _)| *name)
}

/// A refusal of the scheduler's, in the ADR's words, for agent `name`.
pub fn refusal_words(refusal: Refusal, name: &str) -> String {
    match refusal {
        Refusal::UnknownAgent => format!("{name} is not an agent llm knows"),
        Refusal::Empty => String::from("an empty request"),
        Refusal::TooLong { positions, max } => {
            format!("the request from {name} needs {positions} positions; it may hold {max}")
        }
        Refusal::OverQuota { used, .. } => format!("Over quota: {name} used {used} tokens today"),
        Refusal::QueueFull => format!("{name} has {MAX_QUEUED} requests waiting"),
    }
}

/// Why a request of agent `name`'s was ended, in the ADR's words.
pub fn end_words(end: End, name: &str) -> String {
    match end {
        End::Timeout => format!(
            "Timed out: the request from {name} ran over {} s",
            REQUEST_MS / 1_000
        ),
        End::OverQuota { used, budget } => refusal_words(Refusal::OverQuota { used, budget }, name),
    }
}

/// Who sent a request, as the kernel reports it (`RECV_H`): the process, and the
/// badge of the route it came through. Only the badge names the agent; the pid
/// only tells one run of it from the next ([`Jobs::handle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub pid: u64,
    pub badge: u64,
}

/// What a job holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub badge: u64,
    pub kind: Kind,
    pub request: String,
    /// An ask's most tokens of answer, if it named one (`max=`).
    pub max: Option<u32>,
    /// The scheduler's request while it waits or runs; none once it is done.
    pub queued: Option<RequestId>,
    /// Its reply, once done.
    pub done: Option<String>,
    /// The tokens it was charged ([`Jobs::charge`]), told with its answer.
    pub used: u32,
    /// The pid of the agent's process that started it: the run of the agent it
    /// is for, never who the agent is.
    pub pid: u64,
    /// When its answer was kept, in the loop's milliseconds.
    pub done_ms: u64,
    /// How long the work it keeps has run (ADR 0013 section 2's time per
    /// request): a run that gave way to the person's request and carried on later
    /// counts both, and one that starts again from its prompt
    /// ([`Jobs::from_prompt`]) counts from there. Past [`REQUEST_MS`] it ends
    /// ([`Jobs::next_job`]).
    pub ran_ms: u64,
}

/// Agents' jobs and the scheduler they wait in.
pub struct Jobs {
    sched: Scheduler,
    jobs: BTreeMap<u64, Job>,
    next_ticket: u64,
    /// The job the loop runs, its badge and when the run began: [`Jobs::next_job`]
    /// hands it out and [`Jobs::ran`] ends the run, charged even if the job was
    /// stopped meanwhile.
    running: Option<(u64, u64, u64)>,
    /// Each badge's pid: the run of the agent whose jobs these are.
    instances: BTreeMap<u64, u64>,
    /// The loop's last time, in milliseconds.
    now_ms: u64,
    /// Jobs' states out of their slots ([`kept`]), and since when each job's
    /// has been kept.
    kept: BTreeMap<u64, kept::Kept>,
    since: BTreeMap<u64, u64>,
    /// The pool's bytes, and whether a state may spill.
    pool_bytes: u64,
    spill: bool,
    /// The job whose answer gave way last: the one its slot holds.
    last_gave: Option<u64>,
    /// Each packaged agent's name, by badge ([`packaged`]).
    names: BTreeMap<u64, String>,
    /// The highest packaged badge ever added: one at or below it that
    /// `names` does not hold was retired, and never comes back.
    highest: u64,
    /// The lease the loop has handed out ([`lease`]), and the one it took back
    /// last, whose next check carries the block that ran past its last `go`.
    held: Option<lease::Held>,
    taken_back: Option<u64>,
    /// The lease a check ended past its tokens, with the tokens it was charged.
    ran_over: Option<(u64, u32)>,
}

impl Jobs {
    /// Jobs for the built-in agents, in a scheduler of `config`; `run` makes the
    /// tickets of this run of llm, so one from another run is unknown.
    pub fn new(config: Config, run: u64) -> Self {
        let mut sched = Scheduler::new(config);
        for (badge, _, class) in BUILTIN {
            sched.set_agent(Agent::builtin(AgentId(badge as u32), class, 1));
        }
        Self {
            sched,
            jobs: BTreeMap::new(),
            next_ticket: (run << 32) | 1,
            running: None,
            instances: BTreeMap::new(),
            now_ms: 0,
            kept: BTreeMap::new(),
            since: BTreeMap::new(),
            pool_bytes: u64::from(config.pool_mib) << 20,
            spill: config.spill,
            last_gave: None,
            names: BTreeMap::new(),
            highest: 0,
            held: None,
            taken_back: None,
            ran_over: None,
        }
    }

    /// The scheduler, for llm's loop to drive.
    pub fn scheduler(&mut self) -> &mut Scheduler {
        &mut self.sched
    }

    /// Job `ticket`, if any.
    pub fn job(&self, ticket: u64) -> Option<&Job> {
        self.jobs.get(&ticket)
    }

    /// The job to run next when the caller runs requests whole (slice 2a), as
    /// [`Scheduler::next_whole`] picks it: the highest class waiting first, then
    /// within it one that has waited over [`crate::AGING_MS`], else deficit round
    /// robin over tokens by each agent's weight (the built-ins' is 1: no manifest
    /// gives one yet). The person's requests never wait for it: the caller runs
    /// it only while none waits, and stops it when one comes, or when a job of a
    /// higher class comes ([`Jobs::outranked`]). The caller runs it, then says
    /// how with [`Jobs::ran`].
    ///
    /// An agent whose day is spent runs nothing more: its waiting jobs end with
    /// `ended Over quota: ...` at `now` (a new day starts its count again), as
    /// [`Scheduler::next`] ends a request (bug hunt 8, H8-10). A job that has run
    /// over [`REQUEST_MS`], over all its runs, ends with `ended Timed out: ...`.
    pub fn next_job(&mut self, now: Now) -> Option<(u64, &Job)> {
        self.now_ms = now.ms;
        self.end_over_quota(now);
        self.end_timed_out();
        // An answer that gave way and is held nowhere but its slot goes next in
        // its class, else a peer's job would overwrite it (F3's carry-on). The
        // slot holds the last one that gave way; an earlier one is gone from it.
        let first = self
            .last_gave
            .filter(|ticket| self.slot_only(*ticket, now.ms))
            .and_then(|ticket| self.jobs.get(&ticket)?.queued);
        let ticket = loop {
            let request = self.sched.next_whole(now.ms, first)?;
            match self.ticket_of(request) {
                Some(ticket) => break ticket,
                // No job holds it: it is no one's to run.
                None => self.sched.finish_whole(request),
            }
        };
        let job = &self.jobs[&ticket];
        self.running = Some((ticket, job.badge, now.ms));
        self.held = (job.kind == Kind::Lease).then(|| lease::Held::new(ticket, now.ms));
        Some((ticket, job))
    }

    /// Whether a job of a higher class than job `ticket`'s waits: the run of
    /// `ticket` stops at its next step's end and gives way to it, as to the
    /// person's request, and carries on (or starts again from its prompt) once
    /// no higher class waits (ADR 0013 section 2).
    pub fn outranked(&self, ticket: u64) -> bool {
        let Some(class) = self.jobs.get(&ticket).and_then(|job| self.class_of(job)) else {
            return false;
        };
        self.jobs
            .iter()
            .any(|(t, job)| *t != ticket && self.class_of(job).is_some_and(|c| c < class))
    }

    /// A waiting job's class: the one its request was made in, which the
    /// scheduler picks by. None once it no longer waits.
    fn class_of(&self, job: &Job) -> Option<Class> {
        self.sched.class_of_request(job.queued?)
    }

    /// Whether job `ticket`'s answer gave way and is held only in its slot as
    /// of `now_ms`: it waits, was kept nowhere else, and is not past its time.
    pub fn slot_only(&self, ticket: u64, now_ms: u64) -> bool {
        self.waits(ticket)
            && self.since.contains_key(&ticket)
            && !self.kept.contains_key(&ticket)
            && !self.expired(ticket, now_ms)
    }

    /// Whether any job waits to run.
    pub fn waiting(&self) -> bool {
        self.jobs.values().any(|job| job.queued.is_some())
    }

    /// The time job `ticket` may still run before it ends with a timeout.
    pub fn time_left_ms(&self, ticket: u64) -> u64 {
        self.jobs
            .get(&ticket)
            .map_or(0, |job| REQUEST_MS.saturating_sub(job.ran_ms))
    }

    /// Job `ticket`'s run, from [`Jobs::next_job`], starts from its prompt: what
    /// its earlier runs computed is thrown away, so their time no longer counts
    /// toward its [`REQUEST_MS`]. A job the person's requests stop again and
    /// again is not timed out for work it does not keep; the tokens those runs
    /// took stay charged to its agent's day ([`Jobs::ran`]).
    pub fn from_prompt(&mut self, ticket: u64) {
        if let Some(job) = self.jobs.get_mut(&ticket) {
            job.ran_ms = 0;
        }
        self.since.remove(&ticket);
    }

    /// Ends the waiting jobs that have run [`REQUEST_MS`] or more.
    fn end_timed_out(&mut self) {
        let over: alloc::vec::Vec<(RequestId, u64)> = self
            .jobs
            .values()
            .filter(|job| job.ran_ms >= REQUEST_MS)
            .filter_map(|job| Some((job.queued?, job.badge)))
            .collect();
        for (request, badge) in over {
            let name = &self.name_of(badge);
            self.ended(request, &end_words(End::Timeout, name));
        }
    }

    /// Ends the waiting jobs of every agent whose day is spent.
    fn end_over_quota(&mut self, now: Now) {
        let waiting: alloc::vec::Vec<(RequestId, u64)> = self
            .jobs
            .values()
            .filter_map(|job| Some((job.queued?, job.badge)))
            .collect();
        for (request, badge) in waiting {
            if let Some((used, budget)) = self.sched.over_quota(AgentId(badge as u32), now) {
                let name = &self.name_of(badge);
                let why = refusal_words(Refusal::OverQuota { used, budget }, name);
                self.ended(request, &why);
            }
        }
    }

    /// Job `ticket`, from [`Jobs::next_job`], ran and took `tokens`: they are
    /// charged to its agent's day whether or not it finished, since a run that
    /// gave way to a request decoded them too and starts again from its prompt
    /// (bug hunt 8, H8-9). `reply` is its answer, or `None` when it was
    /// interrupted and waits to run again. A job its agent stopped meanwhile is
    /// still charged, to the badge that ran it. The run's time, from
    /// [`Jobs::next_job`] to `now`, counts toward the job's [`REQUEST_MS`], and
    /// the tokens toward its agent's turns among its class ([`Jobs::next_job`]).
    pub fn ran(&mut self, ticket: u64, tokens: u32, now: Now, reply: Option<String>) {
        self.now_ms = now.ms;
        self.held = None;
        let (badge, began) = match self.running.take() {
            Some((running, badge, began)) if running == ticket => (Some(badge), Some(began)),
            _ => (self.jobs.get(&ticket).map(|job| job.badge), None),
        };
        let mut request = None;
        if let Some(job) = self.jobs.get_mut(&ticket) {
            job.used = job.used.saturating_add(tokens);
            let took = began.map_or(0, |began| now.ms.saturating_sub(began));
            job.ran_ms = job.ran_ms.saturating_add(took);
            request = job.queued;
        }
        if let Some(badge) = badge {
            let agent = AgentId(badge as u32);
            self.sched.charge_whole(agent, tokens, now);
            // Its turn among its class's agents is paid too (deficit round robin).
            self.sched.paid_whole(agent, request, tokens, now.ms);
        }
        if let Some(reply) = reply
            && let Some(request) = self.jobs.get(&ticket).and_then(|job| job.queued)
        {
            self.finish(request, reply);
        }
    }

    /// Counts what job `ticket` spent against its agent's day, and keeps it.
    pub fn charge(&mut self, ticket: u64, tokens: u32, now: Now) {
        if let Some(job) = self.jobs.get_mut(&ticket) {
            job.used = job.used.saturating_add(tokens);
            let agent = AgentId(job.badge as u32);
            self.sched.charge_whole(agent, tokens, now);
        }
    }

    /// The ticket whose scheduler request is `request`.
    pub fn ticket_of(&self, request: RequestId) -> Option<u64> {
        self.jobs
            .iter()
            .find(|(_, job)| job.queued == Some(request))
            .map(|(ticket, _)| *ticket)
    }

    /// Answers agent command `command` from `caller`, known by its route's badge
    /// alone. `prompt_tokens` is what the request's prompt takes, and `max_new` what
    /// its answer may, both the engine's.
    pub fn handle(
        &mut self,
        caller: Caller,
        command: Command<'_>,
        prompt_tokens: u32,
        max_new: u32,
        now: Now,
    ) -> String {
        let badge = caller.badge;
        self.now_ms = now.ms;
        match command {
            Command::Start { kind, request, max } => {
                self.new_instance(caller);
                let max_new = max.map_or(max_new, |max| max.min(max_new));
                let reply = self.start(caller, kind, request, prompt_tokens, max_new, now);
                // The job keeps its own most tokens, which llm's run holds it to.
                if let Some(ticket) = reply.strip_prefix("ok ").and_then(|t| t.parse().ok())
                    && let Some(job) = self.jobs.get_mut(&ticket)
                {
                    job.max = max;
                }
                reply
            }
            Command::Take(ticket) => self.take(badge, ticket),
            Command::Lease { ticket, tokens } => self.lease_check(badge, ticket, tokens, now),
            Command::Stop(ticket) => self.stop(badge, ticket),
            Command::Add {
                badge: added,
                manifest,
            } => self.add(badge, added, manifest),
            Command::Retire(retired) => self.retire_packaged(badge, retired),
        }
    }

    /// A job started by a new run of the agent on `caller`'s badge (a pid other
    /// than its last one) ends the old run's jobs: their answers are for a process
    /// that is gone, and would hold the badge's places (bug hunt 8, H8-11). A
    /// restarted agent has no tickets, so it starts before it takes or stops; a
    /// take or stop from another pid is the badge's as before.
    fn new_instance(&mut self, caller: Caller) {
        if caller.badge == NO_AGENT || caller.badge == KAI {
            return;
        }
        if self.instances.insert(caller.badge, caller.pid) == Some(caller.pid) {
            return;
        }
        let old: alloc::vec::Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.badge == caller.badge && job.pid != caller.pid)
            .map(|(ticket, _)| *ticket)
            .collect();
        for ticket in old {
            self.drop_job(ticket);
        }
    }

    /// Drops job `ticket`, and its scheduler request if it waits.
    fn drop_job(&mut self, ticket: u64) {
        if let Some(job) = self.jobs.remove(&ticket)
            && let Some(id) = job.queued
        {
            self.sched.finish_whole(id);
        }
    }

    /// Drops `badge`'s answers left untaken for [`UNTAKEN_MS`].
    fn drop_untaken(&mut self, badge: u64) {
        let now = self.now_ms;
        self.jobs.retain(|_, job| {
            job.badge != badge || job.done.is_none() || now.saturating_sub(job.done_ms) < UNTAKEN_MS
        });
    }

    fn start(
        &mut self,
        caller: Caller,
        kind: Kind,
        request: &str,
        prompt_tokens: u32,
        max_new: u32,
        now: Now,
    ) -> String {
        let badge = caller.badge;
        if badge == NO_AGENT || badge == KAI {
            return String::from("err the person's requests and services' are not agent jobs");
        }
        let name = &self.name_of(badge);
        if let Some(refused) = self.lease_refused(badge, kind) {
            return refused;
        }
        self.drop_untaken(badge);
        if self.jobs.values().filter(|job| job.badge == badge).count() >= MAX_JOBS {
            return format!("err {}", refusal_words(Refusal::QueueFull, name));
        }
        let ask = Ask {
            agent: AgentId(badge as u32),
            prompt_tokens,
            max_new_tokens: max_new,
            shape: kind.shape(),
        };
        let queued = match u32::try_from(badge) {
            Ok(_) => self.sched.submit(ask, now),
            Err(_) => Err(Refusal::UnknownAgent),
        };
        match queued {
            Ok(id) => {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                self.jobs.insert(
                    ticket,
                    Job {
                        badge,
                        kind,
                        request: String::from(request),
                        max: None,
                        queued: Some(id),
                        done: None,
                        used: 0,
                        pid: caller.pid,
                        done_ms: 0,
                        ran_ms: 0,
                    },
                );
                format!("ok {ticket}")
            }
            Err(refusal) => format!("err {}", refusal_words(refusal, name)),
        }
    }

    /// The job `ticket` if `badge` started it.
    fn mine(&self, badge: u64, ticket: u64) -> Option<&Job> {
        self.jobs.get(&ticket).filter(|job| job.badge == badge)
    }

    fn take(&mut self, badge: u64, ticket: u64) -> String {
        match self.mine(badge, ticket).map(|job| job.done.is_some()) {
            None => String::from("ended unknown ticket"),
            Some(false) => String::from("pending"),
            Some(true) => self
                .jobs
                .remove(&ticket)
                .and_then(|job| match job.used {
                    0 => job.done,
                    used => job.done.map(|done| format!("used {used} {done}")),
                })
                .unwrap_or_default(),
        }
    }

    fn stop(&mut self, badge: u64, ticket: u64) -> String {
        if self.mine(badge, ticket).is_some() {
            self.drop_job(ticket);
        }
        String::from("ok")
    }

    /// The loop's answer for scheduler request `request`: its reply, kept for
    /// `agent-take`. The scheduler is told the request is over.
    pub fn finish(&mut self, request: RequestId, reply: String) {
        self.sched.finish_whole(request);
        if let Some(ticket) = self.ticket_of(request)
            && let Some(job) = self.jobs.get_mut(&ticket)
        {
            job.queued = None;
            job.done = Some(reply);
            job.done_ms = self.now_ms;
        }
    }

    /// The scheduler ended `request` (a timeout, the day's budget): its job is done
    /// with `ended <why>`.
    pub fn ended(&mut self, request: RequestId, why: &str) {
        self.finish(request, format!("ended {why}"));
    }
}

#[cfg(test)]
mod lease_tests;
#[cfg(test)]
mod packaged_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turns_tests;

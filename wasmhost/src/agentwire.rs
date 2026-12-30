//! What comphost sends for an agent, and what it makes of the answers (ADR
//! 0013 sections 1-3 and 6; row P3). Pure text, so the host tests hold it.
//!
//! - **Two routes, the kernel's.** A request goes to [`Route::Llm`] or
//!   [`Route::Shell`], picked here by what kind of request it is, never by
//!   anything the agent wrote: comphost holds one route to each, and the
//!   kernel stamps the agent's badge on both. Nothing an agent sends names a
//!   route, a badge or an agent.
//! - **The model** is `agent-start ask <text>` on llm's route, then
//!   `agent-take <ticket>` until it is answered: the scheduler's queue, the
//!   agent's class and its manifest's budgets (`agentsched::jobs`).
//! - **Effects and memory** are `agent-step` on the shell's route, so each
//!   meets the one door (`agentid::Roster::admit`) under the manifest's
//!   `actions` before any tier. An effect is `agent-step effect <row> <WAVE
//!   arguments>`, which the shell admits by the row's name before it reads the
//!   arguments; a memory request is the memory row's act call, held by the
//!   shell to the agent's own scope and its `memory` line.
//! - **Answers that do not parse** are the agent's error, never a panic.

use crate::agent::{AgentRequest, MAX_LIMIT};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Which of comphost's two badged routes a request goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Llm,
    Shell,
}

/// The most a request may be: one message.
pub const MAX_REQUEST: usize = kabi::MAX_MESSAGE;

/// What the parse of a reply that is none of the expected ones says.
pub const UNPARSED: &str = "the answer did not parse";

/// The first message for agent request `request`, and its route; or the
/// answer it gets at once, when it cannot be sent.
pub fn send(request: &AgentRequest) -> Result<(Route, String), String> {
    let (route, text) = match request {
        // Its most tokens go with it: llm's run ends the answer there.
        AgentRequest::Prompt {
            text, max_tokens, ..
        } => (
            Route::Llm,
            format!("agent-start ask max={max_tokens} {text}"),
        ),
        AgentRequest::Search { query, .. } => (
            Route::Shell,
            step(&call("memory_search", &[("query", json_text(query))])),
        ),
        AgentRequest::Remember { text, .. } => (
            Route::Shell,
            step(&call("memory_remember", &[("text", json_text(text))])),
        ),
        AgentRequest::Forget { id, .. } => (
            Route::Shell,
            step(&call("memory_forget", &[("id", id.to_string())])),
        ),
    };
    match text.len() <= MAX_REQUEST {
        true => Ok((route, text)),
        false => Err(String::from("the request is over one message")),
    }
}

/// The message for a `kai:app` effect `call(name, args)`, on the shell's
/// route: `None` for a name no row could have, or arguments with a raw line
/// break, which one message line cannot carry unchanged (it is refused
/// unsent; a WAVE string writes a line break as `\n`).
pub fn effect(name: &str, args: &str) -> Option<String> {
    let plain = !name.is_empty()
        && name.len() <= livecore::txn::MAX_EFFECT_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    let one_line = !args.contains(['\n', '\r']);
    let text = format!("agent-step effect {name} {args}");
    (plain && one_line && text.len() <= MAX_REQUEST).then_some(text)
}

/// The message that asks llm for job `ticket`'s answer.
pub fn take(ticket: u64) -> String {
    format!("agent-take {ticket}")
}

/// The message that asks the shell what came of asked step `id`.
pub fn wait(id: u64) -> String {
    format!("agent-step wait {id}")
}

fn step(call: &str) -> String {
    format!("agent-step {call}")
}

/// An act call, `{"name":…,"arguments":{…}}`, from arguments already JSON.
fn call(name: &str, args: &[(&str, String)]) -> String {
    let args: Vec<String> = args
        .iter()
        .map(|(key, value)| format!("{}:{value}", json_text(key)))
        .collect();
    format!(
        "{{\"name\":{},\"arguments\":{{{}}}}}",
        json_text(name),
        args.join(",")
    )
}

/// `text` as a JSON string.
fn json_text(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// llm's answer to `agent-start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    /// Queued as job `ticket`: take it later.
    Ticket(u64),
    /// llm cannot take it now (`busy …`, an app round): start it again later.
    Busy,
    /// Refused, with why, or an answer that did not parse.
    Refused(String),
}

/// What llm's answer to `agent-start` says.
pub fn started(reply: &str) -> Started {
    if reply.starts_with("busy ") {
        return Started::Busy;
    }
    if let Some(why) = reply.strip_prefix("err ") {
        return Started::Refused(why.to_string());
    }
    match reply.strip_prefix("ok ").and_then(|t| t.parse().ok()) {
        Some(ticket) => Started::Ticket(ticket),
        None => Started::Refused(String::from(UNPARSED)),
    }
}

/// llm's answer to `agent-take`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Taken {
    /// Not yet: take again later.
    Pending,
    /// The model's answer, or why it ended.
    Done(Result<String, String>),
}

/// What llm's answer to `agent-take` says, as `goalcore::planner` reads it:
/// `pending`, or `busy …` while llm cannot answer, is not yet; else the job's
/// reply, after `used <n> ` when llm charged it: `ok <answer>`, `err <why>`,
/// or `ended <why>` (a time-out, a spent day, an unknown ticket).
pub fn taken(reply: &str) -> Taken {
    if reply == "pending" || reply.starts_with("busy ") {
        return Taken::Pending;
    }
    let reply = reply
        .strip_prefix("used ")
        .and_then(|rest| rest.split_once(' '))
        .filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(reply, |(_, reply)| reply);
    let done = match (reply.strip_prefix("ok "), reply.strip_prefix("err ")) {
        (Some(answer), _) => Ok(answer.to_string()),
        (None, Some(why)) => Err(why.to_string()),
        _ => match reply.strip_prefix("ended ") {
            Some(why) => Err(why.to_string()),
            None => Err(String::from(UNPARSED)),
        },
    };
    Taken::Done(done)
}

/// The shell's answer to an `agent-step`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stepped {
    /// It ran, or was refused or failed, with the shell's words.
    Done(Result<String, String>),
    /// It is on the person's card as step `id`: `agent-step wait <id>` later.
    Asked(u64),
    /// Still on the card.
    Waiting,
    /// The person's own question is up: step again later.
    Busy,
}

/// What the shell's answer to an `agent-step` says.
pub fn stepped(reply: &str) -> Stepped {
    let (ok, rest) = match (reply.strip_prefix("ok "), reply.strip_prefix("err ")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        _ => return Stepped::Done(Err(String::from(UNPARSED))),
    };
    if !ok && rest.starts_with("busy:") {
        return Stepped::Busy;
    }
    if ok && let Some(id) = rest.strip_prefix("asked ") {
        return match id.split(':').next().and_then(|id| id.parse().ok()) {
            Some(id) => Stepped::Asked(id),
            None => Stepped::Done(Err(String::from(UNPARSED))),
        };
    }
    if ok && rest.starts_with("waiting #") {
        return Stepped::Waiting;
    }
    // `<tier> #<id>: <words>`, or the words alone.
    let words = rest
        .split_once(": ")
        .filter(|(head, _)| head.contains(" #") || head.starts_with("ran #"))
        .map_or(rest, |(_, words)| words);
    match ok {
        true => Stepped::Done(Ok(words.to_string())),
        false => Stepped::Done(Err(words.to_string())),
    }
}

/// A `memory_list` or `memory_search` step's words as the agent's entries,
/// at most `limit` (`kai:agent/memory`'s `search`). The memory row takes no
/// limit (giving it one would change the act model's registry), so the limit
/// is the reader's: the lines past it are not read, and a long reply the
/// shell cut is no error.
pub fn found(words: &str, limit: u32) -> Result<Vec<(u64, String)>, String> {
    let mut entries = Vec::new();
    for line in words.lines().take(limit.min(MAX_LIMIT) as usize) {
        let Some((id, text)) = line
            .strip_prefix("memory ")
            .and_then(|rest| rest.split_once(": "))
            .and_then(|(id, text)| Some((id.parse::<u64>().ok()?, text)))
        else {
            // The shell's words for none.
            if entries.is_empty() && !line.starts_with("memory ") {
                return Ok(Vec::new());
            }
            return Err(String::from(UNPARSED));
        };
        if entries.len() < limit.min(MAX_LIMIT) as usize {
            entries.push((id, text.to_string()));
        }
    }
    Ok(entries)
}

/// A `memory_remember` step's words as the new memory's id.
pub fn remembered(words: &str) -> Result<u64, String> {
    words
        .split_once("(memory ")
        .and_then(|(_, rest)| rest.split(')').next())
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| String::from(UNPARSED))
}

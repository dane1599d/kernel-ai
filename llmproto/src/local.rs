//! Requests answered by Kernel AI's own engine ([`infer`]), worked out the same
//! way by the llm service inside the OS and by xtask on the host, so what xtask
//! measures and checks is what ships.
//!
//! `ask` and `:why` decode greedily. A script is decoded with
//! [`script::TEMPERATURE`] and [`script::SEED`] under [`SCRIPT_SHAPE`], the JSON
//! envelope a server's `response_format` asks for, so an answer the model closes
//! always parses. Past one of [`script`]'s limits it is refused with the reason
//! [`script::answer`] would give a server's answer, which the shell sends back for
//! a repair; one that runs out of tokens is cut off, and one that fills the
//! context is a local error. The shell checks every answer again and runs it by
//! its tier, as it does a server's: at once for a read or an undoable change,
//! after a yes otherwise (ADR 0002 D2).

use crate::chat::{self, Completion, Role};
use crate::script::{self, Answer, AnswerError, ScriptRequest, TextLimits};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use infer::chat::{Ending, Engine, Step, Turn};
use infer::json::{Choice, Field, Limit, Overflow, Shape};
use infer::{Next, Sampler};

/// [`script::check_text`]'s limits, which it applies once the end is trimmed,
/// and [`script::check_reply`]'s, which it applies to the summary trimmed at both
/// ends: the longer of the summary's two limits, since the field cannot know yet
/// whether the script was empty. [`script::answer`] holds a script's summary to
/// the shorter one.
const SCRIPT_FIELDS: [Field; 2] = fields(script::SCRIPT_LIMITS);
/// [`SCRIPT_FIELDS`] with an app's script limits.
const APP_FIELDS: [Field; 2] = fields(script::APP_LIMITS);

const fn fields(limits: TextLimits) -> [Field; 2] {
    [
        Field {
            name: "script",
            max_chars: limits.bytes,
            max_lines: limits.lines,
            max_line_chars: limits.line_chars,
            trim_start: false,
            hard: false,
        },
        Field {
            name: "summary",
            max_chars: script::REPLY_MAX_CHARS,
            max_lines: 1,
            max_line_chars: script::REPLY_MAX_CHARS,
            trim_start: true,
            hard: false,
        },
    ]
}

/// `{"script":"...","summary":"..."}`, script first so the summary is written
/// knowing the code, as [`script::response_format`] asks a server.
pub const SCRIPT_SHAPE: Shape<'static> = Shape {
    fields: &SCRIPT_FIELDS,
    choices: &[],
    // The literals between fields go as one block (jump-forward). They take the
    // tokenizer's own split, which may differ from the model's picks, so an
    // answer can differ from step decoding's; it is the same from a warm cache or
    // a fresh one and on every tier. S02-1 measures the effect on accuracy.
    jump_forward: true,
};

/// [`SCRIPT_SHAPE`] for an app's `main.c`.
pub const APP_SHAPE: Shape<'static> = Shape {
    fields: &APP_FIELDS,
    choices: &[],
    jump_forward: true,
};

/// One string field whose limits do not apply: the shape makes it a choice.
const fn chosen(name: &'static str) -> Field {
    Field {
        name,
        max_chars: 1,
        max_lines: 1,
        max_line_chars: 1,
        trim_start: false,
        hard: false,
    }
}

/// `tune`'s answer, in [`crate::tune::FIELD_ORDER`]: a one-line reason of at
/// most 160 characters (the reader trims both ends), then the enums.
const TUNE_FIELDS: [Field; 4] = [
    Field {
        name: "reason",
        max_chars: crate::tune::REASON_MAX_CHARS,
        max_lines: 1,
        max_line_chars: crate::tune::REASON_MAX_CHARS,
        trim_start: true,
        hard: true,
    },
    chosen("policy"),
    chosen("preset"),
    chosen("background"),
];
const POLICIES: [&str; 4] = ["interactive", "round-robin", "classes", "responsive"];
const PRESETS: [&str; 2] = ["gentle", "firm"];

/// The system prompts the llm service sends a local model, for a generated test
/// model whose vocabulary is trained on them (`infer::fixture::local_script`).
pub fn system_prompts() -> String {
    [
        script::system_prompt().as_str(),
        crate::explain::SYSTEM_PROMPT,
        chat::ASK_SYSTEM_PROMPT,
    ]
    .join("\n")
}

/// A request's conversation as the engine's turns.
pub fn turns(request: &chat::Request) -> Vec<Turn<'_>> {
    request
        .messages
        .iter()
        .map(|message| {
            let role = match message.role {
                Role::System => infer::chat::Role::System,
                Role::User => infer::chat::Role::User,
                Role::Assistant => infer::chat::Role::Assistant,
            };
            Turn::new(role, &message.content)
        })
        .collect()
}

/// The engine's greedy answer to `request`, which `on_step` may cut short.
pub fn complete(
    engine: &mut Engine<'_>,
    request: &chat::Request,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Completion, infer::Error> {
    let reply = engine.reply(
        &turns(request),
        request.max_tokens as usize,
        &mut Sampler::greedy(),
        None,
        on_step,
    )?;
    Ok(Completion {
        text: reply.text(),
        cut_off: reply.cut_off(),
    })
}

/// A script for `request`, from the same conversation a server gets
/// ([`script::request`]), checked by [`script::answer`]. `on_step` stops it only
/// when time is up.
pub fn script(
    engine: &mut Engine<'_>,
    request: &ScriptRequest,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    script_with(engine, request, true, on_step)
}

/// [`script`], with the `/no_think` tag only when `no_think` (see
/// [`script::request_with`]).
pub fn script_with(
    engine: &mut Engine<'_>,
    request: &ScriptRequest,
    no_think: bool,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    let repair = request
        .repair
        .as_ref()
        .map(|(script, error)| script::Repair { script, error });
    let asked = script::request_with(&request.request, repair, no_think);
    enveloped(engine, &asked, on_step)
}

/// A Kai C program for `request` (ADR 0012, spike S12-2): the `c-1` card's
/// conversation ([`crate::program::request`]), decoded as a script is, under
/// [`SCRIPT_SHAPE`], and checked by [`script::answer`].
pub fn program(
    engine: &mut Engine<'_>,
    request: &ScriptRequest,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    let repair = request
        .repair
        .as_ref()
        .map(|(script, error)| script::Repair { script, error });
    let asked = crate::program::request(&request.request, repair);
    enveloped(engine, &asked, on_step)
}

/// A window app's `main.c` for `request` (plan "Kai builds apps"): the
/// `c-app-1` card's conversation ([`crate::app::request`]), under
/// [`APP_SHAPE`], and checked under [`script::APP_LIMITS`].
pub fn app(
    engine: &mut Engine<'_>,
    request: &ScriptRequest,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    let repair = request
        .repair
        .as_ref()
        .map(|(script, error)| script::Repair { script, error });
    let asked = crate::app::request(&request.request, repair);
    enveloped_within(engine, &asked, &APP_SHAPE, script::APP_LIMITS, on_step)
}

/// `asked`'s answer in the script envelope, seeded, under [`SCRIPT_SHAPE`].
fn enveloped(
    engine: &mut Engine<'_>,
    asked: &chat::Request,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    enveloped_within(engine, asked, &SCRIPT_SHAPE, script::SCRIPT_LIMITS, on_step)
}

/// [`enveloped`] under `shape`, its script held to `limits`.
fn enveloped_within(
    engine: &mut Engine<'_>,
    asked: &chat::Request,
    shape: &Shape<'_>,
    limits: TextLimits,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Answer, AnswerError> {
    let mut sampler = Sampler::seeded(script::TEMPERATURE, script::SEED);
    let reply = engine
        .reply(
            &turns(asked),
            asked.max_tokens as usize,
            &mut sampler,
            Some(shape),
            on_step,
        )
        .map_err(|error| AnswerError::Local(describe(&error)))?;
    match reply.ending {
        Ending::Stopped => Err(AnswerError::Local(String::from(
            "it ran out of time before the script was complete",
        ))),
        Ending::Overflow(overflow) => Err(AnswerError::Rejected(past(&overflow, limits))),
        // A repair of a long script can leave the answer too little of the
        // context; that is no token limit, so it is said as it is.
        Ending::ContextFull => Err(AnswerError::Local(String::from(
            "the conversation filled the model's context",
        ))),
        _ => script::answer_within(
            &Completion {
                text: reply.text(),
                cut_off: reply.cut_off(),
            },
            limits,
        ),
    }
}

/// Computes the script system prompt into `engine`'s cache, so the next script
/// request starts from it instead of paying for it inside its own time limit.
/// It answers the system turn alone with one token, which the next request's
/// user turn replaces. `on_step` may stop it early; the keys and values computed
/// by then stay in the cache.
pub fn warm(
    engine: &mut Engine<'_>,
    on_step: impl FnMut(Step) -> Next,
) -> Result<(), infer::Error> {
    let system = script::system_prompt();
    let turns = [Turn::new(infer::chat::Role::System, &system)];
    engine
        .reply(&turns, 1, &mut Sampler::greedy(), None, on_step)
        .map(|_| ())
}

/// [`warm`] for C programs: the `c-1` card's system prompt into the cache, so
/// the next [`program`] computes only its request. The shell asks for it at
/// `c>` (`warm-lang c`).
pub fn warm_program(
    engine: &mut Engine<'_>,
    on_step: impl FnMut(Step) -> Next,
) -> Result<(), infer::Error> {
    let system = crate::program::system_prompt();
    let turns = [Turn::new(infer::chat::Role::System, &system)];
    engine
        .reply(&turns, 1, &mut Sampler::greedy(), None, on_step)
        .map(|_| ())
}

/// Fills the slot in use from a `kai-kv 1` file read from `input`, for the
/// script system prompt [`warm`] computes: the positions a script request will
/// reuse, or why the file was refused (the slot is then empty).
pub fn restore(
    engine: &mut Engine<'_>,
    key: &infer::segments::Key,
    input: &mut dyn FnMut(&mut [u8]) -> bool,
) -> Result<usize, infer::segments::Refused> {
    let system = script::system_prompt();
    let turns = [Turn::new(infer::chat::Role::System, &system)];
    engine.restore_slot(key, &turns, input)
}

/// The script system prompt's `pack_id`, for its `kai-kv 1` file's key.
pub fn script_pack_id() -> u64 {
    crate::pack::pack_id(crate::pack::Format::M8, "", &script::system_prompt())
}

/// The model's answer to a `tune` request, greedy, under part 1's schema: the
/// reason, `action`, `policy` and `preset` as enums, and `background` a list of
/// at most 8 of the names the request may label. The shell checks it again with
/// [`crate::tune::decide`]; a reason past its limit ends the answer, which the
/// reader then refuses, so it changes nothing.
pub fn tune(
    engine: &mut Engine<'_>,
    request: &crate::tune::TuneRequest,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Completion, infer::Error> {
    let names: Vec<&str> = request
        .labelable
        .iter()
        .map(String::as_str)
        .take(infer::json::MAX_WORDS)
        .collect();
    let choices = [
        Choice {
            field: 1,
            words: &POLICIES,
            list: None,
        },
        Choice {
            field: 2,
            words: &PRESETS,
            list: None,
        },
        Choice {
            field: 3,
            words: &names,
            list: Some(crate::tune::MAX_BACKGROUND),
        },
    ];
    let shape = Shape {
        fields: &TUNE_FIELDS,
        choices: &choices,
        // Off, so `tune` answers stay the ones M10's recording and `tune check`
        // were made with.
        jump_forward: false,
    };
    let asked = request.chat();
    let reply = engine.reply(
        &turns(&asked),
        asked.max_tokens as usize,
        &mut Sampler::greedy(),
        Some(&shape),
        on_step,
    )?;
    Ok(Completion {
        text: reply.text(),
        cut_off: reply.cut_off() || matches!(reply.ending, Ending::Stopped),
    })
}

/// The `answer` field of a `query`: one line of at most
/// [`crate::query::MAX_SHORT_CHARS`], whose limit steers, or a choice.
const QUERY_FIELDS: [Field; 1] = [Field {
    name: "answer",
    max_chars: crate::query::MAX_SHORT_CHARS,
    max_lines: 1,
    max_line_chars: crate::query::MAX_SHORT_CHARS,
    trim_start: true,
    hard: true,
}];

/// The model's answer to a `query`, greedy, under its kind's shape: one of the
/// words for `Bool` and `Enum`, one short line for `Short`. The data is cut to
/// what the context holds with the answer's room (bytes are not tokens: a table
/// of digits takes one a byte). The caller checks the answer again with
/// [`crate::query::answer`].
pub fn query(
    engine: &mut Engine<'_>,
    request: &crate::query::QueryRequest,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Completion, infer::Error> {
    request
        .check()
        .map_err(|_| infer::Error::Shape("a query that fails its own check"))?;
    let request = &query_within(engine, request);
    let words = request.kind.words();
    let choice = words.as_deref().map(|words| Choice {
        field: 0,
        words,
        list: None,
    });
    let shape = Shape {
        fields: &QUERY_FIELDS,
        choices: choice.as_slice(),
        jump_forward: true,
    };
    let asked = request.chat();
    let reply = engine.reply(
        &turns(&asked),
        asked.max_tokens as usize,
        &mut Sampler::greedy(),
        Some(&shape),
        on_step,
    )?;
    Ok(Completion {
        text: reply.text(),
        cut_off: reply.cut_off() || matches!(reply.ending, Ending::Stopped),
    })
}

/// `request` with its data cut, on a character, to the most whose prompt
/// leaves the answer its room in the engine's context.
pub(crate) fn query_within(
    engine: &Engine<'_>,
    request: &crate::query::QueryRequest,
) -> crate::query::QueryRequest {
    let room = engine.about().context;
    let fits = |r: &crate::query::QueryRequest| {
        engine.conversation_tokens(&turns(&r.chat())) + r.chat().max_tokens as usize <= room
    };
    if fits(request) {
        return request.clone();
    }
    // The most bytes that fit, by halving: the prompt's tokens grow with them.
    let (mut lo, mut hi) = (0, request.data.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        match fits(&request.cut_to(mid)) {
            true => lo = mid,
            false => hi = mid - 1,
        }
    }
    request.cut_to(lo)
}

/// Why an answer that went past a limit is refused, in [`script::check_text`]'s
/// and [`script::check_summary`]'s words where they can be: the counts they
/// quote are not known when the answer stops.
fn past(overflow: &Overflow, limits: TextLimits) -> String {
    match (overflow.field, overflow.limit) {
        (0, Limit::Chars) => format!("the script is longer than {} bytes", limits.bytes),
        (0, Limit::Lines) => format!("the script has more than {} lines", limits.lines),
        (0, Limit::LineChars) => format!(
            "line {} is longer than {} characters",
            overflow.line, limits.line_chars
        ),
        (_, Limit::Lines) => String::from("the summary must be one line of plain text"),
        _ => format!(
            "the summary is longer than {} characters",
            script::REPLY_MAX_CHARS
        ),
    }
}

/// What went wrong in the engine, in plain words.
pub fn describe(error: &infer::Error) -> String {
    match error {
        infer::Error::ContextFull => "the request is too long for the model's context".into(),
        infer::Error::NoRoom => "the request leaves the model no room to answer".into(),
        other => other.to_string(),
    }
}

pub mod act;
pub mod forget;
mod partway;
pub use partway::{Partway, Run, complete_from};

#[cfg(test)]
mod tests;

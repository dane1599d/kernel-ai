//! `test=mem-forgets` (row M2 of `docs/plans/agents-os.md`, "forgetting
//! really forgets"): once a memory is forgotten, the next request llm sends
//! the model carries none of its words, in its State line or in history, for
//! `memory_forget` and for forget-all. The mock model answers [`PROBE`] with
//! where the request it received held their word, never the word itself
//! (`xtask/src/mock_llm/recall.rs`).
//!
//! 1. The person's line keeps memory 1, [`BIKE`]. Its turn reaches llm
//!    scrubbed, with no words (M2 part 1), so [`ECHO`]'s answer puts the word
//!    in history, as a model repeating its State line would; [`PROBE`]'s
//!    request then holds it in its State and in history.
//! 2. `forget memory 1`: the next [`PROBE`] holds it nowhere.
//! 3. [`BIKE`] and [`BOAT`] kept again, and [`ECHO`] typed in the Terminal,
//!    which shows the answer: [`PROBE`] holds the word in both again.
//! 4. [`FORGET_ALL`], typed in the Terminal, asks on desktop's card; its
//!    harness's `y` forgets both, and the next [`PROBE`] holds it nowhere.
//!
//! The kernel's log book (`:log`, `shellcore::unlog`): once [`BIKE`] is
//! kept it holds the word in no line, its row's request masked; after
//! [`ECHO`] and [`PROBE`] it holds it, the model having repeated the memory;
//! after `forget memory 1`, and after forget-all, it holds it in no line
//! again. Serial keeps what it got.
//!
//! This is the server's half: what llm sends after `new`. With the mock, llm
//! runs no engine, so the engine's half (each of the person's KV slots kept to
//! its prefix and zeroed past it) is host-tested alone
//! (`llmproto/src/local/forget.rs`, `infer/src/cache_tests.rs`).

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::app_editor_files_tests::shell;
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::{ask_box, input, log, process, terminal, threads};
use alloc::string::String;

const CASE: &str = "mem-forgets";
/// The mock's probe (`mock_llm::recall::PROBE`); both memories hold its
/// watched word, "Zephyrine".
const PROBE: &str = "what is my bike called";
/// The mock's echo (`mock_llm::recall::ECHO`), answered with the word.
const ECHO: &str = "tell me about my bike";
const ECHOED: &str = "ok Your bike is called";
const BIKE: &str = "remember that my bike is called Zephyrine";
const BOAT: &str = "remember that my boat is called Zephyrine";
const FORGET_ALL: &str = "forget all my memories";
const LIST: &str = "what do you remember about me";
const NOTHING: &str = "ok Kai remembers nothing yet";
/// The probe's answers, as the mock words them.
const SEEN: &str = "ok The request held the watched word in its State and history.";
const UNSEEN: &str = "ok The request held the watched word nowhere.";
/// `y` down and up: a card's first arms it, the second answers it.
const YES: [u8; 2] = [0x15, 0x95];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
const KEY_MS: u64 = 1_000;
const MAX_YES: usize = 5;
/// How long the card, and the forget after its yes, have.
const CARD_MS: u64 = 60_000;
const POLL_MS: u64 = 250;

/// The word the memories hold, which no line of the log book may keep.
const WORD: &str = "Zephyrine";

/// The log book holds [`WORD`] nowhere, and shows masked lines in its place.
fn log_book_clean(when: &str) -> Result<(), &'static str> {
    if crate::logbook::holds(WORD) {
        crate::logbook::show(termcore::logbook::LINES);
        return Err("mem-forgets: the log book kept a memory's word");
    }
    if !crate::logbook::holds(termcore::logbook::HIDDEN) {
        return Err("mem-forgets: the log book shows no masked line");
    }
    log!("{CASE}: {when}, the log book held the word in no line");
    Ok(())
}

/// The log book holds [`WORD`]: a request in which the model saw a memory is
/// readable while the memory is kept.
fn log_book_readable() -> Result<(), &'static str> {
    if !crate::logbook::holds(WORD) {
        return Err("mem-forgets: the log book masked a request before any forget");
    }
    log!("{CASE}: with the memory kept, the model's answer was readable in the log book");
    Ok(())
}

/// The shell's answer to `line`, which must start with `want`.
fn expect(line: &str, want: &str) -> Result<String, &'static str> {
    let reply = shell(line)?;
    log!("{CASE}: {line:?} answered {:?}", reply.trim_end());
    match reply.starts_with(want) {
        true => Ok(reply),
        false => Err("mem-forgets: a line got the wrong answer"),
    }
}

/// [`PROBE`], whose answer must be `want`.
fn probe(want: &str) -> Result<(), &'static str> {
    let reply = shell(PROBE)?;
    log!("{CASE}: the probe answered {:?}", reply.trim_end());
    match reply.trim_end() == want {
        true => Ok(()),
        false => {
            Err("mem-forgets: the model's request held the word where it should not, or lost it")
        }
    }
}

/// Polls `done` every [`POLL_MS`] for `ms`.
fn until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..ms / POLL_MS {
        if done() {
            return true;
        }
        threads::sleep_ms(POLL_MS);
    }
    done()
}

/// `y` on the card, past its settle time, until it goes.
fn yes() -> Result<(), &'static str> {
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_YES {
        for _ in 0..2 {
            type_keys(&YES);
            if until(KEY_MS, || !ask_box::shown()) {
                return Ok(());
            }
        }
    }
    Err("mem-forgets: y on the card did not answer it")
}

pub fn check() -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait(CASE, "desktop and term", || {
        claim::showing() && ask_box::alive() && !process::named("term").is_empty()
    })?;
    expect(BIKE, "ok Kai will remember that (memory 1)")?;
    log_book_clean("with the memory kept")?;
    expect(ECHO, ECHOED)?;
    probe(SEEN)?;
    log!("{CASE}: a kept memory's word reached the model in the State line and history");
    log_book_readable()?;
    expect("forget memory 1", "ok Memory 1 forgotten")?;
    probe(UNSEEN)?;
    log!("{CASE}: after memory_forget, the model's next request held the word nowhere");
    log_book_clean("after memory_forget")?;

    // From here on, the log book must still hold every line at the end.
    let step_3 = crate::logbook::count();
    expect(BIKE, "ok Kai will remember that (memory ")?;
    expect(BOAT, "ok Kai will remember that (memory ")?;
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    let mut at = START;
    click(&mut at, TERM_TITLE);
    wait(
        CASE,
        "desktop to lend the keys to the terminal",
        input::leased,
    )?;
    // Typed, so the Terminal shows the answer that repeats the memory.
    type_text(ECHO);
    type_text("\n");
    if !until(CARD_MS, || crate::logbook::holds(WORD)) {
        return Err("mem-forgets: the echo typed in the Terminal was not answered");
    }
    log!("{CASE}: the echo typed in the Terminal was answered");
    probe(SEEN)?;
    type_text(FORGET_ALL);
    type_text("\n");
    if !until(CARD_MS, ask_box::shown) {
        log!("{CASE}: no card came: {}", terminal::card_state());
        return Err("mem-forgets: forget-all did not ask on the card");
    }
    let asked: String = ask_box::question().unwrap_or_default();
    if !asked.starts_with("Forget all 2 memories with memory_forget_all()?") {
        log!("{CASE}: the card asked {asked:?}");
        return Err("mem-forgets: the card asks about something else");
    }
    yes()?;
    if !until(CARD_MS, || {
        shell(LIST).is_ok_and(|l| l.trim_end() == NOTHING)
    }) {
        return Err("mem-forgets: the card's Allow left a memory listed");
    }
    log!("{CASE}: the card's Allow forgot both memories");
    probe(UNSEEN)?;
    log!("{CASE}: after forget-all, the model's next request held the word nowhere");
    log_book_clean("after forget-all")?;
    if crate::logbook::count() - step_3 > termcore::logbook::LINES {
        return Err("mem-forgets: the log book no longer holds the case's lines");
    }
    log!(
        "mem-forgets: a forgotten memory's word reached the model in no later request, after memory_forget and after forget-all on the card"
    );
    Ok(())
}

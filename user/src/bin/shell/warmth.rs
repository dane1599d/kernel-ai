//! Whether the model is warm, for the panel (founder test 2). After a rebuild
//! that changes the prompt, llm fills its two prompt slots again before a
//! request runs at full speed, about 17 s. Until it says both are warm, the
//! panel says "Kai is getting ready" instead of a bare "thinking". The rules
//! (what cools llm, and what a "no" means once it has said "yes") are
//! `deskcore::warmth`'s; this asks llm and tells `desktop`.
//!
//! llm answers `warm` from its serve loop, and while it fills its slots it
//! reads a request only between compute slices of about a second. So the
//! shell asks two ways:
//! - right before it sends the panel's line ([`Warmth::before_request`]),
//!   waiting up to [`ASK_MS`], but only while llm's warmth is in doubt
//!   (unconfirmed, or the panel says getting ready): a confirmed llm is not
//!   asked, so the ask never holds the line back. It asks again once the
//!   answer is in ([`Warmth::after_request`]);
//! - between lines, every few seconds, with a short wait ([`PEEK_MS`]) that
//!   never holds up the shell's loop: an idle llm answers at once, and a busy
//!   one changes nothing.
//!
//! What `desktop` is told is `deskcore::panel_wire`'s `panel ready`: when it
//! changes, and again to a `desktop` that restarted. Each `desktop` is told
//! the running model's name once too (`panel model`), from `updated`'s list
//! of what the OS loaded, never from the model's output. With no `desktop`, llm is
//! not asked at all. A `warm` ask is read-only in llm: it changes no state, and
//! a warm-up answers it without stopping (`request_came` in `llm.rs`).

use super::{ask_desktop, desktop, desktop_pid, llm};
use core::sync::atomic::{AtomicBool, Ordering};
use deskcore::panel_wire;
use deskcore::warmth::{Answer, Readiness};
use user::{println, sys};

/// The wait between lines: short, so the loop never waits on a busy llm.
const PEEK_MS: u64 = 20;
/// The wait before a panel line: longer than one of llm's warm-up slices.
const ASK_MS: u64 = 1_500;
/// The wait for `updated`'s list of models: past `updated`'s own 3 s wait
/// on llm's `health`, so a late answer is never left behind.
const MODELS_MS: u64 = 3_500;
/// The most tries at naming the model to one `desktop`.
const NAME_TRIES: u8 = 3;

/// Set when the shell made llm fill its slots again.
static COOLED: AtomicBool = AtomicBool::new(false);
/// The language llm keeps warm, as the shell last told it: Rhai at start.
static LANG_C: AtomicBool = AtomicBool::new(false);

/// The shell made llm fill its slots again (`new`).
pub(crate) fn cooled() {
    COOLED.store(true, Ordering::Relaxed);
}

/// The shell told llm which language to keep warm (`warm-lang`): a change
/// cools it, as llm does (`cold |= lang != warm_lang`).
pub(crate) fn lang(c: bool) {
    if LANG_C.swap(c, Ordering::Relaxed) != c {
        cooled();
    }
}

/// What the shell believes, and what it last told which `desktop`.
#[derive(Default)]
pub(crate) struct Warmth {
    readiness: Readiness,
    told: Option<(bool, u64)>,
    /// The `desktop` told the model's name, or tried at it: how many times.
    named: Option<(u64, u8)>,
}

impl Warmth {
    /// Between lines, when it is time: a short ask.
    pub(crate) fn peek(&mut self) {
        if !self.readiness.due(sys::time_ns()) {
            return;
        }
        if self.look() {
            self.ask(PEEK_MS, false);
        }
        self.tell();
        // Between lines only, never on a panel line's path, and only once
        // llm confirmed it is warm (not merely "ready" across a cool or a
        // restart): `updated`'s `health` call answers at once and cuts no
        // warm-up, and no try is spent while llm is down or loading.
        if self.readiness.confirmed()
            && let (Some(route), Some(to)) = (desktop(), desktop_pid())
        {
            self.name(route, to);
        }
    }

    /// Right before the panel's line goes to llm. The ask waits on llm, so it
    /// is made only while its warmth is in doubt (`ask_before_line`): a llm
    /// confirmed warm is not asked, and the person's line goes at once.
    pub(crate) fn before_request(&mut self) {
        if self.look() && self.readiness.ask_before_line() {
            self.ask(ASK_MS, true);
        }
        self.tell();
    }

    /// The panel's line has its answer: llm is free, so the next pass asks.
    pub(crate) fn after_request(&mut self) {
        self.readiness.ask_soon();
    }

    /// Whether to ask llm: it runs, and a `desktop` runs to be told, the only
    /// one that is. With no desktop, llm is never asked, so a boot without one
    /// sees no `warm` request and no reply to it. What cooled llm since is
    /// noted first: a `new`, a language switch, or a restart.
    fn look(&mut self) -> bool {
        if desktop_pid().is_none() {
            return false;
        }
        let pid = llm_pid();
        let cooled = COOLED.swap(false, Ordering::Relaxed);
        self.readiness.look(pid, cooled);
        pid.is_some()
    }

    /// llm's answer to `warm` within `wait_ms`; `waits` before a panel line.
    fn ask(&mut self, wait_ms: u64, waits: bool) {
        let mut reply = [0u8; 16];
        let answer = match sys::call_route(llm(), b"warm", &mut reply, wait_ms) {
            Ok(len) => match reply.get(..len) {
                Some(b"ok yes") => Answer::Yes,
                Some(b"ok no") => Answer::No,
                _ => return,
            },
            Err(kabi::Error::TimedOut) => Answer::Late,
            Err(_) => return,
        };
        self.readiness.answer(answer, waits);
    }

    /// What the panel should say, to `desktop`, unless that one was told it.
    fn tell(&mut self) {
        let (Some(ready), Some(to)) = (self.readiness.want(), desktop_pid()) else {
            return;
        };
        if self.told == Some((ready, to)) {
            return;
        }
        let Some(route) = desktop() else {
            return;
        };
        match ask_desktop(route, &panel_wire::encode_ready(ready)) {
            Ok(answer) if answer == "ok" => self.told = Some((ready, to)),
            Ok(answer) => println!("the panel was not told the model's warmth: {answer}"),
            Err(why) => println!("the panel was not told the model's warmth: {why}"),
        }
    }

    /// The running model's name, to `desktop` `to`, once it took it: tried
    /// at most [`NAME_TRIES`] times a `desktop`, so a quiet `updated` costs
    /// the loop a bounded wait.
    fn name(&mut self, route: kabi::handle::Handle, to: u64) {
        let tries = match self.named {
            Some((pid, tries)) if pid == to => tries,
            _ => 0,
        };
        if tries >= NAME_TRIES {
            return;
        }
        let Some(name) = running_model() else {
            self.named = Some((to, tries + 1));
            return;
        };
        match ask_desktop(route, &panel_wire::encode_model(&name)) {
            Ok(answer) if answer == "ok" => self.named = Some((to, NAME_TRIES)),
            Ok(answer) => {
                self.named = Some((to, tries + 1));
                println!("the panel was not told the model's name: {answer}");
            }
            Err(why) => {
                self.named = Some((to, tries + 1));
                println!("the panel was not told the model's name: {why}");
            }
        }
    }
}

/// The model the OS runs, by name, from `updated`'s list: the shell's
/// record of what it loaded. None when `updated` does not answer or names
/// none running.
fn running_model() -> Option<alloc::string::String> {
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(super::updated(), b"models", &mut reply, MODELS_MS).ok()?;
    let text = core::str::from_utf8(reply.get(..len)?).ok()?;
    let models = modelchan::listing::parse(text).ok()?;
    models
        .rows()
        .iter()
        .find(|r| matches!(r.state, comp_models::State::Running))
        .map(|r| r.name())
}

/// The running `llm`'s pid, from the kernel's METRICS.
fn llm_pid() -> Option<u64> {
    let metrics = sys::metrics().ok()?;
    metrics
        .processes
        .iter()
        .take(metrics.process_count as usize)
        .find(|p| p.name() == "llm")
        .map(|p| p.pid)
}

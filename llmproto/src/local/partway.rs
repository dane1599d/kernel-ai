//! A free answer that gives way and carries on (ADR 0013 section 2, row F3 of
//! `docs/plans/agents-os.md`): an agent's `ask`, stopped at a safe point for the
//! person's request, goes on from where it was when it runs again, exactly as it
//! would have gone on alone.
//!
//! A stop comes at a quantum's end: after a prefill block, a token of the
//! answer, or, while the engine yields (S13-1), a layer of either. Stopped in its prompt, the answer starts again, and the prompt's
//! cache is reused. Stopped after a token, the slot holds the prompt and every
//! token but the last, which [`Partway`] keeps with the bytes so far, and
//! `Engine::continue_reply` runs it through the model and picks on (the row
//! `2026-11-11-infer-continue-reply`). Greedy decoding has no state to carry.
//!
//! **Its own slot, or from its prompt.** The state stays only in the engine's slot
//! (the ADR's first place; the RAM pool and the spill file are F4's). It carries on
//! only if the slot still holds it: as many tokens as it left, starting with its
//! prompt (up to its last token, which ends every prompt the same way: the
//! assistant's turn opening). Another request that used the slot meanwhile leaves something
//! else there, and the answer starts again from its prompt, which greedy decoding
//! makes the same answer. Only a request with this very prompt could leave the
//! same count with the same start, and greedy decoding made its tokens the same
//! as this answer's, so carrying on is still exact.

use super::turns;
use crate::chat::{self, Completion};
use alloc::string::String;
use alloc::vec::Vec;
use infer::chat::{Ending, Engine, Step};
use infer::{Error, Next, Sampler};

/// Where a free answer stopped: what carries it on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partway {
    /// The tokens the slot held computed when it stopped.
    cached: usize,
    /// The answer's last token, not yet run through the model; none when it
    /// stopped in its prompt.
    pending: Option<u32>,
    /// The answer so far, and its tokens.
    bytes: Vec<u8>,
    made: usize,
}

impl Partway {
    /// Tokens of the answer made so far.
    pub fn made(&self) -> usize {
        self.made
    }

    /// Whether the engine's slot in use still holds this answer to `request`,
    /// so that [`complete_from`] carries it on: as many tokens as it left,
    /// starting with the prompt. Else it starts again from its prompt.
    pub fn held_by(&self, engine: &Engine<'_>, request: &chat::Request) -> bool {
        self.pending.is_some()
            && engine.cached_len() == self.cached
            // The prompt's last token is always counted, as `reply` runs it
            // again for its logits: 1 is a prompt the slot holds.
            && engine.uncached_tokens(&turns(request)) <= 1
    }

    /// The answer so far, as one the model did not end: what a stop for time
    /// gives, as `reply` stopped then would.
    pub fn cut_off(mut self) -> Completion {
        let bytes = core::mem::take(&mut self.bytes);
        done(bytes, Ending::MaxTokens)
    }
}

/// The answer so far is the agent's words: wiped when it is let go (F4,
/// forgetting really forgets).
impl Drop for Partway {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.bytes);
    }
}

/// How far a run of a free answer got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    /// The answer, as [`super::complete`] gives it.
    Done(Completion),
    /// `on_step` said stop: [`complete_from`] with it carries on.
    Partway(Partway),
    /// It carried on from where it stopped: tokens made before this run.
    Resumed(usize, Completion),
}

/// The greedy answer to `request` in the engine's slot in use, from `from` when
/// the slot still holds it, else from the prompt. `on_step` may stop it after
/// any step; it then gives [`Run::Partway`].
pub fn complete_from(
    engine: &mut Engine<'_>,
    request: &chat::Request,
    from: Option<Partway>,
    mut on_step: impl FnMut(Step) -> Next,
) -> Result<Run, Error> {
    let turns = turns(request);
    let max = request.max_tokens as usize;
    let mut last = None;
    let mut step = |step: Step| {
        if let Step::Token(token) = step {
            last = Some(token);
        }
        on_step(step)
    };
    let held = from.filter(|partway| partway.held_by(engine, request));
    // Stopped again before it made a token, a resumed answer's pending token
    // still is: the engine gave way before running it.
    let resumed = held.as_ref().and_then(|partway| partway.pending);
    let (reply, mut bytes, before) = match held {
        Some(
            mut partway @ Partway {
                pending: Some(pending),
                made,
                ..
            },
        ) => {
            let bytes = core::mem::take(&mut partway.bytes);
            let left = max.saturating_sub(made);
            match engine.continue_reply(pending, left, &mut Sampler::greedy(), &mut step) {
                Ok(reply) => (reply, bytes, Some(made)),
                // Alone, the answer would have ended there, at the context's end.
                Err(Error::ContextFull) => {
                    return Ok(Run::Resumed(made, done(bytes, Ending::ContextFull)));
                }
                Err(error) => return Err(error),
            }
        }
        _ => {
            let reply = engine.reply(&turns, max, &mut Sampler::greedy(), None, &mut step)?;
            (reply, Vec::new(), None)
        }
    };
    bytes.extend_from_slice(&reply.bytes);
    if reply.ending == Ending::Stopped {
        return Ok(Run::Partway(Partway {
            cached: engine.cached_len(),
            pending: last.filter(|_| reply.tokens > 0).or(resumed),
            made: before.unwrap_or(0) + reply.tokens,
            bytes,
        }));
    }
    let answer = done(bytes, reply.ending);
    Ok(match before {
        Some(made) => Run::Resumed(made, answer),
        None => Run::Done(answer),
    })
}

/// The answer in `bytes`, which are wiped once it is made.
fn done(mut bytes: Vec<u8>, ending: Ending) -> Completion {
    let answer = Completion {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        cut_off: ending != Ending::EndToken,
    };
    zeroize::Zeroize::zeroize(&mut bytes);
    answer
}

#[cfg(test)]
#[path = "partway_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "kept_tests.rs"]
mod kept_tests;

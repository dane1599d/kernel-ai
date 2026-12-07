//! The engine's prompt block (S13-1): how many prompt tokens run at once
//! before the callback gets a step. A smaller block lets a caller stop
//! sooner, at some cost in prefill speed; llm runs agents' jobs in small
//! blocks, so the person's request waits less for the block in flight.

use super::Engine;

impl Engine<'_> {
    /// Runs prompts in blocks of `tokens`, 1 to [`crate::PREFILL_TOKENS`] (the
    /// default, and what any other number is clamped to). The replies are the
    /// same whatever the block; only where a stop in the prompt lands moves.
    pub fn set_prefill_block(&mut self, tokens: usize) {
        self.block = tokens.clamp(1, crate::PREFILL_TOKENS);
    }

    /// The prompt block in use: [`Engine::set_prefill_block`].
    pub fn prefill_block(&self) -> usize {
        self.block
    }
}

#[cfg(test)]
mod tests {
    use crate::chat::{Budget, Engine, Role, Step, Turn};
    use crate::fixture::{self, Spec};
    use crate::{Next, PREFILL_TOKENS, Sampler};
    use quant::Tier;

    const ROOMY: Budget = Budget {
        kv_bytes: 64 << 20,
        other_bytes: 64 << 20,
    };
    const SYSTEM: &str = "Write a script as JSON. Keep it short, and say what it does \
        in a word or two; the person reads it before it runs, so leave out \
        anything that is not needed.";

    fn turns() -> [Turn<'static>; 2] {
        [
            Turn::new(Role::System, SYSTEM),
            Turn::new(Role::User, "how much memory is free"),
        ]
    }

    #[test]
    fn the_block_is_clamped_and_the_default_is_the_full_block() {
        let bytes = fixture::build(&Spec::tiny());
        let mut engine = Engine::load(&bytes, Tier::all().next().unwrap(), 256, ROOMY).unwrap();
        assert_eq!(engine.prefill_block(), PREFILL_TOKENS);
        for (asked, set) in [(8, 8), (0, 1), (1, 1), (PREFILL_TOKENS + 1, PREFILL_TOKENS)] {
            engine.set_prefill_block(asked);
            assert_eq!(engine.prefill_block(), set, "asked {asked}");
        }
    }

    /// Runs `turns()` with prompt blocks of `block` until the first prompt
    /// step past `came` prompt tokens, as llm's agent job looks at a block's
    /// end. The reply ran no answer token.
    fn stopped_past<'a>(bytes: &'a [u8], tier: Tier, block: usize, came: usize) -> Engine<'a> {
        let mut engine = Engine::load(bytes, tier, 256, ROOMY).unwrap();
        engine.set_prefill_block(block);
        let mut ran = 0;
        let reply = engine
            .reply(&turns(), 12, &mut Sampler::greedy(), None, |step| {
                ran += usize::from(step == Step::Prompt);
                match step == Step::Prompt && ran > came {
                    true => Next::Stop,
                    false => Next::Continue,
                }
            })
            .unwrap();
        assert_eq!(reply.tokens, 0);
        engine
    }

    #[test]
    fn an_agents_prefill_stops_within_one_small_block_of_a_request() {
        let bytes = fixture::build(&Spec::tiny());
        let tier = Tier::all().next().unwrap();
        // The person's request comes after any prompt token: what ran past it
        // is the rest of the block in flight, under 8 tokens; a full block
        // could run up to 31 past it.
        let mut most = [0; 2];
        for came in 0..2 * PREFILL_TOKENS {
            for (k, block) in [8, PREFILL_TOKENS].into_iter().enumerate() {
                let past = stopped_past(&bytes, tier, block, came).cached_len() - came;
                assert!((1..=block).contains(&past), "came {came} block {block}");
                most[k] = most[k].max(past);
            }
        }
        assert_eq!(most, [8, PREFILL_TOKENS]);
    }

    #[test]
    fn a_resumed_prefill_runs_only_the_uncached_rest() {
        let bytes = fixture::build(&Spec::tiny());
        let tier = Tier::all().next().unwrap();
        for came in [0, 5, 19, 40] {
            let mut engine = stopped_past(&bytes, tier, 8, came);
            let kept = engine.cached_len();
            let (mut cached, mut prompt) = (None, 0);
            let reply = engine
                .reply(&turns(), 12, &mut Sampler::greedy(), None, |step| {
                    match step {
                        Step::Cached(n) => cached = Some(n),
                        Step::Prompt => prompt += 1,
                        Step::Token(_) => {}
                    }
                    Next::Continue
                })
                .unwrap();
            assert_eq!(cached, Some(kept), "came {came}");
            assert_eq!(reply.cached, kept);
            assert_eq!(prompt, reply.prompt_tokens - kept, "came {came}");
        }
    }

    #[test]
    fn the_persons_prefill_keeps_the_full_block() {
        let bytes = fixture::build(&Spec::tiny());
        let tier = Tier::all().next().unwrap();
        let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        assert_eq!(engine.prefill_block(), PREFILL_TOKENS);
        // An agent's run sets 8, and llm sets the full block again after it:
        // the person's request then runs 32 tokens before its first step.
        engine.set_prefill_block(8);
        engine.set_prefill_block(PREFILL_TOKENS);
        engine
            .reply(&turns(), 1, &mut Sampler::greedy(), None, |step| {
                match step == Step::Prompt {
                    true => Next::Stop,
                    false => Next::Continue,
                }
            })
            .unwrap();
        assert_eq!(engine.cached_len(), PREFILL_TOKENS);
    }

    #[test]
    fn a_smaller_block_gives_the_same_reply_and_stops_after_its_own_block() {
        let bytes = fixture::build(&Spec::tiny());
        for tier in Tier::all() {
            let reply = |block| {
                let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
                engine.set_prefill_block(block);
                engine
                    .reply(&turns(), 12, &mut Sampler::greedy(), None, |_| {
                        Next::Continue
                    })
                    .unwrap()
            };
            let full = reply(PREFILL_TOKENS);
            assert!(
                full.prompt_tokens > 2 * PREFILL_TOKENS,
                "{}",
                full.prompt_tokens
            );
            assert_eq!(reply(8), full, "{tier:?}");
            // A stop at the first prompt step keeps only the block that ran:
            // the next reply runs on from 8 tokens, not 32, and is the same.
            let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
            engine.set_prefill_block(8);
            let stopped = engine
                .reply(&turns(), 12, &mut Sampler::greedy(), None, |step| {
                    match matches!(step, Step::Prompt) {
                        true => Next::Stop,
                        false => Next::Continue,
                    }
                })
                .unwrap();
            assert_eq!(stopped.tokens, 0);
            let next = engine
                .reply(&turns(), 12, &mut Sampler::greedy(), None, |_| {
                    Next::Continue
                })
                .unwrap();
            assert_eq!(next.cached, 8, "{tier:?}");
            assert_eq!(
                (next.bytes, next.tokens),
                (full.bytes, full.tokens),
                "{tier:?}"
            );
        }
    }
}

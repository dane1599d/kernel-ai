//! Giving way between layers (S13-1): while an agent's job runs, the person's
//! request should wait for no more than a layer, not a whole prompt block or
//! answer token. With [`Engine::set_yielding`], the engine asks `on_step` with
//! [`Step::Layer`] between each two layers of a block or token; a stop there
//! ends the reply as a stop at the step before would, and the cache is as it
//! was before the block. Run again, the block gives the same bits.

use super::{Engine, Error, Next, Step};

impl Engine<'_> {
    /// Whether replies from here on give way between layers when `on_step`
    /// says stop at a [`Step::Layer`]: llm's agents' jobs, never the person's
    /// requests, which get no such step and pay nothing for it.
    pub fn set_yielding(&mut self, yields: bool) {
        self.yields = yields;
    }

    pub fn yielding(&self) -> bool {
        self.yields
    }

    /// Runs `tokens` (a prompt block, or the tokens an answer step feeds), the
    /// logits for the last when `logits`. Asks `on_step` between layers when
    /// the engine yields and `may_yield`. True when it gave way: the cache, and
    /// the tokens behind it, are as they were.
    pub(super) fn run(
        &mut self,
        tokens: &[u32],
        logits: bool,
        may_yield: bool,
        on_step: &mut impl FnMut(Step) -> Next,
    ) -> Result<bool, Error> {
        debug_assert!(!(self.yields && may_yield) || tokens.len() <= crate::PREFILL_TOKENS);
        let logits = logits.then_some(self.logits.as_mut_slice());
        let mut go = || on_step(Step::Layer) == Next::Continue;
        let layer: Option<&mut dyn FnMut() -> bool> = match self.yields && may_yield {
            true => Some(&mut go),
            false => None,
        };
        let ran = self
            .model
            .forward_until(&mut self.kv, tokens, logits, layer)?;
        Ok(!ran)
    }

    /// Runs the tokens an answer step feeds (the token picked, and any a shape
    /// forces after it) in blocks of at most [`crate::PREFILL_TOKENS`], each
    /// added to the cache's tokens once whole, the logits for the last. True
    /// when it gave way: the cache holds the blocks before the one in flight,
    /// and the reply ends there as a stop does.
    pub(super) fn run_all(
        &mut self,
        tokens: &[u32],
        on_step: &mut impl FnMut(Step) -> Next,
    ) -> Result<bool, Error> {
        let blocks = tokens.chunks(crate::PREFILL_TOKENS).count();
        for (b, block) in tokens.chunks(crate::PREFILL_TOKENS).enumerate() {
            if self.run(block, b + 1 == blocks, true, on_step)? {
                return Ok(true);
            }
            self.cached.extend_from_slice(block);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use crate::chat::{Budget, Ending, Engine, Reply, Role, Step, Turn};
    use crate::fixture::{self, Spec};
    use crate::{Next, PREFILL_TOKENS, Sampler};
    use alloc::vec::Vec;
    use quant::Tier;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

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

    /// A model of four layers: three gaps a step to stop at.
    fn four_layers() -> Vec<u8> {
        fixture::build(&Spec {
            n_layer: 4,
            ..Spec::tiny()
        })
    }

    fn load(bytes: &[u8], tier: Tier) -> Engine<'_> {
        Engine::load(bytes, tier, 256, ROOMY).unwrap()
    }

    /// The reply to `turns()` with at most `max_new` tokens, on `engine`,
    /// stopped at the `at`-th [`Step::Layer`] (counted from 1) when given.
    fn reply(engine: &mut Engine<'_>, max_new: usize, at: Option<usize>) -> Reply {
        stepped(engine, max_new, at).0
    }

    /// [`reply`], and the last token it made.
    fn stepped(engine: &mut Engine<'_>, max_new: usize, at: Option<usize>) -> (Reply, u32) {
        let (mut layers, mut last) = (0, 0);
        let reply = engine
            .reply(&turns(), max_new, &mut Sampler::greedy(), None, |step| {
                match step {
                    Step::Layer => layers += 1,
                    Step::Token(token) => last = token,
                    _ => {}
                }
                match Some(layers) == at && step == Step::Layer {
                    true => Next::Stop,
                    false => Next::Continue,
                }
            })
            .unwrap();
        (reply, last)
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|v| v.to_bits()).collect()
    }

    #[test]
    fn a_yield_mid_block_keeps_the_cache_of_the_whole_blocks_and_runs_again_exactly() {
        let bytes = four_layers();
        for tier in Tier::all() {
            let mut alone = load(&bytes, tier);
            let whole = reply(&mut alone, 1, None);
            assert!(whole.prompt_tokens > 2 * PREFILL_TOKENS);
            let gaps = alone.model.config().n_layer - 1;
            assert_eq!(gaps, 3);
            // Every gap between layers of the second block.
            for gap in 1..=gaps {
                let mut engine = load(&bytes, tier);
                engine.set_yielding(true);
                let stopped = reply(&mut engine, 1, Some(gaps + gap));
                assert_eq!((stopped.ending, stopped.tokens), (Ending::Stopped, 0));
                assert_eq!(engine.cached_len(), PREFILL_TOKENS, "{tier:?} {gap}");
                assert_eq!(engine.kv.len(), PREFILL_TOKENS);
                let again = reply(&mut engine, 1, None);
                assert_eq!(again.cached, PREFILL_TOKENS);
                assert_eq!((&again.bytes, again.tokens), (&whole.bytes, whole.tokens));
                assert_eq!(bits(&engine.logits), bits(&alone.logits), "{tier:?} {gap}");
            }
        }
    }

    #[test]
    fn a_yield_mid_token_leaves_it_pending_and_carries_on_exactly() {
        let bytes = four_layers();
        for tier in Tier::all() {
            let mut alone = load(&bytes, tier);
            let whole = reply(&mut alone, 3, None);
            assert_eq!(whole.tokens, 3);
            let mut engine = load(&bytes, tier);
            let blocks = whole.prompt_tokens.div_ceil(PREFILL_TOKENS);
            let gaps = engine.model.config().n_layer - 1;
            engine.set_yielding(true);
            // The second gap of the first answer token's step.
            let (stopped, pending) = stepped(&mut engine, 3, Some(blocks * gaps + 2));
            assert_eq!((stopped.ending, stopped.tokens), (Ending::Stopped, 1));
            assert_eq!(engine.cached_len(), whole.prompt_tokens);
            assert_eq!(engine.kv.len(), whole.prompt_tokens);
            // Carried on, it gives way again on `pending` itself: nothing ran.
            let held = engine.cached_len();
            let none = engine
                .continue_reply(pending, 2, &mut Sampler::greedy(), |step| {
                    match step == Step::Layer {
                        true => Next::Stop,
                        false => Next::Continue,
                    }
                })
                .unwrap();
            assert_eq!((none.ending, none.tokens), (Ending::Stopped, 0));
            assert_eq!((engine.cached_len(), engine.kv.len()), (held, held));
            let rest = engine
                .continue_reply(pending, 2, &mut Sampler::greedy(), |_| Next::Continue)
                .unwrap();
            let mut bytes = stopped.bytes.clone();
            bytes.extend_from_slice(&rest.bytes);
            assert_eq!(bytes, whole.bytes, "{tier:?}");
            assert_eq!(bits(&engine.logits), bits(&alone.logits), "{tier:?}");
        }
    }

    #[test]
    fn without_yielding_there_is_no_layer_step() {
        let bytes = fixture::build(&Spec::tiny());
        let mut engine = load(&bytes, Tier::all().next().unwrap());
        assert!(!engine.yielding());
        let mut layers = 0;
        let reply = engine
            .reply(&turns(), 4, &mut Sampler::greedy(), None, |step| {
                layers += usize::from(step == Step::Layer);
                Next::Continue
            })
            .unwrap();
        assert_eq!(reply.tokens, 4);
        assert_eq!(layers, 0);
    }

    struct Counting;
    std::thread_local! {
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            ASKED.with(|a| a.set(a.get() + l.size()));
            unsafe { System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
            ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
            unsafe { System.realloc(p, l, n) }
        }
    }

    #[global_allocator]
    static A: Counting = Counting;

    fn asked<T>(f: impl FnOnce() -> T) -> (T, usize) {
        let before = ASKED.with(Cell::get);
        let out = f();
        (out, ASKED.with(Cell::get) - before)
    }

    #[test]
    fn the_persons_path_asks_for_no_memory_of_its_own() {
        let bytes = fixture::build(&Spec::tiny());
        let mut engine = load(&bytes, Tier::all().next().unwrap());
        // A prompt block and an answer token as the person's reply runs them.
        let tokens: Vec<u32> = (1..=PREFILL_TOKENS as u32).collect();
        let mut go = |_: Step| Next::Continue;
        let (gave_way, block) = asked(|| engine.run(&tokens, true, true, &mut go));
        assert!(!gave_way.unwrap());
        let (gave_way, token) = asked(|| engine.run(&[7], true, true, &mut go));
        assert!(!gave_way.unwrap());
        assert_eq!((block, token), (0, 0));
        // And a whole reply asks the same with yielding on, never stopped.
        let (_, person) = asked(|| reply(&mut load(&bytes, Tier::all().next().unwrap()), 4, None));
        let (_, agent) = asked(|| {
            let mut engine = load(&bytes, Tier::all().next().unwrap());
            engine.set_yielding(true);
            reply(&mut engine, 4, None)
        });
        assert_eq!(person, agent);
    }
}

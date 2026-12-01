//! A free answer stopped at every kind of safe point and carried on comes out as
//! it does alone, token for token, on every engine tier: stopped after each token
//! in turn, stopped at every token, stopped in its prompt, with another prompt
//! run in another slot meanwhile (so the engine's logits are not its own), and
//! with another prompt run in its own slot, which makes it start again.

extern crate std;

use super::*;
use crate::local::complete;
use alloc::vec;
use infer::chat::Budget;
use infer::fixture;
use quant::Tier;

const BUDGET: Budget = Budget {
    kv_bytes: 64 << 20,
    other_bytes: 64 << 20,
};

/// The local-ask model, whose answer to `hi` runs to the context's end in 23
/// tokens: one model, as a debug build runs it slowly.
fn models() -> Vec<Vec<u8>> {
    vec![fixture::local_ask()]
}

fn request(question: &str) -> chat::Request {
    let mut request = chat::ask(question);
    request.max_tokens = 24;
    request
}

fn engine(bytes: &[u8], tier: Tier) -> Engine<'_> {
    let mut engine = Engine::load(bytes, tier, 512, BUDGET).unwrap();
    engine.add_slot().unwrap();
    engine
}

/// Runs `request` from `from`, stopping once `stop` says so for a step.
fn run(
    engine: &mut Engine<'_>,
    request: &chat::Request,
    from: Option<Partway>,
    mut stop: impl FnMut(&Step) -> bool,
) -> Run {
    complete_from(engine, request, from, |step| match stop(&step) {
        true => Next::Stop,
        false => Next::Continue,
    })
    .unwrap()
}

fn alone(bytes: &[u8], tier: Tier, request: &chat::Request) -> Completion {
    complete(&mut engine(bytes, tier), request, |_| Next::Continue).unwrap()
}

/// Carries `partway` on to its end, with nothing stopping it.
fn finish(engine: &mut Engine<'_>, request: &chat::Request, partway: Partway) -> Run {
    run(engine, request, Some(partway), |_| false)
}

fn answer(run: Run) -> Completion {
    match run {
        Run::Done(done) | Run::Resumed(_, done) => done,
        Run::Partway(partway) => panic!("still partway: {partway:?}"),
    }
}

fn partway(run: Run) -> Partway {
    match run {
        Run::Partway(partway) => partway,
        other => panic!("not partway: {other:?}"),
    }
}

/// Stops after token `at`, then carries on, for every `at` of the answer.
#[test]
fn stopped_after_any_token_it_carries_on_to_its_answer_alone() {
    let request = request("hi");
    for bytes in models() {
        for tier in Tier::all() {
            let whole = alone(&bytes, tier, &request);
            let mut tokens = 0;
            let Run::Done(_) = run(&mut engine(&bytes, tier), &request, None, |step| {
                tokens += matches!(step, Step::Token(_)) as usize;
                false
            }) else {
                panic!("a run with no stop is done");
            };
            assert!(tokens >= 10, "{} tokens", tokens);
            // The first token, the middle, the last but one, and the last, after
            // which only the context's end is left.
            for at in [1, tokens / 2, tokens - 1, tokens] {
                let mut engine = engine(&bytes, tier);
                let mut seen = 0;
                let stopped = partway(run(&mut engine, &request, None, |step| {
                    seen += matches!(step, Step::Token(_)) as usize;
                    seen == at
                }));
                assert_eq!(stopped.made(), at);
                match finish(&mut engine, &request, stopped) {
                    Run::Resumed(made, done) => {
                        assert_eq!(made, at);
                        assert_eq!(done, whole, "{} stopped at {at}", tier.name());
                    }
                    other => panic!("it started again: {other:?}"),
                }
            }
        }
    }
}

/// The scheduler's decode quantum: one token, then the model goes elsewhere and
/// comes back, every token.
#[test]
fn stopped_at_every_token_with_another_slot_between_it_is_the_same() {
    let request = request("hi");
    let other = request_other();
    for bytes in models() {
        for tier in Tier::all() {
            let whole = alone(&bytes, tier, &request);
            let mut engine = engine(&bytes, tier);
            let mut from = None;
            let mut runs = 0;
            let done = loop {
                engine.use_slot(0);
                let ran = run(&mut engine, &request, from.take(), |step| {
                    matches!(step, Step::Token(_))
                });
                runs += 1;
                assert!(runs <= 64, "it never carried on");
                match ran {
                    Run::Partway(partway) => from = Some(partway),
                    done => break answer(done),
                }
                // Another prompt in the other slot: the logits are its now.
                engine.use_slot(1);
                complete(&mut engine, &other, |_| Next::Continue).unwrap();
            };
            assert_eq!(done, whole, "{}", tier.name());
            assert!(runs > 5, "{runs} runs");
        }
    }
}

fn request_other() -> chat::Request {
    request("what is the time")
}

/// A stop in the prompt keeps what was computed: the next run takes it from the
/// cache and answers as alone.
#[test]
fn stopped_in_its_prompt_it_starts_from_the_cache() {
    let request = request("hi");
    for bytes in models() {
        for tier in Tier::all() {
            let whole = alone(&bytes, tier, &request);
            let mut engine = engine(&bytes, tier);
            let mut prompt = 0;
            let stopped = partway(run(&mut engine, &request, None, |step| {
                prompt += matches!(step, Step::Prompt) as usize;
                prompt == infer::PREFILL_TOKENS + 1
            }));
            assert_eq!(stopped.made(), 0);
            let mut cached = 0;
            let done = run(&mut engine, &request, Some(stopped), |step| {
                if let Step::Cached(n) = step {
                    cached = *n;
                }
                false
            });
            assert!(cached >= infer::PREFILL_TOKENS, "{cached} from the cache");
            assert_eq!(done, Run::Done(whole), "{}", tier.name());
        }
    }
}

/// Another prompt in its own slot takes its state: it starts again from its
/// prompt, never from what the other left, and still answers as alone.
#[test]
fn its_slot_taken_it_starts_again_and_answers_the_same() {
    let request = request("hi");
    let other = request_other();
    for bytes in models() {
        for tier in Tier::all() {
            let whole = alone(&bytes, tier, &request);
            let mut engine = engine(&bytes, tier);
            let mut seen = 0;
            let stopped = partway(run(&mut engine, &request, None, |step| {
                seen += matches!(step, Step::Token(_)) as usize;
                seen == 3
            }));
            complete(&mut engine, &other, |_| Next::Continue).unwrap();
            assert_eq!(
                finish(&mut engine, &request, stopped.clone()),
                Run::Done(whole.clone()),
                "{}",
                tier.name()
            );
            // The same prompt, run whole in its slot meanwhile, leaves its own
            // answer's tokens: whichever way it goes on, it is the same answer.
            let mut engine = self::engine(&bytes, tier);
            let stopped = partway(run(&mut engine, &request, None, |step| {
                matches!(step, Step::Token(_))
            }));
            complete(&mut engine, &request, |_| Next::Continue).unwrap();
            assert_eq!(answer(finish(&mut engine, &request, stopped)), whole);
        }
    }
}

/// A stop for time gives the answer so far, cut off.
#[test]
fn the_answer_so_far_is_cut_off() {
    let request = request("hi");
    let bytes = fixture::local_ask();
    let whole = alone(&bytes, Tier::best(), &request);
    let mut engine = engine(&bytes, Tier::best());
    let mut seen = 0;
    let stopped = partway(run(&mut engine, &request, None, |step| {
        seen += matches!(step, Step::Token(_)) as usize;
        seen == 4
    }));
    let so_far = stopped.cut_off();
    assert!(so_far.cut_off);
    assert!(whole.text.starts_with(&so_far.text), "{so_far:?} {whole:?}");
    assert!(so_far.text.len() < whole.text.len());
}

/// Started again with its slot taken, and stopped again before its end: the run
/// says what it dropped, carries on from its new place, and answers as alone.
/// A run that carried on says nothing dropped.
#[test]
fn started_again_and_stopped_again_it_says_so_and_carries_on() {
    let request = request("hi");
    let bytes = fixture::local_ask();
    let whole = alone(&bytes, Tier::best(), &request);
    let mut engine = engine(&bytes, Tier::best());
    let stop_at = |at: usize| {
        let mut seen = 0;
        move |step: &Step| {
            seen += matches!(step, Step::Token(_)) as usize;
            seen == at
        }
    };
    let first = partway(run(&mut engine, &request, None, stop_at(3)));
    assert_eq!(first.started_again(), None);
    complete(&mut engine, &request_other(), |_| Next::Continue).unwrap();
    let again = partway(run(&mut engine, &request, Some(first), stop_at(5)));
    assert_eq!((again.started_again(), again.made()), (Some(3), 5));
    let on = partway(run(&mut engine, &request, Some(again), stop_at(2)));
    assert_eq!((on.started_again(), on.made()), (None, 7));
    assert_eq!(finish(&mut engine, &request, on), Run::Resumed(7, whole));
}

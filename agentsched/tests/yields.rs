//! An agent's job gives way between the model's layers (S13-1): llm turns the
//! engine's yielding on for the job, and its step callback looks for requests
//! at each `Step::Layer` as at any step, through the same gate and drain. This
//! drives the real engine over the fixture model, on a clock that a layer of
//! the model advances: the person's request that comes mid-block is left for
//! the main loop after a layer, the polls queued before it are answered, and
//! both answers come out exactly as alone.

use agentsched::jobs::drain::{Look, drain};
use agentsched::jobs::{Check, Gate, KAI, WhileJob, while_job};
use infer::chat::{Budget, Ending, Engine, Reply, Role, Step, Turn};
use infer::fixture::{self, Spec};
use infer::{Next, PREFILL_TOKENS, Sampler};
use quant::Tier;
use std::collections::VecDeque;

const MS: u64 = 1_000_000;
/// llm's `AGENT_POLL_NS`.
const POLL_NS: u64 = 20 * MS;
/// A layer of a prompt block on the 4B model, about.
const LAYER_NS: u64 = 15 * MS;
const GOALS: u64 = 2;
const SEARCH: u64 = 3;
const TICKET: u64 = 7;
const BUDGET: Budget = Budget {
    kv_bytes: 64 << 20,
    other_bytes: 64 << 20,
};
const QUESTION: &str = "Write a script as JSON. Keep it short, and say what it does in a \
    word or two; the person reads it before it runs, so leave out anything that is not \
    needed. How much memory is free, and how long has the machine been up?";

fn turns(text: &str) -> [Turn<'_>; 1] {
    [Turn::new(Role::User, text)]
}

fn alone(bytes: &[u8], text: &str) -> Vec<u8> {
    let mut engine = Engine::load(bytes, Tier::all().next().unwrap(), 256, BUDGET).unwrap();
    let reply = engine.reply(&turns(text), 6, &mut Sampler::greedy(), None, |_| {
        Next::Continue
    });
    reply.unwrap().bytes
}

/// Where the job gave way, on the simulated clock.
struct GaveWay {
    at: Step,
    came_ns: u64,
    seen_ns: u64,
}

/// The agent's ask on `engine`'s slot in use, yielding, with the person's act
/// and two agents' polls coming `came_ns` into it.
fn run_job(
    engine: &mut Engine<'_>,
    queue: &mut VecDeque<(u64, String)>,
    came_ns: u64,
) -> (Reply, Option<GaveWay>) {
    engine.set_yielding(true);
    let mut gate = Gate::new(u64::MAX, POLL_NS);
    let (mut now, mut came, mut gave_way, mut last) = (0, false, None, None);
    let reply = engine
        .reply(&turns(QUESTION), 6, &mut Sampler::greedy(), None, |step| {
            // A layer ran before each layer step, and before the step that
            // ends a block or token (its last layer); the rest of a block's
            // steps come at once.
            if step == Step::Layer || last == Some(Step::Layer) {
                now += LAYER_NS;
            }
            last = Some(step);
            if !came && now >= came_ns {
                came = true;
                queue.extend([
                    (GOALS, String::from("agent-take 7")),
                    (SEARCH, String::from("agent-take 9")),
                    (KAI, String::from("act {\"line\":\"open notes\"}")),
                ]);
            }
            if gate.check(now) != Check::Poll {
                return Next::Continue;
            }
            let stops = drain(1, |_| match queue.front() {
                None => Look::Nothing,
                Some((badge, text)) if while_job(*badge, text, TICKET, GOALS) == WhileJob::Stop => {
                    Look::Stops
                }
                Some(_) => {
                    queue.pop_front();
                    Look::Answered
                }
            });
            match stops {
                true => {
                    gave_way = Some(GaveWay {
                        at: step,
                        came_ns,
                        seen_ns: now,
                    });
                    Next::Stop
                }
                false => Next::Continue,
            }
        })
        .unwrap();
    engine.set_yielding(false);
    assert_eq!(reply.ending == Ending::Stopped, gave_way.is_some());
    (reply, gave_way)
}

#[test]
fn the_persons_request_mid_block_waits_a_layer_and_both_answers_are_exact() {
    let bytes = fixture::build(&Spec {
        n_layer: 4,
        ..Spec::tiny()
    });
    let person = "open notes";
    let (agent_alone, person_alone) = (alone(&bytes, QUESTION), alone(&bytes, person));
    // In the second block, at each of its layers. The gate looks every
    // other layer here: two are seen between layers, the last at the
    // block's end, after its last layer.
    let mut between = 0;
    for came_ns in [5 * LAYER_NS, 6 * LAYER_NS, 7 * LAYER_NS] {
        let mut engine = Engine::load(&bytes, Tier::all().next().unwrap(), 256, BUDGET).unwrap();
        let person_slot = engine.add_slot(256).unwrap();
        let mut queue = VecDeque::new();
        let (_, gave_way) = run_job(&mut engine, &mut queue, came_ns);
        let gave_way = gave_way.expect("the act stops the job");
        assert!(matches!(gave_way.at, Step::Layer | Step::Prompt));
        between += usize::from(gave_way.at == Step::Layer);
        let waited = gave_way.seen_ns - gave_way.came_ns;
        assert!(waited <= POLL_NS + LAYER_NS, "waited {waited}");
        // The polls ahead of the act were answered; the act is the main loop's.
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].0, KAI);
        assert!(engine.cached_len() <= 2 * PREFILL_TOKENS);
        assert_eq!(engine.cached_len() % PREFILL_TOKENS, 0);
        // The main loop answers it in its own slot, not yielding.
        let agent_slot = engine.slot();
        engine.use_slot(person_slot);
        let reply = engine.reply(&turns(person), 6, &mut Sampler::greedy(), None, |step| {
            assert_ne!(step, Step::Layer);
            Next::Continue
        });
        assert_eq!(reply.unwrap().bytes, person_alone);
        // The job carries on in a later idle turn, from the blocks it kept.
        engine.use_slot(agent_slot);
        let kept = engine.cached_len();
        let (reply, gave_way) = run_job(&mut engine, &mut VecDeque::new(), u64::MAX);
        assert!(gave_way.is_none());
        assert_eq!(reply.cached, kept);
        assert_eq!(reply.bytes, agent_alone, "came {came_ns}");
    }
    assert_eq!(between, 2);
}

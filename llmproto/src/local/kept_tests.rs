//! F4's exit check on the host: a free answer that gave way, kept out of its
//! slot on every route of ADR 0013 section 2's ladder (the RAM pool, a spill
//! file, the pool then a spill file, or dropped), and brought back after
//! another prompt took its slot, carries on to the answer it gets alone, token
//! for token, on every engine tier.

extern crate std;

use super::*;
use crate::local::complete;
use alloc::vec;
use infer::chat::Budget;
use infer::fixture;
use infer::kvstore::{KvStore, MAX_POOL_BYTES, Place, Region, request_key};
use infer::segments::Key;
use quant::Tier;

const BUDGET: Budget = Budget {
    kv_bytes: 64 << 20,
    other_bytes: 64 << 20,
};
const AGENT: u32 = 2;
const TICKET: u64 = 9;

/// A spill region in memory, taking whole 512-byte sectors as the disk does.
struct Mem(Vec<u8>);

impl Region for Mem {
    fn block(&self) -> u64 {
        512
    }
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> bool {
        let at = at as usize;
        match self.0.get(at..at + buf.len()) {
            Some(part) => {
                buf.copy_from_slice(part);
                true
            }
            None => false,
        }
    }
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> bool {
        let at = at as usize;
        match self.0.get_mut(at..at + bytes.len()) {
            Some(part) => {
                part.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }
    fn flush(&mut self) -> bool {
        true
    }
}

fn asked(question: &str) -> chat::Request {
    let mut request = chat::ask(question);
    request.max_tokens = 24;
    request
}

fn engine(bytes: &[u8], tier: Tier) -> Engine<'_> {
    let mut engine = Engine::load(bytes, tier, 512, BUDGET).unwrap();
    engine.add_slot(usize::MAX).unwrap();
    engine
}

fn key(tier: Tier) -> Key {
    let model = Key {
        model_sha256: [7; 32],
        tier,
        pack_id: 0,
        slot: 0,
    };
    request_key(&model, AGENT, TICKET)
}

/// Stops `request`'s answer after `at` tokens.
fn stopped(engine: &mut Engine<'_>, request: &chat::Request, at: usize) -> Partway {
    let mut seen = 0;
    let run = complete_from(engine, request, None, |step| {
        seen += matches!(step, Step::Token(_)) as usize;
        match seen == at {
            true => Next::Stop,
            false => Next::Continue,
        }
    })
    .unwrap();
    match run {
        Run::Partway(partway) => partway,
        other => panic!("not partway: {other:?}"),
    }
}

/// Every route: the answer stopped at `at` is kept along `route`, another
/// prompt takes its slot, it comes back and carries on as alone.
#[test]
fn kept_on_every_route_it_comes_back_and_answers_as_alone() {
    let request = asked("hi");
    let other = asked("what is the time");
    let bytes = fixture::local_ask();
    let routes: [&[Place]; 4] = [
        &[Place::Ram],
        &[Place::Spill],
        &[Place::Ram, Place::Spill],
        &[Place::Cold],
    ];
    for tier in Tier::all() {
        let whole = complete(&mut engine(&bytes, tier), &request, |_| Next::Continue).unwrap();
        for route in routes {
            for at in [1, 5, 22] {
                let mut engine = engine(&bytes, tier);
                let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem(vec![0; 8 << 20])));
                let key = key(tier);
                let partway = stopped(&mut engine, &request, at);
                store.park(&engine, &key, TICKET, route[0]).unwrap();
                for &to in &route[1..] {
                    store.demote(TICKET, to).unwrap();
                }
                complete(&mut engine, &other, |_| Next::Continue).unwrap();
                assert!(!partway.held_by(&engine, &request));
                let reused = store
                    .restore(&mut engine, &key, TICKET, &turns(&request))
                    .unwrap();
                let label = alloc::format!("{} {route:?} at {at}", tier.name());
                if route == [Place::Cold] {
                    // Nothing kept: it starts again from its prompt.
                    assert_eq!(reused, 0, "{label}");
                    let run =
                        complete_from(&mut engine, &request, Some(partway), |_| Next::Continue);
                    assert_eq!(run.unwrap(), Run::Done(whole.clone()), "{label}");
                    continue;
                }
                assert!(partway.held_by(&engine, &request), "{label}");
                let run = complete_from(&mut engine, &request, Some(partway), |_| Next::Continue);
                assert_eq!(run.unwrap(), Run::Resumed(at, whole.clone()), "{label}");
                assert_eq!(store.place(TICKET), None, "{label}: let go once back");
            }
        }
    }
}

/// A state kept for one agent's request is refused for another's: the key
/// holds the agent and the request, so it starts again from its prompt.
#[test]
fn a_state_comes_back_only_for_its_own_request() {
    let request = asked("hi");
    let bytes = fixture::local_ask();
    let tier = Tier::best();
    let mut engine = engine(&bytes, tier);
    let mut store: KvStore<Mem> = KvStore::new(MAX_POOL_BYTES, None);
    let partway = stopped(&mut engine, &request, 3);
    store.park(&engine, &key(tier), TICKET, Place::Ram).unwrap();
    complete(&mut engine, &asked("what is the time"), |_| Next::Continue).unwrap();
    let model = Key {
        model_sha256: [7; 32],
        tier,
        pack_id: 0,
        slot: 0,
    };
    let other = request_key(&model, AGENT + 1, TICKET);
    assert!(
        store
            .restore(&mut engine, &other, TICKET, &turns(&request))
            .is_err()
    );
    assert!(!partway.held_by(&engine, &request));
}

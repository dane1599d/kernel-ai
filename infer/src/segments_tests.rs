//! `kai-kv 1` files: a restored slot answers as a freshly computed one on every
//! tier, a swapped app group's segment too (spike S10-2), and every mismatch
//! leaves the slot empty for a cold prefill.

extern crate std;

use crate::cache_tests::assert_cache_holds_its_tokens;
use crate::chat::{Budget, Engine, Role, Turn};
use crate::fixture::{self, Spec};
use crate::segments::{Key, Refused};
use crate::{Next, Sampler};
use alloc::vec::Vec;
use quant::Tier;

pub(crate) const ROOMY: Budget = Budget {
    kv_bytes: 64 << 20,
    other_bytes: 64 << 20,
};

pub(crate) fn key(tier: Tier) -> Key {
    Key {
        model_sha256: [7; 32],
        tier,
        pack_id: 0x5cb3_671b_050b_730e,
        slot: 1,
    }
}

/// The prompt a slot is saved for, then one that starts with it.
pub(crate) fn saved() -> [Turn<'static>; 2] {
    [
        Turn::new(Role::System, "You run inside Kernel AI. Answer briefly."),
        Turn::new(Role::User, "hello there"),
    ]
}

pub(crate) fn later() -> [Turn<'static>; 4] {
    [
        Turn::new(Role::System, "You run inside Kernel AI. Answer briefly."),
        Turn::new(Role::User, "hello there"),
        Turn::new(Role::Assistant, "Hi."),
        Turn::new(Role::User, "and now?"),
    ]
}

/// A reply to `turns`, greedy, of at most `max_new` tokens.
pub(crate) fn reply(
    engine: &mut Engine<'_>,
    turns: &[Turn<'_>],
    max_new: usize,
) -> crate::chat::Reply {
    engine
        .reply(turns, max_new, &mut Sampler::greedy(), None, |_| {
            Next::Continue
        })
        .unwrap()
}

/// `turns`' prompt computed into `engine`, and its slot saved.
pub(crate) fn file(engine: &mut Engine<'_>, key: &Key) -> Vec<u8> {
    // One token made and never run: the cache holds the prompt alone.
    reply(engine, &saved(), 1);
    let mut out = Vec::new();
    engine
        .save_slot(key, &mut |bytes| {
            out.extend_from_slice(bytes);
            true
        })
        .unwrap();
    out
}

pub(crate) fn reader(bytes: &[u8]) -> impl FnMut(&mut [u8]) -> bool + '_ {
    let mut at = 0;
    move |buf| match bytes.get(at..at + buf.len()) {
        Some(part) => {
            buf.copy_from_slice(part);
            at += buf.len();
            true
        }
        None => false,
    }
}

#[test]
fn a_restored_slot_answers_as_a_fresh_one_on_every_tier() {
    let bytes = fixture::build(&Spec::tiny());
    for tier in Tier::all() {
        let mut first = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let saved = file(&mut first, &key(tier));
        let mut restored = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let n = restored
            .restore_slot(&key(tier), &later(), &mut reader(&saved))
            .unwrap();
        assert!(n > 0);
        assert_cache_holds_its_tokens(&bytes, tier, &restored);
        let mut fresh = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let (got, want) = (
            reply(&mut restored, &later(), 12),
            reply(&mut fresh, &later(), 12),
        );
        assert_eq!(got.cached, n, "{}", tier.name());
        assert_eq!(want.cached, 0);
        assert_eq!(
            (got.bytes, got.tokens),
            (want.bytes, want.tokens),
            "{}",
            tier.name()
        );
        assert_cache_holds_its_tokens(&bytes, tier, &restored);
    }
}

/// After a restore the slot holds the file's tokens, all of them, however few
/// the next prompt shares: what llm compares with the prefix it would write.
#[test]
fn a_restored_slot_holds_as_many_tokens_as_its_file() {
    let bytes = fixture::build(&Spec::tiny());
    let tier = Tier::best();
    let mut first = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    let saved = file(&mut first, &key(tier));
    let written = first.cached_len();
    assert!(written > 0);
    let mut restored = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    assert_eq!(restored.cached_len(), 0);
    restored
        .restore_slot(&key(tier), &later(), &mut reader(&saved))
        .unwrap();
    assert_eq!(restored.cached_len(), written);
}

/// What a refusal case changes: its name, key, file, prompt and the refusal.
type Case<'a> = (&'a str, Key, Vec<u8>, &'a [Turn<'a>], Refused);

#[test]
fn every_mismatch_leaves_the_slot_empty() {
    let bytes = fixture::build(&Spec::tiny());
    let tier = Tier::best();
    let mut first = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    let good = file(&mut first, &key(tier));
    let other = |edit: fn(&mut Key)| {
        let mut k = key(tier);
        edit(&mut k);
        k
    };
    let byte_flipped = |at: usize| {
        let mut b = good.clone();
        b[at] ^= 1;
        b
    };
    let header = crate::segments::HEADER;
    let next = later();
    let cases: Vec<Case<'_>> = alloc::vec![
        (
            "model",
            other(|k| k.model_sha256[0] = 8),
            good.clone(),
            &next,
            Refused::Key
        ),
        (
            "pack",
            other(|k| k.pack_id += 1),
            good.clone(),
            &next,
            Refused::Key
        ),
        (
            "slot",
            other(|k| k.slot = 0),
            good.clone(),
            &next,
            Refused::Key
        ),
        ("magic", key(tier), byte_flipped(0), &next, Refused::Magic),
        (
            "a token",
            key(tier),
            byte_flipped(header),
            &next,
            Refused::Tokens
        ),
        (
            "a value",
            key(tier),
            byte_flipped(good.len() - 1),
            &next,
            Refused::Values
        ),
        (
            "short",
            key(tier),
            good[..good.len() - 2].to_vec(),
            &next,
            Refused::Short
        ),
    ];
    for (what, key, file, turns, why) in cases {
        let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        // Something cached before, which the refusal must not leave behind.
        reply(&mut engine, &[Turn::new(Role::User, "warm")], 1);
        let refused = engine.restore_slot(&key, turns, &mut reader(&file));
        assert_eq!(refused, Err(why), "{what}");
        assert_eq!(reply(&mut engine, &later(), 1).cached, 0, "{what}");
    }
    // Another tier's file is refused too.
    if let Some(other_tier) = Tier::all().find(|&t| t != tier) {
        let mut engine = Engine::load(&bytes, other_tier, 256, ROOMY).unwrap();
        let refused = engine.restore_slot(&key(other_tier), &later(), &mut reader(&good));
        assert_eq!(refused, Err(Refused::Key));
    }
    // A model of another shape.
    let wide = fixture::build(&Spec {
        n_layer: Spec::tiny().n_layer + 1,
        ..Spec::tiny()
    });
    let mut engine = Engine::load(&wide, tier, 256, ROOMY).unwrap();
    let refused = engine.restore_slot(&key(tier), &later(), &mut reader(&good));
    assert!(
        matches!(refused, Err(Refused::Shape | Refused::Tokens)),
        "{refused:?}"
    );
}

/// `kai-cache` as a new disk has it (zeros), with another disk's bytes in it,
/// and with a header whose count of positions was damaged: each is refused, a
/// count the slot cannot hold before any room is made for it, and the reply is
/// then a fresh engine's.
#[test]
fn a_blank_foreign_or_damaged_region_costs_only_the_prefill() {
    let bytes = fixture::build(&Spec::tiny());
    let tier = Tier::best();
    let mut fresh = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    let good = file(&mut fresh, &key(tier));
    let want = reply(&mut fresh, &later(), 12);
    let positions = |n: u32| {
        let mut b = good.clone();
        b[76..80].copy_from_slice(&n.to_le_bytes());
        b
    };
    let held = u32::from_le_bytes(good[76..80].try_into().unwrap());
    let noise = (0..good.len()).map(|i| (i * 167 + 13) as u8).collect();
    for (what, region, why) in [
        ("blank", alloc::vec![0; good.len()], Refused::Magic),
        ("foreign", noise, Refused::Magic),
        ("no positions", positions(0), Refused::Shape),
        ("one too many", positions(257), Refused::Shape),
        ("the most", positions(u32::MAX), Refused::Shape),
        ("one fewer", positions(held - 1), Refused::Tokens),
    ] {
        let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let refused = engine.restore_slot(&key(tier), &later(), &mut reader(&region));
        assert_eq!(refused, Err(why), "{what}");
        let got = reply(&mut engine, &later(), 12);
        assert_eq!((got.cached, got.bytes), (0, want.bytes.clone()), "{what}");
    }
}

#[test]
fn a_stopped_writer_leaves_a_file_that_is_refused() {
    let bytes = fixture::build(&Spec::tiny());
    let tier = Tier::best();
    let mut engine = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    reply(&mut engine, &saved(), 1);
    let mut out = Vec::new();
    let mut calls = 0;
    let stopped = engine.save_slot(&key(tier), &mut |part| {
        calls += 1;
        out.extend_from_slice(part);
        calls < 2
    });
    assert!(stopped.is_err());
    let mut fresh = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    assert!(
        fresh
            .restore_slot(&key(tier), &later(), &mut reader(&out))
            .is_err()
    );
}

/// A prompt that shares only the template's start with the file reuses only
/// that, and answers as a fresh engine; the saved prompt itself reuses all but
/// its last token, whose logits the reply needs.
#[test]
fn a_prompt_reuses_only_what_it_shares_with_the_file() {
    let bytes = fixture::build(&Spec::tiny());
    let tier = Tier::best();
    let mut first = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
    let saved_file = file(&mut first, &key(tier));
    let bye = [Turn::new(Role::User, "bye")];
    for turns in [&bye[..], &saved()[..]] {
        let mut restored = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let n = restored
            .restore_slot(&key(tier), turns, &mut reader(&saved_file))
            .unwrap();
        let mut fresh = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        let (got, want) = (reply(&mut restored, turns, 8), reply(&mut fresh, turns, 8));
        assert_eq!(got.cached, n);
        assert_eq!(n, got.prompt_tokens.min(n));
        assert_eq!((got.bytes, got.tokens), (want.bytes, want.tokens));
    }
}

/// The layered `act` prompt of spike S10-2 (ADR 0010 §6): the pack, the apps
/// turn's index lines and the request, then one app group's full lines.
fn group_round(lines: &'static str) -> [Turn<'static>; 4] {
    [
        Turn::new(Role::System, "You run inside Kernel AI. Rows: say(text)."),
        Turn::new(
            Role::System,
            "apps: todo: todo_add todo_list; timer: timer_set",
        ),
        Turn::new(Role::User, "add milk to my list"),
        Turn::new(Role::System, lines),
    ]
}

/// S10-2's swap: a slot saved after one group's second round, restored for
/// another group's, reuses the start they share (the pack, the apps turn and
/// the request) and answers as a freshly computed slot, on every tier; for
/// its own group it reuses all but the prompt's last token.
#[test]
fn a_swapped_group_segment_answers_as_a_fresh_one_on_every_tier() {
    let bytes = fixture::build(&Spec::tiny());
    let todo = group_round("todo_add(item): adds an item. todo_list(): lists them.");
    let timer = group_round("timer_set(minutes): starts a timer.");
    for tier in Tier::all() {
        let mut first = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
        // One token made and never run: the cache holds the prompt alone.
        reply(&mut first, &todo, 1);
        let mut saved = Vec::new();
        first
            .save_slot(&key(tier), &mut |part| {
                saved.extend_from_slice(part);
                true
            })
            .unwrap();
        let before_request = first.conversation_tokens(&todo[..2]);
        for (turns, own) in [(&todo, true), (&timer, false)] {
            let mut restored = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
            let n = restored
                .restore_slot(&key(tier), turns, &mut reader(&saved))
                .unwrap();
            let whole = restored.conversation_tokens(turns);
            if own {
                assert_eq!(n, whole - 1, "{}", tier.name());
            } else {
                assert!(n > before_request && n < whole, "{}: {n}", tier.name());
            }
            let mut fresh = Engine::load(&bytes, tier, 256, ROOMY).unwrap();
            let (got, want) = (
                reply(&mut restored, turns, 12),
                reply(&mut fresh, turns, 12),
            );
            assert_eq!(got.cached, n, "{}", tier.name());
            assert_eq!(want.cached, 0);
            assert_eq!(
                (got.bytes, got.tokens),
                (want.bytes, want.tokens),
                "{} own={own}",
                tier.name()
            );
            assert_cache_holds_its_tokens(&bytes, tier, &restored);
        }
    }
}

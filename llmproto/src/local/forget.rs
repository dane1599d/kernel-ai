//! llm's `new` in the engine (agents M2, "forgetting really forgets"). The
//! shell sends `new` whenever a memory is forgotten, and llm clears the
//! person's conversation. Forgetting the memory has to go further: the
//! person's KV slots still hold positions computed from it, from the last
//! `act` request's State line (`kaimem::prompt::state`), from history's turns,
//! and from the lines the script slot was given. A warm-up would only cut
//! those positions off the end, leaving their keys and values in memory until
//! some longer prompt wrote over them.
//!
//! So `new` wipes each of the person's slots (keys, values and tokens zeroed),
//! and llm then fills each again from its `kai-kv 1` file. Those files hold
//! the prefixes alone: the pack and its mode turn, or the script system prompt,
//! saved only while no conversation was in the slot. The other way, computing
//! the prefix again without the forgotten row, costs a prefill of the whole
//! pack (about 40 s on the CPU tier, S13-1), where reading the file takes
//! about 0.4 s; and the prefix never held a memory to begin with.

use infer::chat::Engine;

/// Wipes each of `slots` in `engine`, its keys, values and tokens zeroed, so
/// nothing computed from the conversation, a State line or a request is left
/// in it. The engine is left on the last of them.
pub fn wipe(engine: &mut Engine<'_>, slots: &[usize]) {
    for &slot in slots {
        engine.use_slot(slot);
        engine.wipe_slot();
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::act::{self, ActRequest, History, Turn};
    use crate::local::act::{Slots, act, grammar, pack_id, restore, warm};
    use alloc::string::String;
    use alloc::vec::Vec;
    use infer::Next;
    use infer::chat::Budget;
    use infer::segments::Key;

    /// The memory's word, which only the State line and history carry.
    const WORD: &str = "Zephyrine";

    /// After a request whose State line and history held a memory, `wipe`
    /// leaves the person's slots holding nothing: the request is uncached
    /// again in full. Filled again from the act prefix's file, the act slot
    /// is that file byte for byte, with no position from the request.
    #[test]
    fn a_wiped_slot_keeps_nothing_of_a_forgotten_memory_and_its_file_brings_back_the_prefix() {
        let text = [
            crate::local::system_prompts(),
            crate::pack::render(crate::pack::Format::Dsl1),
        ]
        .join("\n");
        let bytes = infer::fixture::local_script(&text);
        let budget = Budget {
            kv_bytes: 64 << 20,
            other_bytes: 64 << 20,
        };
        let g = grammar().unwrap();
        let mut engine = Engine::load(&bytes, quant::Tier::best(), 3072, budget).unwrap();
        engine.add_slot(usize::MAX).unwrap();
        let slots = Slots::TWO;
        let key = Key {
            model_sha256: [7; 32],
            tier: engine.about().tier,
            pack_id: pack_id(),
            slot: slots.act as u8,
        };
        // The prefix's file, saved as llm saves it: warmed with no conversation.
        engine.use_slot(slots.act);
        let mut history = History::new();
        warm(&mut engine, &g, &history, |_| Next::Continue).unwrap();
        let mut file = Vec::new();
        let saved = |out: &mut Vec<u8>, engine: &Engine<'_>| {
            out.clear();
            engine
                .save_slot(&key, &mut |b| {
                    out.extend_from_slice(b);
                    true
                })
                .unwrap();
        };
        saved(&mut file, &engine);
        // The memory in history and in the next request's State.
        let turn = Turn {
            line: alloc::format!("remember that my bike is called {WORD}"),
            call: String::from(r#"{"name":"memory_remember","arguments":{}}"#),
            result: String::from("Kai will remember that (memory 1)"),
        };
        history.push(turn, 30, act::history::HISTORY_MAX);
        let request = ActRequest {
            line: "what is my bike called".into(),
            state: alloc::format!("the user said earlier (facts only): my bike is called {WORD}"),
            timeout_ms: 1,
            read: None,
            apps: String::new(),
        };
        let _ = act(&mut engine, &g, &request, &history, |_| Next::Continue);
        let prompt = act::request(&request, &history);
        let asked = crate::local::turns(&prompt);
        let whole = engine.conversation_tokens(&asked);
        assert!(engine.uncached_tokens(&asked) < whole / 2);
        // `new`.
        history.clear();
        wipe(&mut engine, &[slots.act, slots.script]);
        for slot in [slots.act, slots.script] {
            engine.use_slot(slot);
            assert_eq!(engine.cached_len(), 0, "slot {slot}");
            assert_eq!(engine.uncached_tokens(&asked), whole, "slot {slot}");
        }
        // The act slot from its file: the prefix, and nothing of the request.
        engine.use_slot(slots.act);
        let mut at = 0;
        let mut input = |buf: &mut [u8]| match file.get(at..at + buf.len()) {
            Some(part) => {
                buf.copy_from_slice(part);
                at += buf.len();
                true
            }
            None => false,
        };
        restore(&mut engine, &history, &key, &mut input).unwrap();
        let mut again = Vec::new();
        saved(&mut again, &engine);
        assert_eq!(again, file);
    }
}

//! llm's `new` in the engine (agents M2, "forgetting really forgets"). The
//! shell sends `new` whenever a memory is forgotten, and llm clears the
//! person's conversation. The person's KV slots also hold positions computed
//! from the memory: the last `act` request's State line
//! (`kaimem::prompt::state`) and history's turns in the act slot, and the
//! lines the script slot was given. A warm-up only cuts those positions off
//! the end, which leaves their keys, values and tokens in memory.
//!
//! So `new` keeps each slot's prefix, which never held a memory (the pack, its
//! mode turn and the apps' turn with no conversation; the script or program
//! system prompt), and zeroes everything after it to the slot's end
//! ([`infer::chat::Engine::keep_only`]). Dropping the rest this way needs no
//! file and no prefill, where computing the prefix again without the row
//! would be a prefill of the whole pack (about 40 s on the CPU tier, S13-1).

use super::act::{Grammar, Slots};
use crate::act::{self, History};
use crate::chat;
use infer::chat::{Engine, Role, Turn};

/// `new` on the person's slots: the act slot, and the script slot when
/// `script` (no agent's answer waits there, kept nowhere else), each keep
/// their prefix alone and are zeroed past it. The engine is left on the last.
pub fn forget(engine: &mut Engine<'_>, grammar: &Grammar, slots: Slots, script: bool) {
    engine.use_slot(slots.act);
    let prefix = chat::Request {
        messages: act::prefix_with(&History::new(), grammar.apps_turn()),
        max_tokens: 1,
    };
    let keep = engine.shared_with(&super::turns(&prefix));
    engine.keep_only(keep);
    if script {
        forget_script(engine, slots.script);
    }
}

/// The script slot `slot` after `new`, or once the agent's answer that held
/// it is gone: its system prompt (the script's, or the `c-1` card's at `c>`)
/// kept, everything after zeroed.
pub fn forget_script(engine: &mut Engine<'_>, slot: usize) {
    engine.use_slot(slot);
    let prompts = [
        crate::script::system_prompt(),
        crate::program::system_prompt(),
    ];
    let keep = prompts
        .iter()
        .map(|prompt| engine.shared_with(&[Turn::new(Role::System, prompt)]))
        .max()
        .unwrap_or(0);
    engine.keep_only(keep);
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::act::{ActRequest, Turn as Said};
    use crate::local::act::{act, grammar, warm};
    use crate::script::ScriptRequest;
    use alloc::string::String;
    use infer::Next;
    use infer::chat::Budget;

    /// The memory's word, which only the State line, history and a line hold.
    const WORD: &str = "Zephyrine";

    /// After an `act` request whose State line and history held a memory, and
    /// a script request whose line did, `forget` leaves each slot its prefix
    /// alone: every key, value and token past it is zero, the buffers' spare
    /// room included, and the next request computes everything after it.
    #[test]
    fn forgetting_keeps_each_slots_prefix_and_zeroes_every_position_after_it() {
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
        // The script slot: its prompt, then a line with the word.
        engine.use_slot(slots.script);
        let line = ScriptRequest {
            request: alloc::format!("name my bike {WORD}"),
            repair: None,
            timeout_ms: 1,
            lang: crate::script::Lang::Rhai,
        };
        let _ = crate::local::script(&mut engine, &line, |_| Next::Continue);
        let system = crate::script::system_prompt();
        let script_prefix = engine.shared_with(&[Turn::new(Role::System, &system)]);
        assert!(
            engine.cached_len() > script_prefix,
            "the line is in the slot"
        );
        // The act slot: the prefix warmed, then the memory in history and State.
        engine.use_slot(slots.act);
        let mut history = History::new();
        warm(&mut engine, &g, &history, |_| Next::Continue).unwrap();
        let turn = Said {
            line: String::from("remember (memory 1)"),
            call: String::from(r#"{"name":"memory_remember","arguments":{}}"#),
            result: alloc::format!("Your bike is called {WORD}."),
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
        // The request, State and history with it, is what the slot holds.
        let asked = act::request_with(&request, &history, g.apps_turn());
        let asked = crate::local::turns(&asked);
        let whole = engine.conversation_tokens(&asked);
        // All but the generation prompt the answer replaced, and further than
        // the same request without its State line: State's tokens are in it.
        let held = engine.shared_with(&asked);
        assert!(held + 16 >= whole, "{held} of {whole}");
        let bare = ActRequest {
            state: String::new(),
            ..request.clone()
        };
        let bare = act::request_with(&bare, &history, g.apps_turn());
        assert!(engine.shared_with(&crate::local::turns(&bare)) < held);
        let prefix = chat::Request {
            messages: act::prefix_with(&History::new(), g.apps_turn()),
            max_tokens: 1,
        };
        let act_prefix = engine.shared_with(&crate::local::turns(&prefix));
        assert!(act_prefix > 100 && act_prefix + 20 < whole);
        // `new`.
        history.clear();
        forget(&mut engine, &g, slots, true);
        for (slot, keep) in [(slots.act, act_prefix), (slots.script, script_prefix)] {
            engine.use_slot(slot);
            assert_eq!(engine.cached_len(), keep, "slot {slot}");
            assert!(engine.zeroed_past(keep), "slot {slot}");
        }
        engine.use_slot(slots.act);
        assert_eq!(engine.uncached_tokens(&asked), whole - act_prefix);
        // The next warm-up computes the prefix's end; nothing past it comes back.
        warm(&mut engine, &g, &history, |_| Next::Continue).unwrap();
        assert!(engine.zeroed_past(engine.cached_len()));
    }
}

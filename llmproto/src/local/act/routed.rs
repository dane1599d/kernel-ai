//! [`routed`]: [`super::act`] in the act slot, then a `script` call's code
//! written by today's script prompt in the script slot ([`script_stage`]).
//! Moving to the script slot is the caller's: llm restores the script prompt
//! there first when an agent's ask took the slot it shares (S13-1).

use super::{ActError, ActRequest, Call, Grammar, History, LANGS, Slots, act};
use crate::script;
use alloc::string::String;
use infer::Next;
use infer::chat::{Engine, Step};

/// [`act`] in the act slot, with a `script` call's code written by today's
/// script prompt in the script slot (see the module's note). Words in its
/// envelope's summary instead of code become `say`. `on_step` keeps one time
/// limit over both decodes. `to_script` moves the engine to the script slot
/// (`slots.script`) as the script stage begins, and only then: a call that is
/// not `script` never moves there. Before the script stage, `room` is told how
/// many prompt tokens it would compute; if it says there is no time for them,
/// the call fails at once instead of running out of time half way (S02-2's
/// first request, while the script slot was still warming).
#[allow(clippy::too_many_arguments)]
pub fn routed<'e>(
    engine: &mut Engine<'e>,
    grammar: &Grammar,
    request: &ActRequest,
    history: &History,
    slots: Slots,
    to_script: impl FnOnce(&mut Engine<'e>, usize),
    room: impl FnMut(usize) -> bool,
    mut on_step: impl FnMut(Step) -> Next,
) -> Result<Call, ActError> {
    engine.use_slot(slots.act);
    let call = act(engine, grammar, request, history, &mut on_step)?;
    script_stage(engine, call, request, slots, to_script, room, on_step)
}

/// What comes after [`act`]'s `call` in [`routed`]: the call itself unless it
/// is `script`; else `to_script` moves the engine to `slots.script`, `room` is
/// asked, and the script prompt writes the code.
pub fn script_stage<'e>(
    engine: &mut Engine<'e>,
    call: Call,
    request: &ActRequest,
    slots: Slots,
    to_script: impl FnOnce(&mut Engine<'e>, usize),
    mut room: impl FnMut(usize) -> bool,
    on_step: impl FnMut(Step) -> Next,
) -> Result<Call, ActError> {
    if call.name != "script" {
        return Ok(call);
    }
    to_script(engine, slots.script);
    let asked = script::ScriptRequest {
        request: request.line.clone(),
        repair: None,
        timeout_ms: request.timeout_ms,
        lang: script::Lang::Rhai,
    };
    let prompt = script::request_with(&asked.request, None, false);
    if !room(engine.uncached_tokens(&crate::local::turns(&prompt))) {
        return Err(ActError::Local(String::from(
            "the AI is still loading its script prompt; try again in a few seconds",
        )));
    }
    let (name, key, value) = match crate::local::script_with(engine, &asked, false, on_step) {
        Ok(answer) => ("script", "code", answer.script),
        Err(script::AnswerError::NoScript(words)) => ("say", "text", words),
        // `ActError::Local` adds its own "local model: ".
        Err(script::AnswerError::Local(why)) => return Err(ActError::Local(why)),
        Err(error) => return Err(ActError::Local(error.describe())),
    };
    let mut arguments = serde_json::Map::new();
    arguments.insert(key.into(), serde_json::Value::String(value));
    if name == "script" {
        arguments.insert("lang".into(), serde_json::Value::String(LANGS[0].into()));
    }
    Ok(Call {
        name: name.into(),
        arguments,
    })
}

#[cfg(test)]
mod tests {
    use super::{ActError, ActRequest, Call, Slots, script_stage};
    use alloc::string::String;
    use core::cell::Cell;
    use infer::Next;
    use infer::chat::Engine;

    fn engine(bytes: &[u8]) -> Engine<'_> {
        let budget = infer::chat::Budget {
            kv_bytes: 64 << 20,
            other_bytes: 64 << 20,
        };
        let tier = quant::Tier::all().next().unwrap();
        let mut engine = Engine::load(bytes, tier, 3072, budget).unwrap();
        engine.add_slot(usize::MAX).unwrap();
        engine
    }

    fn call(name: &str) -> Call {
        Call {
            name: name.into(),
            arguments: serde_json::Map::new(),
        }
    }

    fn request() -> ActRequest {
        ActRequest {
            line: "how much memory is free".into(),
            state: String::new(),
            timeout_ms: 1,
            read: None,
            apps: String::new(),
        }
    }

    /// S13-1: the script stage moves to the script slot through the caller's
    /// `to_script`, once, before it counts or computes the script prompt, so
    /// llm can restore that prompt there first (an agent's ask took the slot
    /// it shares). Any other call never moves there, so a request with no
    /// script stage pays for no restore.
    #[test]
    fn the_script_slot_is_the_callers_to_move_to_and_only_for_a_script_call() {
        let text = crate::local::system_prompts();
        let bytes = infer::fixture::local_script(&text);
        let request = request();
        for name in ["set_policy", "say", "cpus"] {
            let mut engine = engine(&bytes);
            let moved = Cell::new(false);
            let answer = script_stage(
                &mut engine,
                call(name),
                &request,
                Slots::TWO,
                |_, _| moved.set(true),
                |_| panic!("{name}: no script prompt to count"),
                |_| Next::Continue,
            );
            assert_eq!(answer, Ok(call(name)));
            assert!(!moved.get(), "{name} moved to the script slot");
        }
        let mut engine = engine(&bytes);
        let (moved, counted) = (Cell::new(0), Cell::new(false));
        let answer = script_stage(
            &mut engine,
            call("script"),
            &request,
            Slots::TWO,
            |engine, slot| {
                assert!(!counted.get(), "moved after the prompt was counted");
                assert_eq!(slot, Slots::TWO.script);
                moved.set(moved.get() + 1);
                engine.use_slot(slot);
            },
            |_| {
                counted.set(true);
                false
            },
            |_| Next::Continue,
        );
        assert_eq!(moved.get(), 1);
        assert!(counted.get());
        assert!(matches!(answer, Err(ActError::Local(_))), "{answer:?}");
    }
}

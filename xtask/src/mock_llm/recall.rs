//! M2's gate, "forgetting really forgets" (`kernel/src/mem_forgets_tests.rs`):
//! [`PROBE`]'s `act` is answered with a `say` naming where the request the
//! mock received carried [`WORD`], so the case reads what llm sent without the
//! answer ever saying the word itself (a reply that did would reach history).

use serde_json::{Value, json};

/// The probe's line: it shares "called" with each of the case's memories, so
/// the shell's State line carries those still kept (`kaimem::prompt::state`).
pub const PROBE: &str = "what is my bike called";
/// The memories' distinctive word: in no pack, prompt or canned reply.
pub const WORD: &str = "Zephyrine";

/// [`PROBE`]'s call, from the request's last message (its State line and
/// line) and every earlier one (the system prompt, the mode turn and
/// history's turns); `None` for any other line.
pub(super) fn call(line: &str, last: &Value, earlier: &[Value]) -> Option<String> {
    if line != PROBE {
        return None;
    }
    let holds = |m: &Value| m["content"].as_str().is_some_and(|t| t.contains(WORD));
    let mut seen = Vec::new();
    if holds(last) {
        seen.push("its State");
    }
    if earlier.iter().any(holds) {
        seen.push("history");
    }
    let text = match seen.is_empty() {
        true => String::from("The request held the watched word nowhere."),
        false => format!(
            "The request held the watched word in {}.",
            seen.join(" and ")
        ),
    };
    Some(json!({"name": "say", "arguments": {"text": text}}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(call: &str) -> String {
        let call: Value = serde_json::from_str(call).unwrap();
        call["arguments"]["text"].as_str().unwrap().to_string()
    }

    /// Each place the word is in is named, never the word; other lines pass.
    #[test]
    fn the_probe_names_where_the_word_was_and_never_says_it() {
        let msg = |text: &str| json!({"role": "user", "content": text});
        let state = msg(&format!(
            "State: my bike is called {WORD}\nRequest: {PROBE}"
        ));
        let plain = msg(&format!("Request: {PROBE}"));
        let turn = msg(&format!("Request: remember that my bike is called {WORD}"));
        let system = [msg("pack"), msg("mode")];
        let with_turn = [msg("pack"), msg("mode"), turn];
        let cases = [
            (&state, &with_turn[..], "in its State and history."),
            (&state, &system[..], "in its State."),
            (&plain, &with_turn[..], "in history."),
            (&plain, &system[..], "nowhere."),
        ];
        for (last, earlier, ends) in cases {
            let text = said(&call(PROBE, last, earlier).unwrap());
            assert!(text.ends_with(ends), "{text}");
            assert!(!text.contains(WORD));
        }
        assert!(call("what is my boat called", &state, &with_turn).is_none());
    }
}

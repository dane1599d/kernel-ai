//! M2's gate, "forgetting really forgets" (`kernel/src/mem_forgets_tests.rs`):
//! [`PROBE`]'s `act` is answered with a `say` naming where the request the
//! mock received carried [`WORD`], so the case reads what llm sent without the
//! answer ever saying the word itself (a reply that did would reach history).
//!
//! A memory row's turn reaches llm scrubbed (M2 part 1: its line is
//! `remember (memory 1)` and its call has no arguments), so the word reaches
//! history only as a model's answer that repeats what State showed it:
//! [`ECHO`]'s, a `say` that names it.

use serde_json::{Value, json};

/// The probe's line: it shares "called" with each of the case's memories, so
/// the shell's State line carries those still kept (`kaimem::prompt::state`).
pub const PROBE: &str = "what is my bike called";
/// A line answered with the word, as a model repeating its State line would.
pub const ECHO: &str = "tell me about my bike";
/// The memories' distinctive word: in no pack, prompt or other canned reply.
pub const WORD: &str = "Zephyrine";

/// [`PROBE`]'s and [`ECHO`]'s calls, from the request's last message (its
/// State line and line) and every earlier one (the system prompt, the mode
/// turn and history's turns); `None` for any other line.
pub(super) fn call(line: &str, last: &Value, earlier: &[Value]) -> Option<String> {
    let text = match line {
        ECHO => format!("Your bike is called {WORD}."),
        PROBE => probed(last, earlier),
        _ => return None,
    };
    Some(json!({"name": "say", "arguments": {"text": text}}).to_string())
}

/// Where the probe's request held [`WORD`], never the word.
fn probed(last: &Value, earlier: &[Value]) -> String {
    let holds = |m: &Value| m["content"].as_str().is_some_and(|t| t.contains(WORD));
    let mut seen = Vec::new();
    if holds(last) {
        seen.push("its State");
    }
    if earlier.iter().any(holds) {
        seen.push("history");
    }
    match seen.is_empty() {
        true => String::from("The request held the watched word nowhere."),
        false => format!(
            "The request held the watched word in {}.",
            seen.join(" and ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llmproto::act::{History, Turn};
    use llmproto::chat::{Message, Role};

    fn said(call: &str) -> String {
        let call: Value = serde_json::from_str(call).unwrap();
        call["arguments"]["text"].as_str().unwrap().to_string()
    }

    /// Messages as llm sends them: `history`'s turns after the two system ones.
    fn earlier(history: &History) -> Vec<Value> {
        let system = [
            Message::new(Role::System, "pack"),
            Message::new(Role::System, "mode"),
        ];
        system
            .into_iter()
            .chain(history.messages())
            .map(|m| serde_json::to_value(m).unwrap())
            .collect()
    }

    fn turn(line: &str, call: &str, result: &str) -> Turn {
        Turn {
            line: line.into(),
            call: call.into(),
            result: result.into(),
        }
    }

    /// The remember's turn as the shell sends it (scrubbed) holds no word;
    /// the echo's answer does. Each place is named, never the word; other
    /// lines pass.
    #[test]
    fn the_probe_names_where_the_word_was_and_never_says_it() {
        let msg = |text: &str| json!({"role": "user", "content": text});
        let mut history = History::new();
        let remembered = turn(
            "remember (memory 1)",
            r#"{"name":"memory_remember","arguments":{}}"#,
            "Kai will remember that (memory 1)",
        );
        history.push(remembered, 1, 100);
        let scrubbed = earlier(&history);
        let echo = said(&call(ECHO, &msg(ECHO), &scrubbed).unwrap());
        assert!(echo.contains(WORD));
        history.push(turn(ECHO, "{}", &echo), 1, 100);
        let echoed = earlier(&history);
        let state = msg(&format!(
            "State: my bike is called {WORD}\nRequest: {PROBE}"
        ));
        let plain = msg(&format!("Request: {PROBE}"));
        let cases = [
            (&state, &echoed, "in its State and history."),
            (&state, &scrubbed, "in its State."),
            (&plain, &echoed, "in history."),
            (&plain, &scrubbed, "nowhere."),
        ];
        for (last, earlier, ends) in cases {
            let text = said(&call(PROBE, last, earlier).unwrap());
            assert!(text.ends_with(ends), "{text}");
            assert!(!text.contains(WORD));
        }
        assert!(call("what is my boat called", &state, &echoed).is_none());
    }
}

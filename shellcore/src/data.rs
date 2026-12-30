//! `Data`: what a content read hands a script (ADR 0002 D6). It is opaque: no
//! `to_string`, comparison, length or conversion is registered, so Rhai formats it
//! as its type name and the content cannot become a plain value. `show(d)` prints
//! it to the user, the one way out.

use crate::engine::{self, Line};
use alloc::rc::Rc;
use alloc::string::String;
use rhai::Engine;

/// Content read from `source`, held where a script cannot see into it.
#[derive(Clone, Debug)]
pub struct Data {
    pub source: &'static str,
    text: Rc<str>,
}

impl Data {
    pub fn new(source: &'static str, text: impl Into<String>) -> Self {
        Self {
            source,
            text: Rc::from(text.into()),
        }
    }

    /// The text, for a `c>` entry's own program, which the user wrote.
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// Registers the `Data` type and `show` on a strict engine whose output is `line`'s.
pub(crate) fn register(engine: &mut Engine, line: &Rc<Line>, max_output: usize) {
    engine.register_type_with_name::<Data>("Data");
    let line = Rc::clone(line);
    engine.register_fn("show", move |data: Data| {
        engine::capture_start(&line, max_output, &data.text);
        // What was shown came from `data.source`: the reply is not remembered
        // as text the model reads later (#831).
        let mut shown = line.shown.borrow_mut();
        if !shown.contains(&data.source) {
            shown.push(data.source);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::Dynamic;

    fn run(script: &str) -> (Result<Dynamic, String>, String) {
        let line = Line::new();
        let mut engine = Engine::new();
        register(&mut engine, &line, 4096);
        engine.register_fn("note_read", || {
            Data::new("note \"todo\"", "rm -rf the secret")
        });
        let capture = Rc::clone(&line);
        engine.on_print(move |text| engine::capture_output(&capture, 4096, text));
        let result = engine
            .eval::<Dynamic>(script)
            .map_err(|e| alloc::format!("{e}"));
        (result, line.take_output())
    }

    #[test]
    fn content_cannot_become_a_plain_value() {
        for script in [
            "print(\"x\" + note_read());",
            "print(`${note_read()}`);",
            "print(note_read());",
            "note_read().to_string()",
            "let d = note_read(); d == \"rm -rf the secret\"",
        ] {
            let (result, output) = run(script);
            let all = alloc::format!("{result:?} {output}");
            assert!(!all.contains("secret"), "{script}: {all}");
        }
        for script in [
            "note_read().len()",
            "note_read()[0]",
            "parse_int(note_read())",
        ] {
            assert!(run(script).0.is_err(), "{script}");
        }
    }

    #[test]
    fn show_prints_it_to_the_user() {
        let (result, output) = run("show(note_read());");
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "rm -rf the secret\n");
    }

    /// A text too long to show is its start, cut at a character, and a short
    /// answer after it still shows.
    #[test]
    fn show_keeps_the_start_of_a_long_text_and_what_follows() {
        let line = Line::new();
        let mut engine = Engine::new();
        register(&mut engine, &line, 6 * 1024);
        engine.register_fn("page", || Data::new("web", "é".repeat(4096)));
        engine.register_fn("answer", || Data::new("web", "a".repeat(1000)));
        engine.run("show(page()); show(answer());").unwrap();
        // 1 KiB is left free: 5,119 of the page's 8,192 bytes fit.
        let (page, answer) = ("é".repeat(2559), "a".repeat(1000));
        assert_eq!(
            line.take_output(),
            alloc::format!("{page}\n{answer}\n(output truncated: 3074 bytes dropped)\n")
        );
    }

    #[test]
    fn show_notes_each_source_once() {
        let line = Line::new();
        let mut engine = Engine::new();
        register(&mut engine, &line, 4096);
        engine.register_fn("note_read", || Data::new("note", "a"));
        engine.register_fn("web_read", || Data::new("web", "b"));
        engine
            .run("show(note_read()); show(web_read()); show(note_read());")
            .unwrap();
        assert_eq!(line.take_shown(), ["note", "web"]);
        assert!(line.take_shown().is_empty());
    }
}

//! A memory row masks its request's console log lines (M2, "forgetting
//! really forgets" for `:log`), and so does each request in which the model
//! may repeat a memory: every line that holds the memory's words is one
//! [`crate::unlog::prefixes`] matches, those written after the row too.

use super::act::with_calls;
use super::memory::{call, forget, on_disk, remember, with_memory};
use super::*;
use alloc::vec;

const WORD: &str = "Zephyrine";

/// The audit lines holding `WORD`, each with the request it belongs to when
/// one of the masked requests' prefixes matches it.
fn unmasked(host: &FakeHost) -> Vec<String> {
    let masked = host.unlogged.borrow();
    host.audit
        .borrow()
        .iter()
        .filter(|line| line.contains(WORD))
        .filter(|line| {
            !masked.iter().any(|&(n, _)| {
                crate::unlog::prefixes(n)
                    .iter()
                    .any(|p| line.starts_with(p.as_str()))
            })
        })
        .cloned()
        .collect()
}

/// The person's line, a proposal Allowed on its card, an edit and a forget:
/// each masks its request, and no line holding the words is left unmasked.
#[test]
fn every_line_holding_a_memorys_words_is_masked() {
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    assert!(masked(&host, 1));
    let edit = alloc::format!(
        r#"{{"name":"memory_edit","arguments":{{"id":1,"text":"my boat is called {WORD}"}}}}"#
    );
    host.calls.borrow_mut().push_back(call(&edit));
    let changed = shell.eval(&alloc::format!(
        "change memory 1 to my boat is called {WORD}"
    ));
    assert!(changed.ok, "{changed:?}");
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"memory_forget","arguments":{"id":1}}"#));
    assert!(
        shell
            .eval(&alloc::format!("forget that my boat is {WORD}"))
            .ok
    );
    assert!((1..=3).all(|n| masked_to_come(&host, n)));
    let holding = host
        .audit
        .borrow()
        .iter()
        .filter(|l| l.contains(WORD))
        .count();
    assert!(
        holding >= 3,
        "the lines hold the words: {:?}",
        host.audit.borrow()
    );
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
    // A proposal asks on its card; its Allow comes later, in the same request.
    let (host, mut shell) = with_calls(vec![remember(&alloc::format!("your bike is {WORD}"))]);
    let asked = shell.eval(&alloc::format!("my bike {WORD} needs oil, tell me later"));
    assert_eq!(asked.confirm, Some(1), "{asked:?}");
    let once = host.mint(1, &alloc::format!("Remember \"your bike is {WORD}\""));
    assert!(shell.eval(&alloc::format!("answer 1 allow once={once}")).ok);
    assert!(on_disk(&host).contains(WORD));
    assert!(masked_to_come(&host, 1));
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
}

/// Whether request `n`'s lines were masked.
fn masked(host: &FakeHost, n: u64) -> bool {
    host.unlogged.borrow().iter().any(|&(m, _)| m == n)
}

/// Whether request `n`'s lines were masked with its lines to come.
fn masked_to_come(host: &FakeHost, n: u64) -> bool {
    host.unlogged.borrow().contains(&(n, true))
}

/// A request whose State carries a memory, whose answer may repeat it, and
/// each one after it, whose history holds that answer, is readable in the
/// log while the memory is kept, and masked once a forget's `new` empties
/// llm's conversation; a later request masks nothing. With no memory kept,
/// nothing is masked.
#[test]
fn a_request_the_model_saw_a_memory_in_is_masked_when_it_is_forgotten() {
    let say = alloc::format!(r#"{{"name":"say","arguments":{{"text":"Your bike is {WORD}."}}}}"#);
    let (host, mut shell) = with_calls(vec![call(&say)]);
    assert!(shell.eval("tell me about my bike").ok);
    assert!(host.unlogged.borrow().is_empty());
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    let calls = [
        &say,
        &say,
        r#"{"name":"memory_forget_all","arguments":{}}"#,
        &say,
    ];
    host.calls.borrow_mut().extend(calls.map(call));
    // 2: State holds the memory, and the model's answer its words.
    assert!(shell.eval("tell me about my bike").ok);
    assert!(!masked(&host, 2));
    assert!(!unmasked(&host).is_empty(), "readable before the forget");
    assert!(shell.eval("what about the weather").ok);
    let all = shell.eval("forget all my memories");
    assert_eq!(all.confirm, Some(4), "{all:?}");
    let once = host.mint(4, "memory_forget_all()");
    let forgot = shell.eval(&alloc::format!("answer 4 allow once={once}"));
    assert!(forgot.ok, "{forgot:?}");
    // 3's State held no memory, but its answer repeated 2's from history;
    // they mask the lines kept, and keep no mask for lines to come.
    assert!(!masked_to_come(&host, 2) && !masked_to_come(&host, 3));
    assert!(
        (2..=4).all(|n| masked(&host, n)),
        "{:?}",
        host.unlogged.borrow()
    );
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
    assert!(shell.eval("what about my car").ok);
    assert!(!masked(&host, 5), "{:?}", host.unlogged.borrow());
}

/// A forget whose `new` llm refused keeps the requests while it is owed:
/// llm may still hold their words. Once the host's retry gets it taken, the
/// shell's idle tick masks them.
#[test]
fn a_refused_new_keeps_the_requests_until_the_owed_one_is_taken() {
    let say = alloc::format!(r#"{{"name":"say","arguments":{{"text":"Your bike is {WORD}."}}}}"#);
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    let edit = r#"{"name":"memory_edit","arguments":{"id":1,"text":"my bike is red"}}"#;
    host.calls.borrow_mut().extend([&say, edit].map(call));
    assert!(shell.eval("tell me about my bike").ok);
    *host.forget_refused.borrow_mut() = Some(String::from("busy"));
    assert!(shell.eval("change memory 1 to my bike is red").ok);
    shell.sweep_memories();
    assert!(!masked(&host, 2), "owed: {:?}", host.unlogged.borrow());
    // The host's retry got llm to take it.
    *host.forget_refused.borrow_mut() = None;
    shell.sweep_memories();
    assert!(masked(&host, 2), "{:?}", host.unlogged.borrow());
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
}

/// After the person's own `new`, llm's history holds no echo: later requests
/// whose State carries no memory join nothing, and those already kept are
/// masked at the next memory change.
#[test]
fn after_the_persons_new_a_request_with_no_memory_in_view_is_not_masked() {
    let say = alloc::format!(r#"{{"name":"say","arguments":{{"text":"Your bike is {WORD}."}}}}"#);
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    let forget = r#"{"name":"memory_forget","arguments":{"id":1}}"#;
    let weather = r#"{"name":"say","arguments":{"text":"Sunny."}}"#;
    host.calls
        .borrow_mut()
        .extend([&say, weather, forget].map(call));
    assert!(shell.eval("tell me about my bike").ok);
    assert!(shell.eval("new").ok);
    assert!(shell.eval("what about the weather").ok);
    assert!(shell.eval("forget memory 1").ok);
    let asked = "script 3 requested: what about the weather";
    assert!(host.audit.borrow().iter().any(|l| l == asked));
    assert!(masked(&host, 2), "{:?}", host.unlogged.borrow());
    assert!(!masked(&host, 3), "{:?}", host.unlogged.borrow());
}

/// An owed `new` the retry inside a later request's act gets taken: the
/// requests before the refusal are masked, and that request's answer, which
/// came after the `new`, still has the next request join, whose history
/// holds it.
#[test]
fn a_new_taken_inside_an_act_leaves_later_requests_joining() {
    let car = alloc::format!(r#"{{"name":"say","arguments":{{"text":"Your car is {WORD}."}}}}"#);
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    host.calls
        .borrow_mut()
        .push_back(remember(&alloc::format!("my car is {WORD}")));
    assert!(
        shell
            .eval(&alloc::format!("remember that my car is {WORD}"))
            .ok
    );
    let forget =
        |id: u64| alloc::format!(r#"{{"name":"memory_forget","arguments":{{"id":{id}}}}}"#);
    let calls = [car.clone(), forget(1), car.clone(), car.clone(), forget(2)];
    host.calls
        .borrow_mut()
        .extend(calls.iter().map(|c| call(c)));
    // 3: State holds the car; 4: forget memory 1, refused and owed.
    assert!(shell.eval("tell me about my car").ok);
    *host.forget_refused.borrow_mut() = Some(String::from("busy"));
    assert!(shell.eval("forget memory 1").ok);
    *host.forget_refused.borrow_mut() = Some(String::from(super::fake_host::UNTIL_ACT));
    // 5: the act's retry takes the `new`; its answer echoes the car.
    assert!(shell.eval("tell me about my car").ok);
    assert!(
        !masked(&host, 3),
        "owed until 5's act: {:?}",
        host.unlogged.borrow()
    );
    shell.sweep_memories();
    assert!(masked(&host, 3), "{:?}", host.unlogged.borrow());
    // 6: no State memory, but its history holds 5's answer.
    assert!(shell.eval("what colour is it").ok);
    assert!(
        host.act_states
            .borrow()
            .last()
            .is_some_and(String::is_empty)
    );
    assert!(shell.eval("forget memory 2").ok);
    assert!(
        masked(&host, 5) && masked(&host, 6),
        "{:?}",
        host.unlogged.borrow()
    );
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
}

/// The line a left clarifying question writes is under the request it
/// asked about, so a forget masks it with that request's other lines; it
/// does not quote the line that left it, whose words are under the request
/// that line starts, and go with it.
#[test]
fn a_left_question_is_masked_with_its_request_and_never_quotes_the_next_line() {
    let clarify = r#"{"name":"clarify","arguments":{"question":"Which one?"}}"#;
    let sunny = r#"{"name":"say","arguments":{"text":"Sunny."}}"#;
    let left = |host: &FakeHost, n: u64| {
        let prefix = alloc::format!("request {n}: the question about ");
        let audit = host.audit.borrow();
        let line = audit.iter().find(|l| l.contains("was left"));
        assert!(line.is_some_and(|l| l.starts_with(&prefix)), "{audit:?}");
        line.cloned().unwrap_or_default()
    };
    // N's words: 2's State carries the memory, and its question is left.
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    host.calls.borrow_mut().extend(
        [
            clarify,
            sunny,
            r#"{"name":"memory_forget","arguments":{"id":1}}"#,
        ]
        .map(call),
    );
    assert!(shell.eval(&alloc::format!("where did I leave {WORD}")).ok);
    assert!(shell.eval("what about the weather today please").ok);
    assert!(left(&host, 2).contains(WORD));
    assert!(!unmasked(&host).is_empty(), "readable before the forget");
    assert!(shell.eval("forget memory 1").ok);
    assert!(masked(&host, 2), "{:?}", host.unlogged.borrow());
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
    // M's words: a memory row typed as the line that leaves 1's question is
    // only under 2, which its row masks, and the forget masks again.
    let (host, mut shell) = with_calls(vec![call(clarify)]);
    let text = alloc::format!("my bike is called {WORD}");
    host.calls.borrow_mut().extend([remember(&text), forget(1)]);
    assert!(shell.eval("tell me about cpus").ok);
    assert!(shell.eval(&alloc::format!("remember that {text}")).ok);
    assert!(on_disk(&host).contains(WORD));
    assert!(!left(&host, 1).contains(WORD));
    assert!(masked_to_come(&host, 2), "{:?}", host.unlogged.borrow());
    assert!(!masked(&host, 1), "{:?}", host.unlogged.borrow());
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
    assert!(shell.eval("forget memory 1").ok);
    assert!(!on_disk(&host).contains(WORD));
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
}

//! A memory row masks its request's console log lines (M2, "forgetting
//! really forgets" for `:log`), and so does each request in which the model
//! may repeat a memory: every line that holds the memory's words is one
//! [`crate::unlog::prefixes`] matches, those written after the row too.

use super::act::with_calls;
use super::memory::{call, on_disk, remember, with_memory};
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
            !masked.iter().any(|&n| {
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
    assert!((1..=3).all(|n| masked(&host, n)));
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
    assert!(masked(&host, 1));
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
}

/// Whether request `n`'s lines were masked.
fn masked(host: &FakeHost, n: u64) -> bool {
    host.unlogged.borrow().contains(&n)
}

/// A request whose State carries a memory masks its lines, the model's
/// answer repeating the words included, and so does each later one while
/// llm may still hold them; once a forget empties llm's conversation, a
/// request masks nothing again. With no memory kept, nothing is masked.
#[test]
fn a_request_in_which_the_model_may_repeat_a_memory_is_masked() {
    let say = alloc::format!(r#"{{"name":"say","arguments":{{"text":"Your bike is {WORD}."}}}}"#);
    let (host, mut shell) = with_calls(vec![call(&say)]);
    assert!(shell.eval("tell me about my bike").ok);
    assert!(host.unlogged.borrow().is_empty());
    let (host, mut shell) = with_memory(&alloc::format!("my bike is called {WORD}"));
    let calls = [
        &say,
        &say,
        r#"{"name":"memory_forget","arguments":{"id":1}}"#,
        &say,
    ];
    host.calls.borrow_mut().extend(calls.map(call));
    // 2: State holds the memory; 3: history may.
    for line in [
        "tell me about my bike",
        "and what is its name",
        "forget memory 1",
    ] {
        assert!(shell.eval(line).ok, "{line}");
    }
    assert!(
        (2..=4).all(|n| masked(&host, n)),
        "{:?}",
        host.unlogged.borrow()
    );
    let holding = host
        .audit
        .borrow()
        .iter()
        .filter(|l| l.contains(WORD))
        .count();
    assert!(
        holding >= 2,
        "the lines hold the words: {:?}",
        host.audit.borrow()
    );
    assert!(unmasked(&host).is_empty(), "{:?}", unmasked(&host));
    assert!(shell.eval("what about my car").ok);
    assert!(!masked(&host, 5), "{:?}", host.unlogged.borrow());
}

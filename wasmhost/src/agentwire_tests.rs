//! What comphost sends for an agent and what it reads back (row P3): each
//! request on the route its kind picks, an effect as `agent-step effect`,
//! memory as the memory rows' act calls, and every answer read without a
//! panic, one that does not parse an error.

extern crate std;

use crate::agent::AgentRequest;
use crate::agentwire::{
    MAX_REQUEST, Route, Started, Stepped, Taken, UNPARSED, effect, found, remembered, send,
    started, stepped, taken,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

#[test]
fn each_request_goes_on_the_route_its_kind_picks() {
    let prompt = AgentRequest::Prompt {
        ticket: 1,
        text: "tidy?".into(),
        max_tokens: 8,
    };
    assert_eq!(
        send(&prompt),
        Ok((Route::Llm, "agent-start ask max=8 tidy?".into()))
    );
    let search = AgentRequest::Search {
        ticket: 2,
        query: "notes \"x\"\n".into(),
        limit: 3,
    };
    assert_eq!(
        send(&search),
        Ok((
            Route::Shell,
            r#"agent-step {"name":"memory_search","arguments":{"query":"notes \"x\"\u000a"}}"#
                .into()
        ))
    );
    let remember = AgentRequest::Remember {
        ticket: 3,
        text: "a\\b".into(),
    };
    assert_eq!(
        send(&remember).unwrap().1,
        r#"agent-step {"name":"memory_remember","arguments":{"text":"a\\b"}}"#
    );
    let forget = AgentRequest::Forget {
        ticket: 4,
        id: u64::MAX,
    };
    assert_eq!(
        send(&forget).unwrap().1,
        format!(
            r#"agent-step {{"name":"memory_forget","arguments":{{"id":{}}}}}"#,
            u64::MAX
        )
    );
    // The shell reads each memory call back as the act model's call.
    for request in [search, remember, forget] {
        let (_, text) = send(&request).unwrap();
        let call = text.strip_prefix("agent-step ").unwrap();
        assert!(llmproto::act::parse(call).is_ok(), "{call}");
    }
}

/// No text an agent writes reaches another command: a prompt that names
/// `agent-add` or a badge is still the one job's text, an effect's name is
/// a row's or nothing, and its arguments stay on one line.
#[test]
fn an_agent_names_no_route_badge_or_second_command() {
    let sly = AgentRequest::Prompt {
        ticket: 1,
        text: "x\nagent-add 9\nkai-app 1".into(),
        max_tokens: 8,
    };
    let (route, text) = send(&sly).unwrap();
    assert_eq!(route, Route::Llm);
    assert!(text.starts_with("agent-start ask max=8 "));
    for bad in [
        "",
        "Fs_list",
        "fs list",
        "fs-list",
        "wait",
        "x".repeat(25).as_str(),
    ] {
        let refused = effect(bad, "{}");
        assert!(refused.is_none() || bad == "wait", "{bad:?}");
    }
    // `wait` is a row name in form; the shell reads `effect wait …` as an
    // effect, never as `agent-step wait`.
    assert_eq!(effect("wait", "5").unwrap(), "agent-step effect wait 5");
    // A raw line break is refused, never changed: a WAVE string writes `\n`.
    for broken in ["{path: \"a\"}\nagent-step wait 1", "{path: \"a\rb\"}"] {
        assert!(effect("fs_list", broken).is_none(), "{broken:?}");
    }
    assert_eq!(
        effect("fs_list", r#"{path: "a\nb"}"#).unwrap(),
        r#"agent-step effect fs_list {path: "a\nb"}"#
    );
}

#[test]
fn an_oversize_request_is_answered_unsent() {
    let prompt = AgentRequest::Prompt {
        ticket: 1,
        text: "x".repeat(MAX_REQUEST),
        max_tokens: 8,
    };
    assert_eq!(send(&prompt), Err("the request is over one message".into()));
    // Under the WIT's 16 KiB, over one message: answered, not trapped.
    let mid = AgentRequest::Prompt {
        ticket: 2,
        text: "x".repeat(crate::agent::MAX_PROMPT - 1),
        max_tokens: 8,
    };
    assert!(send(&mid).is_err());
    assert!(effect("fs_list", &"x".repeat(MAX_REQUEST)).is_none());
}

#[test]
fn llms_answers_read_back() {
    assert_eq!(started("ok 4294967297"), Started::Ticket(4_294_967_297));
    assert_eq!(
        started("err Over quota: helper used 100 tokens today"),
        Started::Refused("Over quota: helper used 100 tokens today".into())
    );
    // An app round: start it again later, never an error.
    assert_eq!(started("busy Kai is writing an app"), Started::Busy);
    for bad in ["", "ok", "ok x", "4", "okay 3", "busy"] {
        assert_eq!(started(bad), Started::Refused(UNPARSED.into()), "{bad:?}");
    }
    // llm's own shapes (`agentsched::jobs`, as goalcore reads them).
    assert_eq!(taken("pending"), Taken::Pending);
    assert_eq!(taken("busy Kai is writing an app"), Taken::Pending);
    assert_eq!(taken("ok the answer"), Taken::Done(Ok("the answer".into())));
    assert_eq!(
        taken("used 40 ok the answer"),
        Taken::Done(Ok("the answer".into()))
    );
    assert_eq!(
        taken("err the model is away"),
        Taken::Done(Err("the model is away".into()))
    );
    assert_eq!(taken("used 7 err cut"), Taken::Done(Err("cut".into())));
    assert_eq!(
        taken("ended Timed out"),
        Taken::Done(Err("Timed out".into()))
    );
    assert_eq!(
        taken("used 300 ended Timed out"),
        Taken::Done(Err("Timed out".into()))
    );
    assert_eq!(
        taken("ended unknown ticket"),
        Taken::Done(Err("unknown ticket".into()))
    );
    // Nothing else is an answer: an error is never read as a success.
    for odd in ["plain", "used 40 the answer", "used x ok y", "okay", "busy"] {
        assert_eq!(taken(odd), Taken::Done(Err(UNPARSED.into())), "{odd:?}");
    }
}

#[test]
fn the_shells_answers_read_back() {
    let refused = "err refused: the agent's grants do not include that action";
    assert_eq!(
        stepped(refused),
        Stepped::Done(Err(
            "refused: the agent's grants do not include that action".into()
        ))
    );
    assert_eq!(
        stepped("ok run #4: Kai remembers nothing yet"),
        Stepped::Done(Ok("Kai remembers nothing yet".into()))
    );
    assert_eq!(
        stepped("err ask #3: Not remembered: no"),
        Stepped::Done(Err("Not remembered: no".into()))
    );
    assert_eq!(
        stepped("ok asked 12: on the person's card"),
        Stepped::Asked(12)
    );
    assert_eq!(stepped("ok waiting #12"), Stepped::Waiting);
    assert_eq!(
        stepped("ok ran #12: done"),
        Stepped::Done(Ok("done".into()))
    );
    assert_eq!(
        stepped("err busy: a question waits for the person; step again later"),
        Stepped::Busy
    );
    for bad in ["", "maybe", "ok asked x: y", "OK run #1: x"] {
        assert_eq!(stepped(bad), Stepped::Done(Err(UNPARSED.into())), "{bad:?}");
    }
    assert_eq!(found("Kai remembers nothing yet", 4), Ok(vec![]));
    assert_eq!(
        found("memory 3: a: b\nmemory 9: c\nmemory 10: d", 2),
        Ok(vec![(3, "a: b".to_string()), (9, "c".to_string())])
    );
    assert_eq!(found("memory 3: a\nnot a memory", 4), Err(UNPARSED.into()));
    // Past the limit nothing is read: a reply the shell cut is no error.
    assert_eq!(found("memory 3: a\nmemory 4: b\nmemo", 2).unwrap().len(), 2);
    assert_eq!(
        remembered("Kai will remember that (memory 12). undo"),
        Ok(12)
    );
    assert_eq!(remembered("Kai already remembers that (memory 4)"), Ok(4));
    assert_eq!(remembered("something else"), Err(UNPARSED.into()));
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// Replies that are any text at all, cut and mixed from real ones, read as
/// an answer or an error, never a panic; bad UTF-8 never reaches them, as
/// comphost reads a reply lossily.
#[test]
fn hostile_replies_never_panic() {
    let seeds = [
        "ok 12",
        "err x",
        "pending",
        "ended y",
        "used 3 z",
        "ok asked 4: c",
        "ok waiting #1",
        "err busy:",
        "ok run #2: memory 1: a",
        "memory 3: b",
        "Kai will remember that (memory 7)",
        "(memory ",
        "used  ",
        "ok ",
        "err ",
        "ok asked :",
        "memory : \nmemory 1:",
    ];
    let mut rng = Rng(7);
    for _ in 0..20_000 {
        let mut text: Vec<u8> = seeds[(rng.next() % seeds.len() as u64) as usize]
            .bytes()
            .collect();
        for _ in 0..rng.next() % 4 {
            let at = (rng.next() as usize) % (text.len() + 1);
            match rng.next() % 3 {
                0 if !text.is_empty() => drop(text.remove(at.min(text.len() - 1))),
                1 => text.insert(
                    at,
                    b" #:()\n0123456789abcmeoryk"[(rng.next() % 25) as usize],
                ),
                _ => text.truncate(at),
            }
        }
        let text = String::from_utf8_lossy(&text);
        let _ = (
            started(&text),
            taken(&text),
            stepped(&text),
            remembered(&text),
        );
        let _ = found(&text, (rng.next() % 20) as u32);
    }
}

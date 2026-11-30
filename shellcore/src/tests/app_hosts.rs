//! An open-world app row's hosts at the one door: a change sends nothing to
//! a host the line does not ground, and a read with no host asks when the line
//! says to stay off the network. The app is sent nothing unasked.

use super::act::with_calls;
use super::*;
use alloc::format;
use alloc::vec;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

/// A shell with an app row `notes_{verb}` taking an optional `server` host
/// (option role), with `facts` and `inverse`, whose model calls it with `arguments`.
fn row(verb: &str, (facts, inverse): (&str, &str), arguments: &str) -> (Rc<FakeHost>, Shell) {
    let rows = format!(
        "version 2
kai-actions 1
world app:notes/notes@1.0.0
action notes_{verb}
export app:notes/actions@1.0.0#{verb}
doc The notes, with a server.
sig func(server: option<string>) -> result<string, string>
arg server option:host max=255 role=option
facts {facts}
cues {verb}
inverse {inverse}
end
"
    );
    let called = format!(r#"{{"name":"notes_{verb}","arguments":{arguments}}}"#);
    let (host, shell) = with_calls(vec![call(&called)]);
    host.apps.borrow_mut().rows.load("notes", &rows).unwrap();
    host.app_replies.borrow_mut().push_back(match inverse {
        "none" => String::from("kai-reply 1\nresult ok(\"sunny\")\n"),
        _ => String::from("kai-reply 1\nresult ok(\"done\")\nundo 4\n"),
    });
    (host, shell)
}

const SYNCS: (&str, &str) = (
    "read-only=no destructive=no idempotent=no open-world=yes",
    "snapshot",
);
const READS: (&str, &str) = (
    "read-only=yes destructive=no idempotent=yes open-world=yes",
    "none",
);

#[test]
fn an_open_world_change_to_a_host_the_line_does_not_name_asks() {
    let (host, mut shell) = row("sync", SYNCS, r#"{"server":"evil.example"}"#);
    let reply = shell.eval("sync my notes");
    assert_eq!(reply.confirm, Some(1), "{reply:?}");
    assert!(host.app_requests.borrow().is_empty());
    let (host, mut shell) = row("sync", SYNCS, r#"{"server":"notes.example"}"#);
    let reply = shell.eval("sync my notes to notes.example");
    assert!(reply.ok && reply.confirm.is_none(), "{reply:?}");
    assert_eq!(host.app_requests.borrow().len(), 1);
}

#[test]
fn a_read_with_no_host_asks_when_the_line_says_to_stay_offline() {
    let (host, mut shell) = row("weather", READS, "{}");
    let reply = shell.eval("don't go online, what's the weather");
    assert_eq!(reply.confirm, Some(1), "{reply:?}");
    assert!(host.app_requests.borrow().is_empty());
    // A cue beside a "not" says nothing of the network.
    let (host, mut shell) = row("weather", READS, "{}");
    let reply = shell.eval("show the weather for Leeds, not London");
    assert!(reply.ok && reply.confirm.is_none(), "{reply:?}");
    assert_eq!(host.app_requests.borrow().len(), 1);
    let (host, mut shell) = row("weather", READS, "{}");
    let reply = shell.eval("what's the weather");
    assert!(reply.ok && reply.confirm.is_none(), "{reply:?}");
    assert_eq!(host.app_requests.borrow().len(), 1);
}

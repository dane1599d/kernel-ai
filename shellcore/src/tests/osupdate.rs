//! The person's `update`: their own line asks once, an Allow goes to `updated`
//! unspent and the computer restarts once the log is saved; nothing else installs.

use super::*;

const CALL: &str = "update_install(2)";
const INSTALLED: &str = "Release 2 is installed. Type restart to start it.";

fn installs(host: &FakeHost) -> Vec<String> {
    let asked = host.model_requests.borrow();
    asked.iter().filter(|r| *r != "update").cloned().collect()
}

/// An Allow of another release is refused where it is spent; the panel is told so.
#[test]
fn an_allow_on_the_card_installs_the_release_it_named_and_restarts() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    for (allowed, told) in [("update_install(3)", "Refused."), (CALL, INSTALLED)] {
        assert!(host.reboots.borrow().is_empty());
        shell.eval_panel("Check for updates");
        shell.eval_panel("yes");
        let card = shell.eval_console(termcore::menu::TAKE_CARD);
        let question = "Install release v0.3.0 and restart with update_install(2)? Your files stay; copying can take minutes.";
        assert!(card.text.contains(question), "{card:?}");
        let id = card.confirm.expect("asks");
        let once = host.mint(id, allowed);
        shell.eval_console(&format!("answer {id} allow once={once}"));
        let request = format!("update install 2 once={once} id={id}");
        assert_eq!(installs(&host).last(), Some(&request));
        let (ran, line) = shell.take_card_result().unwrap();
        assert_eq!((ran, line.as_str()), (allowed == CALL, told));
    }
    assert_eq!(installs(&host).len(), 2);
    let reboots = host.reboots.borrow();
    let log = reboots[0].as_deref().unwrap_or_default();
    assert!(log.contains(CALL) && log.contains("after=2"), "{log}");
    *host.model_answer.borrow_mut() = Some("died".into());
    assert!(shell.eval("update").text.contains("did not finish. Type"));
    let audited = host.audit.borrow().last().cloned();
    assert_eq!(audited.as_deref(), Some("update: PeerClosed"));
}

#[test]
fn a_deny_an_expiry_and_a_typed_yes_install_nothing() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    for (answer, seconds) in [("deny", 0), ("y", 0), ("allow", 0), ("allow once=", 121)] {
        let id = shell.eval("install the update").confirm.expect("asks");
        let once = host.mint(id, CALL);
        host.clock.set(host.clock.get() + seconds * 1_000_000_000);
        let answer = answer.replace("once=", &format!("once={once}"));
        shell.eval(&format!("answer {id} {answer}"));
    }
    assert!(installs(&host).is_empty() && host.reboots.borrow().is_empty());
}

#[test]
fn only_the_persons_own_line_updates() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    // A question goes to Kai, whose call and script know no such name.
    let call = r#"{"name":"update_install","arguments":{"release":2}}"#;
    let call = llmproto::act::parse(call);
    host.calls.borrow_mut().push_back(call);
    for line in ["how do I update?", CALL] {
        let reply = shell.eval(line);
        assert!(!reply.ok && reply.confirm.is_none(), "{reply:?}");
    }
    shell.eval("let update = 3");
    assert_eq!(shell.eval("update"), ok("3"));
    assert!(host.model_requests.borrow().is_empty());
}

//! An agent's step through the one door (ADR 0013 §1): only `agent-step`
//! from an agent's badged route, admitted by its grants, decided with no
//! borrowed consent, stamped with its name, and an ask sent to the person.

use super::*;
use crate::agentstep::{AGENTS_ONLY_STEP, STEP_NO_HANDLES};

/// `notes-agent`, which may call `cpus` and `set_policy` and nothing else.
pub(super) fn manifest() -> kaiagent::Manifest {
    kaiagent::Manifest::parse(
        "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions cpus set_policy\n\
         memory none\nnet none\n",
    )
    .unwrap()
}

/// A shell with `notes-agent` installed, and its route's badge.
pub(super) fn with_agent() -> (Rc<FakeHost>, Shell, u64) {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let id = shell.roster_mut().install(manifest()).unwrap();
    (host, shell, u64::from(id.badge()))
}

pub(super) const CPUS: &str = r#"{"name":"cpus","arguments":{}}"#;
pub(super) const RR: &str = r#"{"name":"set_policy","arguments":{"name":"round-robin"}}"#;
pub(super) const STOP: &str = r#"{"name":"process_stop","arguments":{"name":"build-3"}}"#;

pub(super) fn step(shell: &mut Shell, badge: u64, call: &str) -> String {
    shell
        .from_route(badge, 0, &format!("agent-step {call}"))
        .expect("an agent's route")
}

#[test]
fn a_read_step_runs_and_its_entry_names_the_agent() {
    let (_, mut shell, badge) = with_agent();
    let wire = step(&mut shell, badge, CPUS);
    assert!(wire.starts_with("ok run #"), "{wire}");
    let id = shell.log.last_id();
    assert_eq!(shell.log.get(id).unwrap().agent.as_str(), "notes-agent");
}

#[test]
fn a_change_step_asks_the_person_and_the_step_waits() {
    let (host, mut shell, badge) = with_agent();
    // The person's words never cue an agent's change: it asks.
    let wire = step(&mut shell, badge, RR);
    assert!(wire.starts_with("ok asked "), "{wire}");
    assert!(shell.desk_ask_waiting(), "on the person's card");
    assert_eq!(host.policy.get(), None, "nothing ran");
    let id = shell.desk_asks[0].pending.id;
    assert_eq!(
        step(&mut shell, badge, &format!("wait {id}")),
        format!("ok waiting #{id}")
    );
}

#[test]
fn a_step_over_the_agents_grants_is_refused() {
    let (host, mut shell, badge) = with_agent();
    let wire = step(&mut shell, badge, STOP);
    assert_eq!(
        wire,
        "err refused: the agent's grants do not include that action"
    );
    assert!(
        host.audit
            .borrow()
            .iter()
            .any(|a| a.contains("process_stop refused"))
    );
}

#[test]
fn a_forged_or_kais_badge_steps_nothing() {
    let (_, mut shell, _) = with_agent();
    assert_eq!(step(&mut shell, 999, CPUS), "err that route is no agent's");
    assert_eq!(
        step(&mut shell, u64::MAX, CPUS),
        "err that route is no agent's"
    );
    let kai = u64::from(shell.roster_mut().by_name("kai").unwrap().id().badge());
    assert_eq!(
        step(&mut shell, kai, CPUS),
        "err kai's lines are typed, not stepped"
    );
    // Badge 0 is the kernel's: not an agent's route at all.
    assert_eq!(shell.from_route(0, 0, &format!("agent-step {CPUS}")), None);
}

#[test]
fn an_agents_route_may_send_nothing_but_a_step() {
    let (host, mut shell, badge) = with_agent();
    for request in [
        "undo",
        "undo 1",
        "net denied 3",
        "answer 1 allow",
        "cpus()",
        "switch to round robin",
        "\u{1}card",
        "panel take",
        "log actlog",
        "agent-stepcpus",
    ] {
        assert_eq!(
            shell.from_route(badge, 0, request),
            Some(format!("err {AGENTS_ONLY_STEP}")),
            "{request:?}"
        );
    }
    assert_eq!(host.policy.get(), None);
}

#[test]
fn a_step_that_carried_handles_is_refused_and_runs_nothing() {
    let (host, mut shell, badge) = with_agent();
    let before = shell.log.last_id();
    for handles in [1, 4] {
        assert_eq!(
            shell.from_route(badge, handles, &format!("agent-step {RR}")),
            Some(format!("err {STEP_NO_HANDLES}"))
        );
    }
    assert_eq!(host.policy.get(), None, "nothing ran");
    assert!(!shell.desk_ask_waiting(), "nothing asked");
    assert_eq!(shell.log.last_id(), before, "nothing logged");
    // The kernel's own requests are the caller's to answer, handles or not.
    assert_eq!(shell.from_route(0, 1, "cpus()"), None);
}

fn effect(shell: &mut Shell, badge: u64, row_and_args: &str) -> String {
    step(shell, badge, &format!("effect {row_and_args}"))
}

/// A packaged agent's `kai:app` effect (P3): the door admits the row by its
/// name before reading the arguments, so one outside the manifest is
/// refused whatever follows, and nothing runs, asks or is logged.
#[test]
fn an_effect_outside_the_manifest_is_refused_at_the_door_before_its_arguments() {
    let (host, mut shell, badge) = with_agent();
    let before = shell.log.last_id();
    for args in [r#"{name: "build-3"}"#, "%%% not wave", ""] {
        assert_eq!(
            effect(&mut shell, badge, &format!("process_stop {args}")),
            "err refused: the agent's grants do not include that action",
            "{args:?}"
        );
    }
    assert_eq!(
        effect(&mut shell, badge, "nosuch_row {}"),
        "err refused: no such action"
    );
    assert!(
        host.audit
            .borrow()
            .iter()
            .any(|a| a.contains("process_stop refused"))
    );
    assert_eq!(shell.log.last_id(), before, "nothing logged");
    assert!(!shell.desk_ask_waiting(), "nothing asked");
}

#[test]
fn an_effect_inside_the_manifest_runs_or_asks_as_its_call() {
    let (host, mut shell, badge) = with_agent();
    let wire = effect(&mut shell, badge, "cpus {}");
    assert!(wire.starts_with("ok run #"), "{wire}");
    let id = shell.log.last_id();
    assert_eq!(shell.log.get(id).unwrap().agent.as_str(), "notes-agent");
    let wire = effect(&mut shell, badge, r#"set_policy {name: "round-robin"}"#);
    assert!(wire.starts_with("ok asked "), "{wire}");
    assert_eq!(host.policy.get(), None, "nothing ran before the yes");
    // Arguments that are not the row's are no call.
    let wire = effect(&mut shell, badge, "cpus {nope: 1}");
    assert!(wire.starts_with("err not a call: "), "{wire}");
    // A goal's step is never an effect.
    let wire = step(&mut shell, badge, "goal=1 effect cpus {}");
    assert_eq!(wire, "err a goal's step is a call, not an effect");
}

/// r227: a row token in any other shape is no row, refused at the door with
/// an audit that names no row and holds none of what followed; the apps'
/// own shell rows and a goal's word are no agent's effect either.
#[test]
fn a_spoofed_row_shape_is_refused_and_its_audit_holds_no_arguments() {
    let (host, mut shell, badge) = with_agent();
    for spoof in [
        "CPUS {secret: 1}",
        "Cpus {secret: 1}",
        "cpus\t{secret: 1}",
        "cpus{secret:1}",
        "cpus_* {secret: 1}",
        "сpus {secret: 1}",
        "cpus-x {secret: 1}",
    ] {
        let wire = effect(&mut shell, badge, spoof);
        assert_eq!(wire, "err refused: no such action", "{spoof:?}");
    }
    for refused in [
        "shell_line {line: \"secret\"}",
        "shell_card {secret: 1}",
        "goal=1 cpus {}",
    ] {
        let wire = effect(&mut shell, badge, refused);
        assert!(wire.starts_with("err refused: "), "{refused:?}: {wire}");
    }
    // A leading space is an empty row: no such action.
    assert_eq!(
        effect(&mut shell, badge, " cpus {}"),
        "err refused: no such action"
    );
    assert!(!host.audit.borrow().iter().any(|a| a.contains("secret")));
    assert!(
        host.audit
            .borrow()
            .iter()
            .any(|a| a.contains("a malformed row refused"))
    );
    assert!(!shell.desk_ask_waiting(), "nothing asked");
}

/// Row P3: an llm that restarted is told of the live packaged agents again
/// in rising badge order, whatever order the roster holds them in; built-ins
/// and retired ones are not told.
#[test]
fn packaged_agents_are_told_again_in_rising_badge_order() {
    let (_, mut shell, first) = with_agent();
    let other = kaiagent::Manifest::parse(
        &manifest()
            .format()
            .replace("id notes-agent", "id mail-agent"),
    )
    .unwrap();
    let second = shell.roster_mut().install(other).unwrap();
    let third = kaiagent::Manifest::parse(
        &manifest()
            .format()
            .replace("id notes-agent", "id tidy-agent"),
    )
    .unwrap();
    let third = shell.roster_mut().install(third).unwrap();
    shell.roster_mut().retire(second).unwrap();
    let told = crate::agentstep::packaged_in_order(shell.roster_mut());
    let badges: Vec<u64> = told.iter().map(|(badge, _)| *badge).collect();
    assert_eq!(badges, [first, u64::from(third.badge())]);
    assert!(badges.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(told[0].1.contains("id notes-agent"));
}

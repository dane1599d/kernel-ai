//! An open-world app row's hosts: a change grounds every host it holds, an
//! option's and each list item too, as a read does; and a read that names no
//! host still asks on a line that says to stay off the network.

use agentabi::consent::{Call, ITEM, Label, Value, Why, decide};
use agentabi::{Action, Arg, ArgType, Facts, Inverse, Owner, ROWS, Role, Tier, find};

const HOST: ArgType = ArgType::Host;
const HOSTS: ArgType = ArgType::List(&HOST, 8);

/// An app row `name` with `facts`, taking `server` of type `ty` as an option
/// role (the line need not name it), cued by `cue`.
fn app_row(name: &'static str, ty: ArgType, facts: Facts, cue: &'static str) -> Action {
    app_row_as(name, ty, facts, cue, Role::Option)
}

/// [`app_row`] with `server` in `role`: from the request unless an option.
fn app_row_as(
    name: &'static str,
    ty: ArgType,
    facts: Facts,
    cue: &'static str,
    role: Role,
) -> Action {
    let args: &'static [Arg] = Box::leak(Box::new([Arg {
        name: "server",
        ty,
        role,
        from_request: role != Role::Option,
        never: &[],
        aliases: &[],
    }]));
    Action {
        name,
        args,
        facts,
        inverse: if facts.read_only {
            Inverse::Read
        } else {
            Inverse::Snapshot
        },
        cues: Box::leak(Box::new([cue])),
        owner: Owner::App("notes"),
        ..*find(&ROWS, "pkg_remove").unwrap()
    }
}

const SYNCS: Facts = Facts {
    read_only: false,
    destructive: false,
    idempotent: false,
    open_world: true,
};
const READS: Facts = Facts {
    read_only: true,
    destructive: false,
    idempotent: true,
    open_world: true,
};

/// The decision for `line` on one call of `row`, with `server` set to
/// `items` (joined as a list is) or left out when `None`.
fn decided(line: &str, row: Action, items: Option<&[&str]>) -> (Tier, Why) {
    let args: &'static [(&'static str, Value<'static>)] = match items {
        Some(items) => {
            let text = Box::leak(items.join(&ITEM.to_string()).into_boxed_str());
            Box::leak(Box::new([(
                "server",
                Value {
                    text,
                    label: Label::Literal,
                },
            )]))
        }
        None => &[],
    };
    let plan = [Call {
        name: row.name,
        args,
        control: Label::Literal,
    }];
    let d = decide(line, &plan, &[row])[0];
    (d.tier, d.why)
}

#[test]
fn an_open_world_change_grounds_its_hosts_as_a_read_does() {
    for ty in [HOST, ArgType::Opt(&HOST), HOSTS, ArgType::Opt(&HOSTS)] {
        let sync = || app_row("notes_sync", ty, SYNCS, "sync");
        assert_eq!(
            decided("sync my notes", sync(), Some(&["evil.example"])),
            (Tier::Ask, Why::Ungrounded),
            "{ty:?}"
        );
        assert_eq!(
            decided(
                "sync my notes to notes.example",
                sync(),
                Some(&["notes.example"])
            ),
            (Tier::Run, Why::Asked),
            "{ty:?}"
        );
        // One host the line types does not carry one it does not.
        if matches!(ty, ArgType::List(..) | ArgType::Opt(ArgType::List(..))) {
            assert_eq!(
                decided(
                    "sync my notes to notes.example",
                    sync(),
                    Some(&["notes.example", "evil.example"])
                ),
                (Tier::Ask, Why::Ungrounded),
                "{ty:?}"
            );
        }
    }
    // An option left out holds no host: the change is asked for as ever.
    let sync = app_row("notes_sync", ArgType::Opt(&HOST), SYNCS, "sync");
    assert_eq!(
        decided("sync my notes", sync, None),
        (Tier::Run, Why::Asked)
    );
    // A change that is not open-world reads no host, as before.
    let local = Facts {
        open_world: false,
        ..SYNCS
    };
    let sync = app_row("notes_sync", ArgType::Opt(&HOST), local, "sync");
    assert_eq!(
        decided("sync my notes", sync, Some(&["evil.example"])),
        (Tier::Run, Why::Asked)
    );
}

#[test]
fn a_read_with_no_host_asks_on_a_line_that_says_to_stay_offline() {
    let weather = || app_row("weather_now", ArgType::Opt(&HOST), READS, "weather");
    assert_eq!(
        decided("don't go online, what's the weather", weather(), None),
        (Tier::Ask, Why::GrantOffline)
    );
    assert_eq!(
        decided("what's the weather? I'm offline", weather(), None),
        (Tier::Ask, Why::GrantOffline)
    );
    // Without it, the read runs as before.
    assert_eq!(
        decided("what's the weather", weather(), None),
        (Tier::Run, Why::Grounded)
    );
    // A row with no host argument at all, the same.
    let bare = Action {
        args: &[],
        ..weather()
    };
    assert_eq!(
        decided("don't go online, what's the weather", bare, None),
        (Tier::Ask, Why::GrantOffline)
    );
    assert_eq!(
        decided("what's the weather", bare, None),
        (Tier::Run, Why::Grounded)
    );
}

/// A change the model added stays Added, whatever its host: the line that
/// only asks to be told, or says not to, never hears it as asked (#721).
#[test]
fn an_unasked_open_world_change_stays_added() {
    for line in ["what notes do I have?", "don't sync my notes"] {
        let sync = app_row("notes_sync", ArgType::Opt(&HOST), SYNCS, "sync");
        assert_eq!(
            decided(line, sync, Some(&["evil.example"])),
            (Tier::Ask, Why::Added),
            "{line}"
        );
    }
}

/// A host the line must name is checked as every target is, by the line:
/// a typed one runs as on main.
#[test]
fn a_typed_target_host_runs_as_before() {
    let sync = app_row_as("notes_sync", HOST, SYNCS, "sync", Role::Target);
    assert_eq!(
        decided("sync my notes to notion.so", sync, Some(&["notion.so"])),
        (Tier::Run, Why::Asked)
    );
}

/// Only the network's own words say to stay offline: a row's cue beside a
/// "not" is no such line.
#[test]
fn a_cue_beside_a_negation_is_not_offline() {
    let notes = || app_row("notes_list", ArgType::Opt(&HOST), READS, "list");
    assert_eq!(
        decided("list my notes, not the archived ones", notes(), None),
        (Tier::Run, Why::Grounded)
    );
    let forecast = || app_row("weather_forecast", ArgType::Opt(&HOST), READS, "forecast");
    assert_eq!(
        decided("show the forecast for Leeds, not London", forecast(), None),
        (Tier::Run, Why::Grounded)
    );
    assert_eq!(
        decided("don't go online, show the forecast", forecast(), None),
        (Tier::Ask, Why::GrantOffline)
    );
}

/// An asked open-world change that names no host asks on a line that says
/// to stay offline, as such a read does; the plain line runs.
#[test]
fn an_open_world_change_with_no_host_asks_offline() {
    let sync = || app_row("notes_sync", ArgType::Opt(&HOST), SYNCS, "sync");
    assert_eq!(
        decided("sync my notes, but don't go online", sync(), None),
        (Tier::Ask, Why::GrantOffline)
    );
    assert_eq!(
        decided("sync my notes", sync(), None),
        (Tier::Run, Why::Asked)
    );
}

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
    let args: &'static [Arg] = Box::leak(Box::new([Arg {
        name: "server",
        ty,
        role: Role::Option,
        from_request: false,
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

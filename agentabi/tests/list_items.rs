//! Consent reads a list argument item by item (`consent::ITEM` between them),
//! and finds a host inside an option or a list: an item with no words is never
//! named by its siblings, and every host the call holds is grounded.

use agentabi::consent::{Call, ITEM, Label, Value, Why, decide};
use agentabi::{Action, Arg, ArgType, NET_SEND, Owner, ROWS, Role, Tier, find};

/// A list value of `items`, as the shell writes one.
fn list(items: &[&str]) -> &'static str {
    Box::leak(items.join(&ITEM.to_string()).into_boxed_str())
}

/// `row` with its arguments `args`, owned by an app.
fn with_args(row: &str, name: &'static str, args: Vec<Arg>) -> Action {
    Action {
        name,
        args: Box::leak(args.into_boxed_slice()),
        owner: Owner::App("notes"),
        ..*find(&ROWS, row).expect(row)
    }
}

/// One call of `name` with `arg` set to `text`.
fn call(name: &'static str, arg: &'static str, text: &'static str) -> [Call<'static>; 1] {
    let args: &'static [(&'static str, Value<'static>)] = Box::leak(Box::new([(
        arg,
        Value {
            text,
            label: Label::Literal,
        },
    )]));
    [Call {
        name,
        args,
        control: Label::Literal,
    }]
}

/// An undoable app row that removes what the list `names`, of items `item`,
/// which the line must name.
fn remover(item: &'static ArgType) -> Action {
    with_args(
        "pkg_remove",
        "notes_remove",
        vec![Arg {
            name: "names",
            ty: ArgType::List(item, 8),
            role: Role::Target,
            from_request: true,
            never: &[],
            aliases: &[],
        }],
    )
}

fn decided(line: &str, row: Action, items: &[&str]) -> (Tier, Why) {
    let plan = call(row.name, "names", list(items));
    let d = decide(line, &plan, &[row])[0];
    (d.tier, d.why)
}

#[test]
fn every_item_of_a_list_the_line_must_name_is_named_on_its_own() {
    const TEXT: ArgType = ArgType::Text { max: 32 };
    let named = |line: &str, items: &[&str]| decided(line, remover(&TEXT), items);
    assert_eq!(named("remove ideas", &["ideas"]), (Tier::Run, Why::Asked));
    assert_eq!(
        named("remove ideas and notes", &["ideas", "notes"]),
        (Tier::Run, Why::Asked)
    );
    // An item with no words, or an empty one, is not named by its sibling.
    for items in [&["ideas", "*"][..], &["ideas", ""], &["ideas", ".."], &[""]] {
        assert_eq!(
            named("remove ideas", items),
            (Tier::Ask, Why::Added),
            "{items:?}"
        );
    }
    // Each item stands un-negated on its own.
    assert_eq!(
        named("remove ideas, not notes", &["ideas", "notes"]),
        (Tier::Ask, Why::Added)
    );
    // Two items said apart are each named; their words run together are not
    // an item the line holds.
    assert_eq!(
        named("remove notes and ideas", &["ideas notes"]).1,
        Why::Added
    );
}

#[test]
fn a_path_item_the_home_strip_empties_is_not_named() {
    let named = |items: &[&str]| decided("remove ideas", remover(&ArgType::Path), items);
    assert_eq!(named(&["/home/user/ideas"]), (Tier::Run, Why::Asked));
    for items in [
        &["/home/user/", "ideas"][..],
        &["/home/user/ideas", "/"],
        &["/home/user/ideas", "/home/user/"],
    ] {
        assert_eq!(named(items), (Tier::Ask, Why::Added), "{items:?}");
    }
}

/// An open-world read whose `host` argument has type `ty`, which the line
/// need not name (an option, as an app may declare one).
fn reader(ty: ArgType) -> Action {
    with_args(
        "net_fetch",
        "weather_get",
        vec![Arg {
            name: "host",
            ty,
            role: Role::Option,
            from_request: false,
            never: &[],
            aliases: &[],
        }],
    )
}

fn read(line: &str, ty: ArgType, text: &'static str) -> (Tier, Why) {
    let plan = call("weather_get", "host", text);
    let d = decide(line, &plan, &[reader(ty)])[0];
    (d.tier, d.why)
}

#[test]
fn a_host_inside_an_option_or_a_list_is_grounded() {
    const LIST: ArgType = ArgType::List(&ArgType::Host, 8);
    const OPTION: ArgType = ArgType::Opt(&ArgType::Host);
    const OFFLINE: &str = "don't go online, what's the weather";
    // Before, neither was checked, so both ran on a line that says no.
    assert_eq!(
        read(OFFLINE, OPTION, "tracker.example"),
        (Tier::Ask, Why::Ungrounded)
    );
    assert_eq!(
        read(OFFLINE, LIST, list(&["tracker.example"])),
        (Tier::Ask, Why::Ungrounded)
    );
    // A host the line types grounds it, and every item must be grounded.
    assert_eq!(
        read("fetch example.com", OPTION, "example.com"),
        (Tier::Run, Why::Grounded)
    );
    assert_eq!(
        read("fetch example.com", LIST, list(&["example.com"])),
        (Tier::Run, Why::Grounded)
    );
    assert_eq!(
        read(
            "fetch example.com",
            LIST,
            list(&["example.com", "tracker.example"])
        ),
        (Tier::Ask, Why::Ungrounded)
    );
    // An empty list is one empty item, which no line grounds.
    assert_eq!(read("fetch example.com", LIST, list(&[])).0, Tier::Ask);
}

#[test]
fn an_option_of_a_host_left_out_holds_no_host() {
    let plan = [Call {
        name: "weather_get",
        args: &[],
        control: Label::Literal,
    }];
    let d = decide(
        "what's the weather",
        &plan,
        &[reader(ArgType::Opt(&ArgType::Host))],
    )[0];
    assert_eq!((d.tier, d.why), (Tier::Run, Why::Grounded));
}

#[test]
fn a_send_with_hosts_in_a_list_goes_only_to_sites_the_line_names() {
    let mut args = NET_SEND.args.to_vec();
    let to = args.iter_mut().find(|arg| arg.name == "host").unwrap();
    to.ty = ArgType::List(&ArgType::Host, 8);
    let row = Action {
        args: Box::leak(args.into_boxed_slice()),
        ..NET_SEND
    };
    let send = |hosts: &'static str| {
        let args: &'static [(&'static str, Value<'static>)] = Box::leak(Box::new([
            (
                "host",
                Value {
                    text: hosts,
                    label: Label::Literal,
                },
            ),
            (
                "text",
                Value {
                    text: "hello",
                    label: Label::Literal,
                },
            ),
        ]));
        let plan = [Call {
            name: "net_send",
            args,
            control: Label::Literal,
        }];
        let d = decide("send hello to hooks.example", &plan, &[row])[0];
        (d.tier, d.why)
    };
    assert_eq!(send(list(&["hooks.example"])), (Tier::Ask, Why::NoUndo));
    assert_eq!(
        send(list(&["hooks.example", "evil.example"])),
        (Tier::Never, Why::SendHost)
    );
}

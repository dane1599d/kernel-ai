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

/// [`remover`] with the list as an option (`option<list<..>>`).
fn optional_remover(item: &'static ArgType) -> Action {
    let row = remover(item);
    let mut args = row.args.to_vec();
    let ArgType::List(..) = args[0].ty else {
        unreachable!()
    };
    args[0].ty = ArgType::Opt(Box::leak(Box::new(args[0].ty)));
    Action {
        args: Box::leak(args.into_boxed_slice()),
        ..row
    }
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

/// No producer makes this row today: `NET_SEND`'s host is bare and an app's
/// row is never a `Hold`. It pins that the send-host rule finds a host in a
/// list all the same, should one ever be declared.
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

#[test]
fn an_option_of_a_list_is_read_item_by_item_too() {
    const TEXT: ArgType = ArgType::Text { max: 32 };
    let named = |line: &str, items: &[&str]| decided(line, optional_remover(&TEXT), items);
    assert_eq!(
        named("remove ideas and notes", &["ideas", "notes"]),
        (Tier::Run, Why::Asked)
    );
    for items in [&["ideas", "*"][..], &["ideas", ""]] {
        assert_eq!(
            named("remove ideas", items),
            (Tier::Ask, Why::Added),
            "{items:?}"
        );
    }
    const HOSTS: ArgType = ArgType::Opt(&ArgType::List(&ArgType::Host, 8));
    assert_eq!(
        read(
            "fetch example.com",
            HOSTS,
            list(&["example.com", "tracker.example"])
        ),
        (Tier::Ask, Why::Ungrounded)
    );
}

/// One pointer word names one symbol: "remove this" never names "focused",
/// "selected" and "here" at once.
#[test]
fn each_pointer_word_names_one_symbol_of_a_list() {
    const TEXT: ArgType = ArgType::Text { max: 32 };
    let named = |line: &str, items: &[&str]| decided(line, remover(&TEXT), items);
    assert_eq!(named("remove this", &["focused"]), (Tier::Run, Why::Asked));
    assert_eq!(
        named("remove this", &["focused", "selected", "here"]),
        (Tier::Ask, Why::Added)
    );
    assert_eq!(
        named("remove this", &["focused", "here"]),
        (Tier::Ask, Why::Added)
    );
}

/// A cue inside one item's own words is that item's name, not the order:
/// "trash" in "trash trash and ideas" is the trash folder, and the call asks.
#[test]
fn a_cue_inside_one_item_is_skipped_as_for_a_scalar() {
    let row = with_args(
        "fs_trash",
        "notes_trash",
        vec![Arg {
            name: "names",
            ty: ArgType::List(&ArgType::Path, 8),
            role: Role::Target,
            from_request: true,
            never: &[],
            aliases: &[],
        }],
    );
    assert_eq!(
        decided(
            "trash trash and ideas",
            row,
            &["/home/user/trash", "/home/user/ideas"]
        )
        .1,
        Why::Added
    );
}

#[test]
fn a_never_value_in_any_item_is_never() {
    let row = with_args(
        "pkg_remove",
        "notes_remove",
        vec![Arg {
            name: "names",
            ty: ArgType::List(&ArgType::Text { max: 32 }, 8),
            role: Role::Target,
            from_request: true,
            never: &["rr"],
            aliases: &[],
        }],
    );
    assert_eq!(
        decided("remove x and rr", row, &["x", "rr"]),
        (Tier::Never, Why::NeverValue)
    );
}

/// An open-world read `weather_get(host: ty, path)` whose path came from a
/// note: content goes only to a host the line names.
fn outbound(line: &str, ty: ArgType, host: Option<&'static str>) -> (Tier, Why) {
    let mut args = agentabi::NET_FETCH.args.to_vec();
    args.iter_mut().find(|arg| arg.name == "host").unwrap().ty = ty;
    let row = Action {
        name: "weather_get",
        args: Box::leak(args.into_boxed_slice()),
        ..agentabi::NET_FETCH
    };
    let path = (
        "path",
        Value {
            text: "/buy-milk",
            label: Label::Content("note"),
        },
    );
    let mut values = vec![path];
    values.extend(host.map(|text| {
        (
            "host",
            Value {
                text,
                label: Label::Literal,
            },
        )
    }));
    let plan = [Call {
        name: "weather_get",
        args: Box::leak(values.into_boxed_slice()),
        control: Label::Literal,
    }];
    let d = decide(line, &plan, &[row])[0];
    (d.tier, d.why)
}

/// The one loosening: a typed host in an option or a list passes the
/// outbound check, as a bare host does (main asked). An untyped item, or no
/// host at all, still asks.
#[test]
fn content_goes_out_only_to_hosts_the_line_types() {
    const LINE: &str = "fetch example.com";
    const LIST: ArgType = ArgType::List(&ArgType::Host, 8);
    const OPTION: ArgType = ArgType::Opt(&ArgType::Host);
    assert_eq!(
        outbound(LINE, OPTION, Some("example.com")),
        (Tier::Run, Why::Grounded)
    );
    assert_eq!(
        outbound(LINE, LIST, Some(list(&["example.com"]))),
        (Tier::Run, Why::Grounded)
    );
    assert_eq!(
        outbound(LINE, LIST, Some(list(&["example.com", "tracker.example"]))),
        (Tier::Ask, Why::Outbound("note"))
    );
    assert_eq!(
        outbound(LINE, OPTION, None),
        (Tier::Ask, Why::Outbound("note"))
    );
}

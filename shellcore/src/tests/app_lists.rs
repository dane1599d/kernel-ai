//! An app row's list argument: each item checked as its type by the argument
//! check, and by consent on its own (`agentabi::consent::ITEM`), so a list the
//! line must name runs only when the line names every item, and a list of
//! hosts only when each host is grounded.

use super::act::with_calls;
use super::*;
use agentabi::consent::ITEM;
use alloc::format;
use alloc::vec;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

/// An app row's list argument, as the decoder writes it (a JSON list), runs
/// with each item checked as its type and reaches the app as a WAVE list.
#[test]
fn an_apps_list_argument_reaches_it_as_a_list() {
    const TAGS: &str = "version 2
kai-actions 1
world app:notes/notes@1.0.0
action notes_tag
export app:notes/actions@1.0.0#tag
doc Tag every note.
sig func(tags: option<list<string>>) -> result<string, string>
arg tags option:list:text max=32 role=option
facts read-only=no destructive=no idempotent=no open-world=no
cues tag
inverse snapshot
end
";
    let tag = r#"{"name":"notes_tag","arguments":{"tags":["a","b"]}}"#;
    let (host, mut shell) = with_calls(vec![call(tag)]);
    host.apps.borrow_mut().rows.load("notes", TAGS).unwrap();
    host.app_replies
        .borrow_mut()
        .push_back(String::from("kai-reply 1\nresult ok(\"done\")\nundo 4\n"));
    let reply = shell.eval("tag my notes a and b");
    assert!(reply.ok, "{reply:?}");
    assert_eq!(
        host.app_requests.borrow()[0].1,
        "kai-call 1\nfunc app:notes/actions@1.0.0#tag\nargs {tags: some([\"a\", \"b\"])}\n"
    );
}

/// A shell with an app row `notes_drop` taking `names`, of type `kind` (a list,
/// or an option of one), with `role` and `facts`, whose model calls it with
/// `arguments`.
fn list_row(kind: &str, role: &str, facts: &str, arguments: &str) -> (Rc<FakeHost>, Shell) {
    let sig = match kind.strip_prefix("option:") {
        Some(_) => "option<list<string>>",
        None => "list<string>",
    };
    let rows = format!(
        "version 2
kai-actions 1
world app:notes/notes@1.0.0
action notes_drop
export app:notes/actions@1.0.0#drop
doc Drop what the list names.
sig func(names: {sig}) -> result<string, string>
arg names {kind} max=32 {role}
facts {facts}
end
"
    );
    let drop = format!(r#"{{"name":"notes_drop","arguments":{{"names":{arguments}}}}}"#);
    let (host, shell) = with_calls(vec![call(&drop)]);
    host.apps.borrow_mut().rows.load("notes", &rows).unwrap();
    (host, shell)
}

const REMOVES: &str = "read-only=no destructive=no idempotent=no open-world=no\ninverse snapshot";
const READS_ONLINE: &str =
    "read-only=yes destructive=no idempotent=yes open-world=yes\ninverse none";
const TARGET: &str = "role=target from-request";

/// Each item of a list the line must name is checked on its own: one with no
/// words, an empty one, or the home folder is not named by "drop ideas", so
/// the call asks, and the app is sent nothing unasked. As an option too.
#[test]
fn a_list_item_the_line_does_not_name_asks_and_the_app_is_sent_nothing() {
    for kind in ["list:text", "option:list:text", "list:path"] {
        for items in [
            r#"["ideas","*"]"#,
            r#"["ideas",""]"#,
            r#"["/home/user/","ideas"]"#,
        ] {
            let (host, mut shell) = list_row(kind, TARGET, REMOVES, items);
            let reply = shell.eval("drop ideas");
            assert_eq!(reply.confirm, Some(1), "{kind} {items}: {reply:?}");
            assert!(host.app_requests.borrow().is_empty(), "{kind} {items}");
        }
    }
}

/// A list the line names item by item runs, and reaches the app as a list.
#[test]
fn a_list_the_line_names_runs() {
    for (kind, args) in [
        ("list:text", "[\"ideas\", \"notes\"]"),
        ("option:list:text", "some([\"ideas\", \"notes\"])"),
    ] {
        let (host, mut shell) = list_row(kind, TARGET, REMOVES, r#"["ideas","notes"]"#);
        host.app_replies
            .borrow_mut()
            .push_back(String::from("kai-reply 1\nresult ok(\"done\")\nundo 4\n"));
        let reply = shell.eval("drop ideas and notes");
        assert!(reply.ok && reply.confirm.is_none(), "{kind}: {reply:?}");
        assert_eq!(
            host.app_requests.borrow()[0].1,
            format!("kai-call 1\nfunc app:notes/actions@1.0.0#drop\nargs {{names: {args}}}\n")
        );
    }
}

/// A list of hosts is grounded item by item, as an option too: a host the
/// line does not name asks, never runs on "don't go online", and the app is
/// sent nothing unasked.
#[test]
fn a_list_of_hosts_the_line_does_not_name_asks_even_as_an_option() {
    for kind in ["list:host", "option:list:host"] {
        let items = r#"["tracker.example"]"#;
        let (host, mut shell) = list_row(kind, "role=option", READS_ONLINE, items);
        let reply = shell.eval("don't go online, what's the weather");
        assert_eq!(reply.confirm, Some(1), "{kind}: {reply:?}");
        assert!(host.app_requests.borrow().is_empty(), "{kind}");
    }
}

/// A list of hosts the line types runs.
#[test]
fn a_list_of_hosts_the_line_types_runs() {
    let items = r#"["api.weather.example"]"#;
    let (host, mut shell) = list_row("list:host", "role=option", READS_ONLINE, items);
    host.app_replies
        .borrow_mut()
        .push_back(String::from("kai-reply 1\nresult ok(\"sunny\")\n"));
    let reply = shell.eval("what's the weather on api.weather.example");
    assert!(reply.ok && reply.confirm.is_none(), "{reply:?}");
    assert_eq!(
        host.app_requests.borrow()[0].1,
        "kai-call 1\nfunc app:notes/actions@1.0.0#drop\nargs {names: [\"api.weather.example\"]}\n"
    );
}

/// A placeholder item in a list target asks which one, though the line holds
/// its word ("item") or says nothing the list names: each item is checked on
/// its own, and the question names the item, never the joined list.
#[test]
fn a_placeholder_item_in_a_list_asks_which_one() {
    for kind in ["list:text", "option:list:text"] {
        for (items, line, item) in [
            (
                r#"["ideas","<item>"]"#,
                "drop ideas and the other item",
                "<item>",
            ),
            (r#"["<note1>","<note2>"]"#, "drop my notes", "<note1>"),
            (r#"["ideas","package_name"]"#, "tidy up", "package_name"),
        ] {
            let (host, mut shell) = list_row(kind, TARGET, REMOVES, items);
            let reply = shell.eval(line);
            let which = format!("Which names? \"{item}\" is a placeholder");
            assert!(reply.text.starts_with(&which), "{kind} {items}: {reply:?}");
            assert!(!reply.text.contains(ITEM), "{kind} {items}: {reply:?}");
            assert!(host.app_requests.borrow().is_empty(), "{kind} {items}");
        }
    }
}

/// An item the line names does not carry one beside it that it does not.
#[test]
fn a_named_item_beside_an_unnamed_one_asks() {
    let (host, mut shell) = list_row("list:text", TARGET, REMOVES, r#"["ideas","recipes"]"#);
    assert_eq!(shell.eval("drop ideas").confirm, Some(1));
    assert!(host.app_requests.borrow().is_empty());
    let items = r#"["api.weather.example","tracker.example"]"#;
    let (host, mut shell) = list_row("list:host", "role=option", READS_ONLINE, items);
    let reply = shell.eval("what's the weather on api.weather.example");
    assert_eq!(reply.confirm, Some(1), "{reply:?}");
    assert!(host.app_requests.borrow().is_empty());
}

/// A shell with an app row `notes_sort` whose `keys` target, of type `kind`
/// (`sig` in WIT), is a list of the enum `order`, which declares `file-name`,
/// and whose model calls it with `["file-name"]`.
fn enum_list_row(kind: &str, sig: &str) -> (Rc<FakeHost>, Shell) {
    let rows = format!(
        "version 2
kai-actions 1
world app:notes/notes@1.0.0
action notes_sort
export app:notes/actions@1.0.0#sort
doc Sort notes by the keys given.
type order = enum {{ file-name, size }}
sig func(keys: {sig}) -> result<string, string>
arg keys {kind} role=target
facts {REMOVES}
end
"
    );
    let sort = r#"{"name":"notes_sort","arguments":{"keys":["file-name"]}}"#;
    let (host, shell) = with_calls(vec![call(sort)]);
    host.apps.borrow_mut().rows.load("notes", &rows).unwrap();
    (host, shell)
}

const ENUM_LISTS: [(&str, &str, &str); 2] = [
    ("list:enum", "list<order>", "[file-name]"),
    (
        "option:list:enum",
        "option<list<order>>",
        "some([file-name])",
    ),
];

/// A value the row's enum declares is never a placeholder, though it reads
/// like one ("file-name"), as an item of a list or of an option of one: the
/// line naming it runs, and a line that does not asks as for any call it did
/// not ask for, never "Which keys?" as if the model had made it up.
#[test]
fn a_list_of_enum_values_shaped_like_a_placeholder_is_no_placeholder() {
    for (kind, sig, args) in ENUM_LISTS {
        let (host, mut shell) = enum_list_row(kind, sig);
        host.app_replies
            .borrow_mut()
            .push_back(String::from("kai-reply 1\nresult ok(\"done\")\nundo 4\n"));
        let reply = shell.eval("sort my notes by file name");
        assert!(reply.ok && reply.confirm.is_none(), "{kind}: {reply:?}");
        assert_eq!(
            host.app_requests.borrow()[0].1,
            format!("kai-call 1\nfunc app:notes/actions@1.0.0#sort\nargs {{keys: {args}}}\n")
        );

        let (host, mut shell) = enum_list_row(kind, sig);
        let reply = shell.eval("sort my notes by name");
        assert_eq!(reply.confirm, Some(1), "{kind}: {reply:?}");
        assert!(!reply.text.contains("placeholder"), "{kind}: {reply:?}");
        assert!(host.app_requests.borrow().is_empty(), "{kind}");
    }
}

//! The editor's file door in the shell (P4): a save is one logged action with
//! undo and the log never holds the text; only the editor may use it; a write
//! needs a person; and no script can reach it.

use super::appline::quote;
use super::*;
use crate::door::{DOOR_APP, MAX_BYTES, not_opened};
use crate::ui::UiCall;
use alloc::boxed::Box;
use kabi::live::FILES_APP;
use llmproto::script::Answer;

const PATH: &str = "/home/user/todo.txt";

fn setup() -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    host.files
        .borrow_mut()
        .insert("todo.txt".into(), "old text\n".into());
    let shell = shell(&host);
    (host, shell)
}

#[test]
fn a_save_is_one_logged_action_that_undo_puts_back_exactly() {
    let (host, mut shell) = setup();
    shell
        .door_write(DOOR_APP, PATH, b"new text\nsecond line\n", false, true)
        .unwrap();
    assert_eq!(host.files.borrow()["todo.txt"], "new text\nsecond line\n");
    // One entry in the log, written to disk with the change.
    let log = host.log_disk.borrow().clone().unwrap();
    assert!(
        log.contains("editor: save /home/user/todo.txt (21 bytes, sha256 "),
        "{log}"
    );
    assert!(log.contains("fs_write(\"todo.txt\", <21 bytes>)"), "{log}");
    // Never the text itself.
    assert!(!log.contains("second line"), "{log}");
    assert_eq!(log.matches("editor: save").count(), 1);
    // `undo` restores the file as it was, byte for byte.
    let reply = shell.eval("undo");
    assert!(reply.ok, "{}", reply.text);
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
}

#[test]
fn a_new_file_is_made_and_never_overwrites() {
    let (host, mut shell) = setup();
    shell
        .door_write(DOOR_APP, "/home/user/new.txt", b"hi", true, true)
        .unwrap();
    assert_eq!(host.files.borrow()["new.txt"], "hi");
    let again = shell.door_write(DOOR_APP, "/home/user/new.txt", b"over", true, true);
    assert!(
        again.unwrap_err().contains("exists already"),
        "a new file never overwrites"
    );
    assert_eq!(host.files.borrow()["new.txt"], "hi");
    // Undoing the creation takes the file away again.
    assert!(shell.eval("undo").ok);
    assert!(!host.files.borrow().contains_key("new.txt"));
}

#[test]
fn a_save_without_a_person_s_key_or_click_writes_nothing() {
    let (host, mut shell) = setup();
    let writes = host.log_writes.get();
    let refused = shell.door_write(DOOR_APP, PATH, b"sneaky", false, false);
    assert!(refused.unwrap_err().contains("key or click"));
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
    assert_eq!(host.log_writes.get(), writes, "no log entry");
}

#[test]
fn only_the_editor_uses_the_door() {
    let (host, mut shell) = setup();
    for app in ["notes", "files", "terminal-window", "shell", ""] {
        let wrote = shell.door_write(app, PATH, b"x", false, true);
        assert!(wrote.unwrap_err().contains("does not use the file door"));
        let read = shell.door_read(app, PATH);
        assert!(read.unwrap_err().contains("does not use the file door"));
    }
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
}

#[test]
fn a_path_outside_the_users_files_is_refused() {
    let (host, mut shell) = setup();
    for path in [
        "/system/log",
        "/home/user",
        "/home/user/../etc",
        "todo.txt",
        "/home/other/x",
    ] {
        assert!(
            shell.door_write(DOOR_APP, path, b"x", false, true).is_err(),
            "{path}"
        );
        assert!(shell.door_read(DOOR_APP, path).is_err(), "{path}");
    }
    assert_eq!(host.files.borrow().len(), 1);
}

#[test]
fn text_that_is_not_text_or_too_big_is_not_written() {
    let (host, mut shell) = setup();
    let bad = shell.door_write(DOOR_APP, PATH, &[0xff, 0xfe], false, true);
    assert!(bad.unwrap_err().contains("not be text"));
    let big = alloc::vec![b'x'; MAX_BYTES + 1];
    let huge = shell.door_write(DOOR_APP, PATH, &big, false, true);
    assert!(huge.unwrap_err().contains("at most"));
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
}

#[test]
fn a_read_gives_the_whole_file_and_a_missing_one_says_so_for_the_editor() {
    let (host, mut shell) = setup();
    let writes = host.log_writes.get();
    assert_eq!(shell.door_read(DOOR_APP, PATH).unwrap(), b"old text\n");
    let missing = shell
        .door_read(DOOR_APP, "/home/user/none.txt")
        .unwrap_err();
    assert!(missing.starts_with("missing"), "{missing}");
    assert_eq!(
        host.log_writes.get(),
        writes,
        "a read is not a logged action"
    );
}

#[test]
fn a_user_who_withheld_the_row_from_the_editor_is_obeyed() {
    let (host, mut shell) = setup();
    *host.withheld_disk.borrow_mut() = Some("kai-withheld 1\neditor fs_write\n".into());
    let refused = shell.door_write(DOOR_APP, PATH, b"x", false, true);
    assert!(refused.unwrap_err().contains("does not declare"));
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
    // The other rows are still allowed.
    assert!(shell.door_read(DOOR_APP, PATH).is_ok());
    // A file out of shape refuses everything (fail closed).
    *host.withheld_disk.borrow_mut() = Some("garbage".into());
    assert!(shell.door_read(DOOR_APP, PATH).is_err());
}

#[test]
fn a_withheld_file_that_cannot_be_read_refuses_every_row() {
    // `withheld: Io` and `withheld: NoSpace` are what the shell's State::read
    // answers for those fs errors: neither is proof that nothing is withheld.
    for error in ["withheld: Io", "withheld: NoSpace"] {
        let (host, mut shell) = setup();
        *host.withheld_disk.borrow_mut() = Some(
            "kai-withheld 1
editor fs_write
"
            .into(),
        );
        *host.withheld_error.borrow_mut() = Some(error.into());
        assert!(
            shell.door_write(DOOR_APP, PATH, b"x", false, true).is_err(),
            "{error}"
        );
        assert_eq!(
            host.files.borrow()["todo.txt"],
            "old text
",
            "{error}"
        );
        // Not only the withheld row: the file cannot say which one it was.
        assert!(shell.door_read(DOOR_APP, PATH).is_err(), "{error}");
        let audit = host.audit.borrow();
        assert!(
            audit
                .iter()
                .any(|line| line.contains("could not be read") && line.contains(error)),
            "{error}: {audit:?}"
        );
        drop(audit);
        // Nor can a regrant overwrite a file it could not read.
        assert!(crate::grants::set(host.as_ref(), DOOR_APP, "fs_write", false).is_err());
        // Once it reads again, only the withheld row is refused.
        *host.withheld_error.borrow_mut() = None;
        assert!(shell.door_read(DOOR_APP, PATH).is_ok(), "{error}");
    }
}

#[test]
fn no_script_can_reach_the_door() {
    // The model's script, the panel's and `shell_line` run through the checker,
    // and the door is no function in any of them: a call to one is unknown.
    let (host, _) = setup();
    let dyn_host: Rc<dyn Host> = host.clone();
    for source in [
        "fs_write(\"todo.txt\", door_text());",
        "door_write(\"todo.txt\", \"x\");",
        "door_text();",
        "editor_save(\"todo.txt\");",
    ] {
        let answer = Answer {
            summary: String::new(),
            script: String::from(source),
        };
        let checked = script::check(&answer, &dyn_host, &DEFAULT_CONFIG);
        assert!(checked.is_err(), "{source} was accepted");
        let checked =
            script::check_against(&answer, &dyn_host, &DEFAULT_CONFIG, &agentabi::FS_ROWS);
        assert!(
            checked.is_err(),
            "{source} was accepted among the file rows"
        );
    }
    assert_eq!(host.files.borrow()["todo.txt"], "old text\n");
}

/// What `app` is told of its `shell_edit` for `path`, with `front`'s window in
/// front (then the window list `later`, if any) and `answer` the editor's result; and
/// whether the editor was asked and whether it was raised.
fn edit(
    (host, shell): &mut (Rc<FakeHost>, Shell),
    (app, user, front): (&str, bool, &'static str),
    later: Option<&'static str>,
    path: &str,
    answer: &str,
) -> (Result<String, String>, bool, bool) {
    let read = Cell::new(false);
    *host.ui_answer.borrow_mut() = Some(Box::new(move |call: &UiCall| match call {
        UiCall::Windows if let Some(list) = later.filter(|_| read.replace(true)) => Ok(list.into()),
        UiCall::Windows => Ok(format!("w3\t{front}\tFront\t1\nw2\tfiles-window\tFiles\t0")),
        _ => Ok(String::from("focused w4 w3")),
    }));
    let reply = format!("kai-reply 1\nresult {answer}\n");
    host.app_replies.borrow_mut().push_back(reply);
    let args = quote(&format!("{{path: {}}}", quote(path)));
    let line = format!("effect 1 call({{name: \"shell_edit\", args: {args}}})");
    let told = shell.run_effects_from(app, &line, user).remove(0).outcome;
    let raised =
        |call: &UiCall| matches!(call, UiCall::Open { app, person: true, .. } if app == DOOR_APP);
    let raised = host.ui_calls.borrow().iter().any(raised);
    (told, !host.app_requests.borrow().is_empty(), raised)
}

const PERSON: (&str, bool, &str) = (FILES_APP, true, FILES_APP);

#[test]
fn a_persons_open_in_files_has_the_editor_show_the_file_and_raises_it() {
    let mut os = setup();
    let (told, asked, raised) = edit(&mut os, PERSON, None, "todo.txt", "ok(\"Opening it.\")");
    assert_eq!((told.as_deref(), asked, raised), (Ok("opened"), true, true));
    let request = "kai-call 1\nfunc app:editor/actions@1.0.0#open-file\nargs {path: \"/home/user/todo.txt\"}\n";
    let asked = [(String::from(DOOR_APP), String::from(request))];
    assert_eq!(*os.0.app_requests.borrow(), asked);
    // The name is the plan's own.
    let planned = |line: &&str| line.split(' ').next() == Some(FILES_APP);
    assert!(kabi::plan::system::APPS.iter().any(planned));
}

#[test]
fn only_a_persons_press_in_the_files_window_in_front_opens_a_file() {
    for who in [
        // The AI's press, a script's, or Files on its own.
        (FILES_APP, false, FILES_APP),
        ("files", true, "files"),
        ("terminal-window", true, "terminal-window"),
        (DOOR_APP, true, DOOR_APP),
        // The person went on to Notes while the press waited.
        (FILES_APP, true, "notes-window"),
    ] {
        let (told, asked, raised) = edit(&mut setup(), who, None, "todo.txt", "ok(\"\")");
        assert!(told.unwrap_err().starts_with("shell_edit "), "{who:?}");
        assert!(!asked && !raised, "{who:?}");
    }
    // Where the focus is once the editor has the file.
    let behind = Err(String::from("The file is open in the Editor"));
    let opened = Ok(String::from("opened"));
    for (later, says, raises) in [
        // The editor's own new window, which took no focus; then Notes.
        ("w4\teditor\tE\t0\nw2\tfiles-window\tF\t1", &opened, true),
        ("w3\tnotes\tN\t1\nw2\tfiles-window\tF\t0", &behind, false),
        // Files closed.
        ("w3\tnotes\tN\t1", &opened, false),
    ] {
        let got = edit(&mut setup(), PERSON, Some(later), "todo.txt", "ok(\"\")");
        assert_eq!(got, (says.clone(), true, raises), "{later}");
    }
}

#[test]
fn a_file_the_editor_cannot_show_is_one_sentence_and_raises_nothing() {
    let ok = "ok(\"Opening it.\")";
    for (path, answer, says, asks) in [
        ("../todo.txt", ok, "does not take that name", false),
        ("/home/user/todo.txt", ok, "does not take that name", false),
        ("docs//todo.txt", ok, "does not take that name", false),
        ("my todo.txt", ok, "does not take that name", false),
        ("none.txt", ok, "it is not there any more", false),
        (
            "todo.txt",
            "err(\"there are edits not saved\")",
            "The Editor says: there are edits not saved",
            true,
        ),
        ("todo.txt", "", "the Editor did not answer", true),
    ] {
        let (told, asked, raised) = edit(&mut setup(), PERSON, None, path, answer);
        let told = told.unwrap_err();
        assert!(told.contains(says), "{path}: {told}");
        assert_eq!((asked, raised), (asks, false), "{path}");
    }
    let mut os = setup();
    *os.0.withheld_disk.borrow_mut() = Some("kai-withheld 1\neditor fs_read\n".into());
    let (told, asked, _) = edit(&mut os, PERSON, None, "todo.txt", ok);
    assert!(told.unwrap_err().contains("the Editor cannot read it") && !asked);
    let mut os = setup();
    let refused = supervise::appcall::no_memory(DOOR_APP).replacen("err ", "", 1);
    os.0.app_errors.borrow_mut().push_back(refused);
    let (told, _, raised) = edit(&mut os, PERSON, None, "todo.txt", ok);
    assert!(told.unwrap_err().contains("Not enough memory") && !raised);
    // The file service's own words, which the fake host does not say.
    for (why, says) in [
        ("fs_read: the file is not text", "it is not text"),
        (
            "fs_read: the file is over 256 KiB, which the editor opens",
            "it is too big for the Editor",
        ),
        ("fs_read: IsDir", "the Editor cannot read it"),
    ] {
        assert_eq!(not_opened(why), format!("Not opened: {says}"));
    }
}

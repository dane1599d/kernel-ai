//! Bug hunt 9: answers of the two services told apart, a read that does not take
//! away what was typed while it was out, a discard that discards, and a status
//! that does not bring back a closed window.

use super::build::{close_it, edited, open_file, pressed};
use super::*;

const MAIN_C: &str = "/home/user/c/hello/main.c";
const OTHER: &str = "/home/user/b.txt";

fn two_files() -> (EditorWindow, Os) {
    let (app, mut os) = window();
    os.disk.insert(PATH.into(), todo());
    os.disk.insert(OTHER.into(), b"other".to_vec());
    (app, os)
}

/// The host numbers the edit service's requests and the file door's apart, each
/// from the start: an edit answer numbered as the build in flight is not its.
#[test]
fn an_edit_answer_numbered_like_the_build_out_is_not_the_builds() {
    let (mut app, mut os) = window();
    os.disk.insert(MAIN_C.into(), b"int x;\n".to_vec());
    open_path(&mut app, &mut os, MAIN_C);
    press(&mut app, &mut os, "b", "", keys::CTRL);
    let (build, _) = os.pending[0].clone();
    // Kai opens notes' source meanwhile: edit tickets 1, 2, as the build's is.
    app.act_open(&mut os, "notes", "src/lib.rs", 1).unwrap();
    assert_eq!(os.edit_ticket, 1);
    app.on_edit_reply(&mut os, 1, Ok(b"ok opened notes 2".to_vec()))
        .unwrap();
    assert_eq!(os.edit_ticket, build, "the tickets are meant to meet");
    app.on_edit_reply(
        &mut os,
        build,
        Ok(b"ok view notes 2 src/lib.rs 6 2 -\n1:fn main() {".to_vec()),
    )
    .unwrap();
    assert_eq!(os.rows()[0], "fn main() {");
    assert!(!os.status().contains("view notes"), "{}", os.status());
    // The screen goes on asking, and the real build answer harms nothing.
    os.build_answer = Some(Ok(String::from("ok built hello 0.0.1")));
    serve(&mut app, &mut os);
    assert_eq!(os.rows()[0], "fn main() {");
}

#[test]
fn a_file_read_while_edits_were_typed_does_not_take_them_away() {
    let (mut app, mut os) = two_files();
    open_path(&mut app, &mut os, PATH);
    open_file(&mut app, &mut os, OTHER).unwrap();
    type_text(&mut app, &mut os, "x");
    serve(&mut app, &mut os);
    assert!(os.title().contains("todo.txt"), "{}", os.title());
    assert!(os.rows()[0].starts_with('x'), "{:?}", os.rows());
    assert!(os.status().contains("not saved"), "{}", os.status());
}

#[test]
fn save_and_close_with_a_read_out_does_not_close_over_lost_edits() {
    let (mut app, mut os) = two_files();
    open_path(&mut app, &mut os, PATH);
    open_file(&mut app, &mut os, OTHER).unwrap();
    type_text(&mut app, &mut os, "x");
    close_it(&mut app, &mut os);
    pressed(&mut app, &mut os, SAVE);
    serve(&mut app, &mut os);
    assert!(os.closed.is_empty(), "{:?}", os.closed);
    assert!(os.rows()[0].starts_with('x'), "{:?}", os.rows());
    // The edits can still be saved, and then the window closes.
    save(&mut app, &mut os);
    assert!(os.disk[PATH].starts_with(b"x"));
}

#[test]
fn a_read_out_when_a_source_takes_its_place_is_dropped() {
    let (mut app, mut os) = two_files();
    open_path(&mut app, &mut os, PATH);
    open_file(&mut app, &mut os, OTHER).unwrap();
    app.act_open(&mut os, "notes", "src/lib.rs", 1).unwrap();
    serve(&mut app, &mut os);
    assert!(!os.title().contains("b.txt"), "{}", os.title());
}

#[test]
fn a_status_does_not_bring_back_a_window_the_person_closed() {
    let (mut app, mut os) = edited();
    close_it(&mut app, &mut os);
    pressed(&mut app, &mut os, DISCARD);
    assert_eq!(os.closed, [7]);
    os.puts.clear();
    app.status(&mut os);
    assert_eq!(app.window(), None);
    assert!(os.puts.is_empty());
}

/// A checkpoint whose path the editor will not ask the door for puts its text
/// on a new screen without any reply; that is not the replacing of a later one.
#[test]
fn a_screen_replaced_on_waking_is_not_counted_against_a_later_reply() {
    let (app, os) = edited();
    let kept = app.export(comp_editor_window::SCHEMA).unwrap();
    let mut state: comp_editor_window::V1 =
        compsdk::state::decode(&kept, comp_editor_window::SCHEMA).unwrap();
    state.path = Some(String::from("/etc/hosts"));
    let kept = compsdk::state::encode(comp_editor_window::SCHEMA, &state);
    let mut os = Os {
        disk: os.disk.clone(),
        ..Os::default()
    };
    let mut woke = EditorWindow::import(&kept, comp_editor_window::SCHEMA).unwrap();
    woke.on_size(&mut os, 10, 60).unwrap();
    assert!(os.pending.is_empty(), "no read for that path");
    save(&mut woke, &mut os);
    // A source takes its place, and a read the agent asks for is refused.
    woke.act_open(&mut os, "notes", "src/lib.rs", 1).unwrap();
    assert_eq!(os.edit_ticket, 1);
    open_file(&mut woke, &mut os, OTHER).unwrap();
    let (ticket, _) = os.pending.remove(0);
    woke.on_file_reply(&mut os, ticket, Err(String::from("denied: not yours")))
        .unwrap();
    // The open's answer is still the screen's: it asks for what it shows next.
    woke.on_edit_reply(&mut os, 1, Ok(b"ok opened notes 2".to_vec()))
        .unwrap();
    assert_eq!(os.edit_ticket, 2, "{:?}", os.log);
}

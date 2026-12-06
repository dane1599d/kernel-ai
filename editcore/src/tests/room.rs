//! Every edit stays within the bundle limit, so a text the editor holds can be
//! kept, put back, and reset to.

use crate::file::{FileEditor, MAX_BYTES};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

fn cmd(editor: &mut FileEditor, line: &str) -> String {
    editor.handle(format!("cmd {line}").as_bytes())
}

#[test]
fn enter_on_indented_lines_cannot_take_the_text_past_what_can_be_put_back() {
    let disk = format!("{}x\n", " ".repeat(18)).repeat(3000);
    let path = "/home/user/big.txt";
    let mut editor = FileEditor::open(path, disk.as_bytes()).unwrap();
    let mut refused = 0;
    for _ in 0..200 {
        if !cmd(&mut editor, "split 1 18 18").starts_with("ok") {
            refused += 1;
        }
    }
    assert!(refused > 0, "the limit was never reached");
    let kept = editor.bytes();
    let mut fresh = FileEditor::open(path, disk.as_bytes()).unwrap();
    assert_eq!(fresh.replace_text(&kept), Ok(()));
}

#[test]
fn a_refused_split_changes_nothing_and_a_later_edit_is_still_possible() {
    // 60,000 bytes: room for a few splits, not for 200.
    let disk = format!("{}x\n", " ".repeat(18)).repeat(3000);
    let mut editor = FileEditor::open("/home/user/big.txt", disk.as_bytes()).unwrap();
    let mut done = 0;
    loop {
        let before = editor.bytes();
        let answer = cmd(&mut editor, "split 1 18 18");
        if !answer.starts_with("ok") {
            assert!(answer.contains("60 KiB"), "{answer}");
            assert_eq!(editor.bytes(), before);
            break;
        }
        done += 1;
        assert!(done < 200);
    }
    // Delete a character: still allowed, and undo of the refused split is the
    // previous one.
    assert!(cmd(&mut editor, "c 1 y").starts_with("ok"));
    assert!(cmd(&mut editor, "undo").starts_with("ok"));
    assert!(cmd(&mut editor, "undo").starts_with("ok"));
    assert_eq!(editor.bytes().len(), 60_000 + (done - 1) * 19);
}

#[test]
fn a_normal_enter_and_one_at_the_end_of_a_file_with_no_final_newline_work() {
    let mut editor = FileEditor::open("/home/user/a.txt", b"one\ntwo").unwrap();
    assert!(cmd(&mut editor, "split 1 1 2").starts_with("ok"));
    assert_eq!(editor.bytes(), b"o\n  ne\ntwo");
    assert!(cmd(&mut editor, "split 3 1 0").starts_with("ok"));
    assert_eq!(editor.bytes(), b"o\n  ne\nt\nwo");
    assert!(cmd(&mut editor, "undo").starts_with("ok"));
    assert!(cmd(&mut editor, "undo").starts_with("ok"));
    assert_eq!(editor.bytes(), b"one\ntwo");
}

#[test]
fn a_split_in_a_crlf_file_gives_the_new_line_a_crlf_ending() {
    let mut editor = FileEditor::open("/home/user/a.txt", b"ab\r\ncd").unwrap();
    assert!(cmd(&mut editor, "split 2 1 0").starts_with("ok"));
    assert_eq!(editor.bytes(), b"ab\r\nc\r\nd");
}

#[test]
fn a_file_saved_near_the_limit_can_be_reset() {
    let path = "/home/user/notes.txt";
    let mut editor = FileEditor::open(path, &alloc::vec![b'a'; MAX_BYTES]).unwrap();
    // The bundle's header bytes count: 498 more would pass the limit.
    let answer = cmd(&mut editor, &format!("i 2 {}", "b".repeat(498)));
    assert!(!answer.starts_with("ok"), "{answer}");
    // What fits is saved, and reset comes back to it.
    let room: Vec<u8> = alloc::vec![b'b'; 400];
    assert!(
        cmd(
            &mut editor,
            &format!("i 2 {}", String::from_utf8(room).unwrap())
        )
        .starts_with("ok")
    );
    editor.saved();
    assert!(cmd(&mut editor, "i 3 later").starts_with("ok"));
    let answer = cmd(&mut editor, "reset");
    assert!(answer.starts_with("ok"), "{answer}");
    assert!(!editor.changed());
}

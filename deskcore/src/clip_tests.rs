use crate::clip::{
    Clip, Content, Error, Kind, MAX_FILES, MAX_GRANTS, MAX_IMAGE, MAX_SIDE, MAX_TEXT,
};
use crate::desk::WindowId;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

const A: WindowId = WindowId(1);
const B: WindowId = WindowId(2);

fn text(t: &str) -> Content {
    Content::Text(t.to_string())
}

fn image(w: u32, h: u32, stride: u32, len: usize) -> Content {
    Content::Image {
        w,
        h,
        stride,
        rgba: vec![7; len],
    }
}

fn read_text(c: &mut Clip, w: WindowId, f: Option<WindowId>, s: u64) -> Result<String, Error> {
    match c.read(w, f, s, Kind::Text)? {
        Content::Text(t) => Ok(t.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_grant_buys_one_read_for_the_focused_window() {
    let mut c = Clip::new();
    assert_eq!(c.copy("notes", text("hello"), false), Ok(1));
    assert_eq!(c.owner(), Some(("notes", 1)));
    c.grant(Some(B), 10).unwrap();
    assert_eq!(read_text(&mut c, B, Some(B), 10).as_deref(), Ok("hello"));
    // The same grant again finds nothing.
    assert_eq!(read_text(&mut c, B, Some(B), 10), Err(Error::NoGrant));
}

#[test]
fn a_read_with_no_grant_gets_nothing() {
    let mut c = Clip::new();
    c.copy("notes", text("secret"), false).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), 1), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, Some(A), 0), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, None, u64::MAX), Err(Error::NoGrant));
}

#[test]
fn a_grant_is_for_its_window_and_another_cannot_spend_it() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    c.grant(Some(A), 5).unwrap();
    // B guesses the serial: refused, and A's grant is still there.
    assert_eq!(read_text(&mut c, B, Some(A), 5), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, B, Some(B), 5), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, Some(A), 5).as_deref(), Ok("x"));
}

#[test]
fn a_grant_for_a_window_that_lost_focus_is_refused_and_spent() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    c.grant(Some(A), 5).unwrap();
    assert_eq!(read_text(&mut c, A, Some(B), 5), Err(Error::NotFocused));
    assert_eq!(read_text(&mut c, A, Some(A), 5), Err(Error::NoGrant));
    c.grant(Some(A), 6).unwrap();
    assert_eq!(read_text(&mut c, A, None, 6), Err(Error::NotFocused));
    // A paste key with no window focused grants nothing.
    assert_eq!(c.grant(None, 7), Err(Error::NotFocused));
    assert_eq!(read_text(&mut c, A, Some(A), 7), Err(Error::NoGrant));
}

#[test]
fn a_serial_must_pass_the_last_so_a_replayed_key_grants_nothing() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    c.grant(Some(A), 5).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), 5).as_deref(), Ok("x"));
    assert_eq!(c.grant(Some(A), 5), Err(Error::Stale));
    assert_eq!(c.grant(Some(A), 4), Err(Error::Stale));
    assert_eq!(read_text(&mut c, A, Some(A), 5), Err(Error::NoGrant));
    c.grant(Some(A), 6).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), 6).as_deref(), Ok("x"));
}

#[test]
fn a_read_of_another_kind_finds_nothing_and_spends_the_grant() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    c.grant(Some(A), 1).unwrap();
    assert_eq!(c.read(A, Some(A), 1, Kind::Image), Err(Error::NoContent));
    assert_eq!(c.read(A, Some(A), 1, Kind::Text), Err(Error::NoGrant));
    let mut empty = Clip::new();
    empty.grant(Some(A), 1).unwrap();
    assert_eq!(empty.read(A, Some(A), 1, Kind::Text), Err(Error::NoContent));
}

#[test]
fn lock_clears_the_content_the_grants_and_the_owner() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    c.grant(Some(A), 5).unwrap();
    c.lock();
    assert!(c.is_empty() && c.owner().is_none());
    assert_eq!(read_text(&mut c, A, Some(A), 5), Err(Error::NoGrant));
    // A grant from before the lock cannot come back after it.
    assert_eq!(c.grant(Some(A), 5), Err(Error::Stale));
    c.copy("notes", text("y"), false).unwrap();
    c.grant(Some(A), 6).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), 6).as_deref(), Ok("y"));
}

#[test]
fn a_closing_window_cannot_write_and_its_grants_go() {
    let mut c = Clip::new();
    c.copy("notes", text("kept"), false).unwrap();
    assert_eq!(c.copy("notes", text("late"), true), Err(Error::Closing));
    // What was there stays.
    c.grant(Some(A), 1).unwrap();
    c.window_closed(A);
    assert_eq!(read_text(&mut c, A, Some(A), 1), Err(Error::NoGrant));
    c.grant(Some(B), 2).unwrap();
    assert_eq!(read_text(&mut c, B, Some(B), 2).as_deref(), Ok("kept"));
}

#[test]
fn text_is_normalised_and_capped() {
    let mut c = Clip::new();
    c.copy("a", text("one\r\ntwo\rthree\nfour\r\r\nfive"), false)
        .unwrap();
    c.grant(Some(A), 1).unwrap();
    assert_eq!(
        read_text(&mut c, A, Some(A), 1).as_deref(),
        Ok("one\ntwo\nthree\nfour\n\nfive")
    );
    assert_eq!(c.copy("a", text("a\0b"), false), Err(Error::Nul));
    assert_eq!(c.copy("a", text("\0"), false), Err(Error::Nul));
    let big = "x".repeat(MAX_TEXT + 1);
    assert_eq!(c.copy("a", text(&big), false), Err(Error::TooBig));
    assert!(c.copy("a", text(&big[1..]), false).is_ok());
    // A refused copy leaves the last good one.
    assert_eq!(c.copy("b", text("\0"), false), Err(Error::Nul));
    assert_eq!(c.owner().map(|o| o.0), Some("a"));
}

#[test]
fn a_picture_whose_numbers_disagree_is_refused() {
    let mut c = Clip::new();
    assert!(c.copy("a", image(2, 2, 8, 16), false).is_ok());
    assert!(c.copy("a", image(2, 2, 12, 24), false).is_ok());
    for (w, h, stride, len) in [
        (0, 2, 8, 0),
        (2, 0, 8, 0),
        (2, 2, 4, 8),
        (2, 2, 8, 15),
        (2, 2, 8, 17),
        (2, 2, 8, 0),
        (2, 2, u32::MAX, 16),
    ] {
        let r = c.copy("a", image(w, h, stride, len), false);
        assert!(
            matches!(r, Err(Error::Image | Error::TooBig)),
            "{w} {h} {stride} {len}: {r:?}"
        );
    }
    assert_eq!(c.copy("a", image(2, 2, 4, 16), false), Err(Error::Image));
    assert_eq!(c.copy("a", image(2, 2, 8, 3), false), Err(Error::Image));
}

#[test]
fn a_picture_past_a_cap_is_refused_before_its_size_is_multiplied() {
    let mut c = Clip::new();
    // stride * h overflows u32 and would wrap to a small number.
    let r = c.copy("a", image(1, 1 << 13, 1 << 20, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    let r = c.copy("a", image(MAX_SIDE + 1, 1, (MAX_SIDE + 1) * 4, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    let r = c.copy("a", image(1, MAX_SIDE + 1, 4, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    let r = c.copy("a", image(u32::MAX, u32::MAX, u32::MAX, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    // Exactly the cap is taken: 2048 x 2048 x 4.
    let n = MAX_IMAGE;
    assert!(c.copy("a", image(2048, 2048, 8192, n), false).is_ok());
    assert_eq!(
        c.copy("a", image(2048, 2049, 8192, n + 8192), false),
        Err(Error::TooBig)
    );
    // A padded stride counts toward the cap.
    assert_eq!(
        c.copy("a", image(4, 2048, 1 << 20, 4), false),
        Err(Error::TooBig)
    );
}

#[test]
fn files_are_plain_paths_under_home() {
    let mut c = Clip::new();
    let files = |p: &[&str]| Content::Files(p.iter().map(|s| s.to_string()).collect());
    assert!(
        c.copy("a", files(&["/home/user/a.txt", "/home/user/d/b"]), false)
            .is_ok()
    );
    for bad in [
        "/home/user/../etc/passwd",
        "/home/user/a/../b",
        "/home/user/./a",
        "/etc/passwd",
        "/home/userx/a",
        "/home/user",
        "/home/user/",
        "/home/user//a",
        "home/user/a",
        "/home/user/a\0b",
        "/home/user/a\nb",
        "/home/user/a b",
        "",
        "/home/other/a",
    ] {
        assert_eq!(
            c.copy("a", files(&["/home/user/ok", bad]), false),
            Err(Error::Path),
            "{bad:?}"
        );
    }
    let long = alloc::format!("/home/user/{}", "a".repeat(300));
    assert_eq!(c.copy("a", files(&[&long]), false), Err(Error::Path));
    assert_eq!(
        c.copy("a", Content::Files(Vec::new()), false),
        Err(Error::Empty)
    );
    let many: Vec<String> = (0..=MAX_FILES)
        .map(|i| alloc::format!("/home/user/f{i}"))
        .collect();
    assert_eq!(
        c.copy("a", Content::Files(many.clone()), false),
        Err(Error::TooBig)
    );
    assert!(
        c.copy("a", Content::Files(many[..MAX_FILES].to_vec()), false)
            .is_ok()
    );
}

#[test]
fn many_grants_drop_the_oldest_and_a_window_holds_one() {
    let mut c = Clip::new();
    c.copy("a", text("x"), false).unwrap();
    for i in 0..=MAX_GRANTS as u32 {
        c.grant(Some(WindowId(100 + i)), u64::from(i) + 1).unwrap();
    }
    assert_eq!(
        read_text(&mut c, WindowId(100), Some(WindowId(100)), 1),
        Err(Error::NoGrant)
    );
    let last = WindowId(100 + MAX_GRANTS as u32);
    assert!(read_text(&mut c, last, Some(last), MAX_GRANTS as u64 + 1).is_ok());
    // A second paste in one window replaces the first grant.
    c.grant(Some(A), 50).unwrap();
    c.grant(Some(A), 51).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), 50), Err(Error::NoGrant));
    assert!(read_text(&mut c, A, Some(A), 51).is_ok());
}

#[test]
fn the_copy_serial_counts_and_names_the_owner() {
    let mut c = Clip::new();
    assert_eq!(c.owner(), None);
    assert_eq!(c.copy("a", text("1"), false), Ok(1));
    assert_eq!(c.copy("b", text("2"), false), Ok(2));
    assert_eq!(c.owner(), Some(("b", 2)));
    assert_eq!(c.kind(), Some(Kind::Text));
}

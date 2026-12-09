use crate::clip::{
    Clip, Content, Error, ImageFault, Kind, MAX_FILES, MAX_GRANTS, MAX_IMAGE, MAX_PAD, MAX_SIDE,
    MAX_TEXT,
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
    let g = c.grant(Some(B)).unwrap();
    assert_eq!(read_text(&mut c, B, Some(B), g).as_deref(), Ok("hello"));
    // The same grant again finds nothing.
    assert_eq!(read_text(&mut c, B, Some(B), g), Err(Error::NoGrant));
}

#[test]
fn a_read_with_no_grant_gets_nothing() {
    let mut c = Clip::new();
    c.copy("notes", text("secret"), false).unwrap();
    for s in [0, 1, u64::MAX] {
        assert_eq!(read_text(&mut c, A, Some(A), s), Err(Error::NoGrant));
    }
}

#[test]
fn a_grant_is_for_its_window_and_another_cannot_spend_it() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    // B guesses the serial: refused, and A's grant is still there.
    assert_eq!(read_text(&mut c, B, Some(A), g), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, B, Some(B), g), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, Some(A), g).as_deref(), Ok("x"));
}

#[test]
fn a_grant_for_a_window_that_lost_focus_is_refused_and_spent() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(read_text(&mut c, A, Some(B), g), Err(Error::NotFocused));
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(read_text(&mut c, A, None, g), Err(Error::NotFocused));
    // A paste key with no window focused grants nothing.
    assert_eq!(c.grant(None), Err(Error::NotFocused));
}

#[test]
fn a_copy_after_the_grant_voids_it() {
    let mut c = Clip::new();
    c.copy("notes", text("harmless"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    // The password manager copies; the person comes back to A.
    c.copy("vault", text("hunter2"), false).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::Stale));
    // The grant is spent, and a new key reads the new content.
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), g).as_deref(), Ok("hunter2"));
    // A grant on an empty clipboard is void against a later copy too.
    let mut c = Clip::new();
    let g = c.grant(Some(A)).unwrap();
    c.copy("bank", text("GB82 WEST"), false).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::Stale));
}

#[test]
fn a_refused_copy_changes_nothing_so_the_grant_still_reads() {
    let mut c = Clip::new();
    c.copy("a", text("one"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    // A refused copy changes nothing, so the grant still reads.
    assert_eq!(c.copy("b", text("\0"), false), Err(Error::Nul));
    assert_eq!(read_text(&mut c, A, Some(A), g).as_deref(), Ok("one"));
}

#[test]
fn a_grant_does_not_survive_the_window_losing_focus() {
    let mut c = Clip::new();
    c.copy("notes", text("harmless"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    c.focus_changed(Some(B));
    c.copy("vault", text("hunter2"), false).unwrap();
    c.focus_changed(Some(A));
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    // Without a copy in between it is still gone: the focus spell ended.
    let g = c.grant(Some(A)).unwrap();
    c.focus_changed(None);
    c.focus_changed(Some(A));
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    // Focus staying put keeps it, and another window's focus keeps only its own.
    let ga = c.grant(Some(A)).unwrap();
    let gb = c.grant(Some(B)).unwrap();
    c.focus_changed(Some(A));
    assert_eq!(read_text(&mut c, B, Some(B), gb), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, Some(A), ga).as_deref(), Ok("hunter2"));
}

#[test]
fn grants_are_minted_here_so_nothing_can_wedge_them() {
    let mut c = Clip::new();
    c.copy("a", text("x"), false).unwrap();
    let g1 = c.grant(Some(A)).unwrap();
    let g2 = c.grant(Some(A)).unwrap();
    assert!(g2 > g1);
    assert_eq!(read_text(&mut c, A, Some(A), g1), Err(Error::NoGrant));
    assert_eq!(read_text(&mut c, A, Some(A), g2).as_deref(), Ok("x"));
    // The screen locking does not wedge them either.
    c.lock();
    c.unlock();
    c.copy("a", text("y"), false).unwrap();
    let g3 = c.grant(Some(A)).unwrap();
    assert!(g3 > g2);
    assert_eq!(read_text(&mut c, A, Some(A), g3).as_deref(), Ok("y"));
}

#[test]
fn a_locked_screen_holds_nothing_and_takes_nothing() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    c.lock();
    assert!(c.locked() && c.is_empty() && c.owner().is_none());
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    assert_eq!(c.copy("evil", text("planted"), false), Err(Error::Locked));
    assert_eq!(c.grant(Some(A)), Err(Error::Locked));
    assert!(c.is_empty());
    c.unlock();
    assert!(!c.locked());
    c.copy("notes", text("y"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), g).as_deref(), Ok("y"));
}

#[test]
fn a_read_of_another_kind_finds_nothing_and_spends_the_grant() {
    let mut c = Clip::new();
    c.copy("notes", text("x"), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(c.read(A, Some(A), g, Kind::Image), Err(Error::NoContent));
    assert_eq!(c.read(A, Some(A), g, Kind::Text), Err(Error::NoGrant));
    // An empty clipboard has nothing of any kind.
    let mut empty = Clip::new();
    let g = empty.grant(Some(A)).unwrap();
    assert_eq!(empty.read(A, Some(A), g, Kind::Text), Err(Error::NoContent));
}

#[test]
fn a_closing_window_cannot_write_and_its_grants_go() {
    let mut c = Clip::new();
    c.copy("notes", text("kept"), false).unwrap();
    assert_eq!(c.copy("notes", text("late"), true), Err(Error::Closing));
    let g = c.grant(Some(A)).unwrap();
    c.window_closed(A);
    assert_eq!(read_text(&mut c, A, Some(A), g), Err(Error::NoGrant));
    let g = c.grant(Some(B)).unwrap();
    assert_eq!(read_text(&mut c, B, Some(B), g).as_deref(), Ok("kept"));
}

#[test]
fn text_is_normalised_and_capped() {
    let mut c = Clip::new();
    c.copy("a", text("one\r\ntwo\rthree\nfour\r\r\nfive"), false)
        .unwrap();
    let g = c.grant(Some(A)).unwrap();
    assert_eq!(
        read_text(&mut c, A, Some(A), g).as_deref(),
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
fn a_picture_whose_numbers_disagree_is_refused_by_name() {
    let mut c = Clip::new();
    assert!(c.copy("a", image(2, 2, 8, 16), false).is_ok());
    assert!(c.copy("a", image(2, 2, 12, 24), false).is_ok());
    assert!(
        c.copy("a", image(1, 1, 4 + MAX_PAD, (4 + MAX_PAD) as usize), false)
            .is_ok()
    );
    let fault = |f| Err(Error::Image(f));
    for (w, h, stride, len, want) in [
        (0, 2, 8, 0, fault(ImageFault::ZeroSide)),
        (2, 0, 8, 0, fault(ImageFault::ZeroSide)),
        (0, 0, 0, 0, fault(ImageFault::ZeroSide)),
        (2, 2, 4, 8, fault(ImageFault::Stride)),
        (2, 2, 0, 0, fault(ImageFault::Stride)),
        (2, 2, 10, 20, fault(ImageFault::Align)),
        (2, 2, 9, 18, fault(ImageFault::Align)),
        (
            1,
            1,
            4 + MAX_PAD + 4,
            (8 + MAX_PAD) as usize,
            fault(ImageFault::Padding),
        ),
        (1, 1, 1 << 24, 1 << 24, fault(ImageFault::Padding)),
        (2, 2, 8, 15, fault(ImageFault::Length)),
        (2, 2, 8, 17, fault(ImageFault::Length)),
        (2, 2, 8, 0, fault(ImageFault::Length)),
        (2, 2, 8, 3, fault(ImageFault::Length)),
        (2, 2, u32::MAX, 16, fault(ImageFault::Align)),
    ] {
        assert_eq!(
            c.copy("a", image(w, h, stride, len), false),
            want,
            "{w} {h} {stride} {len}"
        );
    }
}

#[test]
fn a_picture_past_a_cap_is_refused_before_its_size_is_multiplied() {
    let mut c = Clip::new();
    let r = c.copy("a", image(MAX_SIDE + 1, 1, (MAX_SIDE + 1) * 4, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    let r = c.copy("a", image(1, MAX_SIDE + 1, 4, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    let r = c.copy("a", image(u32::MAX, u32::MAX, u32::MAX, 4), false);
    assert_eq!(r, Err(Error::TooBig));
    // Exactly the cap is taken: 2048 x 2048 x 4.
    assert!(
        c.copy("a", image(2048, 2048, 8192, MAX_IMAGE), false)
            .is_ok()
    );
    assert_eq!(
        c.copy("a", image(2048, 2049, 8192, MAX_IMAGE + 8192), false),
        Err(Error::TooBig)
    );
    // Rows at the side limit with the most padding are past the cap, and refused
    // before the length is looked at.
    let r = c.copy(
        "a",
        image(MAX_SIDE, MAX_SIDE, MAX_SIDE * 4 + MAX_PAD, 4),
        false,
    );
    assert_eq!(r, Err(Error::TooBig));
    // A padded stride counts toward the cap: 2048 rows of 8192 + MAX_PAD bytes.
    assert_eq!(
        c.copy("a", image(2048, 2048, 8192 + MAX_PAD, 4), false),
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
    // A prepended mark (Arabic number sign) is part of an Arabic name; a
    // reversing mark is not.
    assert!(
        c.copy("a", files(&["/home/user/\u{0600}1.txt"]), false)
            .is_ok()
    );
    assert_eq!(
        c.copy("a", files(&["/home/user/gnp\u{202E}.exe"]), false),
        Err(Error::Path)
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
        // What draws nothing: a reversing mark, a zero-width space, a joiner,
        // a byte-order mark, an invisible tag, a soft hyphen.
        "/home/user/\u{202E}gnp.exe",
        "/home/user/a\u{200B}b",
        "/home/user/a\u{200D}b",
        "/home/user/a\u{FEFF}",
        "/home/user/a\u{E0041}",
        "/home/user/a\u{00AD}b",
        "/home/user/a\u{2066}b",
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
    let mut first = 0;
    let mut last = 0;
    for i in 0..=MAX_GRANTS as u32 {
        last = c.grant(Some(WindowId(100 + i))).unwrap();
        if i == 0 {
            first = last;
        }
    }
    assert_eq!(
        read_text(&mut c, WindowId(100), Some(WindowId(100)), first),
        Err(Error::NoGrant)
    );
    let w = WindowId(100 + MAX_GRANTS as u32);
    assert!(read_text(&mut c, w, Some(w), last).is_ok());
    // A second paste in one window replaces the first grant.
    let g1 = c.grant(Some(A)).unwrap();
    let g2 = c.grant(Some(A)).unwrap();
    assert_eq!(read_text(&mut c, A, Some(A), g1), Err(Error::NoGrant));
    assert!(read_text(&mut c, A, Some(A), g2).is_ok());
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

#[test]
fn text_that_shrank_is_not_held_at_its_old_size() {
    let mut c = Clip::new();
    c.copy("a", text(&"\r\n".repeat(100_000)), false).unwrap();
    let g = c.grant(Some(A)).unwrap();
    match c.read(A, Some(A), g, Kind::Text).unwrap() {
        Content::Text(t) => {
            assert_eq!(t.len(), 100_000);
            assert!(t.capacity() <= t.len() + t.len() / 4, "{}", t.capacity());
        }
        other => panic!("{other:?}"),
    }
}

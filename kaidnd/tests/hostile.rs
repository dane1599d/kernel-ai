use kaidnd::{
    Accepts, Dnd, Error, Event, HOME, MAX_FILES, MAX_PATH, MAX_TARGETS, MAX_TEXT, Offer, Refused,
    Win,
};

const A: Win = Win(1);
const B: Win = Win(2);

fn both() -> Accepts {
    Accepts {
        text: true,
        files: true,
    }
}

fn dragging() -> Dnd {
    let mut d = Dnd::new();
    d.set_accepts(B, both()).unwrap();
    d.press(A, (0, 0), Offer::Text("x".into())).unwrap();
    assert_eq!(d.motion((50, 0), Some(A)), Event::Started);
    d
}

fn file(p: &str) -> Result<(), Error> {
    Dnd::new().press(A, (0, 0), Offer::Files(vec![p.into()]))
}

#[test]
fn a_release_with_no_press_does_nothing() {
    let mut d = Dnd::new();
    d.set_accepts(B, both()).unwrap();
    assert_eq!(d.release(Some(B)), Event::None);
    assert_eq!(d.release(None), Event::None);
    assert_eq!(d.escape(), Event::None);
    assert_eq!(d.motion((5, 5), Some(B)), Event::None);
    assert_eq!(d.take(B), Err(Error::NoDrop));
    // A press that never became a drag: its release is nothing.
    d.press(A, (0, 0), Offer::Text("x".into())).unwrap();
    assert_eq!(d.release(Some(B)), Event::None);
    assert_eq!(d.release(Some(B)), Event::None);
}

#[test]
fn a_second_drop_from_one_drag_is_nothing() {
    let mut d = dragging();
    assert!(matches!(d.release(Some(B)), Event::Dropped { .. }));
    assert_eq!(d.release(Some(B)), Event::None);
    assert!(d.take(B).is_ok());
    assert_eq!(d.release(Some(B)), Event::None);
    assert_eq!(d.take(B), Err(Error::NoDrop));
}

#[test]
fn a_drop_on_the_source_itself_is_cancelled() {
    let mut d = Dnd::new();
    d.set_accepts(A, both()).unwrap();
    d.press(A, (0, 0), Offer::Text("x".into())).unwrap();
    d.motion((50, 0), Some(A));
    // The source is never entered, and a release over it ends the drag.
    assert_eq!(d.motion((51, 0), Some(A)), Event::None);
    assert_eq!(d.release(Some(A)), Event::Cancelled);
    assert_eq!(d.take(A), Err(Error::NoDrop));
}

#[test]
fn a_target_that_closes_mid_drag_gets_no_drop() {
    let mut d = dragging();
    assert!(matches!(d.motion((60, 0), Some(B)), Event::Enter { .. }));
    assert_eq!(d.window_closed(B), Event::Leave { window: B });
    assert_eq!(d.release(Some(B)), Event::Cancelled);
    // Closed after the drop, before the read: the data goes with it.
    let mut d = dragging();
    d.release(Some(B));
    assert_eq!(d.window_closed(B), Event::None);
    assert_eq!(d.take(B), Err(Error::NoDrop));
}

#[test]
fn a_window_that_never_registered_cannot_take_a_drop() {
    let mut d = dragging();
    assert_eq!(d.release(Some(Win(99))), Event::Cancelled);
    let mut d = dragging();
    assert_eq!(d.release(None), Event::Cancelled);
    // And one that stopped accepting.
    let mut d = dragging();
    d.set_accepts(B, Accepts::default()).unwrap();
    assert_eq!(d.release(Some(B)), Event::Cancelled);
}

#[test]
fn only_one_drag_at_a_time() {
    let mut d = dragging();
    assert_eq!(
        d.press(B, (0, 0), Offer::Text("y".into())),
        Err(Error::Busy)
    );
    assert!(d.dragging());
}

#[test]
fn paths_outside_home_or_not_plain_are_refused() {
    let bad = |e| Err(Error::Offer(e));
    for p in [
        "/home/user/../etc/passwd",
        "/home/user/a/../b",
        "/home/user/./a",
        "/home/user//a",
        "/home/user/a/",
        "/home/user/",
        "/home/user",
        "/home/userx/a",
        "/etc/passwd",
        "home/user/a",
        "",
        "/home/user/a\0b",
        "/home/user/a b",
        "/home/user/a\tb",
        "/home/user/a:b",
        "/home/user/a\\b",
        "/home/user/a\nb",
        "/home/user/gnp\u{202E}.exe",
        "/home/user/a\u{200B}b",
        "/home/user/a\u{00A0}b",
        "/home/user/a\u{2028}b",
    ] {
        assert_eq!(file(p), bad(Refused::Path), "{p:?}");
    }
    assert_eq!(file("/home/user/a.txt"), Ok(()));
    assert_eq!(file("/home/user/\u{00E9}\u{0600}1.txt"), Ok(()));
    // The length limit, at and over.
    let long = |n: usize| format!("{HOME}{}", "a".repeat(n - HOME.len()));
    assert_eq!(file(&long(MAX_PATH)), Ok(()));
    assert_eq!(file(&long(MAX_PATH + 1)), bad(Refused::Path));
}

#[test]
fn offers_over_the_caps_or_empty_are_refused() {
    let mut d = Dnd::new();
    let mut press = |o| d.press(A, (0, 0), o);
    let bad = |e| Err(Error::Offer(e));
    assert_eq!(press(Offer::Text("a".repeat(MAX_TEXT))), Ok(()));
    assert_eq!(
        press(Offer::Text("a".repeat(MAX_TEXT + 1))),
        bad(Refused::TooBig)
    );
    assert_eq!(press(Offer::Text(String::new())), bad(Refused::Empty));
    assert_eq!(press(Offer::Text("a\0b".into())), bad(Refused::Nul));
    assert_eq!(press(Offer::Files(Vec::new())), bad(Refused::Empty));
    let one = "/home/user/a".to_string();
    assert_eq!(press(Offer::Files(vec![one.clone(); MAX_FILES])), Ok(()));
    assert_eq!(
        press(Offer::Files(vec![one.clone(); MAX_FILES + 1])),
        bad(Refused::TooBig)
    );
    // One bad path among good ones refuses the list.
    let mut list = vec![one; 10];
    list[7] = "/home/user/../x".into();
    assert_eq!(press(Offer::Files(list)), bad(Refused::Path));
    // A refused press starts nothing.
    let mut d = Dnd::new();
    assert!(d.press(A, (0, 0), Offer::Text(String::new())).is_err());
    assert_eq!(d.motion((99, 99), Some(A)), Event::None);
}

#[test]
fn extreme_coordinates_do_not_overflow() {
    let mut d = Dnd::new();
    d.set_accepts(B, both()).unwrap();
    d.press(A, (i32::MIN, i32::MIN), Offer::Text("x".into()))
        .unwrap();
    assert_eq!(d.motion((i32::MAX, i32::MAX), Some(A)), Event::Started);
    d.release(Some(B));
    d.press(A, (i32::MAX, 0), Offer::Text("x".into())).unwrap();
    assert_eq!(d.motion((i32::MIN, 0), Some(A)), Event::Started);
}

#[test]
fn the_target_table_is_bounded() {
    let mut d = Dnd::new();
    for i in 0..MAX_TARGETS as u32 {
        d.set_accepts(Win(i), both()).unwrap();
    }
    assert_eq!(d.set_accepts(Win(u32::MAX), both()), Err(Error::TooMany));
    // A known window can change, and a closed one makes room.
    assert!(d.set_accepts(Win(0), Accepts::default()).is_ok());
    d.window_closed(Win(5));
    assert!(d.set_accepts(Win(u32::MAX), both()).is_ok());
}

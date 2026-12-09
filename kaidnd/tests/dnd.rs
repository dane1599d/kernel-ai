use kaidnd::{Accepts, Dnd, Error, Event, Kind, Offer, Outcome, THRESHOLD, Win};

const A: Win = Win(1);
const B: Win = Win(2);
const C: Win = Win(3);

fn files() -> Offer {
    Offer::Files(vec!["/home/user/a.txt".into(), "/home/user/d/b.png".into()])
}

fn text() -> Offer {
    Offer::Text("hello".into())
}

fn both() -> Accepts {
    Accepts {
        text: true,
        files: true,
    }
}

fn setup() -> Dnd {
    let mut d = Dnd::new();
    d.set_accepts(B, both()).unwrap();
    d
}

/// Press in A, move well past the threshold over A.
fn start(d: &mut Dnd, offer: Offer) {
    d.press(A, (100, 100), offer).unwrap();
    assert_eq!(d.motion((120, 100), Some(A)), Event::Started);
}

#[test]
fn a_drag_starts_only_past_the_threshold() {
    let mut d = setup();
    d.press(A, (100, 100), text()).unwrap();
    let t = THRESHOLD;
    // Inside the circle of 4 and on it: not yet.
    assert_eq!(d.motion((102, 103), Some(A)), Event::None);
    assert_eq!(d.motion((100 + t, 100), Some(A)), Event::None);
    assert!(!d.dragging());
    assert_eq!(d.motion((100 + t + 1, 100), Some(A)), Event::Started);
    assert!(d.dragging());
}

#[test]
fn a_drop_on_an_accepting_window_hands_over_the_data_once() {
    let mut d = setup();
    start(&mut d, files());
    // The first motion over B enters it with the kind and nothing else.
    assert_eq!(
        d.motion((300, 300), Some(B)),
        Event::Enter {
            window: B,
            kind: Kind::Files
        }
    );
    assert_eq!(d.motion((301, 300), Some(B)), Event::None);
    let ev = d.release(Some(B));
    assert_eq!(ev, Event::Dropped { target: B });
    assert_eq!(ev.source_sees(), Some(Outcome::Dropped));
    // Only the target reads, and once.
    assert_eq!(d.take(C), Err(Error::NoDrop));
    assert_eq!(d.take(A), Err(Error::NoDrop));
    assert_eq!(d.take(B), Ok(files()));
    assert_eq!(d.take(B), Err(Error::NoDrop));
}

#[test]
fn a_window_that_does_not_accept_the_kind_is_never_told_of_it() {
    let mut d = Dnd::new();
    d.set_accepts(
        B,
        Accepts {
            text: true,
            files: false,
        },
    )
    .unwrap();
    start(&mut d, files());
    assert_eq!(d.motion((300, 300), Some(B)), Event::None);
    assert_eq!(d.motion((301, 300), Some(C)), Event::None);
    assert_eq!(d.release(Some(B)), Event::Cancelled);
    assert_eq!(d.take(B), Err(Error::NoDrop));
}

#[test]
fn moving_between_windows_leaves_and_enters() {
    let mut d = setup();
    d.set_accepts(C, both()).unwrap();
    start(&mut d, text());
    assert!(matches!(
        d.motion((1, 1), Some(B)),
        Event::Enter { window: B, .. }
    ));
    assert!(matches!(
        d.motion((2, 1), Some(C)),
        Event::Enter { window: C, .. }
    ));
    assert_eq!(d.motion((3, 1), Some(A)), Event::Leave { window: C });
    assert_eq!(d.release(Some(A)), Event::Cancelled);
}

#[test]
fn esc_the_pointer_leaving_every_window_or_the_source_closing_cancel() {
    let mut d = setup();
    start(&mut d, text());
    let ev = d.escape();
    assert_eq!(ev, Event::Cancelled);
    assert_eq!(ev.source_sees(), Some(Outcome::Cancelled));
    assert!(!d.dragging());
    start(&mut d, text());
    assert_eq!(d.motion((500, 500), None), Event::Cancelled);
    assert_eq!(d.release(Some(B)), Event::None);
    start(&mut d, text());
    assert_eq!(d.window_closed(A), Event::Cancelled);
    assert!(!d.dragging());
}

#[test]
fn the_source_sees_nothing_but_the_ending() {
    let mut d = setup();
    d.press(A, (0, 0), text()).unwrap();
    for ev in [
        d.motion((50, 0), Some(A)),
        d.motion((60, 0), Some(B)),
        d.motion((70, 0), Some(A)),
    ] {
        assert_eq!(ev.source_sees(), None, "{ev:?}");
    }
}

#[test]
fn a_new_drag_can_follow_and_an_untaken_drop_is_discarded() {
    let mut d = setup();
    start(&mut d, text());
    d.motion((9, 9), Some(B));
    d.release(Some(B));
    // Nobody took it: the next press discards it.
    start(&mut d, files());
    d.motion((9, 9), Some(B));
    d.release(Some(B));
    assert_eq!(d.take(B), Ok(files()));
}

//! A tab bar wider than its window scrolls to keep the selected tab whole and
//! clickable (Settings' last tabs were drawn past a 640 px window).

mod common;

use common::label;
use uikit::Window;
use uikit::geom::Point;
use uikit::input::{Input, Key, Mods};
use uikit::layout::{FixedAdvance as M, tab_offset, tab_widths};
use uikit::paint::Op;
use uikit::widget::{Layout, ROOT, UiEvent, Value, Widget};

const NAMES: [&str; 6] = [
    "General",
    "Appearance",
    "Network",
    "What Kernel AI remembers",
    "Access",
    "About",
];

fn window(selected: u32, width: u16) -> Window {
    let mut w = Window::new("t", width, 200);
    let labels = NAMES.iter().map(|n| n.to_string()).collect();
    w.put(1, ROOT, Layout::FILL, Widget::Tabs { labels, selected })
        .unwrap();
    for i in 0..NAMES.len() as u32 {
        w.put(10 + i, 1, Layout::FILL, label(NAMES[i as usize]))
            .unwrap();
    }
    w
}

fn widths() -> Vec<i32> {
    tab_widths(&M, &NAMES.map(String::from))
}

fn click(w: &mut Window, at: Point) -> Vec<UiEvent> {
    let btn = |down| Input::Button {
        at,
        down,
        mods: Mods::default(),
    };
    let mut out = w.input(btn(true), &M);
    out.extend(w.input(btn(false), &M));
    out
}

/// Where the tab bar draws the label `text`, if it does.
fn label_x(w: &mut Window, text: &str) -> Option<i32> {
    let f = w.commit(&M);
    f.list
        .groups
        .iter()
        .flat_map(|g| &g.ops)
        .find_map(|op| match op {
            Op::Text { x, text: t, .. } if t == text => Some(*x),
            _ => None,
        })
}

#[test]
fn the_offset_keeps_the_selected_tab_whole_and_is_zero_when_all_fit() {
    let ws = [100, 100, 100, 100];
    for sel in 0..4 {
        assert_eq!(tab_offset(&ws, sel, 400), 0, "fits");
        assert_eq!(tab_offset(&ws, sel, 500), 0, "fits");
    }
    for sel in 0..4 {
        let off = tab_offset(&ws, sel, 250);
        let start: i32 = ws[..sel].iter().sum();
        assert!(off <= start && start + 100 - off <= 250, "{sel}: {off}");
        assert!((0..=150).contains(&off), "{sel}: {off}");
    }
    // The last tab ends at the bar's edge; a tab wider than the bar starts at 0.
    assert_eq!(tab_offset(&ws, 3, 250), 150);
    assert_eq!(tab_offset(&[300, 100], 0, 200), 0);
    assert_eq!(tab_offset(&[], 0, 200), 0);
}

#[test]
fn the_selected_tab_is_drawn_inside_a_narrow_window() {
    let ws = widths();
    let width = 300;
    assert!(ws.iter().sum::<i32>() > width, "the bar overflows");
    for (i, name) in NAMES.iter().enumerate() {
        let mut w = window(i as u32, width as u16);
        let x = label_x(&mut w, name).expect("drawn");
        assert!(
            x >= 0 && x + ws[i] - 24 <= width,
            "tab {i} {name} drawn at {x}"
        );
    }
}

#[test]
fn a_tab_past_the_window_is_reached_by_clicking_on_and_on() {
    let ws = widths();
    let mut w = window(0, 300);
    let mut got = 0u32;
    // Each click lands on the peek of the next tab, so the bar can be walked.
    while (got as usize) < NAMES.len() - 1 {
        let off = tab_offset(&ws, got as usize, 300);
        let next: i32 = ws[..=got as usize].iter().sum::<i32>() - off;
        let at = Point::new(next + 4, 10);
        assert!(at.x < 300, "the next tab is on the bar");
        assert_eq!(
            click(&mut w, at),
            [UiEvent::Changed(1, Value::Index(got + 1))]
        );
        got += 1;
    }
    // The last is whole at the right edge, and the one before it is clickable.
    let off = tab_offset(&ws, got as usize, 300);
    assert_eq!(off, ws.iter().sum::<i32>() - 300);
    let x = label_x(&mut w, "About").unwrap();
    assert!(x + ws[5] - 24 <= 300);
}

#[test]
fn clicks_past_the_bar_or_on_a_scrolled_away_tab_do_nothing() {
    let mut w = window(5, 300);
    // "General" is scrolled off the left; the point where it was is another tab.
    let first = click(&mut w, Point::new(4, 10));
    assert_ne!(first, [UiEvent::Changed(1, Value::Index(0))]);
    assert!(click(&mut w, Point::new(305, 10)).is_empty());
}

#[test]
fn the_arrow_keys_walk_a_bar_wider_than_the_window() {
    let mut w = window(0, 300);
    w.focus(1).unwrap();
    let right = Input::Key {
        key: Key::Right,
        down: true,
        mods: Mods::default(),
        text: String::new(),
    };
    for want in 1..NAMES.len() as u32 {
        assert_eq!(
            w.input(right.clone(), &M),
            [UiEvent::Changed(1, Value::Index(want))]
        );
        let x = label_x(&mut w, NAMES[want as usize]).unwrap();
        assert!((0..300).contains(&x), "tab {want} at {x}");
    }
}

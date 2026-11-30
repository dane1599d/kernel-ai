//! Bug hunt 8: the wheel's reach, text damage at a bigger text size, and the
//! caret when a full field refuses a key.

mod common;

use uikit::Window;
use uikit::geom::{Point, Rect};
use uikit::input::{Input, Key, Mods};
use uikit::layout::{FixedAdvance, Measure};
use uikit::list::Op;
use uikit::style::{Token, Tone, TypeStyle};
use uikit::widget::{Axis, Insets, Layout, ROOT, TextField, UiEvent, Value, Widget};

#[test]
fn the_wheel_over_a_wide_column_scroll_reaches_its_last_row() {
    let mut w = Window::new("s", 300, 100);
    w.put(1, ROOT, Layout::FILL, Widget::Scroll { axis: Axis::Column })
        .unwrap();
    w.put(2, 1, Layout::FILL, Widget::Stack { axis: Axis::Column })
        .unwrap();
    for i in 0..20 {
        w.put(
            10 + i,
            2,
            Layout::FIT,
            Widget::Button {
                text: "b".into(),
                action: None,
            },
        )
        .unwrap();
    }
    w.commit(&FixedAdvance);
    w.input(
        Input::Wheel {
            at: Point::new(10, 10),
            dy: 100,
        },
        &FixedAdvance,
    );
    let f = w.commit(&FixedAdvance);
    let b = f.a11y.iter().find(|n| n.id == 29).unwrap().bounds;
    assert!(!b.is_empty() && b.bottom() <= 100, "{b:?}");
}

/// Every glyph twice as big: a theme at 200%.
struct Twice;

impl Measure for Twice {
    fn measure(&self, s: TypeStyle, t: &str) -> (f32, f32) {
        let (w, h) = FixedAdvance.measure(s, t);
        (2.0 * w, 2.0 * h)
    }
}

#[test]
fn a_changed_label_damages_the_text_as_the_theme_measures_it() {
    let lab = |t: &str| Widget::Label {
        text: t.into(),
        style: TypeStyle::Body,
        tone: Tone::Normal,
    };
    let mut w = Window::new("t", 300, 200);
    w.put(1, ROOT, Layout::FIT, lab("Saving")).unwrap();
    w.commit(&Twice);
    w.put(1, ROOT, Layout::FIT, lab("Saved")).unwrap();
    let f = w.commit(&Twice);
    let all = f.damage.iter().fold(Rect::default(), |a, d| a.union(d));
    // "Saving" measures 96 px wide at 200%, and its line 40 px tall; the type
    // table has 84 and 20.
    assert!(all.right() >= 96 && all.bottom() >= 40, "{all:?}");
}

#[test]
fn a_key_a_full_field_refuses_leaves_the_caret_where_it_was() {
    let mut w = Window::new("t", 300, 100);
    let field = TextField {
        label: String::new(),
        value: "abc".into(),
        placeholder: String::new(),
        max_len: 3,
    };
    w.put(1, ROOT, Layout::FIT, Widget::TextLine(field))
        .unwrap();
    w.focus(1).unwrap();
    let key = |k, t: &str| Input::Key {
        key: k,
        down: true,
        mods: Mods::default(),
        text: t.into(),
    };
    w.input(key(Key::Home, ""), &FixedAdvance);
    w.input(key(Key::Other(0x1b), "x"), &FixedAdvance);
    assert_eq!(
        w.input(key(Key::Delete, ""), &FixedAdvance),
        vec![UiEvent::Changed(1, Value::Text("bc".into()))]
    );
}

fn fills(f: &uikit::Frame, node: u32) -> Vec<(Rect, Token)> {
    f.list
        .groups
        .iter()
        .filter(|g| g.node == node)
        .flat_map(|g| &g.ops)
        .filter_map(|op| match op {
            Op::Fill { rect, token, .. } => Some((*rect, *token)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_caret_typed_past_the_width_of_a_text_line_stays_in_its_box() {
    let mut w = Window::new("t", 200, 60);
    let field = TextField {
        label: String::new(),
        value: "a".repeat(50),
        placeholder: String::new(),
        max_len: 2000,
    };
    w.put(1, ROOT, Layout::FILL, Widget::TextLine(field))
        .unwrap();
    w.focus(1).unwrap();
    let f = w.commit(&FixedAdvance);
    let caret = fills(&f, 1)
        .into_iter()
        .find(|(r, t)| r.w == 1 && *t == Token::Text)
        .unwrap()
        .0;
    assert!(caret.x < 199, "{caret:?}");
    // Home brings the start of the text back, and a click places the caret
    // from where the text is drawn.
    let key = |k| Input::Key {
        key: k,
        down: true,
        mods: Mods::default(),
        text: String::new(),
    };
    w.input(key(Key::Home), &FixedAdvance);
    let f = w.commit(&FixedAdvance);
    let caret = fills(&f, 1)
        .into_iter()
        .find(|(r, t)| r.w == 1 && *t == Token::Text)
        .unwrap()
        .0;
    assert!(caret.x < 30, "{caret:?}");
}

#[test]
fn the_thumb_of_a_padded_scroll_view_is_at_the_end_when_the_offset_is() {
    let mut w = Window::new("s", 300, 100);
    let padded = Layout {
        padding: Insets::all(30),
        ..Layout::FILL
    };
    w.put(1, ROOT, padded, Widget::Scroll { axis: Axis::Column })
        .unwrap();
    w.put(2, 1, Layout::FILL, Widget::Stack { axis: Axis::Column })
        .unwrap();
    for i in 0..20 {
        w.put(
            10 + i,
            2,
            Layout::FIT,
            Widget::Button {
                text: "b".into(),
                action: None,
            },
        )
        .unwrap();
    }
    let thumb_and_row = |w: &mut Window| {
        let f = w.commit(&FixedAdvance);
        let thumb = fills(&f, 1)
            .into_iter()
            .find(|(r, t)| r.w <= 8 && *t == Token::LineStrong)
            .unwrap()
            .0;
        let row = f.a11y.iter().find(|n| n.id == 29).unwrap().bounds;
        (thumb, row)
    };
    let mut ys = Vec::new();
    for _ in 0..20 {
        w.input(
            Input::Wheel {
                at: Point::new(50, 50),
                dy: 1,
            },
            &FixedAdvance,
        );
        ys.push(thumb_and_row(&mut w).0.y);
    }
    // The content takes 13 wheel steps of 40 px to reach its end (its padding
    // is 30), and the thumb moves on each one, the last included.
    assert!(ys[11] < ys[12], "{ys:?}");
    assert_eq!(ys[12], 100 - 17, "{ys:?}");
}

#[test]
fn a_field_the_app_resets_after_it_lost_focus_reads_from_its_start() {
    let mut w = Window::new("t", 200, 100);
    let field = |v: &str| {
        Widget::TextLine(TextField {
            label: String::new(),
            value: v.into(),
            placeholder: String::new(),
            max_len: 2000,
        })
    };
    w.put(1, ROOT, Layout::FIT, field(&"a".repeat(50))).unwrap();
    w.put(
        2,
        ROOT,
        Layout::FIT,
        Widget::Button {
            text: "ok".into(),
            action: None,
        },
    )
    .unwrap();
    w.focus(1).unwrap();
    w.commit(&FixedAdvance);
    w.focus(2).unwrap();
    w.put(1, ROOT, Layout::FIT, field("hi")).unwrap();
    let f = w.commit(&FixedAdvance);
    let x = f
        .list
        .groups
        .iter()
        .filter(|g| g.node == 1)
        .flat_map(|g| &g.ops)
        .find_map(|op| match op {
            Op::Text { x, text, .. } if text == "hi" => Some(*x),
            _ => None,
        })
        .unwrap();
    assert!((0..200).contains(&x), "{x}");
}

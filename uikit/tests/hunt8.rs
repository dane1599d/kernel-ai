//! Bug hunt 8: the wheel's reach, text damage at a bigger text size, and the
//! caret when a full field refuses a key.

mod common;

use uikit::Window;
use uikit::geom::{Point, Rect};
use uikit::input::{Input, Key, Mods};
use uikit::layout::{FixedAdvance, Measure};
use uikit::style::{Tone, TypeStyle};
use uikit::widget::{Axis, Layout, ROOT, TextField, UiEvent, Value, Widget};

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

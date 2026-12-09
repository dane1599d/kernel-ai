//! Next and previous through a sorted list, and the order of file names.

use core::cmp::Ordering;
use kaiphotoview::folder::{Step, cmp_names, position, step};

fn go(list: &[&str], cur: &str, s: Step, wrap: bool) -> Option<usize> {
    step(list, &cur, s, wrap, |a, b| cmp_names(a, b))
}

const L: [&str; 4] = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"];

#[test]
fn next_and_previous() {
    assert_eq!(go(&L, "b.jpg", Step::Next, false), Some(2));
    assert_eq!(go(&L, "b.jpg", Step::Previous, false), Some(0));
    assert_eq!(go(&L, "d.jpg", Step::Next, false), None);
    assert_eq!(go(&L, "a.jpg", Step::Previous, false), None);
    assert_eq!(go(&L, "d.jpg", Step::Next, true), Some(0));
    assert_eq!(go(&L, "a.jpg", Step::Previous, true), Some(3));
    assert_eq!(position(&L, &"c.jpg", |a, b| cmp_names(a, b)), Some((3, 4)));
    assert_eq!(position(&L, &"x.jpg", |a, b| cmp_names(a, b)), None);
}

#[test]
fn an_empty_list_has_nowhere_to_go() {
    let e: [&str; 0] = [];
    for s in [Step::Next, Step::Previous] {
        for wrap in [false, true] {
            assert_eq!(go(&e, "a.jpg", s, wrap), None);
        }
    }
    assert_eq!(position(&e, &"a", |a, b| cmp_names(a, b)), None);
}

#[test]
fn the_file_on_screen_was_removed_from_the_list() {
    // "bb.jpg" is gone: next is the one after it in order, previous the one
    // before it.
    assert_eq!(go(&L, "bb.jpg", Step::Next, false), Some(2));
    assert_eq!(go(&L, "bb.jpg", Step::Previous, false), Some(1));
    // Before them all, and after them all.
    assert_eq!(go(&L, "0.jpg", Step::Next, false), Some(0));
    assert_eq!(go(&L, "0.jpg", Step::Previous, false), None);
    assert_eq!(go(&L, "0.jpg", Step::Previous, true), Some(3));
    assert_eq!(go(&L, "z.jpg", Step::Previous, false), Some(3));
    assert_eq!(go(&L, "z.jpg", Step::Next, false), None);
    assert_eq!(go(&L, "z.jpg", Step::Next, true), Some(0));
}

#[test]
fn a_list_of_one() {
    let one = ["a.jpg"];
    for s in [Step::Next, Step::Previous] {
        for wrap in [false, true] {
            assert_eq!(
                go(&one, "a.jpg", s, wrap),
                None,
                "going round to itself is nowhere"
            );
        }
    }
    // Its file removed and another shown: the one left is a place to go.
    assert_eq!(go(&one, "b.jpg", Step::Previous, false), Some(0));
    assert_eq!(go(&one, "0.jpg", Step::Next, false), Some(0));
}

#[test]
fn equal_names_are_stepped_over_and_an_unsorted_list_is_no_panic() {
    let dup = ["a", "b", "b", "c"];
    assert_eq!(go(&dup, "b", Step::Next, false), Some(3));
    assert_eq!(go(&dup, "b", Step::Previous, false), Some(0));
    let mess = ["z", "a", "q", "b", "a"];
    for cur in ["a", "q", "zz", ""] {
        for s in [Step::Next, Step::Previous] {
            for wrap in [false, true] {
                if let Some(i) = go(&mess, cur, s, wrap) {
                    assert!(i < mess.len());
                }
            }
        }
    }
}

#[test]
fn names_sort_as_a_person_expects() {
    use Ordering::*;
    assert_eq!(cmp_names("img2.jpg", "img10.jpg"), Less);
    assert_eq!(cmp_names("IMG_0002.jpg", "img_0010.jpg"), Less);
    assert_eq!(cmp_names("a.jpg", "B.jpg"), Less);
    assert_eq!(cmp_names("B.jpg", "a.jpg"), Greater);
    assert_eq!(cmp_names("img", "img1"), Less);
    assert_eq!(cmp_names("img1", "img"), Greater);
    assert_eq!(cmp_names("", "a"), Less);
    assert_eq!(cmp_names("", ""), Equal);
    assert_eq!(
        cmp_names("img01", "img1"),
        Less,
        "equal as numbers, the bytes break the tie"
    );
    assert_eq!(cmp_names("img1", "img01"), Greater);
    assert_eq!(cmp_names("A", "a"), Less);
    assert_eq!(cmp_names("10", "9"), Greater);
    assert_eq!(
        cmp_names("é", "z"),
        Greater,
        "non-ASCII after ASCII, by bytes"
    );
    // A run of a thousand digits is a number, not an overflow.
    let big = "9".repeat(1000);
    let bigger = "1".to_owned() + &"0".repeat(1000);
    assert_eq!(cmp_names(&big, &bigger), Less);
    assert_eq!(cmp_names(&bigger, &big), Greater);
    assert_eq!(cmp_names(&big, &big), Equal);
    // The order is total: sorting then stepping agrees with positions.
    let mut names = ["b10", "b9", "B1", "a", "a1", "a01", "", "10", "9"];
    names.sort_by(|a, b| cmp_names(a, b));
    assert_eq!(names, ["", "9", "10", "a", "a01", "a1", "B1", "b9", "b10"]);
    for (i, n) in names.iter().enumerate() {
        assert_eq!(
            position(&names, n, |a, b| cmp_names(a, b)),
            Some((i + 1, names.len()))
        );
    }
}

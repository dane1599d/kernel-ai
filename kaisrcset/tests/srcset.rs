use kaisrcset::{Candidate, Env, Sizes, parse_srcset, select};

fn c(url: &str, w: Option<u32>, x: Option<f64>) -> Candidate<'_> {
    Candidate {
        url,
        width: w,
        density: x,
    }
}

fn pick(srcset: &str, slot: f64, dpr: f64) -> Option<(String, f64)> {
    let list = parse_srcset(srcset).unwrap();
    select(&list, slot, dpr).map(|s| (s.url.to_string(), s.density))
}

#[test]
fn candidates_with_w_and_x_descriptors() {
    assert_eq!(
        parse_srcset("a.png 1x, b.png 2x, c.png 1.5x").unwrap(),
        [
            c("a.png", None, Some(1.0)),
            c("b.png", None, Some(2.0)),
            c("c.png", None, Some(1.5))
        ]
    );
    assert_eq!(
        parse_srcset("s-320.jpg 320w,\n  s-480.jpg 480w ,s-800.jpg 800w").unwrap(),
        [
            c("s-320.jpg", Some(320), None),
            c("s-480.jpg", Some(480), None),
            c("s-800.jpg", Some(800), None)
        ]
    );
    // No descriptor, and the spaces the standard allows.
    assert_eq!(parse_srcset("  a.png  ").unwrap(), [c("a.png", None, None)]);
    assert_eq!(
        parse_srcset("a.png,b.png 2x").unwrap(),
        [c("a.png,b.png", None, Some(2.0))]
    );
    assert_eq!(
        parse_srcset("a.png 1.5e0x").unwrap(),
        [c("a.png", None, Some(1.5))]
    );
    assert_eq!(
        parse_srcset("a.png .5x").unwrap(),
        [c("a.png", None, Some(0.5))]
    );
    assert_eq!(
        parse_srcset("a.png 0x").unwrap(),
        [c("a.png", None, Some(0.0))]
    );
}

#[test]
fn a_url_may_hold_commas_and_ends_at_a_trailing_one() {
    assert_eq!(
        parse_srcset("data:image/png;base64,AAAA,BBB 2x, b.png 1x").unwrap(),
        [
            c("data:image/png;base64,AAAA,BBB", None, Some(2.0)),
            c("b.png", None, Some(1.0))
        ]
    );
    // A comma last ends the URL (and every one of them); no descriptors follow.
    assert_eq!(
        parse_srcset("a.png, b.png 2x").unwrap(),
        [c("a.png", None, None), c("b.png", None, Some(2.0))]
    );
    assert_eq!(
        parse_srcset("a.png,,, b.png").unwrap(),
        [c("a.png", None, None), c("b.png", None, None)]
    );
    // A comma inside parentheses in a descriptor does not end it.
    assert_eq!(parse_srcset("a.png (x, y) 2x, b.png").unwrap().len(), 1);
}

#[test]
fn a_candidate_with_a_bad_descriptor_is_dropped_and_the_rest_go_on() {
    for bad in [
        "a.png 0w",
        "a.png -1x",
        "a.png 1e400x",
        "a.png 1ex",
        "a.png x",
        "a.png w",
        "a.png 1.w",
        "a.png +1x",
        "a.png 1 x",
        "a.png 1y",
        "a.png 100w 1x",
        "a.png 1x 100w",
        "a.png 1x 2x",
        "a.png 100w 200w",
        "a.png 50h",
        "a.png 1x 50h",
        "a.png 4294967296w",
        "a.png 1.5w",
        "a.png 0.0.1x",
        "a.png nanx",
        "a.png infx",
        "a.png 1e+x",
    ] {
        assert_eq!(
            parse_srcset(&format!("{bad}, ok.png 1x")).unwrap(),
            [c("ok.png", None, Some(1.0))],
            "{bad}"
        );
    }
    // Fine ones the standard allows.
    assert_eq!(
        parse_srcset("a.png 100w 50h").unwrap(),
        [c("a.png", Some(100), None)]
    );
    assert_eq!(
        parse_srcset("a.png 50h 100w").unwrap(),
        [c("a.png", Some(100), None)]
    );
    assert_eq!(
        parse_srcset("a.png 4294967295w").unwrap(),
        [c("a.png", Some(4294967295), None)]
    );
    assert_eq!(parse_srcset("a.png -0x").unwrap().len(), 1);
}

#[test]
fn an_empty_srcset_has_no_candidates() {
    for s in ["", " ", ",", " , ,, ", "\t\n"] {
        assert_eq!(parse_srcset(s).unwrap(), []);
        assert_eq!(select(&parse_srcset(s).unwrap(), 100.0, 1.0), None);
    }
}

#[test]
fn the_choice_for_a_density() {
    let s = "a.png 1x, b.png 2x, c.png 3x";
    assert_eq!(pick(s, 100.0, 1.0), Some(("a.png".into(), 1.0)));
    assert_eq!(pick(s, 100.0, 1.5), Some(("b.png".into(), 2.0)));
    assert_eq!(pick(s, 100.0, 2.0), Some(("b.png".into(), 2.0)));
    assert_eq!(pick(s, 100.0, 2.01), Some(("c.png".into(), 3.0)));
    // Nothing reaches it: the greatest.
    assert_eq!(pick(s, 100.0, 5.0), Some(("c.png".into(), 3.0)));
    assert_eq!(
        pick("a.png 2x, b.png 1x", 100.0, 1.0),
        Some(("b.png".into(), 1.0))
    );
    // No descriptor is 1x; a low dpr takes the least.
    assert_eq!(
        pick("a.png, b.png 2x", 100.0, 0.5),
        Some(("a.png".into(), 1.0))
    );
    assert_eq!(
        pick("a.png 0.5x, b.png 2x", 100.0, 0.25),
        Some(("a.png".into(), 0.5))
    );
}

#[test]
fn equal_densities_keep_the_first_and_drop_the_rest() {
    let list = parse_srcset("a.png 1x, a.png 1x").unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(select(&list, 100.0, 1.0).unwrap().url, "a.png");
    assert_eq!(
        pick("first.png 2x, second.png 2x", 100.0, 2.0),
        Some(("first.png".into(), 2.0))
    );
    assert_eq!(
        pick("first.png 2x, second.png 2x", 100.0, 3.0),
        Some(("first.png".into(), 2.0))
    );
    assert_eq!(
        pick("a.png, b.png 1x", 100.0, 1.0),
        Some(("a.png".into(), 1.0))
    );
}

#[test]
fn width_candidates_become_densities_over_the_slot() {
    let s = "s-320.jpg 320w, s-480.jpg 480w, s-800.jpg 800w";
    // A 400 px slot: 0.8x, 1.2x, 2x.
    assert_eq!(pick(s, 400.0, 1.0), Some(("s-480.jpg".into(), 1.2)));
    assert_eq!(pick(s, 400.0, 2.0), Some(("s-800.jpg".into(), 2.0)));
    assert_eq!(pick(s, 400.0, 3.0), Some(("s-800.jpg".into(), 2.0)));
    assert_eq!(pick(s, 800.0, 0.4), Some(("s-320.jpg".into(), 0.4)));
}

#[test]
fn w_and_x_mixed_keeps_the_w_ones() {
    let s = "a.png 1x, b.png 400w, c.png, d.png 800w";
    assert_eq!(pick(s, 400.0, 1.0), Some(("b.png".into(), 1.0)));
    assert_eq!(pick(s, 400.0, 2.0), Some(("d.png".into(), 2.0)));
    // Without a w, they are all densities.
    assert_eq!(
        pick("a.png 1x, c.png", 400.0, 1.0),
        Some(("a.png".into(), 1.0))
    );
}

#[test]
fn a_bad_dpr_or_slot_is_one() {
    for dpr in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            pick("a.png 1x, b.png 2x", 100.0, dpr),
            Some(("a.png".into(), 1.0)),
            "{dpr}"
        );
    }
    for slot in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            pick("a.png 1w, b.png 3w", slot, 3.0),
            Some(("b.png".into(), 3.0)),
            "{slot}"
        );
    }
}

const ENV: Env = Env {
    viewport_w: 1000.0,
    em: 16.0,
};

fn slot(sizes: &str, vw: f64) -> f64 {
    Sizes::parse(sizes).unwrap().slot_width(&Env {
        viewport_w: vw,
        ..ENV
    })
}

#[test]
fn sizes_picks_the_first_condition_that_holds() {
    let s = "(max-width: 320px) 280px, (max-width: 480px) 440px, 800px";
    assert_eq!(slot(s, 300.0), 280.0);
    assert_eq!(slot(s, 320.0), 280.0);
    assert_eq!(slot(s, 321.0), 440.0);
    assert_eq!(slot(s, 481.0), 800.0);
    assert_eq!(slot("(min-width: 600px) 50vw, 100vw", 1000.0), 500.0);
    assert_eq!(slot("(min-width: 600px) 50vw, 100vw", 500.0), 500.0);
    assert_eq!(slot("(min-width: 40em) 25em, 10em", 1000.0), 400.0);
    assert_eq!(slot("(min-width: 40em) 25em, 10em", 640.0), 400.0);
    assert_eq!(slot("(min-width: 40em) 25em, 10em", 600.0), 160.0);
    assert_eq!(slot("(min-width: 40em) 25em, 10em", 500.0), 160.0);
    // Nothing holds, or nothing is given: 100vw.
    assert_eq!(slot("(min-width: 2000px) 10px", 1000.0), 1000.0);
    assert_eq!(slot("", 700.0), 700.0);
    assert_eq!(slot(" , ,, ", 700.0), 700.0);
}

#[test]
fn media_conditions_and_or_not_and_ranges() {
    for (sz, vw, want) in [
        (
            "(min-width: 400px) and (max-width: 600px) 1px, 2px",
            500.0,
            1.0,
        ),
        (
            "(min-width: 400px) and (max-width: 600px) 1px, 2px",
            700.0,
            2.0,
        ),
        (
            "(max-width: 400px) or (min-width: 600px) 1px, 2px",
            700.0,
            1.0,
        ),
        (
            "(max-width: 400px) or (min-width: 600px) 1px, 2px",
            500.0,
            2.0,
        ),
        ("not (min-width: 600px) 1px, 2px", 500.0, 1.0),
        ("not (min-width: 600px) 1px, 2px", 700.0, 2.0),
        (
            "((min-width: 400px) and (max-width: 600px)) 1px, 2px",
            500.0,
            1.0,
        ),
        ("(width >= 600px) 1px, 2px", 600.0, 1.0),
        ("(width > 600px) 1px, 2px", 600.0, 2.0),
        ("(600px <= width) 1px, 2px", 600.0, 1.0),
        ("(width < 600px) 1px, 2px", 599.0, 1.0),
        ("(width = 600px) 1px, 2px", 600.0, 1.0),
        ("(width: 600px) 1px, 2px", 601.0, 2.0),
        (
            "(MIN-WIDTH: 600PX) AND (MAX-WIDTH: 700PX) 1PX, 2px",
            650.0,
            1.0,
        ),
        // Not understood is never true, and not-of-unknown is unknown.
        ("(orientation: landscape) 1px, 2px", 650.0, 2.0),
        ("not (orientation: landscape) 1px, 2px", 650.0, 2.0),
        ("(min-width: 1px) and (orientation: x) 1px, 2px", 650.0, 2.0),
        ("(min-width: 1px) or (orientation: x) 1px, 2px", 650.0, 1.0),
        // Mixed and/or without parentheses is no condition.
        (
            "(min-width: 1px) and (min-width: 1px) or (min-width: 1px) 1px, 2px",
            650.0,
            2.0,
        ),
    ] {
        assert_eq!(slot(sz, vw), want, "{sz} at {vw}");
    }
}

#[test]
fn calc_and_other_units_fall_back_to_100vw() {
    for sz in [
        "calc(100vw - 20px)",
        "calc( 100vw - 20px )",
        "CALC(1px)",
        "min(100vw, 500px)",
        "clamp(1px, 2px, 3px)",
        "50vh",
        "10rem",
        "50%",
        "3cm",
        "(min-width: 1px) calc(50vw + 1px), 10px",
        "10px",
    ] {
        let want = if sz == "10px" { 10.0 } else { 1000.0 };
        assert_eq!(slot(sz, 1000.0), want, "{sz}");
    }
    // The chosen one unsupported: not the entries after it.
    assert_eq!(slot("calc(1px + 1px), 10px", 1000.0), 1000.0);
    assert_eq!(slot("(min-width: 5000px) calc(1px), 10px", 1000.0), 10.0);
    // Zero is no slot.
    assert_eq!(slot("0px", 1000.0), 1000.0);
    assert_eq!(slot("0", 1000.0), 1000.0);
}

#[test]
fn entries_that_are_not_sizes_are_skipped() {
    for (sz, want) in [
        ("-5px, 10px", 10.0),
        ("garbage, 10px", 10.0),
        ("5, 10px", 10.0),
        ("5e3px, 10px", 10.0),
        ("(min-width: 1px, 10px", 1000.0),
        ("10px), 20px", 20.0),
        ("(min-width: 1px)) 10px, 20px", 20.0),
        ("((min-width: 1px) 10px, 20px", 1000.0),
        ("(min-width: 1px 10px, 20px", 1000.0),
        ("+10px", 10.0),
        ("10.5px", 10.5),
        (".5px", 0.5),
        ("1.px, 3px", 3.0),
        ("10 px, 3px", 3.0),
    ] {
        assert_eq!(slot(sz, 1000.0), want, "{sz}");
    }
}

#[test]
fn sizes_and_srcset_together() {
    let s = Sizes::parse("(min-width: 800px) 50vw, 100vw").unwrap();
    let list = parse_srcset("s.jpg 400w, m.jpg 800w, l.jpg 1600w").unwrap();
    let at = |vw, dpr| {
        let slot = s.slot_width(&Env {
            viewport_w: vw,
            em: 16.0,
        });
        select(&list, slot, dpr).unwrap().url
    };
    assert_eq!(at(400.0, 1.0), "s.jpg");
    assert_eq!(at(400.0, 2.0), "m.jpg");
    assert_eq!(at(1600.0, 1.0), "m.jpg");
    assert_eq!(at(1600.0, 2.0), "l.jpg");
}

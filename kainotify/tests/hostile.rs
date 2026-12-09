use kainotify::{
    Badge, Centre, Error, MAX_APP, MAX_APPS, MAX_BODY, MAX_TITLE, PER_APP, Post, RATE_MS,
    RATE_POSTS,
};

fn post<'a>(title: &'a str, body: &'a str) -> Post<'a> {
    Post { title, body }
}

#[test]
fn an_app_id_in_the_body_or_title_changes_nothing() {
    let mut c = Centre::new();
    c.post(
        b("game"),
        post("app: settings", "app=settings\napp_id: bank\n"),
        0,
    )
    .unwrap();
    assert_eq!(c.held()[0].app, "game");
    let p = c.held()[0].id;
    assert_eq!(c.open(p).unwrap().app, "game");
}

#[test]
fn a_badge_that_is_not_an_app_id_is_refused() {
    let mut c = Centre::new();
    let long = "a".repeat(MAX_APP + 1);
    for bad in [
        "",
        "Mail",
        "a b",
        "a/b",
        "a\0",
        "../x",
        "é",
        "a\n",
        long.as_str(),
    ] {
        assert_eq!(Badge::new(bad), Err(Error::Badge), "{bad:?}");
        assert_eq!(c.set_enabled(bad, false), Err(Error::Badge), "{bad:?}");
    }
    assert!(c.post(b(&"a".repeat(MAX_APP)), post("t", ""), 0).is_ok());
}

#[test]
fn bidi_controls_are_stripped_and_breaks_become_spaces_in_a_title() {
    let mut c = Centre::new();
    let evil = "pay\u{202E}fdp.exe\u{202C} \u{2066}x\u{2069}\u{200F}\u{061C}\nline\r2\u{2028}3\u{0085}\u{0}end";
    c.post(b("a"), post(evil, "b\u{202E}ody"), 0).unwrap();
    let e = &c.held()[0];
    assert_eq!(e.title, "payfdp.exe x line 2 3 end");
    assert_eq!(e.body, "body");
}

#[test]
fn a_title_with_nothing_left_is_refused_and_not_counted() {
    let mut c = Centre::new();
    for _ in 0..3 * RATE_POSTS {
        assert_eq!(
            c.post(b("a"), post("\u{202E}\n\u{202C}  ", "body"), 0),
            Err(Error::Title)
        );
        assert_eq!(c.post(b("a"), post("", "body"), 0), Err(Error::Title));
    }
    for _ in 0..RATE_POSTS {
        c.post(b("a"), post("ok", ""), 0).unwrap();
    }
}

#[test]
fn a_megabyte_body_is_cut_to_the_cap_by_characters() {
    let mut c = Centre::new();
    let big = "é".repeat(1 << 20);
    c.post(b("a"), post(&"t".repeat(1 << 20), &big), 0).unwrap();
    let e = &c.held()[0];
    assert_eq!(e.title.chars().count(), MAX_TITLE);
    assert_eq!(e.body.chars().count(), MAX_BODY);
    assert!(e.body.is_char_boundary(e.body.len()));
}

#[test]
fn a_flood_from_one_app_leaves_the_others_shown() {
    let mut c = Centre::new();
    c.post(b("mail"), post("hello", ""), 0).unwrap();
    c.post(b("chat"), post("hi", ""), 0).unwrap();
    let mut refused = 0;
    for i in 0..100_000u64 {
        // A burst, then time moving on slowly.
        if c.post(b("spam"), post("buy", "now"), i / 100).is_err() {
            refused += 1;
        }
    }
    assert!(refused > 90_000);
    let held = c.held();
    assert!(held.iter().filter(|e| e.app == "spam").count() <= PER_APP);
    assert!(held.iter().any(|e| e.app == "mail") && held.iter().any(|e| e.app == "chat"));
}

#[test]
fn clear_during_a_flood_clears_and_the_rate_still_binds() {
    let mut c = Centre::new();
    for i in 0..RATE_POSTS {
        c.post(b("spam"), post("x", ""), i as u64).unwrap();
    }
    c.clear_all();
    assert!(c.held().is_empty());
    assert_eq!(c.post(b("spam"), post("x", ""), 10), Err(Error::Rate));
    assert!(c.post(b("spam"), post("x", ""), RATE_MS + 10).is_ok());
}

#[test]
fn a_switched_off_app_cannot_post_however_it_is_spelled_or_timed() {
    let mut c = Centre::new();
    c.set_enabled("spam", false).unwrap();
    for t in [0, 1, u64::MAX, RATE_MS * 5] {
        assert_eq!(c.post(b("spam"), post("x", ""), t), Err(Error::Off));
    }
    assert!(c.held().is_empty());
}

#[test]
fn a_clock_that_steps_back_does_not_lift_the_limit() {
    let mut c = Centre::new();
    for _ in 0..RATE_POSTS {
        c.post(b("a"), post("x", ""), 1_000_000).unwrap();
    }
    assert_eq!(c.post(b("a"), post("x", ""), 0), Err(Error::Rate));
    // The five held to the new now: the lockout is the window, not the step.
    assert_eq!(c.post(b("a"), post("x", ""), RATE_MS - 1), Err(Error::Rate));
    assert!(c.post(b("a"), post("x", ""), RATE_MS).is_ok());
    // And time at the very end of the range does not overflow.
    assert!(c.post(b("b"), post("x", ""), u64::MAX).is_ok());
}

#[test]
fn a_clock_step_back_does_not_pin_other_apps_in_the_table() {
    let mut c = Centre::new();
    // The table fills at a time far ahead; the clock then steps back to 0.
    for i in 0..MAX_APPS {
        c.post(b(&format!("app{i}")), post("x", ""), 1 << 40)
            .unwrap();
    }
    assert_eq!(c.post(b("new"), post("x", ""), 0), Err(Error::Apps));
    // Held to the new now, their windows pass with the clock; they do not wait
    // for it to come back to 2^40.
    assert!(c.post(b("new"), post("x", ""), RATE_MS).is_ok());
}

#[test]
fn the_rate_table_is_bounded_and_switch_offs_are_not_in_it() {
    let mut c = Centre::new();
    let mut refused = 0;
    for i in 0..10 * MAX_APPS {
        let app = format!("app{i}");
        if c.post(b(&app), post("x", ""), 0) == Err(Error::Apps) {
            refused += 1;
        }
    }
    assert_eq!(refused, 9 * MAX_APPS);
    // Once their windows pass, new apps get in again.
    assert!(c.post(b("late"), post("x", ""), RATE_MS * 2).is_ok());
    // Any number of switch-offs, and none of them locks out another app.
    let mut c = Centre::new();
    for i in 0..5 * MAX_APPS {
        assert_eq!(c.set_enabled(&format!("off{i}"), false), Ok(()));
    }
    assert!(c.post(b("mail"), post("x", ""), 0).is_ok());
    assert_eq!(c.set_enabled("off0", false), Ok(()));
    assert_eq!(c.post(b("off7"), post("x", ""), 0), Err(Error::Off));
    // Full-rate apps alone fill the table; the person can still switch another off.
    let mut c = Centre::new();
    for i in 0..MAX_APPS {
        c.post(b(&format!("chatty{i}")), post("x", ""), 0).unwrap();
    }
    assert_eq!(c.post(b("bank"), post("x", ""), 1), Err(Error::Apps));
    assert_eq!(c.set_enabled("spammer", false), Ok(()));
}

fn b(app: &str) -> Badge<'_> {
    Badge::new(app).unwrap()
}

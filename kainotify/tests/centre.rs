use kainotify::{Centre, Error, Open, PER_APP, Post, RATE_MS, RATE_POSTS, TOTAL};

fn post<'a>(title: &'a str, body: &'a str) -> Post<'a> {
    Post { title, body }
}

#[test]
fn a_post_is_filed_under_the_badge_and_can_only_open_its_app() {
    let mut c = Centre::new();
    let p = c
        .post("mail", post("New mail", "from Sam\r\nhello"), 5)
        .unwrap();
    assert!(p.shown && p.dropped == 0);
    let e = &c.shown()[0];
    assert_eq!(
        (e.app.as_str(), e.title.as_str(), e.body.as_str()),
        ("mail", "New mail", "from Sam\nhello")
    );
    assert_eq!(e.at_ms, 5);
    assert_eq!(c.open(p.id), Ok(Open { app: "mail".into() }));
    assert!(c.held().is_empty());
    assert_eq!(c.open(p.id), Err(Error::NoEntry));
}

#[test]
fn do_not_disturb_keeps_posts_and_shows_none() {
    let mut c = Centre::new();
    c.set_dnd(true);
    let p = c.post("mail", post("a", ""), 0).unwrap();
    assert!(!p.shown);
    assert!(c.shown().is_empty());
    assert_eq!(c.held().len(), 1);
    c.set_dnd(false);
    assert_eq!(c.shown().len(), 1);
}

#[test]
fn a_switch_drops_what_the_app_has_and_refuses_its_posts_until_on() {
    let mut c = Centre::new();
    c.post("mail", post("a", ""), 0).unwrap();
    c.post("chat", post("b", ""), 0).unwrap();
    c.set_enabled("mail", false).unwrap();
    assert!(!c.enabled("mail") && c.enabled("chat"));
    assert_eq!(c.held().len(), 1);
    assert_eq!(c.post("mail", post("c", ""), 1), Err(Error::Off));
    c.set_enabled("mail", true).unwrap();
    assert!(c.post("mail", post("c", ""), 2).is_ok());
}

#[test]
fn each_app_keeps_its_newest_and_the_oldest_go_first() {
    let mut c = Centre::new();
    let mut t = 0;
    for i in 0..PER_APP + 3 {
        // Spaced past the rate window.
        t += RATE_MS;
        let title = format!("n{i}");
        c.post("mail", post(&title, ""), t).unwrap();
    }
    let titles: Vec<&str> = c.held().iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles.len(), PER_APP);
    assert_eq!(titles[0], "n3");
    assert_eq!(titles[PER_APP - 1], format!("n{}", PER_APP + 2));
}

#[test]
fn the_total_cap_drops_the_oldest_overall() {
    let mut c = Centre::new();
    let mut t = 0;
    // 12 apps of 10 each is past the total.
    for round in 0..10 {
        for a in 0..12 {
            t += 1;
            let app = format!("app{a}");
            c.post(&app, post(&format!("{round}"), ""), t * RATE_MS)
                .unwrap();
        }
    }
    assert_eq!(c.held().len(), TOTAL);
    assert!(c.held().windows(2).all(|w| w[0].id < w[1].id));
    assert_eq!(c.held()[0].id, 120 - TOTAL as u64);
}

#[test]
fn dismiss_and_clear_all() {
    let mut c = Centre::new();
    let a = c.post("a", post("x", ""), 0).unwrap().id;
    c.post("b", post("y", ""), 0).unwrap();
    assert_eq!(c.dismiss(a), Ok(()));
    assert_eq!(c.dismiss(a), Err(Error::NoEntry));
    c.set_dnd(true);
    c.set_enabled("z", false).unwrap();
    c.clear_all();
    assert!(c.held().is_empty());
    // Switches and Do not disturb stand.
    assert!(c.dnd() && !c.enabled("z"));
}

#[test]
fn the_rate_is_per_app_and_the_window_slides() {
    let mut c = Centre::new();
    for i in 0..RATE_POSTS {
        c.post("spam", post("x", ""), i as u64).unwrap();
    }
    assert_eq!(c.post("spam", post("x", ""), 100), Err(Error::Rate));
    // Another app is not held back.
    assert!(c.post("mail", post("x", ""), 100).is_ok());
    // The oldest leaves the window and one more fits.
    assert!(c.post("spam", post("x", ""), RATE_MS).is_ok());
    assert_eq!(c.post("spam", post("x", ""), RATE_MS), Err(Error::Rate));
}

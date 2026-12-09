//! History: visits, the recency score, and deletion by range and by site.

use kaibookmarks::{History, HistoryLimits, Refused};

const DAY: u64 = 86_400;
const NOW: u64 = 1_700_000_000;

fn history() -> History {
    History::new(HistoryLimits::default())
}

#[test]
fn visits_are_counted_with_their_title() {
    let mut h = history();
    h.visit("https://a.example/", "A", NOW - 10).unwrap();
    h.visit("https://a.example/", "", NOW).unwrap();
    assert_eq!(
        h.get("https://a.example/").unwrap().title,
        "A",
        "an empty title keeps the old"
    );
    h.visit("HTTPS://a.example/", "A \u{202E}two\n", NOW + 1)
        .unwrap();
    let e = h.get("https://a.example/").unwrap();
    assert_eq!(e.count(), 3);
    assert_eq!(e.last(), NOW + 1);
    assert_eq!(e.title, "A two");
    assert_eq!(h.len(), 1);
    assert!(
        h.get(" https://a.example/\n").is_some(),
        "cleaned as visit cleans"
    );
}

#[test]
fn only_http_and_https_are_recorded() {
    let mut h = history();
    let cases = [
        ("javascript:alert(1)", Refused::Javascript),
        ("data:text/html,x", Refused::Data),
        ("file:///home/user", Refused::File),
        ("about:blank", Refused::Scheme),
        ("no scheme", Refused::Invalid),
        ("https://a\u{7}.example/", Refused::Invalid),
        ("https://a.example/\u{7F}x", Refused::Invalid),
    ];
    for (url, why) in cases {
        assert_eq!(h.visit(url, "t", NOW), Err(why), "{url}");
    }
    assert!(h.is_empty());
}

#[test]
fn the_score_favours_recent_and_frequent() {
    let mut h = history();
    for d in 0..5 {
        h.visit("https://often.example/", "", NOW - d * DAY)
            .unwrap();
    }
    h.visit("https://once-today.example/", "", NOW).unwrap();
    for d in 0..5 {
        h.visit("https://often-long-ago.example/", "", NOW - (200 + d) * DAY)
            .unwrap();
    }
    h.visit("https://once-old.example/", "", NOW - 100 * DAY)
        .unwrap();
    let order: Vec<&str> = h.top(NOW, 10).into_iter().map(|(u, _)| u).collect();
    assert_eq!(
        order,
        [
            "https://often.example/",
            "https://once-today.example/",
            "https://often-long-ago.example/",
            "https://once-old.example/",
        ]
    );
    // Buckets at 4, 14, 31 and 90 days.
    let e = h.get("https://once-today.example/").unwrap();
    let scores: Vec<u64> = [0, 4, 14, 31, 90]
        .iter()
        .map(|d| e.score(NOW + d * DAY))
        .collect();
    assert_eq!(scores, [100, 70, 50, 30, 10]);
    assert_eq!(h.top(NOW, 2).len(), 2);
}

#[test]
fn the_score_samples_the_most_recent_visits() {
    let mut h = history();
    h.visit("https://a.example/", "", NOW - 365 * DAY).unwrap();
    for i in 0..10 {
        h.visit("https://a.example/", "", NOW - i).unwrap();
    }
    // Eleven visits at the weight of the ten newest, not of the year-old one.
    assert_eq!(h.get("https://a.example/").unwrap().score(NOW), 11 * 100);
}

#[test]
fn ties_go_to_the_more_recent_then_the_url() {
    let mut h = history();
    h.visit("https://b.example/", "", NOW - 2).unwrap();
    h.visit("https://a.example/", "", NOW - 1).unwrap();
    h.visit("https://c.example/", "", NOW - 1).unwrap();
    let order: Vec<&str> = h.top(NOW, 3).into_iter().map(|(u, _)| u).collect();
    assert_eq!(
        order,
        [
            "https://a.example/",
            "https://c.example/",
            "https://b.example/"
        ]
    );
}

#[test]
fn a_clock_that_steps_back_keeps_visits_in_order() {
    let mut h = history();
    for t in [NOW, NOW - 100, NOW + 5, NOW - 100, 0] {
        h.visit("https://a.example/", "", t).unwrap();
    }
    let e = h.get("https://a.example/").unwrap();
    assert_eq!(
        e.visits().collect::<Vec<_>>(),
        [0, NOW - 100, NOW - 100, NOW, NOW + 5]
    );
    assert_eq!(e.last(), NOW + 5);
    // A visit after now weighs as now.
    assert_eq!(e.score(0), 5 * 100);
}

#[test]
fn old_visits_past_the_cap_are_counted_not_kept() {
    let mut h = History::new(HistoryLimits {
        max_visits: 3,
        ..HistoryLimits::default()
    });
    for t in 1..=10 {
        h.visit("https://a.example/", "", t).unwrap();
    }
    h.visit("https://a.example/", "", 0).unwrap();
    h.visit("https://a.example/", "", 5).unwrap();
    let e = h.get("https://a.example/").unwrap();
    assert_eq!(e.count(), 12);
    assert_eq!(e.visits().collect::<Vec<_>>(), [8, 9, 10]);
    // A late visit newer than the oldest kept one pushes that one out.
    h.visit("https://a.example/", "", 9).unwrap();
    let e = h.get("https://a.example/").unwrap();
    assert_eq!(
        (e.count(), e.visits().collect::<Vec<_>>()),
        (13, vec![9, 9, 10])
    );
}

#[test]
fn delete_by_range() {
    let mut h = history();
    h.visit("https://a.example/", "", 100).unwrap();
    h.visit("https://a.example/", "", 200).unwrap();
    h.visit("https://b.example/", "", 150).unwrap();
    h.visit("https://c.example/", "", 300).unwrap();
    assert_eq!(
        h.delete_range(140, 201),
        1,
        "b goes; a keeps its visit at 100"
    );
    assert_eq!(
        h.get("https://a.example/")
            .unwrap()
            .visits()
            .collect::<Vec<_>>(),
        [100]
    );
    assert!(h.get("https://b.example/").is_none());
    assert_eq!(h.delete_range(5, 5), 0);
    assert_eq!(h.delete_range(300, 299), 0);
    assert_eq!(h.delete_range(0, u64::MAX), 2);
    assert!(h.is_empty());
}

#[test]
fn delete_by_range_takes_counted_visits_it_may_reach() {
    let mut h = History::new(HistoryLimits {
        max_visits: 2,
        ..HistoryLimits::default()
    });
    for t in [10, 20, 30, 40] {
        h.visit("https://a.example/", "", t).unwrap();
    }
    // 10 and 20 are only counted, the newest at 20. A range from 25 can't
    // reach them.
    h.delete_range(25, 35);
    assert_eq!(h.get("https://a.example/").unwrap().count(), 3);
    // A range from 20 might, so they go, though 10 is outside it.
    h.delete_range(20, 21);
    assert_eq!(h.get("https://a.example/").unwrap().count(), 1);
}

#[test]
fn delete_by_site_takes_the_site_and_its_subdomains() {
    let mut h = history();
    let urls = [
        "https://example.com/",
        "https://www.example.com/a",
        "http://user:pw@deep.www.example.com.:8080/x",
        "https://example.com.evil.test/",
        "https://notexample.com/",
        "https://[::1]:8080/",
        "https://example.com?q",
        "https://example.com#f",
    ];
    for u in urls {
        h.visit(u, "", NOW).unwrap();
    }
    assert_eq!(h.delete_site("Example.COM."), 5);
    let left: Vec<&str> = h.top(NOW, 10).into_iter().map(|(u, _)| u).collect();
    assert_eq!(
        left,
        [
            "https://[::1]:8080/",
            "https://example.com.evil.test/",
            "https://notexample.com/"
        ]
    );
    assert_eq!(h.delete_site("[::1]"), 1);
    assert_eq!(h.delete_site(""), 0);
    assert_eq!(h.delete_site("."), 0);
}

#[test]
fn the_entry_cap_forgets_the_least_recent() {
    let mut h = History::new(HistoryLimits {
        max_entries: 2,
        ..HistoryLimits::default()
    });
    h.visit("https://a.example/", "", 1).unwrap();
    h.visit("https://b.example/", "", 2).unwrap();
    h.visit("https://a.example/", "", 3).unwrap();
    h.visit("https://c.example/", "", 4).unwrap();
    assert!(h.get("https://b.example/").is_none());
    assert!(h.get("https://a.example/").is_some());
    assert_eq!(h.len(), 2);
    let mut none = History::new(HistoryLimits {
        max_entries: 0,
        ..HistoryLimits::default()
    });
    none.visit("https://a.example/", "", 1).unwrap();
    assert!(none.is_empty());
}

#[test]
fn remove_and_clear() {
    let mut h = history();
    h.visit("https://a.example/", "", 1).unwrap();
    h.visit("https://b.example/", "", 2).unwrap();
    assert!(h.remove("https://a.example/"));
    assert!(!h.remove("https://a.example/"));
    assert!(!h.remove("javascript:x"));
    h.clear();
    assert!(h.is_empty());
}

#[test]
fn every_deletion_keeps_the_eviction_index_true() {
    // A stale index entry would be evicted in place of a real one, and the
    // history would grow past its cap.
    let limits = HistoryLimits {
        max_entries: 2,
        ..HistoryLimits::default()
    };
    let deletions: [fn(&mut History); 3] = [
        |h| assert!(h.remove("https://a.example/")),
        |h| assert_eq!(h.delete_range(1, 2), 1),
        |h| assert_eq!(h.delete_site("a.example"), 1),
    ];
    for delete in deletions {
        let mut h = History::new(limits);
        h.visit("https://a.example/", "", 1).unwrap();
        h.visit("https://b.example/", "", 2).unwrap();
        delete(&mut h);
        h.visit("https://c.example/", "", 3).unwrap();
        h.visit("https://d.example/", "", 4).unwrap();
        assert_eq!(h.len(), 2);
        assert!(h.get("https://b.example/").is_none());
    }
    // A range that moves an entry's last visit moves it in the index.
    let mut h = History::new(limits);
    h.visit("https://a.example/", "", 1).unwrap();
    h.visit("https://a.example/", "", 10).unwrap();
    h.visit("https://b.example/", "", 5).unwrap();
    h.delete_range(10, 11);
    h.visit("https://c.example/", "", 12).unwrap();
    assert!(
        h.get("https://a.example/").is_none(),
        "a's last visit is now 1"
    );
    assert_eq!(h.len(), 2);
}

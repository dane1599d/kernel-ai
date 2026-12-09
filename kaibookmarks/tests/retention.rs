//! History's budgets and deletions: counted visits, titles from deleted
//! visits, the byte budget, the spellings it takes, and times at the edges.

use kaibookmarks::{History, HistoryLimits, MAX_TIME, Refused};

const DAY: u64 = 86_400;
const NOW: u64 = 1_700_000_000;

fn with(limits: HistoryLimits) -> History {
    History::new(limits)
}

#[test]
fn a_retention_sweep_keeps_counted_visits_it_doesnt_reach() {
    let mut h = with(HistoryLimits {
        max_visits: 32,
        ..HistoryLimits::default()
    });
    // A busy week: 1,000 visits, 968 of them only counted.
    for i in 0..1_000 {
        h.visit("https://busy.example/", "", NOW - 7 * DAY + i * 600)
            .unwrap();
    }
    h.delete_range(0, NOW - 90 * DAY);
    assert_eq!(h.get("https://busy.example/").unwrap().count(), 1_000);
    // A range that reaches the counted ones takes them all, as their times
    // aren't kept.
    h.delete_range(NOW - 7 * DAY, NOW - 7 * DAY + 1);
    assert_eq!(h.get("https://busy.example/").unwrap().count(), 32);
    // And one past the newest counted visit leaves them, though it starts
    // before the oldest kept one.
    let mut h = with(HistoryLimits {
        max_visits: 2,
        ..HistoryLimits::default()
    });
    for t in [10, 20, 30, 40, 50] {
        h.visit("https://a.example/", "", t).unwrap();
    }
    h.delete_range(31, 45);
    assert_eq!(h.get("https://a.example/").unwrap().count(), 4);
    h.delete_range(9, 10);
    assert_eq!(
        h.get("https://a.example/").unwrap().count(),
        4,
        "9..10 misses 10..=30"
    );
    h.delete_range(30, 31);
    assert_eq!(h.get("https://a.example/").unwrap().count(), 1);
}

#[test]
fn a_title_from_a_deleted_visit_goes() {
    let mut h = with(HistoryLimits::default());
    h.visit("https://mail.example/", "Inbox", NOW - 2 * DAY)
        .unwrap();
    h.visit(
        "https://mail.example/",
        "Re: layoffs list - Inbox",
        NOW - 600,
    )
    .unwrap();
    h.delete_range(NOW - 3_600, NOW);
    let e = h.get("https://mail.example/").unwrap();
    assert_eq!(e.title, "", "earlier titles aren't kept, so none is shown");
    assert_eq!(e.count(), 1);
    // A visit older than the title's doesn't replace it, and a newer one does.
    h.visit("https://mail.example/", "New", NOW).unwrap();
    h.visit("https://mail.example/", "Stale", NOW - DAY)
        .unwrap();
    assert_eq!(h.get("https://mail.example/").unwrap().title, "New");
    assert_eq!(h.bytes(), "https://mail.example/".len() + 3);
}

#[test]
fn the_byte_budget_forgets_the_least_recent() {
    let url = |i: u64| format!("https://h{i:03}.example/{}", "p".repeat(80));
    let one = url(0).len() + 5;
    let mut h = with(HistoryLimits {
        max_bytes: 10 * one,
        ..HistoryLimits::default()
    });
    for i in 0..25 {
        h.visit(&url(i), "title", NOW + i).unwrap();
        assert!(h.bytes() <= 10 * one);
    }
    assert_eq!(h.len(), 10);
    assert!(h.get(&url(14)).is_none());
    assert!(h.get(&url(15)).is_some());
    // A longer title for a kept URL makes room the same way, never by
    // forgetting that URL.
    h.visit(&url(15), &"t".repeat(3 * one), NOW + 100).unwrap();
    assert!(h.get(&url(15)).is_some());
    assert!(h.bytes() <= 10 * one);
    assert_eq!(h.len(), 7);
    // Deletions give the bytes back.
    h.clear();
    assert_eq!(h.bytes(), 0);
}

#[test]
fn only_serialized_urls_are_taken() {
    let mut h = with(HistoryLimits::default());
    let refused = [
        "https:/evil.example/",
        "https:\\\\evil.example/",
        "https:evil.example/",
        "https:///evil.example/",
        "https://%65vil.example/",
        "https://evil\u{3002}example/",
        "https://\u{130}nstagram.example/",
        "https://Evil.example/",
        "https://evil.example\\@bank.example/",
        "https://evil.example/caf\u{E9}",
        "https://evil.example/a b",
        "https://:443/",
        "https://",
    ];
    for url in refused {
        assert_eq!(h.visit(url, "", NOW), Err(Refused::Invalid), "{url:?}");
        assert!(h.get(url).is_none());
        assert!(!h.remove(url));
    }
    assert!(h.is_empty());
    for url in [
        "https://evil.example/",
        "http://user:PW@evil.example:8080/A%20B?Q=%C3%A9#F",
        "https://xn--nstagram-yfb.example/",
        "https://[::1]/",
        "HTTPS://evil.example",
    ] {
        h.visit(url, "", NOW).unwrap();
    }
    // The site is given in ASCII, as hosts are kept.
    assert_eq!(h.delete_site("evil.example"), 3);
    assert_eq!(h.delete_site("xn--nstagram-yfb.example"), 1);
}

#[test]
fn times_past_the_ceiling_are_held_to_it() {
    let mut h = with(HistoryLimits {
        max_entries: 2,
        ..HistoryLimits::default()
    });
    h.visit("https://future.example/", "", u64::MAX).unwrap();
    assert_eq!(h.get("https://future.example/").unwrap().last(), MAX_TIME);
    // A range can reach it, and so can the entry cap.
    assert_eq!(h.delete_range(MAX_TIME, MAX_TIME + 1), 1);
    h.visit("https://future.example/", "", u64::MAX).unwrap();
    h.visit("https://b.example/", "", MAX_TIME).unwrap();
    h.visit("https://c.example/", "", MAX_TIME).unwrap();
    assert_eq!(h.len(), 2);
}

#[test]
fn an_entry_with_only_counted_visits_keeps_its_time_and_score() {
    let mut h = with(HistoryLimits {
        max_visits: 0,
        ..HistoryLimits::default()
    });
    for t in [NOW - 2 * DAY, NOW - DAY] {
        h.visit("https://a.example/", "", t).unwrap();
    }
    let e = h.get("https://a.example/").unwrap();
    assert_eq!((e.count(), e.last()), (2, NOW - DAY));
    assert_eq!(e.score(NOW), 2 * 100);
    // It isn't the least recent because of it.
    let mut h = with(HistoryLimits {
        max_entries: 2,
        max_visits: 0,
        ..HistoryLimits::default()
    });
    h.visit("https://old.example/", "", NOW - DAY).unwrap();
    h.visit("https://counted.example/", "", NOW).unwrap();
    h.visit("https://new.example/", "", NOW + 1).unwrap();
    assert!(h.get("https://counted.example/").is_some());
    assert!(h.get("https://old.example/").is_none());
}

#[test]
fn a_stepped_back_visit_moves_the_oldest_counted_time() {
    let mut h = with(HistoryLimits {
        max_visits: 2,
        ..HistoryLimits::default()
    });
    for t in [30, 40, 50, 5] {
        h.visit("https://a.example/", "", t).unwrap();
    }
    // 30 and 5 are counted; a range over 5 alone reaches them.
    assert_eq!(h.get("https://a.example/").unwrap().count(), 4);
    h.delete_range(0, 10);
    assert_eq!(h.get("https://a.example/").unwrap().count(), 2);
}

#[test]
fn what_could_never_fit_evicts_nothing() {
    let url = |i: usize| format!("https://h{i}.example/");
    let mut h = with(HistoryLimits {
        max_bytes: 100,
        ..HistoryLimits::default()
    });
    h.visit(&url(1), "", NOW).unwrap();
    h.visit(&url(2), "", NOW).unwrap();
    let long = format!("https://a.example/{}", "p".repeat(100));
    assert_eq!(h.visit(&long, "", NOW), Err(Refused::Invalid));
    assert_eq!(h.len(), 2);
    // A title that wouldn't fit beside its URL is dropped, and the URL kept.
    let near = format!("https://a.example/{}", "p".repeat(70));
    h.visit(&near, &"t".repeat(40), NOW).unwrap();
    assert_eq!(h.get(&near).unwrap().title, "");
    assert!(h.bytes() <= 100);
}

#[test]
fn titles_are_kept_without_slack() {
    let mut h = with(HistoryLimits::default());
    h.visit(
        "https://a.example/",
        "  a   title  built  from  pieces  ",
        NOW,
    )
    .unwrap();
    let t = &h.get("https://a.example/").unwrap().title;
    assert_eq!(t, "a title built from pieces");
    assert_eq!(t.capacity(), t.len());
}

#[test]
fn a_cleared_title_takes_the_next_one_whatever_its_time() {
    let mut h = with(HistoryLimits::default());
    h.visit("https://a.example/", "Old", NOW - DAY).unwrap();
    h.visit("https://a.example/", "Secret", NOW).unwrap();
    h.delete_range(NOW, NOW + 1);
    // A visit older than the deleted title's may give one again.
    h.visit("https://a.example/", "Back", NOW - 2 * DAY)
        .unwrap();
    assert_eq!(h.get("https://a.example/").unwrap().title, "Back");
}

#[test]
fn numeric_hosts_userinfo_and_ports_have_one_spelling() {
    let mut h = with(HistoryLimits::default());
    let refused = [
        "http://0x7f.1/",
        "http://2130706433/",
        "http://127.1/",
        "http://127.000.0.1/",
        "http://127.0.0.256/",
        "http://1.2.3.4./",
        "http://example.123/",
        "http://example.0x1/",
        "https://@a.example/",
        "https://:@a.example/",
        "https://user:@a.example/",
        "https://a.example:443/",
        "http://a.example:80/",
        "https://a.example:/",
        "https://a.example:0444/",
        "https://a.example:4x/",
    ];
    for url in refused {
        assert_eq!(h.visit(url, "", NOW), Err(Refused::Invalid), "{url}");
    }
    for url in [
        "http://127.0.0.1/",
        "http://0.0.0.0/",
        "https://user@a.example/",
        "https://user:pw@a.example/",
        "https://a.example:8443/",
        "http://a.example:443/",
        "https://a.example./",
        "https://1a.example/",
        "https://[::1]:8443/",
    ] {
        h.visit(url, "", NOW)
            .unwrap_or_else(|e| panic!("{url}: {e:?}"));
    }
}

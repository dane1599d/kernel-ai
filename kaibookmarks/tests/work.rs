//! Memory, counted per thread by testkit's allocator: an import costs what it
//! keeps, never what the file is padded with, and history stays within its
//! caps.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaibookmarks::{History, HistoryLimits, Limits, export, import};

const KIB: usize = 1 << 10;

#[test]
fn padding_costs_nothing() {
    // 32 MiB of comments, unknown tags, icons, descriptions and text outside
    // any title, around one link.
    let mut html = String::from("<DL><p>");
    let filler = format!(
        "<!-- {c} --><META X=\"{c}\"><DD>{c}<HR>{c}<DT><A HREF=\"javascript:{c}\">j</A>",
        c = "x".repeat(KIB)
    );
    while html.len() < 32 << 20 {
        html.push_str(&filler);
    }
    html.push_str("<DT><A HREF=\"https://a.example/\" ICON=\"");
    html.push_str(&"A".repeat(1 << 20));
    html.push_str("\">a</A></DL>");
    let (r, peak) = hostile::peak_alloc(|| import(html.as_bytes(), Limits::default()));
    let (root, report) = r.unwrap();
    assert_eq!(outline(&root), ["0 a <https://a.example/>"]);
    assert!(report.javascript > 5_000);
    assert!(peak < 4 * KIB, "{peak} bytes");
}

#[test]
fn a_title_or_url_past_its_cap_stops_growing() {
    let big = "t ".repeat(1 << 20);
    let html = format!(
        "<DT><A HREF=\"https://a.example/{big}\">u</A><DT><A HREF=\"https://b.example/\">{big}</A>"
    );
    let (r, peak) = hostile::peak_alloc(|| import(html.as_bytes(), Limits::default()));
    let (root, report) = r.unwrap();
    assert_eq!(report.invalid, 1);
    assert_eq!(outline(&root).len(), 1);
    let limits = Limits::default();
    // The title (1,024 characters) and the URL (8 KiB), each grown by
    // doubling, and the tree.
    assert!(
        peak < 2 * (limits.max_title + limits.max_url) + 4 * KIB,
        "{peak} bytes"
    );
}

#[test]
fn ten_thousand_deep_costs_its_folders_not_a_stack_of_them() {
    let html = nested(10_000, false);
    let (r, peak) = hostile::peak_alloc(|| import(html.as_bytes(), Limits::default()));
    let (root, _) = r.unwrap();
    assert_eq!(outline(&root).len(), 10_001);
    // Each folder is a few words and a short title, and a children vector
    // grown by doubling.
    assert!(peak < 10_000 * 256, "{peak} bytes");
}

#[test]
fn the_item_cap_bounds_what_is_kept() {
    let html = "<DT><A HREF=\"https://a.example/\">a</A>".repeat(200_000);
    let limits = Limits {
        max_items: 1_000,
        ..Limits::default()
    };
    let (r, peak) = hostile::peak_alloc(|| import(html.as_bytes(), limits));
    assert_eq!(r.unwrap().1.over_cap, 199_000);
    assert!(peak < 1_000 * 256, "{peak} bytes");
}

#[test]
fn export_costs_about_its_output() {
    let html = "<DT><A HREF=\"https://a.example/\" ADD_DATE=\"1\">a &amp; b</A>".repeat(10_000);
    let (root, _) = imp(&html);
    let (out, peak) = hostile::peak_alloc(|| export(&root));
    assert!(peak < 3 * out.len(), "{peak} bytes for {}", out.len());
}

#[test]
fn history_stays_within_its_caps_under_a_flood() {
    let limits = HistoryLimits {
        max_entries: 1_000,
        max_visits: 8,
        ..HistoryLimits::default()
    };
    let mut h = History::new(limits);
    let ((), peak) = hostile::peak_alloc(|| {
        for i in 0..100_000u64 {
            h.visit(&format!("https://h{i}.example/"), "title", i)
                .unwrap();
            h.visit("https://same.example/", "", i).unwrap();
        }
    });
    assert_eq!(h.len(), 1_000);
    assert_eq!(h.get("https://same.example/").unwrap().count(), 100_000);
    // Per entry: the URL twice (map and index), a title, eight visit
    // times, and the trees' nodes.
    assert!(peak < 1_000 * 512, "{peak} bytes");
}

#[test]
fn history_at_its_defaults_holds_one_copy_of_each_url_within_its_byte_budget() {
    let limits = HistoryLimits::default();
    let mut h = History::new(limits);
    let path = "p".repeat(8_000);
    let ((), peak) = hostile::peak_alloc(|| {
        for i in 0..20_000u64 {
            let url = format!("https://h{i}.example/{path}");
            h.visit(&url, &"t".repeat(limits.max_title), i).unwrap();
        }
    });
    assert!(h.bytes() <= limits.max_bytes);
    assert!(h.len() < 2_100);
    // The budget's 16 MiB once, plus each entry's visit times and the two
    // trees' nodes: a second copy of every URL would be 16 MiB more.
    assert!(peak < limits.max_bytes + (4 << 20), "{peak} bytes");
}

#[test]
fn unmatched_lists_cost_nothing() {
    let html = "<DL>".repeat(4 << 20);
    let (r, peak) = hostile::peak_alloc(|| import(html.as_bytes(), Limits::default()));
    assert!(r.unwrap().0.children.is_empty());
    assert!(peak < 4 << 10, "{peak} bytes");
}

//! What a bookmark file from anywhere can hold: deep nesting, unclosed
//! lists, huge attributes, hostile titles and URLs, and random damage.
//! Nothing panics, every cap holds, and what is kept exports and imports
//! back the same.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaibookmarks::{Error, Folder, History, HistoryLimits, Item, Limits, export, import};

/// Imports `bytes` and checks what came out: within the caps, and stable
/// through an export and a second import.
fn check(bytes: &[u8], limits: Limits) -> Folder {
    let (root, report) = import(bytes, limits).unwrap();
    assert!(report.links + report.folders <= limits.max_items);
    let mut depth_seen = 0;
    let mut stack = vec![(0, &root)];
    while let Some((depth, f)) = stack.pop() {
        depth_seen = depth_seen.max(depth);
        assert!(f.title.chars().count() <= limits.max_title);
        for item in &f.children {
            match item {
                Item::Folder(sub) => stack.push((depth + 1, sub)),
                Item::Link(l) => {
                    assert!(l.url.starts_with("http:") || l.url.starts_with("https:"));
                    assert!(l.url.len() <= limits.max_url);
                    assert!(!l.url.chars().any(char::is_control), "{:?}", l.url);
                    assert!(!l.title.chars().any(char::is_control), "{:?}", l.title);
                }
            }
        }
    }
    assert!(depth_seen <= limits.max_depth + 1);
    let (again, _) = import(export(&root).as_bytes(), limits).unwrap();
    assert_eq!(again, root);
    root
}

#[test]
fn nesting_ten_thousand_deep_is_capped_and_flattened() {
    let limits = Limits::default();
    for closed in [true, false] {
        let html = nested(10_000, closed);
        let (root, report) = import(html.as_bytes(), limits).unwrap();
        assert_eq!(report.too_deep, 10_000 - limits.max_depth);
        assert_eq!(report.folders, 10_000);
        let lines = outline(&root);
        assert_eq!(lines.len(), 10_001);
        // The 64th folder holds the 65th onward, kept empty, and the link.
        let deepest = lines
            .iter()
            .map(|l| l.split(' ').next().unwrap())
            .max_by_key(|d| d.parse::<usize>().unwrap());
        assert_eq!(deepest, Some("64"));
        assert_eq!(lines.last().unwrap(), "64 deep <https://deep.example/>");
        check(html.as_bytes(), limits);
    }
}

#[test]
fn an_unclosed_dl_closes_at_the_end() {
    let (root, _) =
        imp("<DL><p><DT><H3>A</H3><DL><p><DT><H3>B</H3><DL><p><DT><A HREF='https://x.example/'>x");
    assert_eq!(outline(&root), ["0 A", "1 B", "2 x <https://x.example/>"]);
}

#[test]
fn a_one_megabyte_attribute_is_skipped() {
    let icon = "A".repeat(1 << 20);
    let html = format!(
        "<DL><DT><A HREF=\"https://a.example/\" ICON=\"data:image/png;base64,{icon}\" ADD_DATE=\"9\">a</A>\
         <DT><A HREF=\"https://b.example/{icon}\">b</A>\
         <DT><A ICON=\"{icon}>\" HREF=\"https://c.example/\">c</A>\
         <DT><H3 X=\"{icon}\">F</H3><DL></DL></DL>"
    );
    let (root, report) = imp(&html);
    assert_eq!(
        outline(&root),
        [
            "0 a <https://a.example/>",
            "0 c <https://c.example/>",
            "0 F"
        ]
    );
    assert_eq!(report.invalid, 1, "the 1 MiB URL is past the cap");
    let ((), peak) = hostile::peak_alloc(|| drop(imp(&html)));
    assert!(peak < 64 << 10, "{peak} bytes");
}

#[test]
fn an_unterminated_quote_ends_the_tag_at_the_end() {
    let (root, _) =
        imp("<DT><A HREF='https://a.example/'>a</A><DT><A HREF=\"https://b.example/>b</A>");
    assert_eq!(outline(&root), ["0 a <https://a.example/>"]);
}

#[test]
fn entities_and_nul_in_titles() {
    let html = "<DT><A HREF='https://a.example/'>a\0b&#0;c&#x0;d&#xD800;e&#99999999999;f&#x110000;g\
                &#x7;h&#127;i&#x202E;j\u{202E}k\u{200F}l&#65m&#0000006500000000;</A>";
    let (root, _) = imp(html);
    let Item::Link(l) = &root.children[0] else {
        panic!()
    };
    assert_eq!(
        l.title,
        "ab\u{FFFD}c\u{FFFD}d\u{FFFD}e\u{FFFD}f\u{FFFD}ghijklAm\u{FFFD}"
    );
    // Bytes that aren't UTF-8 become U+FFFD, and nothing panics.
    let mut bytes = b"<DT><A HREF='https://a.example/\xFF'>x\xC3y\xE2\x82</A>".to_vec();
    let root = check(&bytes, Limits::default());
    let Item::Link(l) = &root.children[0] else {
        panic!()
    };
    assert_eq!(
        (l.url.as_str(), l.title.as_str()),
        ("https://a.example/\u{FFFD}", "x\u{FFFD}y\u{FFFD}")
    );
    bytes.truncate(20);
    check(&bytes, Limits::default());
}

#[test]
fn javascript_in_href_however_it_is_dressed() {
    let hrefs = [
        "javascript:alert(1)",
        "JAVASCRIPT:alert(1)",
        "  javascript:alert(1)",
        "\u{1}javascript:alert(1)",
        "java\nscript:alert(1)",
        "java\tscript:alert(1)",
        "java&#10;script:alert(1)",
        "&#x6A;avascript:alert(1)",
        "jav&#x09;ascript:alert(1)",
        "javascript&colon;alert(1)",
        "vbscript:msgbox(1)",
    ];
    for href in hrefs {
        let (root, report) = imp(&format!("<DT><A HREF=\"{href}\">x</A>"));
        assert!(root.children.is_empty(), "{href:?}");
        assert_eq!(report.links, 0);
    }
    let (_, report) = imp(&hrefs.map(|h| format!("<DT><A HREF=\"{h}\">x</A>")).concat());
    // `&colon;` is not a reference here, so that one has no scheme at all.
    assert_eq!(
        (report.javascript, report.scheme, report.invalid),
        (9, 1, 1)
    );
}

#[test]
fn an_href_with_cr_and_lf_is_joined_as_a_url_parser_joins_it() {
    let (root, _) = imp("<DT><A HREF=\"https://a.ex\r\nample/p\nath\">x</A>");
    assert_eq!(outline(&root), ["0 x <https://a.example/path>"]);
    // Nothing else that's a control is taken.
    let (root, report) = imp(
        "<DT><A HREF=\"https://a.example/\u{0}x\">x</A><DT><A HREF=\"https://a.example/\u{85}\">y</A>",
    );
    assert!(root.children.is_empty());
    assert_eq!(report.invalid, 2);
}

#[test]
fn a_duplicate_url_and_a_missing_doctype_change_nothing() {
    let html = "<H1>Mine</H1><DL><DT><A HREF='https://a.example/'>1</A><DT><A HREF='https://a.example/'>1</A></DL>";
    let root = check(html.as_bytes(), Limits::default());
    assert_eq!(root.title, "Mine");
    assert_eq!(
        outline(&root),
        ["0 1 <https://a.example/>", "0 1 <https://a.example/>"]
    );
}

#[test]
fn caps_on_items_titles_urls_and_input() {
    let limits = Limits {
        max_items: 3,
        max_title: 5,
        max_url: 30,
        max_input: 4096,
        ..Limits::default()
    };
    let html = "<DL><DT><H3>Folder name</H3><DL>\
                <DT><A HREF='https://a.example/'>a b c d e f</A>\
                <DT><A HREF='https://a.example/123456789012345'>long</A>\
                <DT><A HREF='https://b.example/'>b</A>\
                <DT><H3>G</H3><DL><DT><A HREF='https://c.example/'>c</A></DL>\
                </DL></DL>";
    let (root, report) = import(html.as_bytes(), limits).unwrap();
    assert_eq!(
        outline(&root),
        [
            "0 Folde",
            "1 a b c <https://a.example/>",
            "1 b <https://b.example/>"
        ]
    );
    assert_eq!((report.over_cap, report.invalid), (2, 1));
    check(html.as_bytes(), limits);
    assert_eq!(import(&[b' '; 4097], limits), Err(Error::TooLarge));
    // A title never ends in the space before a character that didn't fit.
    let (root, _) = import(b"<DT><A HREF='https://a.example/'>abcd efg</A>", limits).unwrap();
    assert_eq!(outline(&root), ["0 abcd <https://a.example/>"]);
}

/// A file with something of everything to cut and mutate.
const SAMPLE: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<!-- c -->\n<H1>B</H1>\n<DL><p>\n\
    <DT><H3 ADD_DATE=\"1\" PERSONAL_TOOLBAR_FOLDER=\"true\">T &amp; t</H3>\n<DL><p>\n\
    <DT><A HREF=\"https://a.example/?x=1&amp;y\" ADD_DATE='2'>A &#x41;</A>\n<DD>d\n\
    <DT><A HREF=javascript:x>j</A>\n</DL><p>\n<HR>\n\
    <DT><H3>E</H3>\n<DL><p></DL><p>\n<DT><A HREF=\"http://b.example\">b</A>\n</DL><p>\n";

#[test]
fn every_truncation_imports_and_round_trips() {
    hostile::truncations(SAMPLE.as_bytes(), |_, bytes| {
        check(bytes, Limits::default());
    });
}

#[test]
fn random_damage_imports_and_round_trips() {
    let limits = Limits {
        max_depth: 3,
        max_items: 6,
        max_title: 8,
        ..Limits::default()
    };
    hostile::fuzz(SAMPLE.as_bytes(), 0xB00C, 20_000, |bytes| {
        check(bytes, Limits::default());
        check(bytes, limits);
    });
}

#[test]
fn random_tag_soup_imports_and_round_trips() {
    const PARTS: [&str; 16] = [
        "<DL>",
        "</DL>",
        "<DT>",
        "<H3>",
        "</H3>",
        "<A HREF='https://a.example/'>",
        "</A>",
        "<A HREF=\"javascript:",
        "<!--",
        "-->",
        "&amp;",
        "x",
        "\"",
        "'",
        "<",
        ">",
    ];
    let mut rng = hostile::XorShift::new(0x50_0B);
    let limits = Limits {
        max_depth: 4,
        max_items: 20,
        ..Limits::default()
    };
    for _ in 0..5_000 {
        let soup: String = (0..rng.below(60))
            .map(|_| PARTS[rng.below(PARTS.len())])
            .collect();
        check(soup.as_bytes(), limits);
    }
}

#[test]
fn history_holds_its_caps_under_random_use() {
    let limits = HistoryLimits {
        max_entries: 20,
        max_visits: 4,
        max_title: 10,
        max_url: 40,
        max_bytes: 400,
    };
    let mut h = History::new(limits);
    let mut rng = hostile::XorShift::new(0x415);
    for _ in 0..50_000 {
        let host = rng.below(40);
        let url = format!("https://h{host}.example/{}", "p".repeat(rng.below(30)));
        let at = rng.next() % 1000;
        match rng.below(10) {
            0 => {
                let from = rng.next() % 1000;
                h.delete_range(from, from + rng.next() % 300);
            }
            1 => {
                h.delete_site(&format!("h{host}.example"));
            }
            2 => {
                h.remove(&url);
            }
            _ => {
                let _ = h.visit(&url, &"t ".repeat(rng.below(20)), at);
            }
        }
        assert!(h.len() <= limits.max_entries);
        assert!(h.bytes() <= limits.max_bytes);
    }
    for (url, e) in h.top(1000, usize::MAX) {
        assert!(url.len() <= limits.max_url);
        assert!(e.title.chars().count() <= limits.max_title);
        assert!(e.visits().count() <= limits.max_visits);
        assert!(e.visits().is_sorted());
        assert!(e.count() >= e.visits().count() as u64);
    }
}

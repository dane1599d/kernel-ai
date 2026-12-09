//! Bookmark files as browsers write them, and as people leave them.

mod common;

use common::*;
use kaibookmarks::{Folder, Item, Link, Report};

/// In the form Firefox exports: a CSP meta, ICON and ICON_URI attributes,
/// TAGS, `place:` queries, an `HR`, and `DD` descriptions.
const FIREFOX: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<meta http-equiv="Content-Security-Policy"
      content="default-src 'self'; script-src 'none'; img-src data: *; object-src 'none'"></meta>
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks Menu</H1>

<DL><p>
    <DT><A HREF="https://www.mozilla.org/en-US/about/" ADD_DATE="1700000000" LAST_MODIFIED="1700000001" ICON_URI="https://www.mozilla.org/favicon.ico" ICON="data:image/png;base64,iVBORw0KGgo=">About Us</A>
    <DT><H3 ADD_DATE="1700000002" LAST_MODIFIED="1700000003" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks Toolbar</H3>
    <DL><p>
        <DT><A HREF="place:sort=8&amp;maxResults=10" ADD_DATE="1700000004">Most Visited</A>
        <DT><A HREF="https://example.com/?a=1&amp;b=2" ADD_DATE="1700000005" TAGS="news,daily">Example &amp; Co</A>
        <DD>A description, which is not kept
    </DL><p>
    <HR>    <DT><H3 ADD_DATE="1700000006" LAST_MODIFIED="1700000007">Empty</H3>
    <DL><p>
    </DL><p>
</DL>
"#;

/// In the form Chrome exports: no CSP, `ICON` data URIs, a bookmarklet.
const CHROME: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000" LAST_MODIFIED="1700000100" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="https://www.rust-lang.org/" ADD_DATE="1700000050" ICON="data:image/png;base64,AAAA">Rust Programming Language</A>
        <DT><H3 ADD_DATE="1700000060" LAST_MODIFIED="0">Docs</H3>
        <DL><p>
            <DT><A HREF="https://doc.rust-lang.org/std/" ADD_DATE="1700000070">std - Rust</A>
        </DL><p>
    </DL><p>
    <DT><A HREF="javascript:alert(document.cookie)" ADD_DATE="1700000080">bookmarklet</A>
</DL><p>
"#;

#[test]
fn a_firefox_export() {
    let (root, report) = imp(FIREFOX);
    assert_eq!(root.title, "Bookmarks Menu");
    assert_eq!(
        outline(&root),
        [
            "0 About Us <https://www.mozilla.org/en-US/about/>",
            "0 Bookmarks Toolbar",
            "1 Example & Co <https://example.com/?a=1&b=2>",
            "0 Empty",
        ]
    );
    let Item::Folder(bar) = &root.children[1] else {
        panic!()
    };
    assert!(bar.toolbar);
    assert_eq!(
        (bar.add_date, bar.last_modified),
        (Some(1_700_000_002), Some(1_700_000_003))
    );
    let Item::Link(about) = &root.children[0] else {
        panic!()
    };
    assert_eq!(about.add_date, Some(1_700_000_000));
    assert_eq!(
        report,
        Report {
            links: 2,
            folders: 2,
            scheme: 1,
            ..Report::default()
        }
    );
}

#[test]
fn a_chrome_export() {
    let (root, report) = imp(CHROME);
    assert_eq!(
        outline(&root),
        [
            "0 Bookmarks bar",
            "1 Rust Programming Language <https://www.rust-lang.org/>",
            "1 Docs",
            "2 std - Rust <https://doc.rust-lang.org/std/>",
        ]
    );
    assert_eq!(
        report,
        Report {
            links: 2,
            folders: 2,
            javascript: 1,
            ..Report::default()
        }
    );
}

#[test]
fn only_http_and_https_are_kept_and_the_rest_counted() {
    let html = r#"<DL>
        <DT><A HREF="http://a.example/">1</A>
        <DT><A HREF="HTTPS://b.example/">2</A>
        <DT><A HREF="javascript:void(0)">3</A>
        <DT><A HREF=" JavaScript:x">4</A>
        <DT><A HREF="data:text/html,<script>1</script>">5</A>
        <DT><A HREF="file:///etc/passwd">6</A>
        <DT><A HREF="ftp://c.example/">7</A>
        <DT><A HREF="chrome://settings">8</A>
        <DT><A HREF="/relative">9</A>
        <DT><A HREF="">10</A>
        <DT><A>11</A>
        <DT><A HREF="https:">12</A>
        <DT><A HREF="&#106;avascript:x">13</A>
    </DL>"#;
    let (root, report) = imp(html);
    assert_eq!(
        outline(&root),
        ["0 1 <http://a.example/>", "0 2 <https://b.example/>"]
    );
    let want = Report {
        links: 2,
        javascript: 3,
        data: 1,
        file: 1,
        scheme: 2,
        invalid: 4,
        ..Report::default()
    };
    assert_eq!(report, want);
}

#[test]
fn titles_are_text_only() {
    let html = "<DL><DT><A HREF='https://a.example/'>  <b>Bold</b> &lt;i&gt; \n\t &#x1F600;\
                &quot;q&quot; &apos;&nbsp;&#169;&copy; &unknown; & </A>\
                <DT><H3>Folder<script>x</script> name</H3><DL></DL></DL>";
    let (root, _) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 Bold <i> 😀\"q\" ' ©&copy; &unknown; & <https://a.example/>",
            "0 Folderx name"
        ]
    );
}

#[test]
fn tags_and_attributes_in_any_case_and_quoting() {
    let html = "<dl><p><dt><a href=https://a.example/x add_date=12>bare</a>\
                <Dt><A Href = 'https://b.example/' ADD_date = \"7\" >single</A>\
                <DT><A HREF=\"https://c.example/\"ADD_DATE=\"1\">tight</A></dl>";
    let (root, _) = imp(html);
    let urls: Vec<_> = root
        .children
        .iter()
        .map(|i| match i {
            Item::Link(Link { url, add_date, .. }) => (url.as_str(), *add_date),
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        urls,
        [
            ("https://a.example/x", Some(12)),
            ("https://b.example/", Some(7)),
            ("https://c.example/", Some(1))
        ]
    );
}

#[test]
fn dates_that_are_not_plain_seconds_are_none() {
    let dates = [
        "",
        "-1",
        "1.5",
        "0x10",
        " 42 ",
        "18446744073709551615",
        "18446744073709551616",
        "１",
    ];
    let want = [None, None, None, None, Some(42), Some(u64::MAX), None, None];
    for (d, w) in dates.iter().zip(want) {
        let (root, _) = imp(&format!(
            "<DT><A HREF=\"https://a.example/\" ADD_DATE=\"{d}\">x</A>"
        ));
        let Item::Link(l) = &root.children[0] else {
            panic!()
        };
        assert_eq!(l.add_date, w, "{d:?}");
    }
}

#[test]
fn a_missing_doctype_unclosed_lists_and_tags_are_taken() {
    let html =
        "<DT><A HREF=\"https://a.example/\">a\n<DT><H3>F\n<DL><DT><A HREF=\"https://b.example/\">b";
    let (root, report) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 a <https://a.example/>",
            "0 F",
            "1 b <https://b.example/>"
        ]
    );
    assert_eq!(report.links, 2);
    // An H3 with no DL after it is an empty folder.
    let (root, _) = imp("<DL><DT><H3>lonely</H3><DT><H3>two</H3></DL>");
    assert_eq!(outline(&root), ["0 lonely", "0 two"]);
    // Stray end tags close nothing.
    let (root, _) = imp("</DL></DL></A></H3><DT><A HREF='https://a.example/'>a</A></DL>");
    assert_eq!(outline(&root), ["0 a <https://a.example/>"]);
}

#[test]
fn a_dl_with_no_h3_before_it_opens_nothing() {
    let html = "<DL><DT><H3>F</H3><DL><DL><DT><A HREF='https://a.example/'>a</A></DL>\
                <DT><A HREF='https://b.example/'>b</A></DL><DT><A HREF='https://c.example/'>c</A></DL>";
    let (root, _) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 F",
            "1 a <https://a.example/>",
            "1 b <https://b.example/>",
            "0 c <https://c.example/>"
        ]
    );
}

#[test]
fn duplicate_urls_are_kept() {
    let html = "<DL><DT><A HREF='https://a.example/'>one</A><DT><A HREF='https://a.example/'>two</A>\
                <DT><H3>F</H3><DL><DT><A HREF='https://a.example/'>three</A></DL></DL>";
    let (root, report) = imp(html);
    assert_eq!(report.links, 3);
    assert_eq!(outline(&root).len(), 4);
}

#[test]
fn comments_and_doctypes_hide_what_is_in_them() {
    let html = "<!-- <DT><A HREF='https://hidden.example/'>no</A> --><!DOCTYPE x <A>>\
                <DT><A HREF='https://a.example/'>yes</A><? <A HREF='https://pi.example/'> ?>";
    let (root, _) = imp(html);
    assert_eq!(outline(&root), ["0 yes <https://a.example/>"]);
    assert_eq!(
        imp("<!-- never closed <DT><A HREF='https://a.example/'>x</A>").0,
        Folder::default()
    );
}

#[test]
fn a_bare_lt_is_text() {
    let (root, _) = imp("<DT><A HREF='https://a.example/'>1 < 2 <3 </A>");
    assert_eq!(outline(&root), ["0 1 < 2 <3 <https://a.example/>"]);
}

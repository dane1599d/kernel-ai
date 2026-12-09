//! The markup rules HTML has and a bookmark file can trip: quotes in tags,
//! comment ends, tag names, character references, characters that draw
//! nothing, lists that open no folder, and the depth ceiling.

mod common;

use common::*;
use kaibookmarks::{Item, Limits, MAX_DEPTH, import};

#[test]
fn a_stray_quote_loses_nothing_after_it() {
    let html = r#"<DL>
        <DT><A HREF="https://a.example/" x">a</A>
        <DT><A HREF="https://b.example/" TAGS=don't>b</A>
        <DT><A HREF="https://c.example/" TITLE=it"s>c</A>
        <DT><A HREF='https://d.example/' ICON = "data:x" '>d</A>
        <DT><A HREF="https://e.example/">e</A>
    </DL>"#;
    let (root, report) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 a <https://a.example/>",
            "0 b <https://b.example/>",
            "0 c <https://c.example/>",
            "0 d <https://d.example/>",
            "0 e <https://e.example/>",
        ]
    );
    assert_eq!(report.cut_off, 0);
}

#[test]
fn a_quote_after_equals_still_runs_to_its_close() {
    // A `>` inside a quoted value is part of it.
    let (root, _) = imp("<DT><A HREF=\"https://a.example/?q=a>b\">x</A>");
    assert_eq!(outline(&root), ["0 x <https://a.example/?q=a>b>"]);
    // An unclosed one runs to the end, and the cut-off tag is counted.
    let (root, report) =
        imp("<DT><A HREF='https://a.example/'>a</A><DT><A HREF= \"https://b.example/>b</A>");
    assert_eq!(outline(&root), ["0 a <https://a.example/>"]);
    assert_eq!(report.cut_off, 1);
    let (_, report) = imp("<DT><A HREF='https://a.example/'");
    assert_eq!(report.cut_off, 1);
}

#[test]
fn comments_end_where_html_ends_them() {
    let after = "<DT><A HREF='https://a.example/'>a</A>";
    for comment in [
        "<!-->",
        "<!--->",
        "<!-- x --!>",
        "<!-- x -->",
        "<!-- - -- x --->",
        "<!---->",
    ] {
        let (root, _) = imp(&format!("{comment}{after}"));
        assert_eq!(outline(&root), ["0 a <https://a.example/>"], "{comment}");
    }
    for open in ["<!-- x", "<!-- x -- >", "<!-- x -!>"] {
        let (root, _) = imp(&format!("{open}{after}"));
        assert!(root.children.is_empty(), "{open}");
    }
}

#[test]
fn a_tag_name_runs_to_space_slash_or_gt() {
    let html = "<DL><DT><dl-x><A:x HREF='https://x.example/'>x</A:x>\
                <DT><a/HREF='https://a.example/'>a</a><DT><A\tHREF='https://b.example/'>b</A></DL>";
    let (root, _) = imp(html);
    assert_eq!(
        outline(&root),
        ["0 a <https://a.example/>", "0 b <https://b.example/>"]
    );
}

#[test]
fn character_references_as_html_reads_them() {
    let title = |t: &str| -> String {
        let (root, _) = imp(&format!("<DT><A HREF='https://a.example/'>{t}</A>"));
        let Item::Link(l) = &root.children[0] else {
            panic!()
        };
        l.title.clone()
    };
    // Leading zeros don't count toward the digit limit.
    assert_eq!(title("&#0000000000065;&#x0000000041;"), "AA");
    assert_eq!(title("&#000000000;"), "\u{FFFD}");
    // C1 through windows-1252; its five holes stay controls, and go.
    assert_eq!(title("&#128;&#x99;&#150;&#x9F;"), "€™–Ÿ");
    assert_eq!(title("a&#x81;&#x8D;&#x8F;&#x90;&#x9D;b"), "ab");
    // The legacy names in both cases, and the common ones.
    assert_eq!(title("&AMP;&LT;&GT;&QUOT;&COPY;&REG;"), "&<>\"©®");
    assert_eq!(
        title("&hellip;&mdash;&ndash;&lsquo;&rsquo;&ldquo;&rdquo;&euro;"),
        "…—–‘’“”€"
    );
    assert_eq!(title("&laquo;x&raquo;&middot;&trade;"), "«x»·™");
    // Others, and names without their `;`, stay as written.
    assert_eq!(
        title("&Amp; &copy &hearts; &#; &#x;"),
        "&Amp; &copy &hearts; &#; &#x;"
    );
}

#[test]
fn titles_drop_what_draws_nothing_at_each_range_end() {
    const HIDDEN: [char; 27] = [
        '\u{AD}',
        '\u{34F}',
        '\u{61C}',
        '\u{115F}',
        '\u{1160}',
        '\u{17B4}',
        '\u{17B5}',
        '\u{180B}',
        '\u{180F}',
        '\u{200B}',
        '\u{200F}',
        '\u{202A}',
        '\u{202E}',
        '\u{2060}',
        '\u{206F}',
        '\u{3164}',
        '\u{FE00}',
        '\u{FE0F}',
        '\u{FEFF}',
        '\u{FFA0}',
        '\u{FFF0}',
        '\u{FFFB}',
        '\u{13430}',
        '\u{1343F}',
        '\u{E0000}',
        '\u{E0041}',
        '\u{E0FFF}',
    ];
    // Their neighbours outside the ranges are kept.
    const KEPT: [char; 6] = [
        '\u{AC}',
        '\u{2010}',
        '\u{2070}',
        '\u{FE10}',
        '\u{FFFC}',
        '\u{E1000}',
    ];
    for c in HIDDEN {
        let (root, _) = imp(&format!("<DT><A HREF='https://a.example/'>a{c}b</A>"));
        assert_eq!(
            outline(&root),
            ["0 ab <https://a.example/>"],
            "U+{:04X}",
            c as u32
        );
    }
    for c in KEPT {
        let (root, _) = imp(&format!("<DT><A HREF='https://a.example/'>a{c}b</A>"));
        assert_eq!(
            outline(&root),
            [format!("0 a{c}b <https://a.example/>")],
            "U+{:04X}",
            c as u32
        );
    }
    // Tag characters smuggling text drop whole.
    let smuggled: String = "ignore"
        .chars()
        .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
        .collect();
    let (root, _) = imp(&format!("<DT><H3>Work{smuggled}</H3>"));
    assert_eq!(outline(&root), ["0 Work"]);
}

#[test]
fn a_folder_inside_a_list_that_opens_none_closes_at_its_own_end() {
    // The middle DL has no H3 before it; F inside it closes at its own
    // </DL>, so G is F's sibling, not its child.
    let html = "<DL><DT><H3>A</H3><DL><DL><DT><H3>F</H3><DL><DT><A HREF='https://f.example/'>f</A></DL>\
                <DT><H3>G</H3><DL></DL></DL><DT><A HREF='https://a.example/'>a</A></DL>\
                <DT><A HREF='https://root.example/'>r</A></DL>";
    let (root, _) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 A",
            "1 F",
            "2 f <https://f.example/>",
            "1 G",
            "1 a <https://a.example/>",
            "0 r <https://root.example/>"
        ]
    );
}

#[test]
fn the_depth_limit_is_held_to_its_ceiling() {
    let limits = Limits {
        max_depth: usize::MAX,
        ..Limits::default()
    };
    let html = nested(1_000, true);
    let (root, report) = import(html.as_bytes(), limits).unwrap();
    assert_eq!(report.too_deep, 1_000 - MAX_DEPTH);
    assert_eq!(
        outline(&root).last().unwrap(),
        &format!("{MAX_DEPTH} deep <https://deep.example/>")
    );
}

#[test]
fn a_bare_value_ends_at_white_space_and_a_quote_after_it_opens_one() {
    let (root, _) = imp("<DT><A HREF=https://a.example/ TITLE=\"x>y\">t</A>");
    assert_eq!(outline(&root), ["0 t <https://a.example/>"]);
}

#[test]
fn an_equals_where_a_name_starts_is_a_name() {
    let html = r#"<DT><A HREF="https://a.example/" =">a</A><DT><A HREF="https://b.example/">b</A>"#;
    let (root, report) = imp(html);
    assert_eq!(
        outline(&root),
        ["0 a <https://a.example/>", "0 b <https://b.example/>"]
    );
    assert_eq!(report.cut_off, 0);
    // Also after the tag name, `/` and a bare value's white space.
    let html = r#"<DT><A =" HREF="https://a.example/">a</A><DT><A/=" HREF="https://b.example/">b</A>
                  <DT><A X=y =" HREF="https://c.example/">c</A><DT><A HREF="https://d.example/">d</A>"#;
    let (root, _) = imp(html);
    assert_eq!(
        outline(&root),
        [
            "0 a <https://a.example/>",
            "0 b <https://b.example/>",
            "0 c <https://c.example/>",
            "0 d <https://d.example/>"
        ]
    );
    // White space between a name and its `=` still gives it a value.
    let (root, _) = imp("<DT><A HREF\n= \"https://a.example/?x>y\">a</A>");
    assert_eq!(outline(&root), ["0 a <https://a.example/?x>y>"]);
}

#[test]
fn an_end_tag_with_no_letter_is_a_bogus_comment() {
    let after = "<DT><A HREF='https://a.example/'>a</A>";
    for bogus in ["</ <DT>", "</\"<A>", "</3>", "</>", "</-- x>"] {
        let (root, _) = imp(&format!("{bogus}{after}"));
        assert_eq!(outline(&root), ["0 a <https://a.example/>"], "{bogus}");
    }
    let (root, _) = imp("</ x<A HREF='https://a.example/'>a</A>");
    assert!(root.children.is_empty(), "runs to the first `>`");
}

#[test]
fn line_and_paragraph_separators_are_white_space() {
    let (root, _) = imp("<DT><A HREF='https://a.example/'>a\u{2028}b\u{2029}\u{2028}c</A>");
    assert_eq!(outline(&root), ["0 a b c <https://a.example/>"]);
}

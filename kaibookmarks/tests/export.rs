//! Export writes what browsers write, and importing an export gives the
//! same tree back.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use hostile::XorShift;
use kaibookmarks::{Folder, Item, Limits, Link, clean_title, clean_url, export, import};

fn round_trip(root: &Folder) {
    let html = export(root);
    let (back, report) = import(html.as_bytes(), Limits::default()).unwrap();
    assert_eq!(&back, root, "{html}");
    assert_eq!(
        report.javascript + report.data + report.file + report.scheme + report.invalid,
        0
    );
    assert_eq!(export(&back), html);
}

#[test]
fn the_file_byte_for_byte() {
    let root = Folder {
        title: "Bookmarks".into(),
        children: vec![
            Item::Folder(Folder {
                title: "Bar".into(),
                add_date: Some(1),
                last_modified: Some(2),
                toolbar: true,
                children: vec![link("A & B", "https://a.example/?x=1&y=\"2\"", Some(3))],
            }),
            link("<none>", "https://b.example/", None),
        ],
        ..Folder::default()
    };
    let want = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1" LAST_MODIFIED="2" PERSONAL_TOOLBAR_FOLDER="true">Bar</H3>
    <DL><p>
        <DT><A HREF="https://a.example/?x=1&amp;y=&quot;2&quot;" ADD_DATE="3">A &amp; B</A>
    </DL><p>
    <DT><A HREF="https://b.example/">&lt;none&gt;</A>
</DL><p>
"#;
    assert_eq!(export(&root), want);
    round_trip(&root);
}

#[test]
fn empty_trees_folders_and_titles_round_trip() {
    round_trip(&Folder::default());
    round_trip(&Folder {
        children: vec![
            folder("", vec![]),
            folder(
                "x",
                vec![folder("", vec![link("", "https://a.example/", None)])],
            ),
            link("", "http://b.example", Some(0)),
        ],
        ..Folder::default()
    });
}

#[test]
fn text_that_looks_like_markup_round_trips() {
    let titles = [
        "&amp;",
        "&#38;",
        "</A><DT><A HREF=\"javascript:x\">",
        "<!--",
        "'\"",
        "a &unknown; b",
        "\u{1F600} ünïcödé ✓",
    ];
    let children = titles
        .iter()
        .map(|t| {
            link(
                t,
                &format!("https://a.example/?q={t}").replace(' ', "%20"),
                None,
            )
        })
        .chain(titles.iter().map(|t| folder(t, vec![])))
        .collect();
    round_trip(&Folder {
        title: "</H1><DL>".into(),
        children,
        ..Folder::default()
    });
}

/// A random tree within the import limits, its text cleaned as import
/// would leave it.
fn random_tree(rng: &mut XorShift, depth: usize, budget: &mut usize) -> Folder {
    const BITS: [&str; 12] = [
        "a",
        " ",
        "&",
        "<",
        ">",
        "\"",
        "'",
        "é",
        "\u{A0}",
        "&amp;",
        "\u{1F600}",
        "\t\n",
    ];
    let text = |rng: &mut XorShift| -> String {
        (0..rng.below(8))
            .map(|_| BITS[rng.below(BITS.len())])
            .collect()
    };
    let date = |rng: &mut XorShift| [None, Some(0), Some(rng.next())][rng.below(3)];
    let mut f = Folder {
        title: clean_title(&text(rng), 1024),
        add_date: date(rng),
        last_modified: date(rng),
        toolbar: rng.below(4) == 0,
        children: Vec::new(),
    };
    while *budget > 0 && rng.below(5) != 0 {
        *budget -= 1;
        if depth < 6 && rng.below(3) == 0 {
            f.children
                .push(Item::Folder(random_tree(rng, depth + 1, budget)));
        } else {
            let url = format!("https://{}.example/{}", rng.below(100), text(rng));
            let url = clean_url(&url, 8 << 10).unwrap();
            let title = clean_title(&text(rng), 1024);
            f.children.push(Item::Link(Link {
                title,
                url,
                add_date: date(rng),
            }));
        }
    }
    f
}

#[test]
fn random_trees_round_trip() {
    let mut rng = XorShift::new(0xB00C_3A4B);
    for _ in 0..500 {
        let mut root = random_tree(&mut rng, 0, &mut 200);
        root.add_date = None;
        root.last_modified = None;
        root.toolbar = false;
        round_trip(&root);
    }
}

#[test]
fn a_browser_file_reads_back_the_same_after_one_import() {
    let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<TITLE>Bookmarks</TITLE><H1>Menu</H1>
<DL><p><DT><H3 PERSONAL_TOOLBAR_FOLDER="TRUE" ADD_DATE="5">Toolbar</H3>
<DL><p><DT><A HREF=" https://a.example/
?x=1&amp;y=2 " ICON="data:image/png;base64,AA">  spaced   out  </A><DD>gone
</DL><p><HR><DT><A HREF="javascript:1">dropped</A></DL><p>"#;
    let (once, _) = imp(html);
    round_trip(&once);
    assert_eq!(
        outline(&once),
        ["0 Toolbar", "1 spaced out <https://a.example/?x=1&y=2>"]
    );
}

#[test]
fn a_tree_of_any_depth_is_written_without_recursion() {
    let mut deep = Folder::default();
    for i in 0..20_000 {
        deep = Folder {
            title: format!("{i}"),
            children: vec![Item::Folder(deep)],
            ..Folder::default()
        };
    }
    let html = export(&deep);
    // Dropping the tree would recurse; the test leaves it.
    std::mem::forget(deep);
    assert_eq!(html.matches("<DL><p>").count(), 20_001);
    let (back, report) = import(html.as_bytes(), Limits::default()).unwrap();
    assert_eq!(report.too_deep, 20_000 - 64);
    assert_eq!(outline(&back).len(), 20_000);
}

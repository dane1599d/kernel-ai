//! Ordinary pages, built here, read to the blocks and links a person sees.

use webtext::{Block, Kind, LIMITS, Link, read};

fn block(kind: Kind, text: &str) -> Block {
    Block {
        kind,
        text: String::from(text),
    }
}

fn link(text: &str, href: &str, host: Option<&str>) -> Link {
    Link {
        text: String::from(text),
        href: String::from(href),
        host: host.map(String::from),
        cut: false,
    }
}

#[test]
fn an_article_reads_to_its_headings_paragraphs_lists_and_cells() {
    let page = read(
        r#"<!DOCTYPE html>
<html><head><title>Kai &amp; the web</title>
<meta charset="utf-8"><link rel="stylesheet" href="a.css">
<style>p { color: red }</style><script>var x = "<p>not text</p>";</script></head>
<body>
<h1>Reading   pages</h1>
<p>A <b>bold</b> and <i>quiet</i>
   paragraph, with an <a href="/docs">inside link</a>.</p>
<p>Caf&eacute; &#8212; 3&nbsp;&lt;&nbsp;4
<ul><li>one<li>two <em>items</em></ul>
<h2>Table</h2>
<table><tr><th>Name<th>Size</tr><tr><td>a.txt<td>3 KB</table>
<pre>line one
  line two</pre>
</body></html>"#,
        &LIMITS,
    )
    .unwrap();
    assert_eq!(page.title, "Kai & the web");
    assert_eq!(
        page.blocks,
        [
            block(Kind::Heading(1), "Reading pages"),
            block(
                Kind::Paragraph,
                "A bold and quiet paragraph, with an inside link."
            ),
            block(Kind::Paragraph, "Café — 3 < 4"),
            block(Kind::Item, "one"),
            block(Kind::Item, "two items"),
            block(Kind::Heading(2), "Table"),
            block(Kind::Cell, "Name"),
            block(Kind::Cell, "Size"),
            block(Kind::Cell, "a.txt"),
            block(Kind::Cell, "3 KB"),
            block(Kind::Paragraph, "line one\nline two"),
        ]
    );
    assert_eq!(page.links, [link("inside link", "/docs", None)]);
    // The style and script were hidden.
    assert_eq!(page.dropped.hidden, 2);
    assert!(!page.cut);
    assert_eq!(
        page.text(),
        "# Reading pages\nA bold and quiet paragraph, with an inside link.\nCafé — 3 < 4\n\
         - one\n- two items\n## Table\n| Name\n| Size\n| a.txt\n| 3 KB\nline one\nline two"
    );
}

#[test]
fn links_carry_the_host_their_href_names() {
    let page = read(
        r#"<p>See <a href="https://Docs.Example.org/start#x">the docs</a>,
<a href="//cdn.example.net/a.js">a file</a>, <a href=page2.html>next</a>,
<a name=anchor>no href</a> and <a href="mailto:me@example.org">mail</a>.</p>"#,
        &LIMITS,
    )
    .unwrap();
    assert_eq!(
        page.links,
        [
            link(
                "the docs",
                "https://Docs.Example.org/start#x",
                Some("docs.example.org")
            ),
            link("a file", "//cdn.example.net/a.js", Some("cdn.example.net")),
            link("next", "page2.html", None),
        ]
    );
    assert_eq!(page.dropped.links_refused, 1);
    assert_eq!(
        page.blocks,
        [block(
            Kind::Paragraph,
            "See the docs, a file, next, no href and mail."
        )]
    );
}

#[test]
fn a_closed_details_shows_only_its_summary() {
    let page = read(
        "<details><summary>More</summary>tucked away</details>\
         <details open><summary>Open</summary>shown</details>",
        &LIMITS,
    )
    .unwrap();
    assert_eq!(
        page.blocks,
        [
            block(Kind::Paragraph, "More"),
            block(Kind::Paragraph, "Open"),
            block(Kind::Paragraph, "shown"),
        ]
    );
    assert_eq!(page.dropped.hidden, 1);
    assert_eq!(page.dropped.hidden_chars, "tuckedaway".len());
}

#[test]
fn misnested_formatting_is_reopened_as_a_browser_reopens_it() {
    let page = read("<p><b>bold<p>still bold</b> plain", &LIMITS).unwrap();
    assert_eq!(
        page.blocks,
        [
            block(Kind::Paragraph, "bold"),
            block(Kind::Paragraph, "still bold plain"),
        ]
    );
    // A link a misnested end tag closes is reopened with its href.
    let page = read(r#"<p><a href="/x">one<p>two</a>"#, &LIMITS).unwrap();
    assert_eq!(
        page.links,
        [link("one", "/x", None), link("two", "/x", None)]
    );
}

#[test]
fn shown_text_beside_hidden_text_is_kept() {
    let page = read(
        r#"<p>a<span style="display:none">x</span>b <span style="color:red">c</span></p>
<p hidden>gone</p><p>d</p>"#,
        &LIMITS,
    )
    .unwrap();
    assert_eq!(
        page.blocks,
        [block(Kind::Paragraph, "ab c"), block(Kind::Paragraph, "d")]
    );
    assert_eq!(page.dropped.hidden, 2);
    assert_eq!(page.dropped.hidden_chars, 5);
}

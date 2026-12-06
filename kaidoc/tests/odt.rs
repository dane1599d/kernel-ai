mod common;

use common::*;
use kaidoc::{Doc, Error, Limits, read_odt};

fn read(styles: &str, body: &str) -> Doc {
    let xml = odt_xml(styles, body);
    read_odt(&[("content.xml", xml.as_bytes())], &Limits::default()).unwrap()
}

const BOLD: &str = r#"<style:style style:name="B" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>"#;
const ITALIC: &str = r#"<style:style style:name="I" style:family="text"><style:text-properties fo:font-style="italic"/></style:style>"#;

#[test]
fn spans_carry_bold_and_italic() {
    let styles = format!(
        "{BOLD}{ITALIC}{}",
        r#"<style:style style:name="BI" style:family="text" style:parent-style-name="B"><style:text-properties fo:font-style="italic"/></style:style>
        <style:style style:name="P" style:family="paragraph"><style:text-properties fo:font-weight="700"/></style:style>"#
    );
    let doc = read(
        &styles,
        r#"<text:p>Plain <text:span text:style-name="B">bold <text:span text:style-name="I">both</text:span></text:span>
        <text:span text:style-name="I">it</text:span> <text:span text:style-name="BI">bi</text:span></text:p>
        <text:p text:style-name="P">all <text:a>link</text:a></text:p>"#,
    );
    assert_eq!(
        doc.blocks,
        vec![
            para(vec![
                plain("Plain "),
                run("bold ", true, false),
                run("both", true, true),
                plain(" "),
                run("it", false, true),
                plain(" "),
                run("bi", true, true),
            ]),
            para(vec![run("all link", true, false)]),
        ]
    );
}

#[test]
fn whitespace_collapses_and_the_explicit_kinds_stay() {
    let doc = read(
        "",
        "<text:p>\n   one \t two<text:s/>x<text:s text:c=\"3\"/>y<text:tab/>z<text:line-break/>w  </text:p>",
    );
    assert_eq!(doc.text(), "one two x   y\tz\nw \n");
}

#[test]
fn headings_have_their_outline_level() {
    let doc = read(
        "",
        r#"<text:h text:outline-level="2">Two</text:h><text:h>One</text:h><text:h text:outline-level="99">Ten</text:h><text:p>body</text:p>"#,
    );
    assert_eq!(
        doc.blocks,
        vec![
            heading(2, "Two"),
            heading(1, "One"),
            heading(10, "Ten"),
            text("body")
        ]
    );
}

#[test]
fn lists_nest_and_take_their_kind_from_the_list_style() {
    let styles = r#"<text:list-style style:name="L1"><text:list-level-style-bullet text:level="1"/><text:list-level-style-number text:level="2"/></text:list-style>
        <text:list-style style:name="N"><text:list-level-style-number text:level="1"/></text:list-style>"#;
    let doc = read(
        styles,
        r#"<text:list text:style-name="L1"><text:list-item><text:p>a</text:p>
        <text:list><text:list-item><text:p>b</text:p></text:list-item></text:list></text:list-item></text:list>
        <text:list text:style-name="N"><text:list-item><text:p>c</text:p></text:list-item></text:list>
        <text:list><text:list-item><text:p>d</text:p></text:list-item></text:list><text:p>e</text:p>"#,
    );
    assert_eq!(
        doc.blocks,
        vec![
            item(0, false, "a"),
            item(1, true, "b"),
            item(0, true, "c"),
            item(0, false, "d"),
            text("e"),
        ]
    );
}

#[test]
fn tables_nest_and_a_cell_in_a_list_is_not_an_item() {
    let doc = read(
        "",
        r#"<text:list><text:list-item><table:table>
        <table:table-header-rows><table:table-row><table:table-cell><text:p>h</text:p></table:table-cell>
        <table:covered-table-cell><text:p>hidden</text:p></table:covered-table-cell></table:table-row></table:table-header-rows>
        <table:table-row><table:table-cell table:number-columns-repeated="1000000000"><text:p>a</text:p></table:table-cell>
        <table:table-cell><table:table><table:table-row><table:table-cell><text:p>deep</text:p></table:table-cell></table:table-row></table:table></table:table-cell>
        </table:table-row></table:table></text:list-item></text:list>"#,
    );
    assert_eq!(
        doc.blocks,
        vec![table(vec![
            vec![vec![text("h")]],
            vec![vec![text("a")], vec![table(vec![vec![vec![text("deep")]]])],],
        ])]
    );
}

#[test]
fn notes_comments_changes_and_text_boxes_are_not_read() {
    let doc = read(
        "",
        r#"<text:tracked-changes><text:changed-region><text:deletion><text:p>deleted</text:p></text:deletion></text:changed-region></text:tracked-changes>
        <text:p>kept<text:note text:note-class="footnote"><text:note-body><text:p>note</text:p></text:note-body></text:note>
        <office:annotation><text:p>comment</text:p></office:annotation>
        <draw:frame><draw:text-box><text:p>box</text:p></draw:text-box></draw:frame> on</text:p>"#,
    );
    assert_eq!(doc.blocks, vec![text("kept on")]);
}

#[test]
fn styles_xml_supplies_named_styles() {
    let content = odt_xml(
        "",
        r#"<text:p><text:span text:style-name="Strong">s</text:span></text:p>"#,
    );
    let styles = r#"<?xml version="1.0"?><office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
        xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
        <office:styles><style:style style:name="Strong" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style></office:styles></office:document-styles>"#;
    let parts: [(&str, &[u8]); 3] = [
        ("content.xml", content.as_bytes()),
        ("styles.xml", styles.as_bytes()),
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
    ];
    let doc = read_odt(&parts, &Limits::default()).unwrap();
    assert_eq!(doc.blocks, vec![para(vec![run("s", true, false)])]);
}

#[test]
fn other_kinds_of_file_and_a_missing_part_are_named() {
    let content = odt_xml("", "<text:p>x</text:p>");
    let sheet = content.replace("office:text", "office:spreadsheet");
    assert_eq!(
        read_odt(&[("content.xml", sheet.as_bytes())], &Limits::default()),
        Err(Error::Unsupported("not a text document"))
    );
    let parts: [(&str, &[u8]); 2] = [
        ("content.xml", content.as_bytes()),
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.spreadsheet",
        ),
    ];
    assert_eq!(
        read_odt(&parts, &Limits::default()),
        Err(Error::Unsupported("not a text document"))
    );
    let empty: [(&str, &[u8]); 0] = [];
    assert_eq!(
        read_odt(&empty, &Limits::default()),
        Err(Error::Missing("content.xml"))
    );
    let wrong =
        r#"<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"/>"#;
    let err = read_odt(&[("content.xml", wrong.as_bytes())], &Limits::default());
    assert!(matches!(err, Err(Error::Malformed(_))), "{err:?}");
}

#[test]
fn a_drawing_shape_with_text_is_skipped_not_fatal() {
    let doc = read(
        "",
        r#"<text:p>a<draw:custom-shape><text:p>in a shape</text:p></draw:custom-shape>b<draw:g><draw:rect><text:p>r</text:p></draw:rect></draw:g>c</text:p><text:p>d</text:p>"#,
    );
    assert_eq!(doc.blocks, vec![text("abc"), text("d")]);
}

#[test]
fn out_of_range_numbers_saturate_instead_of_falling_back() {
    let doc = read(
        "",
        r#"<text:h text:outline-level="99999999999999999999999">x</text:h><text:h text:outline-level="300">y</text:h><text:h text:outline-level="-3">z</text:h>
        <text:p>a<text:s text:c="99999999999999999999999"/>b</text:p>"#,
    );
    assert_eq!(doc.blocks[0], heading(10, "x"));
    assert_eq!(doc.blocks[1], heading(10, "y"));
    assert_eq!(doc.blocks[2], heading(1, "z"));
    assert_eq!(doc.text().lines().last().unwrap().len(), 4098);
}

#[test]
fn a_list_header_is_not_an_item_and_levels_past_ten_are_not_numbered() {
    let levels: String = (1..=12)
        .map(|i| format!(r#"<text:list-level-style-number text:level="{i}"/>"#))
        .collect();
    let styles = format!(r#"<text:list-style style:name="N">{levels}</text:list-style>"#);
    let nest = |n: usize, inner: &str| {
        let open = r#"<text:list-item><text:list>"#.repeat(n - 1);
        let close = "</text:list></text:list-item>".repeat(n - 1);
        format!(
            r#"<text:list text:style-name="N">{open}<text:list-item>{inner}</text:list-item>{close}</text:list>"#
        )
    };
    let body = format!(
        r#"<text:list text:style-name="N"><text:list-header><text:p>head</text:p></text:list-header><text:list-item><text:p>one</text:p></text:list-item></text:list>{}{}"#,
        nest(10, "<text:p>ten</text:p>"),
        nest(11, "<text:p>eleven</text:p>"),
    );
    let doc = read(&styles, &body);
    assert_eq!(doc.blocks[0], text("head"));
    assert_eq!(doc.blocks[1], item(0, true, "one"));
    assert_eq!(doc.blocks[2], item(9, true, "ten"));
    assert_eq!(doc.blocks[3], item(10, false, "eleven"));
}

#[test]
fn a_name_over_the_cap_names_nothing() {
    let long = "x".repeat(300);
    let styles = format!(
        r#"<style:style style:name="{long}"><style:text-properties fo:font-weight="bold"/></style:style>"#
    );
    let doc = read(
        &styles,
        &format!(r#"<text:p text:style-name="{long}">t</text:p>"#),
    );
    assert_eq!(doc.blocks, vec![text("t")]);
}

#[test]
fn long_values_in_skipped_shapes_do_not_fail_the_document() {
    let path = "M0,0 L1,1 ".repeat(1000);
    let points = "0,0 1,1 ".repeat(1500);
    let body = format!(
        r#"<text:p>a<draw:custom-shape><draw:enhanced-geometry xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" svg:d="{path}" draw:points="{points}"/></draw:custom-shape>b</text:p>"#
    );
    assert!(path.len() > 4096 && points.len() > 4096);
    let doc = read("", &body);
    assert_eq!(doc.blocks, vec![text("ab")]);
}

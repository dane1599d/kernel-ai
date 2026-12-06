mod common;

use common::*;
use kaidoc::{Doc, Error, Limits, read_docx};

fn read(body: &str) -> Doc {
    let xml = docx_xml(body);
    read_docx(&[("word/document.xml", xml.as_bytes())], &Limits::default()).unwrap()
}

fn read_with(body: &str, numbering: &str, styles: &str) -> Doc {
    let xml = docx_xml(body);
    let parts: [(&str, &[u8]); 3] = [
        ("word/document.xml", xml.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
    ];
    read_docx(&parts, &Limits::default()).unwrap()
}

#[test]
fn runs_carry_bold_and_italic_and_merge_when_alike() {
    let doc = read(
        r#"<w:p><w:r><w:t>Hello </w:t></w:r><w:r><w:t>there, </w:t></w:r>
        <w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r>
        <w:r><w:rPr><w:i/><w:b w:val="0"/></w:rPr><w:t xml:space="preserve"> it</w:t></w:r>
        <w:r><w:rPr><w:b/><w:i w:val="true"/></w:rPr><w:t>both</w:t></w:r></w:p>"#,
    );
    assert_eq!(
        doc.blocks,
        vec![para(vec![
            plain("Hello there, "),
            run("bold", true, false),
            run(" it", false, true),
            run("both", true, true),
        ])]
    );
}

#[test]
fn tabs_breaks_entities_and_cdata_are_text() {
    let doc = read(
        r#"<w:p><w:r><w:t>a &amp; b &lt;c&gt; &#x41;&#66;</w:t><w:tab/><w:t><![CDATA[<raw>]]></w:t>
        <w:br/><w:br w:type="page"/><w:t>d</w:t></w:r></w:p>"#,
    );
    assert_eq!(doc.text(), "a & b <c> AB\t<raw>\nd\n");
}

#[test]
fn headings_by_style_name_style_id_and_outline_level() {
    let styles = word_part(
        "styles",
        r#"<w:style w:type="paragraph" w:styleId="Kopf"><w:name w:val="Heading 2"/></w:style>
        <w:style w:type="paragraph" w:styleId="Big"><w:name w:val="Big"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
        <w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
    );
    let body = r#"
        <w:p><w:pPr><w:pStyle w:val="Kopf"/></w:pPr><w:r><w:t>two</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Big"/></w:pPr><w:r><w:t>one</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Normal"/><w:outlineLvl w:val="3"/></w:pPr><w:r><w:t>four</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r><w:t>body</w:t></w:r></w:p>"#;
    let doc = read_with(body, &word_part("numbering", ""), &styles);
    assert_eq!(
        doc.blocks,
        vec![
            heading(2, "two"),
            heading(1, "one"),
            heading(4, "four"),
            text("body")
        ]
    );
    // No styles part: Word's own ids still name their levels.
    let doc = read(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="Heading10"/></w:pPr><w:r><w:t>y</w:t></w:r></w:p>"#,
    );
    assert_eq!(doc.blocks, vec![heading(3, "x"), text("y")]);
}

#[test]
fn list_items_know_their_level_and_whether_they_are_numbered() {
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl>
        <w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
        <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="lowerRoman"/></w:lvl></w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
        <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#,
    );
    let li = |id: u32, lvl: u32, t: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{lvl}"/><w:numId w:val="{id}"/></w:numPr></w:pPr><w:r><w:t>{t}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        li(1, 0, "dot"),
        li(1, 1, "one"),
        li(2, 0, "i"),
        li(0, 0, "none"),
        li(9, 0, "unknown"),
    ]
    .concat();
    let doc = read_with(&body, &numbering, &word_part("styles", ""));
    assert_eq!(
        doc.blocks,
        vec![
            item(0, false, "dot"),
            item(1, true, "one"),
            item(0, true, "i"),
            text("none"),
            item(0, false, "unknown"),
        ]
    );
}

#[test]
fn tables_hold_paragraphs_and_tables() {
    let cell = |t: &str| format!(r#"<w:tc><w:tcPr/><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>"#);
    let inner = format!("<w:tbl><w:tr>{}</w:tr></w:tbl><w:p/>", cell("deep"));
    let doc = read(&format!(
        r#"<w:p><w:r><w:t>before</w:t></w:r></w:p>
        <w:tbl><w:tblPr/><w:tblGrid/><w:tr>{}{}</w:tr><w:tr>{}<w:tc>{inner}</w:tc></w:tr></w:tbl>
        <w:p><w:r><w:t>after</w:t></w:r></w:p>"#,
        cell("a"),
        cell("b"),
        cell("c"),
    ));
    assert_eq!(
        doc.blocks,
        vec![
            text("before"),
            table(vec![
                vec![vec![text("a")], vec![text("b")]],
                vec![
                    vec![text("c")],
                    vec![table(vec![vec![vec![text("deep")]]]), para(vec![])],
                ],
            ]),
            text("after"),
        ]
    );
    assert_eq!(doc.text(), "before\na\tb\nc\tdeep\nafter\n");
}

#[test]
fn deletions_text_boxes_and_fallbacks_are_not_read() {
    let doc = read(
        r#"<w:p><w:r><w:t>kept</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del>
        <w:ins><w:r><w:t> added</w:t></w:r></w:ins>
        <w:hyperlink><w:r><w:t> link</w:t></w:r></w:hyperlink>
        <w:r><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
        <mc:Choice><w:txbxContent><w:p><w:r><w:t>in a box</w:t></w:r></w:p></w:txbxContent></mc:Choice>
        <mc:Fallback><w:p><w:r><w:t>fallback</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent></w:r></w:p>"#,
    );
    assert_eq!(doc.blocks, vec![text("kept added link")]);
}

#[test]
fn the_prefix_is_the_documents_to_choose() {
    let xml = r#"<doc:document xmlns:doc="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
        xmlns:w="urn:not-word"><doc:body><w:p><w:r><w:t>not word's</w:t></w:r></w:p>
        <doc:p><doc:r><doc:t>word's</doc:t></doc:r></doc:p></doc:body></doc:document>"#;
    let doc = read_docx(&[("word/document.xml", xml.as_bytes())], &Limits::default()).unwrap();
    assert_eq!(doc.blocks, vec![text("word's")]);
}

#[test]
fn a_missing_main_part_or_the_wrong_root_is_named() {
    let empty: [(&str, &[u8]); 0] = [];
    assert_eq!(
        read_docx(&empty, &Limits::default()),
        Err(Error::Missing("word/document.xml"))
    );
    let xml = r#"<html/>"#;
    let err = read_docx(&[("word/document.xml", xml.as_bytes())], &Limits::default());
    assert!(matches!(err, Err(Error::Malformed(_))), "{err:?}");
}

#[test]
fn a_style_can_carry_the_list() {
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
        <w:num w:numId="5"><w:abstractNumId w:val="0"/></w:num>"#,
    );
    let styles = word_part(
        "styles",
        r#"<w:style w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:pPr><w:numPr><w:numId w:val="5"/></w:numPr></w:pPr></w:style>
        <w:style w:styleId="Deep"><w:name w:val="Deep"/><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="5"/></w:numPr></w:pPr></w:style>
        <w:style w:styleId="Off"><w:name w:val="Off"/><w:pPr><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr></w:style>"#,
    );
    let p = |style: &str, extra: &str, t: &str| {
        format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/>{extra}</w:pPr><w:r><w:t>{t}</w:t></w:r></w:p>"#
        )
    };
    let body = [
        p("ListBullet", "", "a"),
        p("Deep", "", "b"),
        p(
            "ListBullet",
            r#"<w:numPr><w:ilvl w:val="1"/></w:numPr>"#,
            "c",
        ),
        p(
            "ListBullet",
            r#"<w:numPr><w:ilvl w:val="99999999999"/><w:numId w:val="5"/></w:numPr>"#,
            "d",
        ),
        p("Off", "", "e"),
    ]
    .concat();
    let doc = read_with(&body, &numbering, &styles);
    assert_eq!(
        doc.blocks,
        vec![
            item(0, false, "a"),
            item(1, true, "b"),
            item(1, true, "c"),
            item(8, false, "d"),
            text("e"),
        ]
    );
}

#[test]
fn a_heading_in_a_numbered_style_is_a_heading_and_an_item() {
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
        <w:num w:numId="3"><w:abstractNumId w:val="0"/></w:num>"#,
    );
    let styles = word_part(
        "styles",
        r#"<w:style w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr></w:style>"#,
    );
    let body =
        r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>"#;
    let doc = read_with(body, &numbering, &styles);
    assert_eq!(
        doc.blocks,
        vec![kaidoc::Block::Para(kaidoc::Para {
            heading: Some(2),
            item: Some(kaidoc::Item {
                level: 1,
                ordered: true
            }),
            runs: vec![plain("Intro")],
        })]
    );
}

#[test]
fn a_tracked_change_to_a_styles_numbering_does_not_win() {
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>
        <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#,
    );
    let styles = word_part(
        "styles",
        r#"<w:style w:styleId="L"><w:name w:val="L"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr>
        <w:pPrChange><w:pPr><w:numPr><w:numId w:val="0"/></w:numPr><w:outlineLvl w:val="2"/></w:pPr></w:pPrChange></w:pPr></w:style>"#,
    );
    let body = r#"<w:p><w:pPr><w:pStyle w:val="L"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p>"#;
    let doc = read_with(body, &numbering, &styles);
    assert_eq!(doc.blocks, vec![item(0, false, "x")]);
}

#[test]
fn a_long_style_id_names_no_style_and_costs_nothing_per_properties() {
    let id = format!("heading{}1", " ".repeat(4088));
    let xml = docx_xml(&format!(
        r#"<w:p><w:pPr><w:pStyle w:val="{id}"/></w:pPr>{}<w:r><w:t>x</w:t></w:r></w:p>"#,
        "<w:pPr/>".repeat(50_000)
    ));
    let doc = read_docx(&[("word/document.xml", xml.as_bytes())], &Limits::default()).unwrap();
    assert_eq!(doc.blocks, vec![text("x")]);
}

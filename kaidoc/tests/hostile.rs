//! Files meant to hurt: expansion, nesting, size, cuts and damage. None may
//! panic, hang or grow without bound; each is a named error or a model.

mod common;

use common::*;
use kaidoc::{Error, Limits, read_docx, read_odt};

fn docx_with(xml: &str, limits: &Limits) -> Result<kaidoc::Doc, Error> {
    read_docx(&[("word/document.xml", xml.as_bytes())], limits)
}

fn odt_with(xml: &str, limits: &Limits) -> Result<kaidoc::Doc, Error> {
    read_odt(&[("content.xml", xml.as_bytes())], limits)
}

const LAUGHS: &str = r#"<!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol1 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;"><!ENTITY lol2 "&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;">]>"#;

#[test]
fn entity_declarations_are_refused_in_every_part() {
    let doc = docx_xml("<w:p><w:r><w:t>&lol2;</w:t></w:r></w:p>")
        .replace("<w:document", &format!("{LAUGHS}<w:document"));
    assert_eq!(docx_with(&doc, &Limits::default()), Err(Error::Doctype));
    let doc = odt_xml("", "<text:p>&lol2;</text:p>").replace(
        "<office:document-content",
        &format!("{LAUGHS}<office:document-content"),
    );
    assert_eq!(odt_with(&doc, &Limits::default()), Err(Error::Doctype));
    // Nor in the parts that only supply names.
    let main = docx_xml("");
    for part in ["word/numbering.xml", "word/styles.xml"] {
        let bad = format!("{LAUGHS}<w:x {W}/>");
        let parts: [(&str, &[u8]); 2] = [
            ("word/document.xml", main.as_bytes()),
            (part, bad.as_bytes()),
        ];
        assert_eq!(
            read_docx(&parts, &Limits::default()),
            Err(Error::Doctype),
            "{part}"
        );
    }
    let content = odt_xml("", "");
    let parts: [(&str, &[u8]); 2] = [
        ("content.xml", content.as_bytes()),
        ("styles.xml", LAUGHS.as_bytes()),
    ];
    assert_eq!(read_odt(&parts, &Limits::default()), Err(Error::Doctype));
}

#[test]
fn undeclared_entities_do_not_expand_either() {
    let xml = docx_xml("<w:p><w:r><w:t>&lol2;</w:t></w:r></w:p>");
    assert_eq!(docx_with(&xml, &Limits::default()), Err(Error::BadEntity));
}

#[test]
fn nesting_is_capped_for_elements_and_for_tables() {
    let deep = format!("{}{}", "<w:sdt>".repeat(500), "</w:sdt>".repeat(500));
    assert_eq!(
        docx_with(&docx_xml(&deep), &Limits::default()),
        Err(Error::TooBig("depth"))
    );
    let tables = format!(
        "{}{}",
        "<w:tbl><w:tr><w:tc>".repeat(200),
        "</w:tc></w:tr></w:tbl>".repeat(200)
    );
    assert_eq!(
        docx_with(&docx_xml(&tables), &Limits::default()),
        Err(Error::TooBig("depth"))
    );
    let lists = format!(
        "{}{}",
        "<text:list><text:list-item>".repeat(300),
        "</text:list-item></text:list>".repeat(300)
    );
    assert_eq!(
        odt_with(&odt_xml("", &lists), &Limits::default()),
        Err(Error::TooBig("depth"))
    );
    // Within the ceiling it reads, and drops, without recursion trouble.
    let some = format!(
        "{}{}",
        "<w:tbl><w:tr><w:tc>".repeat(30),
        "<w:p/></w:tc></w:tr></w:tbl>".repeat(30)
    );
    assert!(docx_with(&docx_xml(&some), &Limits::default()).is_ok());
}

#[test]
fn parts_paragraphs_cells_and_text_have_ceilings() {
    let limits = Limits {
        max_part: 200,
        ..Limits::default()
    };
    let big = docx_xml(&"<w:p/>".repeat(100));
    assert_eq!(docx_with(&big, &limits), Err(Error::TooBig("part")));
    let limits = Limits {
        max_paragraphs: 10,
        ..Limits::default()
    };
    assert!(docx_with(&docx_xml(&"<w:p/>".repeat(10)), &limits).is_ok());
    assert_eq!(
        docx_with(&docx_xml(&"<w:p/>".repeat(11)), &limits),
        Err(Error::TooBig("paragraphs"))
    );
    assert_eq!(
        odt_with(&odt_xml("", &"<text:p/>".repeat(11)), &limits),
        Err(Error::TooBig("paragraphs"))
    );
    let limits = Limits {
        max_cells: 10,
        ..Limits::default()
    };
    let row = "<w:tr><w:tc/><w:tc/><w:tc/></w:tr>";
    assert!(
        docx_with(
            &docx_xml(&format!("<w:tbl>{}</w:tbl>", row.repeat(2))),
            &limits
        )
        .is_ok()
    );
    assert_eq!(
        docx_with(
            &docx_xml(&format!("<w:tbl>{}</w:tbl>", row.repeat(3))),
            &limits
        ),
        Err(Error::TooBig("cells"))
    );
    let rows = "<table:table-row/>".repeat(11);
    assert_eq!(
        odt_with(
            &odt_xml("", &format!("<table:table>{rows}</table:table>")),
            &limits
        ),
        Err(Error::TooBig("cells"))
    );
    let limits = Limits {
        max_text: 20,
        ..Limits::default()
    };
    let words = "<w:p><w:r><w:t>0123456789</w:t></w:r></w:p>".repeat(3);
    assert_eq!(
        docx_with(&docx_xml(&words), &limits),
        Err(Error::TooBig("text"))
    );
}

#[test]
fn a_huge_count_of_spaces_or_cells_costs_only_what_is_there() {
    let xml = odt_xml(
        "",
        r#"<text:p>a<text:s text:c="4294967295"/>b</text:p><table:table><table:table-row table:number-rows-repeated="999999999"><table:table-cell table:number-columns-repeated="999999999"/></table:table-row></table:table>"#,
    );
    let doc = odt_with(&xml, &Limits::default()).unwrap();
    assert_eq!(doc.text().len(), 4096 + 2 + 2);
    let tight = Limits {
        max_text: 1000,
        ..Limits::default()
    };
    assert_eq!(odt_with(&xml, &tight), Err(Error::TooBig("text")));
}

#[test]
fn bad_structure_is_named() {
    let l = Limits::default();
    assert_eq!(
        docx_with(&docx_xml("<w:p></w:r>"), &l),
        Err(Error::Mismatched)
    );
    assert_eq!(docx_with(&docx_xml("<w:p>"), &l), Err(Error::Mismatched));
    assert_eq!(
        docx_with(&format!("<w:document {W}/>x"), &l).err(),
        Some(Error::Malformed("text outside the root element"))
    );
    assert!(matches!(
        docx_with(&docx_xml("<w:p><w:p/></w:p>"), &l),
        Err(Error::Malformed(_))
    ));
    assert!(matches!(
        docx_with(&docx_xml("<w:tbl><w:p/></w:tbl>"), &l),
        Err(Error::Malformed(_))
    ));
    assert!(matches!(
        docx_with(&docx_xml("<w:tc/>"), &l),
        Err(Error::Malformed(_))
    ));
    assert!(matches!(
        docx_with(&docx_xml("<w:p><w:tbl/></w:p>"), &l),
        Err(Error::Malformed(_))
    ));
    assert!(matches!(
        odt_with(&odt_xml("", "<text:p><text:p/></text:p>"), &l),
        Err(Error::Malformed(_))
    ));
    assert_eq!(docx_with("", &l), Err(Error::Truncated));
    assert_eq!(odt_with("<?xml version='1.0'?>", &l), Err(Error::Truncated));
}

#[test]
fn bad_utf8_is_named_in_any_part() {
    let l = Limits::default();
    let mut xml = docx_xml("<w:p><w:r><w:t>x</w:t></w:r></w:p>").into_bytes();
    let at = xml.windows(4).position(|w| w == b">x</").unwrap() + 1;
    xml[at] = 0xFF;
    assert_eq!(
        read_docx(&[("word/document.xml", &xml[..])], &l),
        Err(Error::BadUtf8)
    );
    let good = docx_xml("");
    let parts: [(&str, &[u8]); 2] = [
        ("word/document.xml", good.as_bytes()),
        ("word/styles.xml", b"<w:styles \xC3\x28/>"),
    ];
    assert_eq!(read_docx(&parts, &l), Err(Error::BadUtf8));
    let content = odt_xml("", "");
    let parts: [(&str, &[u8]); 2] = [
        ("content.xml", content.as_bytes()),
        ("mimetype", b"\xFF\xFE"),
    ];
    assert_eq!(read_odt(&parts, &l), Err(Error::BadUtf8));
}

/// A document with every feature, and a multi-byte character to cut through.
fn samples() -> (String, String) {
    let docx = docx_xml(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Überschrift</w:t></w:r></w:p>
        <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>x &amp; y</w:t></w:r></w:p>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>日本</w:t><w:tab/></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    let odt = odt_xml(
        r#"<style:style style:name="B" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>"#,
        r#"<text:h text:outline-level="1">Überschrift</text:h><text:list><text:list-item><text:p>a<text:span text:style-name="B">日本</text:span></text:p></text:list-item></text:list>
        <table:table><table:table-row><table:table-cell><text:p>c<text:s/></text:p></table:table-cell></table:table-row></table:table>"#,
    );
    (docx, odt)
}

#[test]
fn every_cut_of_a_document_is_an_error_and_never_a_panic() {
    let (docx, odt) = samples();
    let l = Limits::default();
    assert!(docx_with(&docx, &l).is_ok() && odt_with(&odt, &l).is_ok());
    for at in 0..docx.len() {
        let cut = &docx.as_bytes()[..at];
        assert!(
            read_docx(&[("word/document.xml", cut)], &l).is_err(),
            "docx cut at {at}"
        );
    }
    for at in 0..odt.len() {
        let cut = &odt.as_bytes()[..at];
        assert!(
            read_odt(&[("content.xml", cut)], &l).is_err(),
            "odt cut at {at}"
        );
    }
}

#[test]
fn damaged_documents_never_panic() {
    let (docx, odt) = samples();
    let l = Limits {
        max_part: 1 << 16,
        ..Limits::default()
    };
    let bytes = [
        b'<', b'>', b'&', b'"', b'\'', b'/', b';', 0xFF, 0x00, b'-', b'!', b'?',
    ];
    for (xml, is_docx) in [(docx.as_bytes(), true), (odt.as_bytes(), false)] {
        for at in 0..xml.len() {
            for b in bytes {
                let mut copy = xml.to_vec();
                copy[at] = b;
                let _ = match is_docx {
                    true => read_docx(&[("word/document.xml", &copy[..])], &l),
                    false => read_odt(&[("content.xml", &copy[..])], &l),
                };
            }
            // And with the byte gone.
            let mut copy = xml.to_vec();
            copy.remove(at);
            let _ = match is_docx {
                true => read_docx(&[("word/document.xml", &copy[..])], &l),
                false => read_odt(&[("content.xml", &copy[..])], &l),
            };
        }
    }
}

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
        Err(Error::TooBig("table depth"))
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
    // A caller who allows deeper elements still gets no deeper tables.
    let wide = Limits {
        max_depth: 100_000,
        ..Limits::default()
    };
    let tables = |n: usize| {
        let inner =
            "<w:tbl><w:tr><w:tc>".repeat(n) + "<w:p/>" + &"</w:tc></w:tr></w:tbl>".repeat(n);
        docx_xml(&inner)
    };
    assert!(docx_with(&tables(32), &wide).is_ok());
    assert_eq!(
        docx_with(&tables(33), &wide),
        Err(Error::TooBig("table depth"))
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

/// Every part of a document that carries a name or a number.
fn side_parts() -> (String, String, String) {
    let numbering = word_part(
        "numbering",
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#,
    );
    let styles = word_part(
        "styles",
        r#"<w:style w:type="paragraph" w:styleId="H"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
    );
    let odf_styles = r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><office:styles><style:style style:name="S" style:parent-style-name="T"><style:text-properties fo:font-weight="bold"/></style:style><text:list-style style:name="L"><text:list-level-style-number text:level="1"/></text:list-style></office:styles></office:document-styles>"#;
    (numbering, styles, odf_styles.into())
}

#[test]
fn damaged_documents_never_panic() {
    let (docx, odt) = samples();
    let (numbering, styles, odf_styles) = side_parts();
    let l = Limits {
        max_part: 1 << 16,
        ..Limits::default()
    };
    let read_all = |kind: usize, copy: &[u8]| {
        // The damaged part among the sound ones.
        let (d, o, n, s, os) = (
            docx.as_bytes(),
            odt.as_bytes(),
            numbering.as_bytes(),
            styles.as_bytes(),
            odf_styles.as_bytes(),
        );
        let _ = match kind {
            0 => read_docx(
                &[
                    ("word/document.xml", copy),
                    ("word/numbering.xml", n),
                    ("word/styles.xml", s),
                ],
                &l,
            ),
            1 => read_docx(
                &[
                    ("word/document.xml", d),
                    ("word/numbering.xml", copy),
                    ("word/styles.xml", s),
                ],
                &l,
            ),
            2 => read_docx(
                &[
                    ("word/document.xml", d),
                    ("word/numbering.xml", n),
                    ("word/styles.xml", copy),
                ],
                &l,
            ),
            3 => read_odt(
                &[
                    ("content.xml", copy),
                    ("styles.xml", os),
                    ("mimetype", b"application/vnd.oasis.opendocument.text"),
                ],
                &l,
            ),
            4 => read_odt(&[("content.xml", o), ("styles.xml", copy)], &l),
            _ => read_odt(&[("content.xml", o), ("mimetype", copy)], &l),
        };
    };
    let sources = [
        docx.as_bytes(),
        numbering.as_bytes(),
        styles.as_bytes(),
        odt.as_bytes(),
        odf_styles.as_bytes(),
        b"application/vnd.oasis.opendocument.text",
    ];
    for (kind, xml) in sources.into_iter().enumerate() {
        for at in 0..xml.len() {
            let mut copy = xml.to_vec();
            // Every byte value in every place.
            for b in 0..=255u8 {
                copy[at] = b;
                read_all(kind, &copy);
            }
            // The byte gone, and the part cut here.
            let mut gone = xml.to_vec();
            gone.remove(at);
            read_all(kind, &gone);
            read_all(kind, &xml[..at]);
        }
    }
}

#[test]
fn a_long_mimetype_is_held_to_the_part_ceiling() {
    let content = odt_xml("", "");
    let long = "t".repeat(300);
    let limits = Limits {
        max_part: 200,
        ..Limits::default()
    };
    let parts: [(&str, &[u8]); 2] = [
        ("content.xml", content.as_bytes()),
        ("mimetype", long.as_bytes()),
    ];
    assert_eq!(read_odt(&parts, &limits), Err(Error::TooBig("part")));
}

#![allow(dead_code)]

use kaidoc::{Block, Cell, Item, Para, Run, Table};

pub const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const ODF: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#;

/// A `word/document.xml` around `body`.
pub fn docx_xml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W}><w:body>{body}</w:body></w:document>"#
    )
}

/// A `word/numbering.xml` (or `styles.xml`) around `inner`.
pub fn word_part(root: &str, inner: &str) -> String {
    format!(r#"<?xml version="1.0"?><w:{root} {W}>{inner}</w:{root}>"#)
}

/// An ODF `content.xml`: `styles` in the automatic styles, `body` in the text.
pub fn odt_xml(styles: &str, body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {ODF} office:version="1.3"><office:automatic-styles>{styles}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    )
}

pub fn run(text: &str, bold: bool, italic: bool) -> Run {
    Run {
        text: text.into(),
        bold,
        italic,
    }
}

pub fn plain(text: &str) -> Run {
    run(text, false, false)
}

pub fn para(runs: Vec<Run>) -> Block {
    Block::Para(Para {
        heading: None,
        item: None,
        runs,
    })
}

pub fn text(t: &str) -> Block {
    para(vec![plain(t)])
}

pub fn heading(level: u8, t: &str) -> Block {
    Block::Para(Para {
        heading: Some(level),
        item: None,
        runs: vec![plain(t)],
    })
}

pub fn item(level: u8, ordered: bool, t: &str) -> Block {
    Block::Para(Para {
        heading: None,
        item: Some(Item { level, ordered }),
        runs: vec![plain(t)],
    })
}

pub fn table(rows: Vec<Vec<Vec<Block>>>) -> Block {
    Block::Table(Table {
        rows: rows
            .into_iter()
            .map(|r| r.into_iter().map(|blocks| Cell { blocks }).collect())
            .collect(),
    })
}

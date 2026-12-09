//! Memory bounds, counted per thread by testkit's allocator: what a workbook
//! costs is its cells and its text, held to the ceilings, never what its
//! markup claims or how many empty cells it has.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaisheet::{Cell, Error, Limits, read};

#[test]
fn empty_cells_cost_nothing_to_hold() {
    let full: String = "<c/>".repeat(16_384);
    let rows: String = (0..61).map(|_| format!("<row>{full}</row>")).collect();
    let f = one(&rows);
    let (r, peak) =
        hostile::peak_alloc(|| read(&f, &Limits::default()).map(|w| w.sheets[0].cells.len()));
    assert_eq!(r, Ok(0));
    assert!(peak < 16 << 10, "{peak} bytes");
    // Past the cap it stops where it is.
    let rows: String = (0..70).map(|_| format!("<row>{full}</row>")).collect();
    let f = one(&rows);
    let (r, peak) = hostile::peak_alloc(|| read(&f, &Limits::default()).err());
    assert_eq!(r, Some(Error::TooBig("cells")));
    assert!(peak < 16 << 10, "{peak} bytes");
}

#[test]
fn cells_cost_their_size_and_a_vector_growing() {
    let n = 100_000usize;
    let rows: String = (1..=n)
        .map(|i| format!(r#"<row r="{i}"><c r="A{i}"><v>{i}</v></c></row>"#))
        .collect();
    let f = one(&rows);
    let (r, peak) =
        hostile::peak_alloc(|| read(&f, &Limits::default()).map(|w| w.sheets[0].cells.len()));
    assert_eq!(r, Ok(n));
    let cell = std::mem::size_of::<Cell>();
    assert!(peak < n * cell * 3, "{peak} bytes for {n} cells of {cell}");
    assert!(peak > n * cell, "{peak} bytes");
}

#[test]
fn copies_of_one_big_string_stop_at_the_text_cap() {
    let big = "x".repeat(1 << 20);
    let rows: String = (1..=5000)
        .map(|i| format!(r#"<row r="{i}"><c r="A{i}" t="s"><v>0</v></c></row>"#))
        .collect();
    let f = one(&rows).add("xl/sharedStrings.xml", &strings(&[&big]));
    let cap = 4 << 20;
    let l = Limits {
        max_text: cap,
        ..Limits::default()
    };
    let (r, peak) = hostile::peak_alloc(|| read(&f, &l).err());
    assert_eq!(r, Some(Error::TooBig("text")));
    // The table's string, and three copies, and a little.
    assert!(peak < cap + (256 << 10), "{peak} bytes");
}

#[test]
fn nesting_a_million_deep_costs_nothing() {
    let deep = format!("{}{}", "<x>".repeat(1_000_000), "</x>".repeat(1_000_000));
    let f = book(&[("S", sheet("", &deep))]);
    let (r, peak) = hostile::peak_alloc(|| read(&f, &Limits::default()).err());
    assert_eq!(r, Some(Error::Xml(kaidoc::Error::TooBig("depth"))));
    assert!(peak < 64 << 10, "{peak} bytes");
}

#[test]
fn a_part_is_never_copied_whole() {
    // A 20 MiB part of one long text: held only as the cell's text.
    let text = "y".repeat(20 << 20);
    let f = one(&format!(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>{text}</t></is></c></row>"#
    ));
    let (r, peak) = hostile::peak_alloc(|| read(&f, &Limits::default()).map(|w| w.sheets.len()));
    assert_eq!(r, Ok(1));
    // The string grows by doubling from one push of the whole text.
    assert!(peak < 3 * text.len(), "{peak} bytes");
}

#[test]
fn a_million_cell_formats_against_the_last_custom_format_are_not_a_million_searches() {
    // 5000 custom formats (the ceiling) and a million cell formats that all
    // name the last: a linear search per format is five billion compares.
    let fmts: String = (0..5000)
        .map(|i| format!(r#"<numFmt numFmtId="{}" formatCode="0.00"/>"#, 164 + i))
        .collect();
    let xfs = r#"<xf numFmtId="5163"/>"#.repeat(1_000_000);
    let st = format!(
        r#"<styleSheet xmlns="{NS}"><numFmts>{fmts}</numFmts><cellXfs>{xfs}</cellXfs></styleSheet>"#
    );
    assert!(st.len() < 32 << 20);
    let f = one(r#"<row r="1"><c r="A1" s="999999"><v>1</v></c></row>"#).add("xl/styles.xml", &st);
    let start = std::time::Instant::now();
    let (r, peak) = hostile::peak_alloc(|| read(&f, &Limits::default()).map(|w| w.sheets.len()));
    let took = start.elapsed();
    assert_eq!(r, Ok(1));
    // The formats are a byte each; the parts are the test's.
    assert!(peak < 8 << 20, "{peak} bytes");
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
    // One more custom format than the ceiling is refused, before the cell
    // formats are read.
    let fmts: String = (0..5001)
        .map(|i| format!(r#"<numFmt numFmtId="{}" formatCode="0.00"/>"#, 164 + i))
        .collect();
    let st = format!(
        r#"<styleSheet xmlns="{NS}"><numFmts>{fmts}</numFmts><cellXfs>{xfs}</cellXfs></styleSheet>"#
    );
    let f = one("").add("xl/styles.xml", &st);
    assert_eq!(
        read(&f, &Limits::default()),
        Err(Error::TooBig("number formats"))
    );
}

#[test]
fn many_relationships_cost_nothing_to_hold() {
    let many: String = (0..100_000)
        .map(|i| {
            format!(r#"<Relationship Id="x{i}" Type="http://x/customXml" Target="../c/{i}.xml"/>"#)
        })
        .collect();
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://x/worksheet" Target="worksheets/sheet1.xml"/>{many}</Relationships>"#
    );
    let f = book(&[("A", sheet("", ""))]).add("xl/_rels/workbook.xml.rels", &rels);
    let (r, peak) = hostile::peak_alloc(|| read(&f, &Limits::default()).map(|w| w.sheets.len()));
    assert_eq!(r, Ok(1));
    assert!(peak < 64 << 10, "{peak} bytes");
}

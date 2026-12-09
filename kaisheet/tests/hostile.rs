//! What a hostile workbook may not do: bad references, bad indexes, rows out
//! of order, cell floods, missing sheets, deep nesting, impossible dates.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::*;
use kaisheet::{Error, Limits, Value, read};

fn cells(xml: &str) -> Files {
    one(xml)
}

fn reference(why_has: &str, e: Error) {
    match e {
        Error::Reference { why, .. } => assert!(why.contains(why_has), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_reference_past_xfd1048576_is_refused() {
    for r in [
        "XFE1",
        "A1048577",
        "XFD1048577",
        "AAAA1",
        "A0",
        "a1",
        "A",
        "1",
        "A1x",
        "A 1",
    ] {
        let f = cells(&format!(r#"<row r="1"><c r="{r}"><v>1</v></c></row>"#));
        let e = refused(&f);
        // A cell on another row than its row's is a reference error too.
        assert!(matches!(e, Error::Reference { .. }), "{r}: {e:?}");
    }
    // The last cell there is.
    let f = cells(r#"<row r="1048576"><c r="XFD1048576"><v>1</v></c></row>"#);
    let wb = ok(&f);
    assert_eq!(wb.sheets[0].cells[0].address(), "XFD1048576");
    for r in ["0", "1048577", "-1", "1.5", "", "99999999999", "x"] {
        let f = cells(&format!(r#"<row r="{r}"><c><v>1</v></c></row>"#));
        reference("row", refused(&f));
    }
    // Cells with no reference run off the end of the row.
    let row: String = (0..16_385).map(|_| "<c/>").collect();
    reference("XFD", refused(&cells(&format!("<row>{row}</row>"))));
    let row: String = (0..16_384).map(|_| "<c/>").collect();
    assert!(read(&cells(&format!("<row>{row}</row>")), &Limits::default()).is_ok());
    // And rows with no number off the end of the sheet.
    let f = cells(r#"<row r="1048576"><c><v>1</v></c></row><row><c><v>1</v></c></row>"#);
    reference("1048576", refused(&f));
    // A merged range past it, or backwards, or not a range.
    for r in ["A1:XFE1", "A1:A1048577", "B2:A1", "A1:", "x", ""] {
        let f = book(&[(
            "S",
            sheet(
                "",
                &format!(r#"<mergeCells><mergeCell ref="{r}"/></mergeCells>"#),
            ),
        )]);
        reference("merged", refused(&f));
    }
    let f = book(&[("S", sheet("", r#"<mergeCells><mergeCell/></mergeCells>"#))]);
    reference("merged", refused(&f));
}

#[test]
fn a_shared_string_index_past_the_table_is_refused() {
    let f = |index: &str| {
        cells(&format!(
            r#"<row r="1"><c r="B1" t="s"><v>{index}</v></c></row>"#
        ))
        .add("xl/sharedStrings.xml", &strings(&["a", "b"]))
    };
    assert_eq!(
        ok(&f("1")).sheets[0].cells[0].value,
        Value::Text("b".into())
    );
    for index in ["2", "3", "4294967296", "18446744073709551615"] {
        match refused(&f(index)) {
            Error::SharedIndex {
                row, col, index: i, ..
            } => {
                assert_eq!((row, col, i.to_string()), (1, 2, index.to_string()));
            }
            other => panic!("{index}: {other:?}"),
        }
    }
    for index in ["-1", "1.5", "x", "1e1", "99999999999999999999999", "+1"] {
        assert!(matches!(refused(&f(index)), Error::Cell { .. }), "{index}");
    }
    // With no table at all, every index is past it.
    let f = cells(r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#);
    assert!(matches!(refused(&f), Error::SharedIndex { index: 0, .. }));
}

#[test]
fn rows_out_of_order_or_repeated_are_refused() {
    let c = |r: u32| format!(r#"<c r="A{r}"><v>1</v></c>"#);
    for rows in [[3, 2], [2, 2], [5, 1]] {
        let f = cells(&format!(
            r#"<row r="{}">{}</row><row r="{}">{}</row>"#,
            rows[0],
            c(rows[0]),
            rows[1],
            c(rows[1])
        ));
        assert_eq!(
            refused(&f),
            Error::RowOrder {
                sheet: "S".into(),
                row: rows[1]
            },
            "{rows:?}"
        );
    }
    // Cells in a row too.
    for cols in [["B", "A"], ["B", "B"], ["XFD", "A"]] {
        let f = cells(&format!(
            r#"<row r="1"><c r="{}1"><v>1</v></c><c r="{}1"><v>2</v></c></row>"#,
            cols[0], cols[1]
        ));
        assert!(
            matches!(refused(&f), Error::CellOrder { row: 1, .. }),
            "{cols:?}"
        );
    }
    // A cell on another row than its row.
    reference(
        "row",
        refused(&cells(r#"<row r="2"><c r="A3"><v>1</v></c></row>"#)),
    );
    // Rows in order with gaps are fine.
    let f = cells(&format!(
        r#"<row r="2">{}</row><row r="4">{}</row>"#,
        c(2),
        c(4)
    ));
    assert_eq!(ok(&f).sheets[0].cells.len(), 2);
    // Order is per sheet.
    let f = book(&[
        ("A", sheet(&format!(r#"<row r="5">{}</row>"#, c(5)), "")),
        ("B", sheet(&format!(r#"<row r="1">{}</row>"#, c(1)), "")),
    ]);
    assert_eq!(ok(&f).sheets.len(), 2);
}

/// `rows` rows of 16,384 empty cells with no references, and `extra` more.
fn flood(rows: usize, extra: usize) -> Files {
    let full: String = (0..16_384).map(|_| "<c/>").collect();
    let part: String = (0..extra).map(|_| "<c/>").collect();
    let mut xml = String::new();
    for _ in 0..rows {
        xml.push_str(&format!("<row>{full}</row>"));
    }
    xml.push_str(&format!("<row>{part}</row>"));
    cells(&xml)
}

#[test]
fn a_million_empty_cells_are_a_cap() {
    // 61 rows and 576 cells is 1,000,000: at the cap, and none is kept.
    let at = flood(61, 576);
    let wb = ok(&at);
    assert!(wb.sheets[0].cells.is_empty());
    // One more is past it.
    assert_eq!(refused(&flood(61, 577)), Error::TooBig("cells"));
    // The cap is the workbook's, over its sheets.
    let half: String = format!("<row>{}</row>", "<c/>".repeat(600));
    let f = book(&[("A", sheet(&half, "")), ("B", sheet(&half, ""))]);
    let l = Limits {
        max_cells: 1199,
        ..Limits::default()
    };
    assert_eq!(read(&f, &l).unwrap_err(), Error::TooBig("cells"));
    assert!(
        read(
            &f,
            &Limits {
                max_cells: 1200,
                ..l
            }
        )
        .is_ok()
    );
    // Cells with values count the same.
    let f = cells(&format!("<row>{}</row>", "<c><v>1</v></c>".repeat(10)));
    let l = Limits {
        max_cells: 9,
        ..Limits::default()
    };
    assert_eq!(read(&f, &l).unwrap_err(), Error::TooBig("cells"));
}

#[test]
fn a_sheet_named_but_not_given() {
    let f = book(&[("A", sheet("", "")), ("B", sheet("", ""))]);
    let mut gone = f.clone();
    gone.0.retain(|(n, _)| n != "xl/worksheets/sheet2.xml");
    assert_eq!(refused(&gone), Error::MissingSheet("B".into()));
    // Through relationships: the part is not given, or the id is not there.
    let rels = |id: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="{id}" Type="x/worksheet" Target="worksheets/nope.xml"/></Relationships>"#
        )
    };
    let one = book(&[("A", sheet("", ""))]).add("xl/_rels/workbook.xml.rels", &rels("rId1"));
    assert_eq!(refused(&one), Error::MissingSheet("A".into()));
    let one = book(&[("A", sheet("", ""))]).add("xl/_rels/workbook.xml.rels", &rels("rId7"));
    assert!(matches!(refused(&one), Error::Workbook(_)));
    // No workbook part.
    let mut none = f.clone();
    none.0.retain(|(n, _)| n != "xl/workbook.xml");
    assert_eq!(refused(&none), Error::Missing("xl/workbook.xml"));
    // A sheet with no name, empty, or twice (in any case).
    for list in [
        r#"<sheet sheetId="1"/>"#,
        r#"<sheet name="" sheetId="1"/>"#,
        r#"<sheet name="A"/><sheet name="a"/>"#,
    ] {
        let wb = format!(r#"<workbook xmlns="{NS}"><sheets>{list}</sheets></workbook>"#);
        assert!(matches!(
            refused(&f.clone().add("xl/workbook.xml", &wb)),
            Error::Workbook(_)
        ));
    }
    // Targets that climb out of the package, or are not paths.
    let rel = |target: &str, id: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="{id}" Type="x/worksheet" Target="{target}"/></Relationships>"#
        )
    };
    for target in [
        "../../x.xml",
        "a/../../../b.xml",
        "/../x.xml",
        "a\\b.xml",
        "a//b.xml",
        "/",
        "",
        "..",
    ] {
        let f =
            book(&[("A", sheet("", ""))]).add("xl/_rels/workbook.xml.rels", &rel(target, "rId1"));
        assert!(matches!(refused(&f), Error::Workbook(_)), "{target:?}");
    }
    // `..` that stays inside is resolved, and the part is then not given.
    for target in ["../x.xml", "./a.xml", "b/../a.xml", "/xl/a.xml", "/a.xml"] {
        let f =
            book(&[("A", sheet("", ""))]).add("xl/_rels/workbook.xml.rels", &rel(target, "rId1"));
        assert_eq!(refused(&f), Error::MissingSheet("A".into()), "{target:?}");
    }
}

#[test]
fn nesting_is_bounded() {
    let deep = |n: usize| format!("{}{}", "<x>".repeat(n), "</x>".repeat(n));
    let tail = |n| deep(n);
    let l = Limits {
        max_depth: 20,
        ..Limits::default()
    };
    // The worksheet is 1 deep, then the nest.
    let at = book(&[("S", sheet("", &tail(19)))]);
    assert!(read(&at, &l).is_ok());
    let over = book(&[("S", sheet("", &tail(20)))]);
    assert_eq!(
        read(&over, &l).unwrap_err(),
        Error::Xml(kaidoc::Error::TooBig("depth"))
    );
    // At the default limit, and a million deep, no stack is used.
    let f = book(&[("S", sheet("", &tail(99)))]);
    assert!(read(&f, &Limits::default()).is_ok());
    let f = book(&[("S", sheet("", &tail(1_000_000)))]);
    assert_eq!(refused(&f), Error::Xml(kaidoc::Error::TooBig("depth")));
    // In the shared strings and the workbook too.
    let f = one("").add(
        "xl/sharedStrings.xml",
        &format!(r#"<sst xmlns="{NS}">{}</sst>"#, deep(1000)),
    );
    assert_eq!(refused(&f), Error::Xml(kaidoc::Error::TooBig("depth")));
    let f = one("").add(
        "xl/workbook.xml",
        &format!(r#"<workbook xmlns="{NS}">{}</workbook>"#, deep(1000)),
    );
    assert_eq!(refused(&f), Error::Xml(kaidoc::Error::TooBig("depth")));
}

#[test]
fn a_date_serial_that_is_negative_or_huge_stays_a_number() {
    let st =
        format!(r#"<styleSheet xmlns="{NS}"><cellXfs><xf numFmtId="14"/></cellXfs></styleSheet>"#);
    for (serial, want) in [
        ("-1", -1.0),
        ("-0.0001", -0.0001),
        ("-1e300", -1e300),
        ("2958466", 2_958_466.0),
        ("1e300", 1e300),
        ("1e9", 1e9),
        ("99999999999999999999999999", 1e26),
    ] {
        let f = cells(&format!(
            r#"<row r="1"><c r="A1" s="0"><v>{serial}</v></c></row>"#
        ))
        .add("xl/styles.xml", &st);
        assert_eq!(
            ok(&f).sheets[0].cells[0].value,
            Value::Number(want),
            "{serial}"
        );
    }
    for serial in ["2958465", "0", "1e-300", "2958465.4999999"] {
        let f = cells(&format!(
            r#"<row r="1"><c r="A1" s="0"><v>{serial}</v></c></row>"#
        ))
        .add("xl/styles.xml", &st);
        assert!(
            matches!(ok(&f).sheets[0].cells[0].value, Value::Date(..)),
            "{serial}"
        );
    }
    // Numbers that are not numbers are refused, whatever the format.
    for bad in [
        "NaN", "inf", "-inf", "infinity", "1e999", "0x10", "1,5", "--1", "1 2", ".",
    ] {
        let f = cells(&format!(
            r#"<row r="1"><c r="A1" s="0"><v>{bad}</v></c></row>"#
        ))
        .add("xl/styles.xml", &st);
        assert!(matches!(refused(&f), Error::Cell { .. }), "{bad}");
    }
}

#[test]
fn cell_values_that_are_not_valid() {
    for (t, v) in [
        ("b", "2"),
        ("b", "yes"),
        ("b", "-1"),
        ("e", "DIV/0"),
        ("e", "oops"),
        ("e", "#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ("x", "1"),
        ("N", "1"),
        ("", "1"),
    ] {
        let f = cells(&format!(
            r#"<row r="1"><c r="A1" t="{t}"><v>{v}</v></c></row>"#
        ));
        assert!(
            matches!(refused(&f), Error::Cell { row: 1, col: 1, .. }),
            "{t} {v}"
        );
    }
    // A cell inside a cell.
    let f = cells(r#"<row r="1"><c r="A1"><c r="B1"/></c></row>"#);
    assert!(matches!(refused(&f), Error::Xml(_)));
    // Cells outside a row, rows outside sheetData: not read.
    let f = book(&[(
        "S",
        format!(r#"<worksheet xmlns="{NS}"><row r="1"><c r="A1"><v>1</v></c></row></worksheet>"#),
    )]);
    assert!(ok(&f).sheets[0].cells.is_empty());
}

#[test]
fn text_is_capped_with_every_copy_a_cell_makes() {
    let big = "x".repeat(1 << 20);
    let f = |n: usize| {
        let row: String = (1..=n)
            .map(|i| format!(r#"<c r="A{i}" t="s"><v>0</v></c>"#))
            .collect();
        let rows: String = (1..=n)
            .map(|i| format!(r#"<row r="{i}"><c r="A{i}" t="s"><v>0</v></c></row>"#))
            .collect();
        let _ = row;
        cells(&rows).add("xl/sharedStrings.xml", &strings(&[&big]))
    };
    let l = Limits {
        max_text: (10 << 20) + 100,
        ..Limits::default()
    };
    // The table's one and nine copies are 10 MiB, and their indexes.
    assert!(read(&f(9), &l).is_ok());
    assert_eq!(read(&f(10), &l).unwrap_err(), Error::TooBig("text"));
    // Inline strings and formulas count.
    let rows = format!(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>{big}</t></is></c><c r="B1"><f>{big}</f></c></row>"#
    );
    let l = Limits {
        max_text: (2 << 20) - 1,
        ..Limits::default()
    };
    assert_eq!(read(&cells(&rows), &l).unwrap_err(), Error::TooBig("text"));
    assert!(
        read(
            &cells(&rows),
            &Limits {
                max_text: 2 << 20,
                ..l
            }
        )
        .is_ok()
    );
}

#[test]
fn counts_are_capped() {
    let many = |n: usize| {
        let si: String = (0..n).map(|_| "<si><t>a</t></si>").collect();
        one("").add(
            "xl/sharedStrings.xml",
            &format!(r#"<sst xmlns="{NS}">{si}</sst>"#),
        )
    };
    let l = Limits {
        max_strings: 100,
        ..Limits::default()
    };
    assert!(read(&many(100), &l).is_ok());
    assert_eq!(
        read(&many(101), &l).unwrap_err(),
        Error::TooBig("shared strings")
    );
    let merges = |n: usize| {
        let m: String = (0..n).map(|_| r#"<mergeCell ref="A1:B2"/>"#).collect();
        book(&[("S", sheet("", &format!("<mergeCells>{m}</mergeCells>")))])
    };
    let l = Limits {
        max_merges: 50,
        ..Limits::default()
    };
    assert!(read(&merges(50), &l).is_ok());
    assert_eq!(
        read(&merges(51), &l).unwrap_err(),
        Error::TooBig("merged ranges")
    );
    let sheets: Vec<(String, String)> = (0..5).map(|i| (format!("s{i}"), sheet("", ""))).collect();
    let refs: Vec<(&str, String)> = sheets
        .iter()
        .map(|(n, x)| (n.as_str(), x.clone()))
        .collect();
    let f = book(&refs);
    let l = Limits {
        max_sheets: 4,
        ..Limits::default()
    };
    assert_eq!(read(&f, &l).unwrap_err(), Error::TooBig("sheets"));
    assert!(read(&f, &Limits { max_sheets: 5, ..l }).is_ok());
    // Formats: more than the cap.
    let xfs: String = (0..101).map(|_| r#"<xf numFmtId="0"/>"#).collect();
    let st = format!(r#"<styleSheet xmlns="{NS}"><cellXfs>{xfs}</cellXfs></styleSheet>"#);
    let l = Limits {
        max_strings: 100,
        ..Limits::default()
    };
    assert_eq!(
        read(&one("").add("xl/styles.xml", &st), &l).unwrap_err(),
        Error::TooBig("cell formats")
    );
}

#[test]
fn a_part_that_is_not_xml_is_refused_by_name() {
    let part = |bytes: &[u8]| {
        let mut f = one("");
        f.0.retain(|(n, _)| n != "xl/worksheets/sheet1.xml");
        f.0.push(("xl/worksheets/sheet1.xml".into(), bytes.to_vec()));
        refused(&f)
    };
    assert_eq!(part(b"\xFF\xFE<a/>"), Error::Xml(kaidoc::Error::BadUtf8));
    assert_eq!(
        part(b"<!DOCTYPE x [<!ENTITY a \"b\">]><worksheet/>"),
        Error::Xml(kaidoc::Error::Doctype)
    );
    assert_eq!(
        part(b"<worksheet><sheetData>"),
        Error::Xml(kaidoc::Error::Truncated)
    );
    assert_eq!(part(b"<a></b>"), Error::Xml(kaidoc::Error::Mismatched));
    assert!(matches!(
        part(b"<a>\0</a>"),
        Error::Xml(kaidoc::Error::Malformed(_))
    ));
    assert!(matches!(part(b""), Error::Xml(_)));
    let l = Limits {
        max_part: 100,
        ..Limits::default()
    };
    let f = one(&format!(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>{}</t></is></c></row>"#,
        "x".repeat(200)
    ));
    assert_eq!(
        read(&f, &l).unwrap_err(),
        Error::Xml(kaidoc::Error::TooBig("part"))
    );
}

fn sample() -> Files {
    let wb = format!(
        r#"<workbook xmlns="{NS}" xmlns:r="{RNS}"><workbookPr date1904="1"/><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="x/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rId3" Type="x/styles" Target="styles.xml"/><Relationship Id="rId4" Type="x/customXml" Target="../customXml/item1.xml"/></Relationships>"#;
    let sst = format!(
        r#"<sst xmlns="{NS}"><si><r><t>s_x000D_</t></r><rPh sb="0" eb="1"><t>ph</t></rPh></si></sst>"#
    );
    let st = format!(
        r#"<styleSheet xmlns="{NS}"><numFmts count="2"><numFmt numFmtId="164" formatCode="[h]:mm"/><numFmt numFmtId="165" formatCode="yyyy-mm-dd"/></numFmts><cellXfs><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/></cellXfs></styleSheet>"#
    );
    let rows = r#"<row r="1"><c r="A1"><v>1.5</v></c><c r="B1" t="s"><v>0</v></c><c r="C1" s="0"><v>45000</v></c><c r="D1" t="b"><v>1</v></c><c r="E1" s="1"><v>1.25</v></c><c r="F1" t="d"><v>2023-03-15</v></c></row><row r="2"><c r="A2" t="e"><v>#N/A</v></c><c r="B2"><f>A1*2</f><v>3</v></c><c r="C2" t="inlineStr"><is><t>hi</t></is></c></row>"#;
    book(&[(
        "Data",
        sheet(rows, r#"<mergeCells><mergeCell ref="A1:B1"/></mergeCells>"#),
    )])
    .add("xl/workbook.xml", &wb)
    .add("xl/_rels/workbook.xml.rels", rels)
    .add("xl/sharedStrings.xml", &sst)
    .add("xl/styles.xml", &st)
}

#[test]
fn every_cut_and_every_flip_is_an_answer_never_a_panic() {
    let f = sample();
    let wb = ok(&f);
    assert!(wb.date1904);
    assert_eq!(wb.sheets[0].cells.len(), 9);
    assert_eq!(wb.sheets[0].cells[1].value, Value::Text("s\r".into()));
    for (name, bytes) in f.0.clone() {
        hostile::truncations(&bytes, |_, cut| {
            let mut g = f.clone();
            g.0.retain(|(n, _)| *n != name);
            g.0.push((name.clone(), cut.to_vec()));
            let _ = read(&g, &Limits::default());
        });
        hostile::fuzz(&bytes, 0xCE11, 400, |bad| {
            let mut g = f.clone();
            g.0.retain(|(n, _)| *n != name);
            g.0.push((name.clone(), bad.to_vec()));
            let _ = read(&g, &Limits::default());
        });
    }
}

#[test]
fn values_swapped_for_hostile_ones_are_answers_never_panics() {
    let f = sample();
    let long = "x".repeat(5000);
    let swaps: Vec<(&str, String)> = vec![
        ("r=\"A1\"", "r=\"XFD1048577\"".into()),
        ("r=\"B1\"", "r=\"A1\"".into()),
        ("<row r=\"2\"", "<row r=\"1\"".into()),
        ("<row r=\"2\"", "<row r=\"4294967296\"".into()),
        ("<v>1.5</v>", "<v>1e309</v>".into()),
        ("<v>1.5</v>", "<v>-</v>".into()),
        ("<v>1.5</v>", format!("<v>{long}</v>")),
        ("t=\"s\"><v>0", "t=\"s\"><v>4294967296".into()),
        ("t=\"s\"><v>0", "t=\"s\"><v>-0".into()),
        ("numFmtId=\"164\"", "numFmtId=\"99999999999\"".into()),
        ("numFmtId=\"165\"", "numFmtId=\"164\"".into()),
        ("[h]", "[x]".into()),
        ("[h]:mm", format!("[{long}]")),
        (
            "formatCode=\"yyyy-mm-dd\"",
            format!("formatCode=\"{long}\""),
        ),
        (
            "Target=\"worksheets/sheet1.xml\"",
            "Target=\"../../x\"".into(),
        ),
        (
            "Target=\"styles.xml\"",
            "Target=\"worksheets/sheet1.xml\"".into(),
        ),
        ("Id=\"rId1\"", "Id=\"rId2\"".into()),
        ("date1904=\"1\"", "date1904=\"2\"".into()),
        ("r:id=\"rId1\"", "r:id=\"rId9\"".into()),
        ("name=\"Data\"", format!("name=\"{long}\"")),
        ("<t>", format!("<t>{long}")),
        ("<t>hi", "<t>_x".into()),
        ("t=\"b\"", "t=\"zz\"".into()),
        ("2023-03-15", "2023-02-30".into()),
        ("A1:B1", "B1:A1".into()),
        ("s=\"0\"", "s=\"4294967296\"".into()),
        ("s=\"1\"", format!("s=\"{long}\"")),
    ];
    let mut refused_any = 0;
    for (name, bytes) in f.0.clone() {
        let text = String::from_utf8(bytes).unwrap();
        for (from, to) in &swaps {
            if !text.contains(from) {
                continue;
            }
            let mut g = f.clone();
            g.0.retain(|(n, _)| *n != name);
            g.0.push((name.clone(), text.replacen(from, to, 1).into_bytes()));
            refused_any += usize::from(read(&g, &Limits::default()).is_err());
        }
    }
    assert!(refused_any >= 10, "{refused_any}");
}

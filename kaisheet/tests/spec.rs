//! Workbooks read as the format says: values, A1, dates, merges, sheets.

mod common;

use common::*;
use kaisheet::{
    DateTime, Range, Shows, Value, address, col_name, parse_range, parse_ref, serial_to_datetime,
};

fn t(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> DateTime {
    DateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    }
}

#[test]
fn every_kind_of_cell() {
    let f = book(&[(
        "Data",
        sheet(
            r#"<row r="1">
                 <c r="A1"><v>42</v></c>
                 <c r="B1" t="s"><v>1</v></c>
                 <c r="C1" t="inlineStr"><is><t>inline</t></is></c>
                 <c r="D1" t="b"><v>1</v></c>
                 <c r="E1" t="e"><v>#DIV/0!</v></c>
                 <c r="F1"><v>-1.5E-3</v></c>
               </row>
               <row r="3">
                 <c r="A3"><f>SUM(A1:F1)</f><v>40.5</v></c>
                 <c r="B3" t="str"><f>"a"&amp;"b"</f><v>ab</v></c>
                 <c r="C3"><f>NOW()</f></c>
                 <c r="D3" t="b"><v>0</v></c>
                 <c r="E3" s="9"/>
                 <c r="F3" t="s"><v>0</v></c>
               </row>"#,
            "",
        ),
    )])
    .add(
        "xl/sharedStrings.xml",
        &strings(&["zero", "one &amp; &lt;two&gt;"]),
    );
    let wb = ok(&f);
    assert!(!wb.date1904);
    let s = &wb.sheets[0];
    assert_eq!(s.name, "Data");
    let got: Vec<_> = s
        .cells
        .iter()
        .map(|c| (c.address(), c.value.clone(), c.formula.clone()))
        .collect();
    let text = |x: &str| Value::Text(x.into());
    assert_eq!(
        got,
        [
            ("A1".into(), Value::Number(42.0), None),
            ("B1".into(), text("one & <two>"), None),
            ("C1".into(), text("inline"), None),
            ("D1".into(), Value::Bool(true), None),
            ("E1".into(), Value::Error("#DIV/0!".into()), None),
            ("F1".into(), Value::Number(-0.0015), None),
            ("A3".into(), Value::Number(40.5), Some("SUM(A1:F1)".into())),
            ("B3".into(), text("ab"), Some("\"a\"&\"b\"".into())),
            ("C3".into(), Value::Empty, Some("NOW()".into())),
            ("D3".into(), Value::Bool(false), None),
            ("F3".into(), text("zero"), None),
        ]
    );
    assert_eq!(s.get(3, 1).unwrap().value, Value::Number(40.5));
    assert!(s.get(3, 5).is_none(), "an empty styled cell is left out");
    assert!(s.get(2, 1).is_none());
    assert!(s.get(1, 7).is_none());
}

#[test]
fn strings_with_runs_and_phonetics() {
    let sst = format!(
        r#"<sst xmlns="{NS}">
             <si><r><rPr><b/></rPr><t>bold </t></r><r><t xml:space="preserve">and plain</t></r></si>
             <si><t>漢字</t><rPh sb="0" eb="2"><t>かんじ</t></rPh><phoneticPr fontId="1"/></si>
             <si><t><![CDATA[a<b]]></t></si>
             <si/>
           </sst>"#
    );
    let f = one(r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c></row>"#)
        .add("xl/sharedStrings.xml", &sst);
    let wb = ok(&f);
    let v: Vec<_> = wb.sheets[0].cells.iter().map(|c| c.value.clone()).collect();
    assert_eq!(
        v,
        [
            Value::Text("bold and plain".into()),
            Value::Text("漢字".into()),
            Value::Text("a<b".into()),
            Value::Text("".into()),
        ]
    );
    // Inline rich text, phonetic left out.
    let f = one(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><r><t>x</t></r><r><t>y</t></r><rPh><t>zz</t></rPh></is></c></row>"#,
    );
    assert_eq!(ok(&f).sheets[0].cells[0].value, Value::Text("xy".into()));
}

#[test]
fn a1_references() {
    for (text, want) in [
        ("A1", Some((1, 1))),
        ("Z9", Some((9, 26))),
        ("AA10", Some((10, 27))),
        ("AZ1", Some((1, 52))),
        ("BA1", Some((1, 53))),
        ("XFD1048576", Some((1_048_576, 16_384))),
        ("XFD1", Some((1, 16_384))),
        ("XFE1", None),
        ("A1048577", None),
        ("A0", None),
        ("A01", None),
        ("a1", None),
        ("1A", None),
        ("A", None),
        ("", None),
        ("AAAA1", None),
        ("A1 ", None),
        ("A-1", None),
        ("A99999999", None),
    ] {
        assert_eq!(parse_ref(text), want, "{text:?}");
    }
    for col in 1..=16_384u32 {
        let name = col_name(col);
        assert_eq!(parse_ref(&format!("{name}1")), Some((1, col)), "{name}");
    }
    assert_eq!(col_name(0), "");
    assert_eq!(address(5, 28), "AB5");
    assert_eq!(
        parse_range("A1:C3"),
        Some(Range {
            row1: 1,
            col1: 1,
            row2: 3,
            col2: 3
        })
    );
    assert_eq!(parse_range("B2"), parse_range("B2:B2"));
    for bad in ["C3:A1", "A1:", ":A1", "A1:B", "A1:B2:C3", "A1:XFE1", ""] {
        assert_eq!(parse_range(bad), None, "{bad:?}");
    }
}

#[test]
fn cells_and_rows_with_no_reference_follow_the_one_before() {
    let f = one(
        r#"<row><c><v>1</v></c><c><v>2</v></c><c r="E1"><v>3</v></c><c><v>4</v></c></row><row><c><v>5</v></c></row><row r="9"><c><v>6</v></c></row>"#,
    );
    let at: Vec<_> = ok(&f).sheets[0]
        .cells
        .iter()
        .map(|c| (c.address(), c.value.clone()))
        .collect();
    let n = |x: f64| Value::Number(x);
    assert_eq!(
        at,
        [
            ("A1".into(), n(1.0)),
            ("B1".into(), n(2.0)),
            ("E1".into(), n(3.0)),
            ("F1".into(), n(4.0)),
            ("A2".into(), n(5.0)),
            ("A9".into(), n(6.0)),
        ]
    );
}

#[test]
fn dates_through_the_1900_base() {
    // Hand-derived: 1 is 1900-01-01; 59 the 28th of February; 60 the day that
    // never was; 61 March 1st (every serial after 60 counts it).
    let d = |s| serial_to_datetime(s, false);
    assert_eq!(d(0.0), Some(t(1900, 1, 0, 0, 0, 0)));
    assert_eq!(d(1.0), Some(t(1900, 1, 1, 0, 0, 0)));
    assert_eq!(d(31.0), Some(t(1900, 1, 31, 0, 0, 0)));
    assert_eq!(d(32.0), Some(t(1900, 2, 1, 0, 0, 0)));
    assert_eq!(d(59.0), Some(t(1900, 2, 28, 0, 0, 0)));
    assert_eq!(d(60.0), Some(t(1900, 2, 29, 0, 0, 0)));
    assert_eq!(d(61.0), Some(t(1900, 3, 1, 0, 0, 0)));
    assert_eq!(d(366.0), Some(t(1900, 12, 31, 0, 0, 0)));
    assert_eq!(d(367.0), Some(t(1901, 1, 1, 0, 0, 0)));
    assert_eq!(d(36_526.0), Some(t(2000, 1, 1, 0, 0, 0)));
    assert_eq!(d(36_585.0), Some(t(2000, 2, 29, 0, 0, 0)));
    assert_eq!(d(36_586.0), Some(t(2000, 3, 1, 0, 0, 0)));
    assert_eq!(d(45_000.0), Some(t(2023, 3, 15, 0, 0, 0)));
    assert_eq!(d(2_958_465.0), Some(t(9999, 12, 31, 0, 0, 0)));
    // Times: a fraction of a day, to the nearest second.
    assert_eq!(d(45_000.75), Some(t(2023, 3, 15, 18, 0, 0)));
    assert_eq!(d(0.5), Some(t(1900, 1, 0, 12, 0, 0)));
    assert_eq!(d(45_000.0 + 1.0 / 86_400.0), Some(t(2023, 3, 15, 0, 0, 1)));
    assert_eq!(
        d(45_000.999_999),
        Some(t(2023, 3, 16, 0, 0, 0)),
        "rounds up a day"
    );
    assert_eq!(d(59.999_999), Some(t(1900, 2, 29, 0, 0, 0)));
    assert_eq!(
        d(45_000.5 + 30.0 / 86_400.0),
        Some(t(2023, 3, 15, 12, 0, 30))
    );
    // Not dates.
    for bad in [
        -1.0,
        -0.001,
        2_958_466.0,
        1e9,
        1e300,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        assert_eq!(d(bad), None, "{bad}");
    }
}

#[test]
fn dates_through_the_1904_base() {
    let d = |s| serial_to_datetime(s, true);
    assert_eq!(d(0.0), Some(t(1904, 1, 1, 0, 0, 0)));
    assert_eq!(d(1.0), Some(t(1904, 1, 2, 0, 0, 0)));
    // 1904-01-01 is 1462 in the 1900 base.
    assert_eq!(serial_to_datetime(1462.0, false), d(0.0));
    assert_eq!(
        d(365.0),
        Some(t(1904, 12, 31, 0, 0, 0)),
        "1904 is a leap year"
    );
    assert_eq!(d(366.0), Some(t(1905, 1, 1, 0, 0, 0)));
    assert_eq!(d(43_538.0), Some(t(2023, 3, 15, 0, 0, 0)));
    assert_eq!(d(0.25), Some(t(1904, 1, 1, 6, 0, 0)));
    assert_eq!(d(2_957_003.0), Some(t(9999, 12, 31, 0, 0, 0)));
    assert_eq!(d(2_957_004.0), None);
    assert_eq!(d(-1.0), None);
}

fn styles(codes: &[(u32, &str)], xfs: &[u32]) -> String {
    let fmts: String = codes
        .iter()
        .map(|(i, c)| format!(r#"<numFmt numFmtId="{i}" formatCode="{c}"/>"#))
        .collect();
    let xf: String = xfs
        .iter()
        .map(|i| format!(r#"<xf numFmtId="{i}" fontId="0"/>"#))
        .collect();
    // cellStyleXfs come first, and are not cell formats.
    format!(
        r#"<styleSheet xmlns="{NS}"><numFmts count="{}">{fmts}</numFmts><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs>{xf}</cellXfs></styleSheet>"#,
        codes.len()
    )
}

/// What each format code does to 45000.5 (2023-03-15 12:00): `None` is a
/// plain number.
fn shown(codes: &[&str]) -> Vec<Option<Shows>> {
    let fmts: Vec<(u32, &str)> = codes
        .iter()
        .enumerate()
        .map(|(i, c)| (164 + i as u32, *c))
        .collect();
    let ids: Vec<u32> = fmts.iter().map(|(i, _)| *i).collect();
    let cells: String = (0..codes.len())
        .map(|i| {
            format!(
                r#"<c r="{}1" s="{i}"><v>45000.5</v></c>"#,
                col_name(i as u32 + 1)
            )
        })
        .collect();
    let f = one(&format!("<row r=\"1\">{cells}</row>")).add("xl/styles.xml", &styles(&fmts, &ids));
    ok(&f).sheets[0]
        .cells
        .iter()
        .map(|c| match c.value {
            Value::Date(_, s) => Some(s),
            _ => None,
        })
        .collect()
}

#[test]
fn a_number_is_a_date_or_time_when_its_format_says() {
    let (d, tm, b) = (Some(Shows::Date), Some(Shows::Time), Some(Shows::Both));
    let table: [(&str, Option<Shows>); 34] = [
        ("yyyy\\-mm\\-dd", d),
        ("0.00", None),
        ("h:mm AM/PM", tm),
        ("h:mm A/P", tm),
        ("[h]:mm:ss", None),
        ("[mm]:ss", None),
        ("[ss]", None),
        ("&quot;day&quot; 0", None),
        ("[$-409]d\\ mmm", d),
        ("\\d0", None),
        ("0.00E+00", None),
        ("0.00E-00", None),
        ("[Red]0.0;[Blue]d", None),
        ("General", None),
        ("m/d/yy h:mm", b),
        ("yyyy-mm-dd hh:mm:ss", b),
        ("dd/mm/yyyy hh:mm", b),
        ("mm:ss", tm),
        ("mm:ss.0", tm),
        ("h:mm", tm),
        ("hh:mm:ss", tm),
        ("mmm yyyy", d),
        ("mm-dd-yy", d),
        ("d-mmm", d),
        ("m", d),
        ("mmmm", d),
        ("hh:mm;@", tm),
        ("ggge&quot;年&quot;", d),
        ("yy", d),
        ("0.0\\ &quot;s&quot;", None),
        ("#,##0.00", None),
        ("0%", None),
        ("@", None),
        ("[Color10]d", d),
    ];
    let codes: Vec<&str> = table.iter().map(|(c, _)| *c).collect();
    let got = shown(&codes);
    for (i, (code, want)) in table.iter().enumerate() {
        assert_eq!(got[i], *want, "{code}");
    }
    assert_eq!(
        ok(
            &one(r#"<row r="1"><c r="A1" s="0"><v>45000.5</v></c></row>"#).add(
                "xl/styles.xml",
                &styles(&[(164, "yyyy-mm-dd hh:mm")], &[164])
            )
        )
        .sheets[0]
            .cells[0]
            .value,
        Value::Date(t(2023, 3, 15, 12, 0, 0), Shows::Both)
    );
}

#[test]
fn built_in_formats_are_dates_times_or_numbers() {
    let ids: Vec<u32> = (0..=58).collect();
    let cells: String = ids
        .iter()
        .map(|i| format!(r#"<c r="{}1" s="{i}"><v>45000.5</v></c>"#, col_name(i + 1)))
        .collect();
    let f = one(&format!("<row r=\"1\">{cells}</row>")).add("xl/styles.xml", &styles(&[], &ids));
    let wb = ok(&f);
    let kind = |id: usize| match wb.sheets[0].cells[id].value {
        Value::Date(_, s) => Some(s),
        _ => None,
    };
    let (d, tm, b) = (Some(Shows::Date), Some(Shows::Time), Some(Shows::Both));
    for id in 0..=58usize {
        let want = match id {
            14..=17 | 27..=31 | 36 | 50..=58 => d,
            18..=21 | 32..=35 | 45 | 47 => tm,
            22 => b,
            _ => None,
        };
        assert_eq!(kind(id), want, "built-in {id}");
    }
    // 46 is [h]:mm:ss: a length of time, 1.25 days and 6 hours, a number.
    let f = one(r#"<row r="1"><c r="A1" s="1"><v>1.25</v></c></row>"#)
        .add("xl/styles.xml", &styles(&[(164, "[h]:mm:ss")], &[0, 164]));
    assert_eq!(ok(&f).sheets[0].cells[0].value, Value::Number(1.25));
    let f = one(r#"<row r="1"><c r="A1" s="46"><v>100.5</v></c></row>"#)
        .add("xl/styles.xml", &styles(&[], &(0..=46).collect::<Vec<_>>()));
    assert_eq!(ok(&f).sheets[0].cells[0].value, Value::Number(100.5));
}

#[test]
fn a_custom_format_that_shares_a_built_in_id_wins_and_the_first_of_an_id_wins() {
    // Two codes for one id: the first.
    let st = styles(&[(164, "0.00"), (164, "yyyy")], &[164]);
    let f = one(r#"<row r="1"><c r="A1" s="0"><v>45000</v></c></row>"#).add("xl/styles.xml", &st);
    assert_eq!(ok(&f).sheets[0].cells[0].value, Value::Number(45_000.0));
    // A custom code on a built-in's id is the custom one.
    let st = styles(&[(14, "0.00")], &[14]);
    let f = one(r#"<row r="1"><c r="A1" s="0"><v>45000</v></c></row>"#).add("xl/styles.xml", &st);
    assert_eq!(ok(&f).sheets[0].cells[0].value, Value::Number(45_000.0));
    // A style past the table, or none, is General, as in Excel.
    let f = one(r#"<row r="1"><c r="A1" s="99"><v>45000</v></c><c r="B1"><v>45000</v></c></row>"#)
        .add("xl/styles.xml", &styles(&[], &[0, 14]));
    assert!(
        ok(&f).sheets[0]
            .cells
            .iter()
            .all(|c| matches!(c.value, Value::Number(_)))
    );
}

#[test]
fn the_date_base_is_the_workbooks() {
    let wb = format!(
        r#"<workbook xmlns="{NS}"><workbookPr date1904="1"/><sheets><sheet name="S" sheetId="1"/></sheets></workbook>"#
    );
    let f = one(r#"<row r="1"><c r="A1" s="1"><v>0</v></c><c r="B1" s="1"><v>-1</v></c><c r="C1" s="1"><v>1e12</v></c></row>"#)
        .add("xl/workbook.xml", &wb)
        .add("xl/styles.xml", &styles(&[], &[0, 14]));
    let book = ok(&f);
    assert!(book.date1904);
    let v: Vec<_> = book.sheets[0]
        .cells
        .iter()
        .map(|c| c.value.clone())
        .collect();
    // A serial that is not a date stays the number.
    assert_eq!(
        v,
        [
            Value::Date(t(1904, 1, 1, 0, 0, 0), Shows::Date),
            Value::Number(-1.0),
            Value::Number(1e12)
        ]
    );
    for on in ["0", "false", ""] {
        let wb = wb.replace("1\"/>", &format!("{on}\"/>"));
        assert!(
            !ok(&f.clone().add("xl/workbook.xml", &wb)).date1904,
            "{on:?}"
        );
    }
}

#[test]
fn merged_ranges_are_listed() {
    let f = book(&[(
        "S",
        sheet(
            r#"<row r="1"><c r="A1"><v>1</v></c></row>"#,
            r#"<mergeCells count="3"><mergeCell ref="A1:B2"/><mergeCell ref="D4"/><mergeCell ref="C1:XFD1048576"/></mergeCells>"#,
        ),
    )]);
    let r = |row1, col1, row2, col2| Range {
        row1,
        col1,
        row2,
        col2,
    };
    assert_eq!(
        ok(&f).sheets[0].merged,
        [r(1, 1, 2, 2), r(4, 4, 4, 4), r(1, 3, 1_048_576, 16_384)]
    );
}

#[test]
fn sheets_come_by_the_relationships_or_by_their_place() {
    let wb = format!(
        r#"<workbook xmlns="{NS}" xmlns:r="{RNS}"><sheets>
             <sheet name="Second" sheetId="7" r:id="rId9"/>
             <sheet name="Chart" sheetId="2" r:id="rId2"/>
             <sheet name="Hidden" sheetId="3" state="hidden" r:id="rId3"/>
             <sheet name="Very" sheetId="4" state="veryHidden" r:id="rId4"/>
           </sheets></workbook>"#
    );
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/a.xml"/>
        <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet" Target="chartsheets/sheet1.xml"/>
        <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/b.xml"/>
        <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/c.xml"/>
        <Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="http://x" TargetMode="External"/>
      </Relationships>"#;
    let one_cell = |n: u32| sheet(&format!(r#"<row r="1"><c r="A1"><v>{n}</v></c></row>"#), "");
    let f = Files::default()
        .add("xl/workbook.xml", &wb)
        .add("xl/_rels/workbook.xml.rels", rels)
        .add("xl/worksheets/a.xml", &one_cell(1))
        .add("xl/worksheets/b.xml", &one_cell(2))
        .add("xl/worksheets/c.xml", &one_cell(3));
    let book = ok(&f);
    let names: Vec<_> = book
        .sheets
        .iter()
        .map(|s| (s.name.as_str(), s.hidden))
        .collect();
    assert_eq!(names, [("Second", false), ("Hidden", true), ("Very", true)]);
    let first: Vec<_> = book
        .sheets
        .iter()
        .map(|s| s.cells[0].value.clone())
        .collect();
    assert_eq!(
        first,
        [Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)]
    );
    // With no relationships part: by place, from 1, as the list has them.
    let by_place = book_two();
    assert_eq!(ok(&by_place).sheets[1].cells[0].value, Value::Number(2.0));
}

fn book_two() -> Files {
    let one_cell = |n: u32| sheet(&format!(r#"<row r="1"><c r="A1"><v>{n}</v></c></row>"#), "");
    book(&[("A", one_cell(1)), ("B", one_cell(2))])
}

#[test]
fn prefixes_strict_namespaces_a_bom_and_extensions() {
    let sheet = String::from(
        "\u{FEFF}<x:worksheet xmlns:x=\"http://purl.oclc.org/ooxml/spreadsheetml/main\"><x:sheetData><x:row r=\"1\"><x:c r=\"A1\"><x:v>7</x:v></x:c></x:row></x:sheetData><x:extLst><x:ext><y:c xmlns:y=\"urn:other\" r=\"A1\"><y:v>9</y:v></y:c></x:ext></x:extLst></x:worksheet>",
    );
    let f = book(&[("S", sheet)]);
    let cells = &ok(&f).sheets[0].cells;
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].value, Value::Number(7.0));
    // Elements of another namespace with the same names are not cells.
    let other = format!(
        r#"<worksheet xmlns="{NS}" xmlns:o="urn:other"><sheetData><row r="1"><o:c r="A1"><o:v>5</o:v></o:c><c r="B1"><v>6</v></c></row></sheetData></worksheet>"#
    );
    let cells = &ok(&book(&[("S", other)])).sheets[0].cells;
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].address(), "B1");
}

#[test]
fn a_workbook_with_no_cells_and_a_sheet_with_no_rows() {
    let f = book(&[("E", sheet("", ""))]);
    let wb = ok(&f);
    assert_eq!(wb.sheets.len(), 1);
    assert!(wb.sheets[0].cells.is_empty() && wb.sheets[0].merged.is_empty());
    let f = Files::default().add(
        "xl/workbook.xml",
        &format!(r#"<workbook xmlns="{NS}"><sheets/></workbook>"#),
    );
    assert!(ok(&f).sheets.is_empty());
}

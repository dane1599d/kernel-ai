//! The review's cases (r396): relationships, ST_Xstring escapes, elapsed
//! times, ISO dates, fallbacks, long attributes, shared parts.

mod common;

use common::*;
use kaisheet::{Error, Limits, Shows, Value, read};

const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OD: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn rels(items: &[(&str, &str, &str)]) -> String {
    let r: String = items
        .iter()
        .map(|(id, kind, target)| {
            format!(r#"<Relationship Id="{id}" Type="{OD}/{kind}" Target="{target}"/>"#)
        })
        .collect();
    format!(r#"<Relationships xmlns="{PKG}">{r}</Relationships>"#)
}

fn values(f: &Files) -> Vec<Value> {
    ok(f).sheets[0]
        .cells
        .iter()
        .map(|c| c.value.clone())
        .collect()
}

#[test]
fn the_relationships_excel_writes_do_not_refuse_the_workbook() {
    let f = book(&[("A", sheet(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#, ""))]).add(
        "xl/_rels/workbook.xml.rels",
        &format!(
            r#"<Relationships xmlns="{PKG}">
                 <Relationship Id="rId1" Type="{OD}/worksheet" Target="worksheets/sheet1.xml"/>
                 <Relationship Id="rId2" Type="{OD}/theme" Target="theme/theme1.xml"/>
                 <Relationship Id="rId3" Type="{OD}/customXml" Target="../customXml/item1.xml"/>
                 <Relationship Id="rId4" Type="{OD}/customXml" Target="../../../x/../../y"/>
                 <Relationship Id="rId5" Type="{OD}/externalLink" Target="C:\\\\a\\\\b.xlsx" TargetMode="External"/>
                 <Relationship Id="rId6" Type="{OD}/styles" Target="styles.xml"/>
                 <Relationship Id="rId7" Type="{OD}/sharedStrings" Target="sharedStrings.xml"/>
               </Relationships>"#
        ),
    );
    assert_eq!(values(&f), [Value::Number(1.0)]);
    // Only worksheets count toward the cap, and none of the others is kept.
    let many: String = (0..50_000)
        .map(|i| {
            format!(r#"<Relationship Id="x{i}" Type="{OD}/customXml" Target="../c/{i}.xml"/>"#)
        })
        .collect();
    let f = book(&[("A", sheet("", ""))]).add(
        "xl/_rels/workbook.xml.rels",
        &format!(
            r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{OD}/worksheet" Target="worksheets/sheet1.xml"/>{many}</Relationships>"#
        ),
    );
    assert_eq!(ok(&f).sheets.len(), 1);
}

#[test]
fn shared_strings_and_styles_are_the_relationships_parts() {
    let cell = r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="0"><v>45000</v></c></row>"#;
    let base = || {
        book(&[("A", sheet(cell, ""))])
            .add("xl/sharedStrings.xml", &strings(&["decoy"]))
            .add("xl/strings2.xml", &strings(&["real"]))
            .add("xl/styles2.xml", &format!(r#"<styleSheet xmlns="{NS}"><cellXfs><xf numFmtId="14"/></cellXfs></styleSheet>"#))
    };
    let named = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "sharedStrings", "strings2.xml"),
        ("rId3", "styles", "styles2.xml"),
    ]);
    let f = base().add("xl/_rels/workbook.xml.rels", &named);
    let v = values(&f);
    assert_eq!(v[0], Value::Text("real".into()));
    assert!(matches!(v[1], Value::Date(..)));
    // With relationships that name neither, the decoy is not read.
    let none = rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]);
    let f = base().add("xl/_rels/workbook.xml.rels", &none);
    assert!(matches!(refused(&f), Error::SharedIndex { index: 0, .. }));
    // Without a relationships part, the usual places.
    assert_eq!(values(&base())[0], Value::Text("decoy".into()));
    // Two of either are refused.
    for kind in ["sharedStrings", "styles"] {
        let two = rels(&[
            ("rId1", "worksheet", "worksheets/sheet1.xml"),
            ("rId2", kind, "a.xml"),
            ("rId3", kind, "b.xml"),
        ]);
        let f = base().add("xl/_rels/workbook.xml.rels", &two);
        assert!(matches!(refused(&f), Error::Workbook(_)), "{kind}");
    }
}

#[test]
fn two_sheets_may_not_share_a_relationship_or_a_part() {
    let wb = |list: &str| {
        format!(r#"<workbook xmlns="{NS}" xmlns:r="{RNS}"><sheets>{list}</sheets></workbook>"#)
    };
    let two = book(&[("A", sheet("", "")), ("B", sheet("", ""))]);
    let same_id =
        wb(r#"<sheet name="A" sheetId="1" r:id="rId1"/><sheet name="B" sheetId="2" r:id="rId1"/>"#);
    assert!(matches!(
        refused(&two.clone().add("xl/workbook.xml", &same_id)),
        Error::Workbook(_)
    ));
    let both =
        wb(r#"<sheet name="A" sheetId="1" r:id="rId1"/><sheet name="B" sheetId="2" r:id="rId2"/>"#);
    let one_part = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId2", "worksheet", "worksheets/./sheet1.xml"),
    ]);
    let f = two
        .clone()
        .add("xl/workbook.xml", &both)
        .add("xl/_rels/workbook.xml.rels", &one_part);
    assert_eq!(refused(&f), Error::Workbook("two sheets are one part"));
    // Two relationships of one Id.
    let dup = rels(&[
        ("rId1", "worksheet", "worksheets/sheet1.xml"),
        ("rId1", "worksheet", "worksheets/sheet2.xml"),
        ("rId2", "worksheet", "worksheets/sheet2.xml"),
    ]);
    let f = two
        .add("xl/workbook.xml", &both)
        .add("xl/_rels/workbook.xml.rels", &dup);
    assert_eq!(
        refused(&f),
        Error::Workbook("two relationships have one Id")
    );
}

#[test]
fn sheet_names_are_at_most_31_characters() {
    let name = |n: &str| {
        let f = book(&[("x", sheet("", ""))]);
        let wb = format!(
            r#"<workbook xmlns="{NS}"><sheets><sheet name="{n}" sheetId="1"/></sheets></workbook>"#
        );
        read(&f.add("xl/workbook.xml", &wb), &Limits::default())
    };
    assert!(name(&"a".repeat(31)).is_ok());
    assert!(name(&"日".repeat(31)).is_ok());
    assert!(name(&"😀".repeat(31)).is_ok());
    for n in ["a".repeat(32), "日".repeat(32)] {
        assert!(matches!(name(&n), Err(Error::Workbook(_))), "{n}");
    }
}

#[test]
fn xstring_escapes_are_decoded() {
    for (raw, want) in [
        ("a_x000D_b", "a\rb"),
        ("_x005F_x0041_", "_x0041_"),
        ("a_x0041_b", "aAb"),
        ("_x0041_", "A"),
        ("_x000d_", "\r"),
        ("_xD83D__xDE00_", "😀"),
        ("a_xD83D_b", "a\u{FFFD}b"),
        ("_xDE00_", "\u{FFFD}"),
        ("_xD83D__xD83D__xDE00_", "\u{FFFD}😀"),
        ("_xD83D_", "\u{FFFD}"),
        ("_x00ZZ_", "_x00ZZ_"),
        ("_x41_", "_x41_"),
        ("_x0041", "_x0041"),
        ("x0041_", "x0041_"),
        ("_x", "_x"),
        ("_x00_x0041_", "_x00A"),
        ("日_x0020_本", "日 本"),
        ("__x0041__", "_A_"),
        ("", ""),
    ] {
        let text = raw.replace('&', "&amp;");
        // In a shared string, an inline string, and a formula's string.
        let f = one(&format!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>{text}</t></is></c><c r="C1" t="str"><v>{text}</v></c></row>"#
        ))
        .add("xl/sharedStrings.xml", &strings(&[&text]));
        let v = values(&f);
        for (i, got) in v.iter().enumerate() {
            let want = match (want.is_empty(), i) {
                (true, 1 | 2) => Value::Empty,
                _ => Value::Text(want.into()),
            };
            if want != Value::Empty {
                assert_eq!(*got, want, "{raw:?} in {i}");
            }
        }
    }
    // Runs are joined first: an escape may span them, and a formula is not decoded.
    let sst = format!(r#"<sst xmlns="{NS}"><si><r><t>_x00</t></r><r><t>0D_</t></r></si></sst>"#);
    let f = one(r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><f>"_x0041_"</f></c></row>"#)
        .add("xl/sharedStrings.xml", &sst);
    let cells = &ok(&f).sheets[0].cells;
    assert_eq!(cells[0].value, Value::Text("\r".into()));
    assert_eq!(cells[1].formula.as_deref(), Some("\"_x0041_\""));
}

#[test]
fn elapsed_times_are_numbers_and_times_say_so() {
    let st = |codes: &str| {
        format!(
            r#"<styleSheet xmlns="{NS}"><numFmts>{codes}</numFmts><cellXfs><xf numFmtId="164"/><xf numFmtId="165"/><xf numFmtId="166"/></cellXfs></styleSheet>"#
        )
    };
    let f = one(r#"<row r="1"><c r="A1" s="0"><v>1.25</v></c><c r="B1" s="1"><v>100.5</v></c><c r="C1" s="2"><v>0.5</v></c></row>"#)
        .add(
            "xl/styles.xml",
            &st(r#"<numFmt numFmtId="164" formatCode="[h]:mm:ss"/><numFmt numFmtId="165" formatCode="[m]"/><numFmt numFmtId="166" formatCode="h:mm"/>"#),
        );
    let v = values(&f);
    assert_eq!(v[0], Value::Number(1.25));
    assert_eq!(v[1], Value::Number(100.5));
    match &v[2] {
        Value::Date(d, Shows::Time) => assert_eq!((d.hour, d.minute, d.second), (12, 0, 0)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_date_cell_in_iso_form() {
    for (text, want) in [
        ("2023-03-15", Some((2023, 3, 15, 0, 0, 0, Shows::Date))),
        ("2024-02-29", Some((2024, 2, 29, 0, 0, 0, Shows::Date))),
        (
            "2023-03-15T18:30:05",
            Some((2023, 3, 15, 18, 30, 5, Shows::Both)),
        ),
        (
            "2023-03-15T18:30:05Z",
            Some((2023, 3, 15, 18, 30, 5, Shows::Both)),
        ),
        (
            "2023-03-15T18:30:05.123",
            Some((2023, 3, 15, 18, 30, 5, Shows::Both)),
        ),
        (
            "2023-03-15T18:30",
            Some((2023, 3, 15, 18, 30, 0, Shows::Both)),
        ),
        ("2023-02-29", None),
        ("2023-13-01", None),
        ("2023-00-10", None),
        ("2023-04-31", None),
        ("2023-03-15T24:00:00", None),
        ("2023-03-15T18:60", None),
        ("2023-03-15 18:30", None),
        ("2023-03-15T18:30:05.", None),
        ("15/03/2023", None),
        ("23-03-15", None),
        ("20230315", None),
        ("2023-03-15T18:30:05+01:00", None),
        ("x", None),
    ] {
        let f = one(&format!(
            r#"<row r="1"><c r="A1" t="d"><v>{text}</v></c></row>"#
        ));
        match (want, read(&f, &Limits::default())) {
            (Some((y, mo, d, h, mi, s, shows)), Ok(wb)) => match &wb.sheets[0].cells[0].value {
                Value::Date(t, got) => {
                    assert_eq!(
                        (t.year, t.month, t.day, t.hour, t.minute, t.second, *got),
                        (y, mo, d, h, mi, s, shows),
                        "{text}"
                    );
                }
                other => panic!("{text}: {other:?}"),
            },
            (None, Err(Error::Cell { .. })) => {}
            (want, got) => panic!("{text}: {want:?} {got:?}"),
        }
    }
}

#[test]
fn a_fallback_is_not_read_beside_its_choice() {
    let ns = "http://schemas.openxmlformats.org/markup-compatibility/2006";
    let sheet_xml = format!(
        r#"<worksheet xmlns="{NS}" xmlns:mc="{ns}"><sheetData>
             <row r="1"><c r="A1"><v>1</v></c></row>
             <mc:AlternateContent><mc:Choice Requires="x"><row r="2"><c r="A2"><v>2</v></c></row></mc:Choice>
               <mc:Fallback><row r="2"><c r="A2"><v>99</v></c></row><row r="3"><c r="A3"><v>98</v></c></row></mc:Fallback>
             </mc:AlternateContent>
             <row r="4"><c r="A4"><v>4</v></c></row>
           </sheetData></worksheet>"#
    );
    let f = book(&[("S", sheet_xml)]);
    assert_eq!(
        values(&f),
        [Value::Number(1.0), Value::Number(2.0), Value::Number(4.0)]
    );
    // And in the other parts.
    let sst = format!(
        r#"<sst xmlns="{NS}" xmlns:mc="{ns}"><si><t>a</t></si><mc:AlternateContent><mc:Fallback><si><t>b</t></si></mc:Fallback></mc:AlternateContent></sst>"#
    );
    let f =
        one(r#"<row r="1"><c r="A1" t="s"><v>1</v></c></row>"#).add("xl/sharedStrings.xml", &sst);
    assert!(matches!(refused(&f), Error::SharedIndex { index: 1, .. }));
}

#[test]
fn an_attribute_too_long_to_read_is_refused_not_absent() {
    let l = Limits {
        max_value: 80,
        ..Limits::default()
    };
    let long = "A".repeat(100);
    let go = |xml: String| read(&one(&xml), &l);
    // `r` on a cell or a row, `s` and `t`.
    assert!(matches!(
        go(format!(r#"<row r="1"><c r="{long}1"><v>1</v></c></row>"#)),
        Err(Error::Reference { .. })
    ));
    assert!(matches!(
        go(format!(
            r#"<row r="{}"><c><v>1</v></c></row>"#,
            "1".repeat(100)
        )),
        Err(Error::Reference { .. })
    ));
    assert!(matches!(
        go(format!(
            r#"<row r="1"><c r="A1" s="{}"><v>1</v></c></row>"#,
            "1".repeat(100)
        )),
        Err(Error::Cell { .. })
    ));
    assert!(matches!(
        go(format!(
            r#"<row r="1"><c r="A1" t="{long}"><v>1</v></c></row>"#
        )),
        Err(Error::Cell { .. })
    ));
    // Another attribute, a long one, is not read and not refused.
    assert!(
        go(format!(
            r#"<row r="1" spans="{long}"><c r="A1" x="{long}"><v>1</v></c></row>"#
        ))
        .is_ok()
    );
    // A cell with no `r` still follows the one before.
    assert!(go(r#"<row><c><v>1</v></c><c><v>2</v></c></row>"#.into()).is_ok());
}

#[test]
fn a_backwards_merge_a_bad_boolean_and_such_are_refused_as_documented() {
    for (xml, tail) in [
        (r#"<row r="1"><c r="A1" t="b"><v>TRUE</v></c></row>"#, ""),
        (r#"<row r="1"><c r="A1"><v>1e400</v></c></row>"#, ""),
        (r#"<row r="1"><c r="$A$1"><v>1</v></c></row>"#, ""),
        (r#"<row r="1"><c r="a1"><v>1</v></c></row>"#, ""),
        ("", r#"<mergeCells><mergeCell ref="B2:A1"/></mergeCells>"#),
    ] {
        let f = book(&[("S", sheet(xml, tail))]);
        assert!(read(&f, &Limits::default()).is_err(), "{xml}{tail}");
    }
}

#[test]
fn xstring_with_non_ascii_after_the_x_does_not_panic_and_keeps_the_text() {
    // A multi-byte character at each offset of the four digits and the close.
    for raw in [
        "_x000é",
        "_x00é0",
        "_x0é00",
        "_xé000",
        "_x000é_",
        "_xabcé",
        "_x0😀",
        "_x00日",
        "_x000日_x0041_",
        "_x日",
        "_xé",
        "_x000_é",
        "_x0041é",
    ] {
        let f = one(&format!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>{raw}</t></is></c><c r="C1" t="str"><v>{raw}</v></c></row>"#
        ))
        .add("xl/sharedStrings.xml", &strings(&[raw]));
        let want = raw.replace("_x0041_", "A");
        for v in values(&f) {
            assert_eq!(v, Value::Text(want.clone()), "{raw:?}");
        }
    }
}

#[test]
fn xstring_maps_control_characters_to_the_replacement_character() {
    for (raw, want) in [
        ("_x0000_", "\u{FFFD}"),
        ("_x001B_[31m", "\u{FFFD}[31m"),
        ("_x001b_", "\u{FFFD}"),
        ("_x0008_", "\u{FFFD}"),
        ("_x000B_", "\u{FFFD}"),
        ("_x000C_", "\u{FFFD}"),
        ("_x000E_", "\u{FFFD}"),
        ("_x001F_", "\u{FFFD}"),
        ("a_x0009_b", "a\tb"),
        ("a_x000A_b", "a\nb"),
        ("a_x000D_b", "a\rb"),
        ("_x0020_", " "),
    ] {
        let f = one(&format!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>{raw}</t></is></c></row>"#
        ));
        assert_eq!(values(&f), [Value::Text(want.into())], "{raw:?}");
    }
}

#[test]
fn a_workbook_or_relationship_attribute_too_long_to_read_is_refused() {
    let l = Limits {
        max_value: 80,
        ..Limits::default()
    };
    let long = "r".repeat(100);
    let refuses = |f: &Files| matches!(read(f, &l), Err(Error::Workbook(_)));
    let sheet_xml = sheet(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#, "");
    let wb = |rid: &str| {
        format!(
            r#"<workbook xmlns="{NS}" xmlns:r="{RNS}"><sheets><sheet name="S" sheetId="1" r:id="{rid}"/></sheets></workbook>"#
        )
    };
    let with = |rid: &str, rel: &str| {
        Files::default()
            .add("xl/workbook.xml", &wb(rid))
            .add("xl/worksheets/sheet1.xml", &sheet_xml)
            .add(
                "xl/_rels/workbook.xml.rels",
                &format!(r#"<Relationships xmlns="{PKG}">{rel}</Relationships>"#),
            )
    };
    let good = format!(
        r#"<Relationship Id="rId1" Type="{OD}/worksheet" Target="worksheets/sheet1.xml"/>"#
    );
    assert!(read(&with("rId1", &good), &l).is_ok());
    // r:id on the sheet.
    assert!(refuses(&with(&long, &good)));
    // Id, Type and Target on a relationship.
    for rel in [
        format!(
            r#"<Relationship Id="{long}" Type="{OD}/worksheet" Target="worksheets/sheet1.xml"/>"#
        ),
        format!(
            r#"<Relationship Id="rId1" Type="{OD}/worksheet/{long}" Target="worksheets/sheet1.xml"/>"#
        ),
        format!(
            r#"<Relationship Id="rId1" Type="{OD}/worksheet" Target="worksheets/{long}.xml"/>"#
        ),
        format!(r#"{good}<Relationship Id="rId2" Type="{OD}/styles" Target="{long}.xml"/>"#),
    ] {
        assert!(refuses(&with("rId1", &rel)), "{rel}");
    }
}

//! Workbooks built by hand: the parts of an `.xlsx`, as strings.
#![allow(dead_code)]

use kaisheet::{Limits, Parts, Workbook};

pub const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const RNS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Parts by name.
#[derive(Default, Clone)]
pub struct Files(pub Vec<(String, Vec<u8>)>);

impl Parts for Files {
    fn part(&self, name: &str) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.as_slice())
    }
}

impl Files {
    pub fn add(mut self, name: &str, xml: &str) -> Self {
        self.0.retain(|(n, _)| n != name);
        self.0.push((name.into(), xml.as_bytes().to_vec()));
        self
    }
}

/// `<worksheet>` around `rows` (and anything after sheetData in `tail`).
pub fn sheet(rows: &str, tail: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="{NS}"><sheetData>{rows}</sheetData>{tail}</worksheet>"#
    )
}

/// A workbook of sheets (name, XML), with no relationships part: sheet N is
/// `xl/worksheets/sheetN.xml`.
pub fn book(sheets: &[(&str, String)]) -> Files {
    let list: String = sheets
        .iter()
        .enumerate()
        .map(|(i, (n, _))| {
            format!(
                r#"<sheet name="{n}" sheetId="{}" r:id="rId{}"/>"#,
                i + 1,
                i + 1
            )
        })
        .collect();
    let mut f = Files::default().add(
        "xl/workbook.xml",
        &format!(r#"<workbook xmlns="{NS}" xmlns:r="{RNS}"><sheets>{list}</sheets></workbook>"#),
    );
    for (i, (_, xml)) in sheets.iter().enumerate() {
        f = f.add(&format!("xl/worksheets/sheet{}.xml", i + 1), xml);
    }
    f
}

pub fn one(rows: &str) -> Files {
    book(&[("S", sheet(rows, ""))])
}

pub fn strings(items: &[&str]) -> String {
    let si: String = items
        .iter()
        .map(|s| format!("<si><t>{s}</t></si>"))
        .collect();
    format!(r#"<sst xmlns="{NS}">{si}</sst>"#)
}

pub fn read(f: &Files) -> Result<Workbook, kaisheet::Error> {
    kaisheet::read(f, &Limits::default())
}

pub fn ok(f: &Files) -> Workbook {
    read(f).unwrap()
}

pub fn refused(f: &Files) -> kaisheet::Error {
    read(f).unwrap_err()
}

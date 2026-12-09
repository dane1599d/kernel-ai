//! Shared helpers: parse against an optional base, and check a table of
//! `(input, base, expected href or None for failure)`.
#![allow(dead_code)]

use weburl::{Error, Limits, Url};

pub fn parse(input: &str, base: &str) -> Result<Url, Error> {
    let base = (!base.is_empty()).then(|| Url::parse(base).expect("the base parses"));
    Url::parse_with(input, base.as_ref(), &Limits::default())
}

/// Each case's href, or its failure; and every href that parses reads back
/// as the same URL.
pub fn check(cases: &[(&str, &str, Option<&str>)]) {
    let mut wrong = Vec::new();
    for &(input, base, want) in cases {
        let got = parse(input, base);
        match (&got, want) {
            (Ok(url), Some(href)) if url.href() == href => {
                let again = Url::parse(href).expect("an href parses");
                assert_eq!(&again, url, "{href:?} reads back differently");
            }
            (Err(_), None) => {}
            _ => wrong.push(format!(
                "{input:?} on {base:?}: got {:?}, want {want:?}",
                got.map(|u| u.href())
            )),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

pub fn url(s: &str) -> Url {
    Url::parse(s).unwrap_or_else(|e| panic!("{s:?}: {e:?}"))
}

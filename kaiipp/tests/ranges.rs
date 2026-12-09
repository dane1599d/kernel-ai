//! Page ranges, copies and collation.

use kaiipp::ranges::{
    Copies, MAX_COPIES, MAX_RANGES, MAX_TEXT, PageRanges, PrintRange, RangeError,
};
use kaiipp::{Attribute, Group, GroupTag, Message, Value};

fn ok(text: &str, pages: u32) -> Vec<(u32, u32)> {
    PageRanges::parse(text, pages).unwrap().ranges().to_vec()
}

fn err(text: &str, pages: u32) -> RangeError {
    PageRanges::parse(text, pages).unwrap_err()
}

#[test]
fn the_example_from_the_dialog() {
    let r = PageRanges::parse("1-3, 5, 8-", 10).unwrap();
    assert_eq!(r.ranges(), [(1, 3), (5, 5), (8, 10)]);
    assert_eq!(r.page_total(), 3 + 1 + 3);
    assert_eq!(r.text(), "1-3,5,8-10");
    assert!(r.contains(1) && r.contains(5) && r.contains(10));
    assert!(!r.contains(4) && !r.contains(0) && !r.contains(11) && !r.contains(u32::MAX));
    assert!(!r.is_all());
    assert_eq!(r.document_pages(), 10);
    // As the IPP attribute.
    let a = r.attribute();
    assert_eq!(a.name, "page-ranges");
    assert_eq!(
        a.values,
        [Value::Range(1, 3), Value::Range(5, 5), Value::Range(8, 10)]
    );
}

#[test]
fn ranges_are_sorted_and_merged_and_an_open_end_is_closed() {
    assert_eq!(ok("5, 1-3", 9), [(1, 3), (5, 5)]);
    assert_eq!(ok("1-3, 4-5", 9), [(1, 5)], "touching ranges merge");
    assert_eq!(ok("1-5, 3-7", 9), [(1, 7)], "so do overlapping ones");
    assert_eq!(ok("3-4, 1-9", 9), [(1, 9)]);
    assert_eq!(ok("1,1,1", 3), [(1, 1)]);
    assert_eq!(ok("2, 1, 3", 3), [(1, 3)]);
    assert_eq!(ok("7-", 9), [(7, 9)]);
    assert_eq!(ok("9-", 9), [(9, 9)]);
    assert_eq!(ok("1-", 1), [(1, 1)]);
    assert_eq!(ok("1-,2-", 5), [(1, 5)]);
    assert_eq!(ok("1-1", 5), [(1, 1)]);
    assert_eq!(ok("2-2, 4-4", 5), [(2, 2), (4, 4)]);
    assert!(PageRanges::parse("1-", 5).unwrap().is_all());
    assert!(PageRanges::all(5).unwrap().is_all());
    assert_eq!(PageRanges::all(5).unwrap().text(), "1-5");
    assert_eq!(PageRanges::all(1).unwrap().text(), "1");
}

#[test]
fn spaces_and_one_trailing_comma() {
    assert_eq!(ok("  1 - 3 ,  5 ", 9), [(1, 3), (5, 5)]);
    assert_eq!(ok("1-3,5,", 9), [(1, 3), (5, 5)]);
    assert_eq!(ok("1-3,5 , ", 9), [(1, 3), (5, 5)]);
    assert_eq!(ok("\t1\t,\t2\t", 9), [(1, 2)]);
    assert_eq!(ok("007, 0002-0003", 9), [(2, 3), (7, 7)], "leading zeros");
    assert_eq!(ok("1 -", 9), [(1, 9)]);
    // Two commas, a lone one, a leading one are empty parts.
    assert_eq!(err("1,,2", 9), RangeError::EmptyPart);
    assert_eq!(err("1,2,,", 9), RangeError::EmptyPart);
    assert_eq!(err(",", 9), RangeError::EmptyPart);
    assert_eq!(err(",1", 9), RangeError::EmptyPart);
    assert_eq!(err("1, ,2", 9), RangeError::EmptyPart);
    // Nothing at all.
    assert_eq!(err("", 9), RangeError::Empty);
    assert_eq!(err("   ", 9), RangeError::Empty);
    assert_eq!(err("\t", 9), RangeError::Empty);
}

#[test]
fn what_is_refused() {
    assert_eq!(err("0", 9), RangeError::PageZero);
    assert_eq!(err("00", 9), RangeError::PageZero);
    assert_eq!(err("0-3", 9), RangeError::PageZero);
    assert_eq!(err("1-0", 9), RangeError::PageZero);
    assert_eq!(err("5-3", 9), RangeError::Reversed);
    assert_eq!(err("2-1", 9), RangeError::Reversed);
    assert_eq!(err("1--2", 9), RangeError::BadNumber);
    assert_eq!(err("-5", 9), RangeError::BadNumber, "no open start");
    assert_eq!(err("-", 9), RangeError::BadNumber);
    assert_eq!(err("1-2-3", 9), RangeError::BadNumber);
    assert_eq!(err("a", 9), RangeError::BadNumber);
    assert_eq!(err("1a", 9), RangeError::BadNumber);
    assert_eq!(err("1e3", 9), RangeError::BadNumber);
    assert_eq!(err("+1", 9), RangeError::BadNumber);
    assert_eq!(err("1.5", 9), RangeError::BadNumber);
    assert_eq!(err("1 2", 9), RangeError::BadNumber);
    assert_eq!(err("1;2", 9), RangeError::BadNumber);
    assert_eq!(err("all", 9), RangeError::BadNumber);
    // Not ASCII digits: Arabic-Indic, full-width, superscript.
    assert_eq!(err("٣", 9), RangeError::BadNumber);
    assert_eq!(err("１", 9), RangeError::BadNumber);
    assert_eq!(err("1-３", 9), RangeError::BadNumber);
    assert_eq!(err("²", 9), RangeError::BadNumber);
    assert_eq!(err("1\u{0}", 9), RangeError::BadNumber);
    assert_eq!(err("1\n", 9), RangeError::BadNumber);
    assert_eq!(err("1\u{a0}", 9), RangeError::BadNumber);
    // Past the end.
    assert_eq!(err("3-", 2), RangeError::PastEnd);
    assert_eq!(err("10", 9), RangeError::PastEnd);
    assert_eq!(err("1-10", 9), RangeError::PastEnd);
    assert_eq!(err("1-3, 20", 9), RangeError::PastEnd);
    assert_eq!(err("2-", 1), RangeError::PastEnd);
    // A number past u32, and past the document.
    assert_eq!(err("4294967296", 9), RangeError::TooBig);
    assert_eq!(err("99999999999999999999999999", 9), RangeError::TooBig);
    assert_eq!(err("1-4294967296", 9), RangeError::TooBig);
    assert_eq!(err("4294967295", 9), RangeError::PastEnd);
    assert_eq!(
        ok(&format!("{}1", "0".repeat(30)), 9),
        [(1, 1)],
        "zeros are not a size"
    );
}

#[test]
fn a_document_of_no_pages_has_no_ranges() {
    assert_eq!(err("1", 0), RangeError::NoPages);
    assert_eq!(err("", 0), RangeError::NoPages);
    assert_eq!(err("1-", 0), RangeError::NoPages);
    assert_eq!(PageRanges::all(0).unwrap_err(), RangeError::NoPages);
    // Too many pages for IPP's integer.
    assert_eq!(PageRanges::all(u32::MAX).unwrap_err(), RangeError::NoPages);
    assert_eq!(err("1", i32::MAX as u32 + 1), RangeError::NoPages);
    let big = PageRanges::parse("1-", i32::MAX as u32).unwrap();
    assert_eq!(big.ranges(), [(1, i32::MAX as u32)]);
    assert_eq!(big.attribute().values, [Value::Range(1, i32::MAX)]);
    assert_eq!(big.page_total(), i32::MAX as u32);
}

#[test]
fn a_hundred_ranges_and_not_one_more() {
    let hundred: Vec<String> = (1..=MAX_RANGES).map(|i| (i * 2).to_string()).collect();
    let text = hundred.join(",");
    assert!(text.len() < MAX_TEXT);
    let r = PageRanges::parse(&text, 1000).unwrap();
    assert_eq!(r.ranges().len(), MAX_RANGES, "even pages do not touch");
    let more = format!("{text},300");
    assert_eq!(err(&more, 1000), RangeError::TooMany);
    // Counted as written: a hundred ones merge to one, a 101st is too many.
    let ones = vec!["1"; MAX_RANGES].join(",");
    assert_eq!(ok(&ones, 5), [(1, 1)]);
    assert_eq!(err(&format!("{ones},1"), 5), RangeError::TooMany);
    assert_eq!(
        ok(&format!("{ones},"), 5),
        [(1, 1)],
        "a trailing comma is not a part"
    );
    // The text cap.
    assert_eq!(err(&"1,".repeat(MAX_TEXT), 5), RangeError::TooLong);
    assert_eq!(err(&" ".repeat(MAX_TEXT + 1), 5), RangeError::TooLong);
    assert_eq!(err(&"9".repeat(1 << 20), 5), RangeError::TooLong);
    assert_eq!(err(&"1".repeat(MAX_TEXT), 5), RangeError::TooBig);
}

#[test]
fn copies_and_collation_as_attributes() {
    assert_eq!(Copies::new(1).unwrap().get(), 1);
    assert_eq!(Copies::new(MAX_COPIES).unwrap().get(), 999);
    assert_eq!(Copies::new(0), Err(RangeError::BadCopies));
    assert_eq!(Copies::new(1000), Err(RangeError::BadCopies));
    assert_eq!(Copies::new(u32::MAX), Err(RangeError::BadCopies));
    assert_eq!(Copies::parse(" 12 ").unwrap().get(), 12);
    for bad in [
        "",
        "0",
        "1000",
        "-1",
        "1.0",
        "٣",
        "abc",
        "99999999999999999999",
        " ",
    ] {
        assert_eq!(Copies::parse(bad), Err(RangeError::BadCopies), "{bad:?}");
    }
    // Defaults send nothing.
    assert_eq!(PrintRange::default().attributes(), []);
    let one_page_all = PrintRange {
        pages: Some(PageRanges::all(7).unwrap()),
        ..PrintRange::default()
    };
    assert_eq!(one_page_all.attributes(), [], "every page is the default");
    // Ranges, copies, collated.
    let job = PrintRange {
        pages: Some(PageRanges::parse("1-3, 5", 9).unwrap()),
        copies: Copies::new(3).unwrap(),
        collate: true,
    };
    let a = job.attributes();
    let names: Vec<_> = a.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        ["page-ranges", "copies", "multiple-document-handling"]
    );
    assert_eq!(a[1].values, [Value::Integer(3)]);
    assert_eq!(
        a[2].values,
        [Value::Keyword("separate-documents-collated-copies".into())]
    );
    let un = PrintRange {
        collate: false,
        ..job.clone()
    }
    .attributes();
    assert_eq!(
        un[2].values,
        [Value::Keyword(
            "separate-documents-uncollated-copies".into()
        )]
    );
    // One copy has nothing to collate.
    let single = PrintRange {
        copies: Copies::ONE,
        ..job
    }
    .attributes();
    assert_eq!(single.len(), 1);
}

#[test]
fn the_attributes_survive_encoding() {
    let job = PrintRange {
        pages: Some(PageRanges::parse("1-3, 5, 8-", 10).unwrap()),
        copies: Copies::new(2).unwrap(),
        collate: false,
    };
    let mut m = Message::new((2, 0), 0x0002, 1);
    let mut g = Group::new(GroupTag::JOB);
    for a in job.attributes() {
        g.push(a);
    }
    m.groups.push(g);
    let bytes = m.encode(b"").unwrap();
    let (back, rest) = Message::decode(&bytes).unwrap();
    assert!(rest.is_empty());
    assert_eq!(back, m);
    let ranges: &Attribute = &back.groups[0].attributes[0];
    assert_eq!(ranges.name, "page-ranges");
    assert_eq!(ranges.values.len(), 3);
}

#[test]
fn every_text_of_small_characters_is_an_answer() {
    // All strings of up to 4 characters from an alphabet of what matters:
    // answers, never a panic, and an answer is always well formed.
    let alphabet = ['0', '1', '5', '9', '-', ',', ' ', 'x', '٣'];
    let mut count = 0u32;
    let mut stack = vec![String::new()];
    while let Some(s) = stack.pop() {
        if let Ok(r) = PageRanges::parse(&s, 9) {
            count += 1;
            let rs = r.ranges();
            assert!(!rs.is_empty() && rs.len() <= MAX_RANGES);
            for w in rs.windows(2) {
                assert!(w[0].1 + 1 < w[1].0, "{s:?}: {rs:?} sorted, apart");
            }
            for &(a, b) in rs {
                assert!(1 <= a && a <= b && b <= 9);
            }
            // Written back it reads back the same.
            assert_eq!(PageRanges::parse(&r.text(), 9).unwrap(), r);
        }
        if s.chars().count() < 4 {
            for c in alphabet {
                stack.push(format!("{s}{c}"));
            }
        }
    }
    assert!(count > 100, "{count}");
}

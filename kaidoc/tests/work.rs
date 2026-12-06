//! Work grows with the input, not with what the input says: a counting
//! allocator totals every byte asked for while a hostile part is read, and the
//! total must stay within a small multiple of the part. One counting test, so
//! nothing else allocates while it counts. (Allocation is what is counted: CPU
//! work is bounded by the cases in `hostile.rs`, not measured here.)

mod common;

use common::*;
use kaidoc::{Error, Limits, read_docx, read_odt};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static ASKED: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.fetch_add(l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.fetch_add(n.saturating_sub(l.size()), Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Bytes asked for while `f` runs.
fn asked<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.load(Ordering::Relaxed);
    let out = f();
    (out, ASKED.load(Ordering::Relaxed) - before)
}

/// Reads `xml` as an odt and checks the work stayed within 32 times the part
/// and a megabyte.
fn odt_bounded(what: &str, xml: &str) -> Result<kaidoc::Doc, Error> {
    let (out, bytes) = asked(|| read_odt(&[("content.xml", xml.as_bytes())], &Limits::default()));
    let allowed = 32 * xml.len() + (1 << 20);
    assert!(
        bytes <= allowed,
        "{what}: {bytes} bytes asked for from a {} byte part",
        xml.len()
    );
    out
}

#[test]
fn work_is_bounded_by_the_input() {
    // A long list-style name under many levels: once per level was a copy.
    let name = "n".repeat(4000);
    let levels: String = (1..=3000)
        .map(|i| format!(r#"<text:list-level-style-number text:level="{i}"/>"#))
        .collect();
    let styles = format!(r#"<text:list-style style:name="{name}">{levels}</text:list-style>"#);
    odt_bounded("levels", &odt_xml(&styles, "<text:p/>")).ok();

    // A long name on the outer list, and many lists inside it.
    let nested = format!(
        "<text:list text:style-name=\"{}\">{}<text:p>x</text:p>{}",
        "m".repeat(4000),
        "<text:list>".repeat(90),
        "</text:list>".repeat(91)
    );
    odt_bounded("nested lists", &odt_xml("", &nested)).ok();

    // A name too long to be one, on a list with many items.
    let name = "s".repeat(3000);
    let styles = format!(
        r#"<text:list-style style:name="{name}"><text:list-level-style-number text:level="1"/></text:list-style>"#
    );
    let items = "<text:list-item><text:p>x</text:p></text:list-item>".repeat(20_000);
    let body = format!(r#"<text:list text:style-name="{name}">{items}</text:list>"#);
    odt_bounded("long list name", &odt_xml(&styles, &body)).ok();

    // Paragraph and span styles that point at a long parent: the model's own
    // size, in proportion to the part.
    let parent = "p".repeat(3000);
    let styles = format!(
        r#"<style:style style:name="{parent}"><style:text-properties fo:font-weight="bold"/></style:style>
        <style:style style:name="c" style:parent-style-name="{parent}"/>"#
    );
    let body =
        r#"<text:p text:style-name="c"><text:span text:style-name="c">x</text:span></text:p>"#
            .repeat(20_000);
    let doc = odt_bounded("parents", &odt_xml(&styles, &body)).unwrap();
    assert_eq!(doc.blocks.len(), 20_000);
}

#[test]
fn tables_count_against_a_ceiling() {
    let limits = Limits {
        max_cells: 100,
        ..Limits::default()
    };
    let xml = docx_xml(&"<w:tbl/>".repeat(101));
    assert_eq!(
        read_docx(&[("word/document.xml", xml.as_bytes())], &limits),
        Err(Error::TooBig("cells"))
    );
    let xml = odt_xml("", &"<table:table/>".repeat(101));
    assert_eq!(
        read_odt(&[("content.xml", xml.as_bytes())], &limits),
        Err(Error::TooBig("cells"))
    );
}

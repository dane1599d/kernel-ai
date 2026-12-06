//! Work grows with the input, not with what the input says: a counting
//! allocator totals every byte asked for while a hostile file is read, and the
//! total must stay within a small multiple of the file. One counting test, so
//! nothing else allocates while it counts. (Allocation is what is counted: the
//! passes over the text are each one scan, which `hostile.rs` exercises.)

use kaivtt::{Error, Limits, Track};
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

/// Parses `text` and checks the work stayed within 40 times it and a megabyte.
fn bounded(what: &str, text: &str) -> Result<Track, Error> {
    let before = ASKED.load(Ordering::Relaxed);
    // Roomy cue and block ceilings, so long text is read rather than refused.
    let roomy = Limits {
        max_cue: 8 << 20,
        max_block: 8 << 20,
        ..Limits::default()
    };
    let out = Track::parse(text.as_bytes(), &roomy);
    let bytes = ASKED.load(Ordering::Relaxed) - before;
    let allowed = 40 * text.len() + (1 << 20);
    assert!(
        bytes <= allowed,
        "{what}: {bytes} bytes asked for from {} bytes",
        text.len()
    );
    out
}

fn file(body: &str) -> String {
    format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{body}\n")
}

#[test]
fn work_is_bounded_by_the_input() {
    let n = 50_000;
    // Text that is nothing but markup starts.
    assert!(bounded("lt", &file(&"<".repeat(n))).is_ok());
    assert!(bounded("ltgt", &file(&"<>".repeat(n))).is_ok());
    assert!(bounded("amp", &file(&"&".repeat(n))).is_ok());
    assert!(bounded("amp#", &file(&"&#x1;&#;&x".repeat(n / 8))).is_ok());
    assert!(bounded("long tag", &file(&format!("<i {}>", "a ".repeat(n)))).is_ok());
    assert!(bounded("classes", &file(&format!("<c{}>x", ".a".repeat(n)))).is_ok());
    assert!(bounded("annotation", &file(&format!("<v {}>x", "a ".repeat(n)))).is_ok());
    assert!(bounded("end tags", &file(&"</i>".repeat(n / 4))).is_ok());
    assert!(bounded("stamps", &file(&"<00:00.000>".repeat(n / 10))).is_ok());
    // Elements to the depth cap, then siblings, then a deep close.
    let deep = format!("{}{}", "<i>".repeat(30), "<b>x</b>".repeat(n / 8));
    assert!(bounded("siblings", &file(&deep)).is_ok());
    assert_eq!(
        bounded("past the cap", &file(&"<i>".repeat(n))),
        Err(Error::TooDeep)
    );
    // Lines.
    assert!(bounded("blank lines", &format!("WEBVTT\n{}", "\n".repeat(n))).is_ok());
    assert!(bounded("arrows", &format!("WEBVTT\n\n{}", "-->\n".repeat(n))).is_ok());
    assert!(bounded("ids", &format!("WEBVTT\n\n{}", "id\n".repeat(n))).is_ok());
    assert!(
        bounded(
            "notes",
            &format!("WEBVTT\n\n{}", "NOTE\nx\n\n".repeat(n / 8))
        )
        .is_ok()
    );
    assert!(bounded("text lines", &file(&"line\n".repeat(n / 5))).is_ok());
    assert!(
        bounded(
            "crlf",
            &format!(
                "WEBVTT\r\n\r\n{}",
                "00:00.000 --> 00:01.000\r\nx\r\n\r\n".repeat(n / 30)
            )
        )
        .is_ok()
    );
    assert!(bounded("nul", &file(&"\0".repeat(n))).is_ok());
    // Settings and long ids.
    assert!(
        bounded(
            "settings",
            &format!(
                "WEBVTT\n\n00:00.000 --> 00:01.000{}\nx\n",
                " line:1,end".repeat(n / 11)
            )
        )
        .is_ok()
    );
    assert!(
        bounded(
            "bad stamps",
            &format!(
                "WEBVTT\n\n{}",
                "00:00.000 --> 00:00.000\nx\n\n".repeat(n / 26)
            )
        )
        .is_ok()
    );
    // Many cues, and one long one up to its ceiling.
    let t = bounded(
        "many cues",
        &format!(
            "WEBVTT\n\n{}",
            "00:00.000 --> 00:01.000\nx\n\n".repeat(n / 26)
        ),
    );
    assert_eq!(t.unwrap().cues.len(), n / 26);
    assert!(bounded("long cue", &file(&"a<i>b</i>&amp;".repeat(4000))).is_ok());
    // A region and a style at their ceilings.
    assert!(
        bounded(
            "style",
            &format!("WEBVTT\n\nSTYLE\n{}\n", "x".repeat(60_000))
        )
        .is_ok()
    );
    // Active cues is a scan, not a copy.
    let t = Track::parse(
        format!(
            "WEBVTT\n\n{}",
            "00:00.000 --> 00:01.000\nx\n\n".repeat(2000)
        )
        .as_bytes(),
        &Limits::default(),
    )
    .unwrap();
    let before = ASKED.load(Ordering::Relaxed);
    assert_eq!(t.active(500).count(), 2000);
    assert_eq!(ASKED.load(Ordering::Relaxed) - before, 0);
}

//! Work grows with the input, not with what the input says: a counting
//! allocator totals every byte asked for while a hostile file is read, and the
//! total must stay within a small multiple of the file. The tests take turns, so
//! nothing else allocates while one counts. (Allocation is what is counted: the
//! passes over the text are each one scan, which `hostile.rs` exercises.)

use kaivtt::{Error, Limits, Track};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// The tests count a global total, so they run one at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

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

/// Parses `text` and checks the work stayed within 48 times it and 64 KiB (the worst shape here, text and a one-child element, is about 36; what is kept is bounded outright by `max_nodes`).
/// The shapes are sized so the slack does not decide it: it is under a tenth
/// of what each is allowed.
fn bounded(what: &str, text: &str) -> Result<Track, Error> {
    let before = ASKED.load(Ordering::Relaxed);
    // Roomy cue and block ceilings, so long text is read rather than dropped.
    let roomy = Limits {
        max_cue: 8 << 20,
        max_block: 8 << 20,
        max_timing: 8 << 20,
        max_nodes: 100_000_000,
        ..Limits::default()
    };
    let out = Track::parse(text.as_bytes(), &roomy);
    let bytes = ASKED.load(Ordering::Relaxed) - before;
    let allowed = 48 * text.len() + (1 << 16);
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
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let n = 400_000;
    // Text that is nothing but markup starts.
    assert!(bounded("lt", &file(&"<".repeat(n))).is_ok());
    assert!(bounded("ltgt", &file(&"<>".repeat(n / 2))).is_ok());
    assert!(bounded("amp", &file(&"&".repeat(n))).is_ok());
    assert!(bounded("amp#", &file(&"&#x1;&#;&x".repeat(n / 8))).is_ok());
    assert!(bounded("long tag", &file(&format!("<i {}>", "a ".repeat(n / 2)))).is_ok());
    assert!(bounded("classes", &file(&format!("<c{}>x", ".a".repeat(n / 2)))).is_ok());
    assert!(bounded("annotation", &file(&format!("<v {}>x", "a ".repeat(n / 2)))).is_ok());
    assert!(
        bounded(
            "entity annotation",
            &file(&format!("<v {}>x", "&amp;".repeat(n / 5)))
        )
        .is_ok()
    );
    assert!(bounded("end tags", &file(&"</i>".repeat(n / 4))).is_ok());
    assert!(bounded("stamps", &file(&"<00:00.000>".repeat(n / 10))).is_ok());
    // The shape that is the worst per byte: closed elements, one child each.
    let deep = format!("{}{}", "<i>".repeat(30), "<b>x</b>".repeat(n / 8));
    assert!(bounded("siblings", &file(&deep)).is_ok());
    assert!(bounded("empty elements", &file(&"<b></b>".repeat(n / 7))).is_ok());
    assert!(bounded("text and elements", &file(&"a<b>c</b>".repeat(n / 9))).is_ok());
    let t = bounded("past the cap", &file(&"<i>".repeat(n)));
    assert_eq!(t.unwrap().skipped, 1);
    // Lines.
    assert!(bounded("blank lines", &format!("WEBVTT\n{}", "\n".repeat(n))).is_ok());
    assert!(bounded("arrows", &format!("WEBVTT\n\n{}", "-->\n".repeat(n / 4))).is_ok());
    assert!(bounded("ids", &format!("WEBVTT\n\n{}", "id\n".repeat(n / 3))).is_ok());
    assert!(
        bounded(
            "notes",
            &format!("WEBVTT\n\n{}", "NOTE\nx\n\n".repeat(n / 8))
        )
        .is_ok()
    );
    assert!(bounded("text lines", &file(&"line\n".repeat(n / 5))).is_ok());
    let crlf = "00:00.000 --> 00:01.000\r\nx\r\n\r\n".repeat(n / 30);
    assert!(bounded("crlf", &format!("WEBVTT\r\n\r\n{crlf}")).is_ok());
    assert!(bounded("nul", &file(&"\0".repeat(n))).is_ok());
    // The header, regions, styles and settings.
    assert!(bounded("title", &format!("WEBVTT {}\n", "t".repeat(n))).is_ok());
    assert!(
        bounded(
            "header lines",
            &format!("WEBVTT\n{}", "Kind: x\n".repeat(n / 8))
        )
        .is_ok()
    );
    assert!(bounded("region", &format!("WEBVTT\n\nREGION\n{}\n", "x".repeat(n))).is_ok());
    assert!(
        bounded(
            "regions",
            &format!("WEBVTT\n\n{}", "REGION\nid:x\n\n".repeat(1000))
        )
        .is_ok()
    );
    assert!(
        bounded(
            "style",
            &format!("WEBVTT\n\nSTYLE\n{}\n", "x\n".repeat(n / 2))
        )
        .is_ok()
    );
    let settings = " line:1,end".repeat(n / 11);
    assert!(
        bounded(
            "settings",
            &format!("WEBVTT\n\n00:00.000 --> 00:01.000{settings}\nx\n")
        )
        .is_ok()
    );
    assert!(
        bounded(
            "region setting",
            &format!(
                "WEBVTT\n\n00:00.000 --> 00:01.000 region:{}\nx\n",
                "r".repeat(n)
            )
        )
        .is_ok()
    );
    assert!(
        bounded(
            "zero length",
            &format!(
                "WEBVTT\n\n{}",
                "00:00.000 --> 00:00.000\nx\n\n".repeat(n / 26)
            )
        )
        .is_ok()
    );
    assert!(
        bounded(
            "bad stamps",
            &format!(
                "WEBVTT\n\n{}",
                "00:0.000 --> 00:01.000\nx\n\n".repeat(n / 26)
            )
        )
        .is_ok()
    );
    // Many cues, and one long one.
    let t = bounded(
        "many cues",
        &format!(
            "WEBVTT\n\n{}",
            "00:00.000 --> 00:01.000\nx\n\n".repeat(n / 26)
        ),
    );
    assert_eq!(t.unwrap().cues.len(), n / 26);
    assert!(bounded("long cue", &file(&"a<i>b</i>&amp;".repeat(n / 14))).is_ok());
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

/// A `&` looks ahead 12 bytes for its `;`, not to the end of the text: a run
/// of them before a far `;` would otherwise be quadratic (here some 10^10 byte
/// steps, minutes in a debug build).
#[test]
fn an_ampersand_does_not_search_far() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let n = 200_000;
    let text = file(&format!("{}a;", "&".repeat(n)));
    let start = Instant::now();
    let t = bounded("amps", &text).unwrap();
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    assert_eq!(t.cues[0].plain().len(), n + 2);
}

/// Memory at the node ceiling: every node kept is bounded, so the file's
/// worst case is `max_nodes` times a node, not the input times a factor.
#[test]
fn the_node_ceiling_bounds_what_is_kept() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let limits = Limits::default();
    // 64 KiB cues of one-child elements, far past 250,000 nodes in all.
    let cue = format!("00:00.000 --> 00:01.000\n{}\n\n", "<b>x</b>".repeat(8191));
    let text = format!("WEBVTT\n\n{}", cue.repeat(300));
    let before = ASKED.load(Ordering::Relaxed);
    let out = Track::parse(text.as_bytes(), &limits);
    let bytes = ASKED.load(Ordering::Relaxed) - before;
    assert_eq!(out, Err(Error::TooBig("cue text nodes")));
    // 250,000 nodes at a few hundred bytes with their growth, and the copy.
    assert!(bytes < 100_000_000, "{bytes}");
}

/// A class is a string of its own, so it costs a node: classes do not get
/// around `max_nodes`. At the default limits.
#[test]
fn classes_are_charged_to_the_node_ceiling() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let limits = Limits::default();
    // Cues of about 60 KiB, 30,000 classes on one element each.
    let cue = format!(
        "00:00.000 --> 00:01.000\n<c{}>x</c>\n\n",
        ".a".repeat(30_000)
    );
    let text = format!("WEBVTT\n\n{}", cue.repeat(300));
    let before = ASKED.load(Ordering::Relaxed);
    let out = Track::parse(text.as_bytes(), &limits);
    let bytes = ASKED.load(Ordering::Relaxed) - before;
    assert_eq!(out, Err(Error::TooBig("cue text nodes")));
    // 250,000 classes of a few dozen bytes each, and the copy and the cue.
    assert!(bytes < 60_000_000, "{bytes}");
    // A few of them are fine.
    let few = format!("WEBVTT\n\n{}", cue.repeat(4));
    assert_eq!(Track::parse(few.as_bytes(), &limits).unwrap().cues.len(), 4);
}

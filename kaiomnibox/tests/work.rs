//! Memory follows the text: a refused or blocked input asks for nothing, and a
//! decision asks for a small multiple of the input.

use kaiomnibox::{SearchTemplate, decide};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn asked(f: impl FnOnce()) -> usize {
    ASKED.with(|a| a.set(0));
    f();
    ASKED.with(Cell::get)
}

#[test]
fn refusals_ask_for_nothing() {
    let tpl = SearchTemplate::new("https://s.test/?q=%s").unwrap();
    let huge = "a".repeat(64 * 1024);
    let js = format!("javascript:{}", "x".repeat(30_000));
    let tabbed = format!("{}java\tscript:alert(1)", " ".repeat(10_000));
    let ftp = "ftp://example.com/x".to_string();
    for s in [
        huge,
        js,
        tabbed,
        ftp,
        String::new(),
        "   ".into(),
        "?".into(),
        "admin:hunter2@router.lan".into(),
        "/Users/alice/My Documents/tax 2025.pdf".into(),
        "\\\\fileserver\\hr\\x".into(),
        "admin:correct horse battery staple@router.lan".into(),
        "admin:hunter2@router.lan/@scope/pkg".into(),
        "\u{a0}admin:hunter2@router".into(),
        "~alice/notes".into(),
        "$HOME/Documents/tax.pdf".into(),
    ] {
        assert_eq!(asked(|| assert!(decide(&s, &tpl).is_err())), 0, "{:.20}", s);
    }
}

#[test]
fn a_decision_asks_for_memory_linear_in_the_input() {
    let tpl = SearchTemplate::new("https://s.test/?q=%s").unwrap();
    // A search of N bytes: encoded (up to 3x), built, and parsed into a URL,
    // each a pass with a few copies; what matters is that it is linear, with
    // a bounded constant, not what the constant is.
    let cost = |n: usize| {
        let q = "ab cd ".repeat(n / 6);
        asked(|| assert!(decide(&q, &tpl).is_ok()))
    };
    let (small, big) = (cost(7_500), cost(30_000));
    assert!(big < 4 * small + 8192, "{small} {big}");
    assert!(big < 40 * 30_000, "{big}");
    let url = |n: usize| {
        let u = format!("https://example.com/{}", "a".repeat(n));
        asked(|| assert!(decide(&u, &tpl).is_ok()))
    };
    let (small, big) = (url(7_500), url(30_000));
    assert!(big < 4 * small + 8192, "{small} {big}");
    assert!(big < 16 * 30_000, "{big}");
    // A short one is small.
    assert!(asked(|| assert!(decide("example.com", &tpl).is_ok())) < 1024);
}

#[test]
fn refusals_behind_invisible_characters_ask_for_nothing() {
    let tpl = SearchTemplate::new("https://s.test/?q=%s").unwrap();
    for s in [
        "\u{202A}C:\\Users\\alice\\Documents\\tax.pdf",
        "admin:hunter2@router.lan\u{200E}",
        "admin:hunter2@router\u{2060}x",
        "élodie:secret@nas",
    ] {
        assert_eq!(asked(|| assert!(decide(s, &tpl).is_err())), 0, "{s:?}");
    }
}

#[test]
fn refusals_of_pasted_text_ask_for_nothing() {
    let tpl = SearchTemplate::new("https://s.test/?q=%s").unwrap();
    // Thousands of pairs, and of marks in a host, are slices too.
    let nested = format!(
        "{}C:\\Users\\alice{}",
        "(\"".repeat(5_000),
        "\")".repeat(5_000)
    );
    let marked = format!("admin:hunter2@{}router.lan", "\u{200B}".repeat(5_000));
    for s in [
        nested,
        marked,
        "\"C:\\Users\\alice\\Documents\\tax.pdf\"".into(),
        "\u{201C}admin:hunter2@router.lan\u{201D}".into(),
        "(https://admin:hunter2@router.lan)".into(),
        "<file:///etc/passwd>".into(),
        "admin:hunter2@\u{200B}router.lan".into(),
        "admin:hunter2@192.168\u{FE0F}.1.1".into(),
        "\u{3164}/Users/alice/tax.pdf".into(),
        "\u{9F}C:\\Users\\alice".into(),
        ".\\Documents\\x".into(),
        "~\\Documents\\x".into(),
        "admin:hunter2@router.lan,".into(),
        "\u{202E}admin:hunter2@router.lan".into(),
        "https://admin:hunter2@router.lan/\u{202E}".into(),
        "\u{202D}ftp://example.com".into(),
    ] {
        assert_eq!(asked(|| assert!(decide(&s, &tpl).is_err())), 0, "{:.20}", s);
    }
}

#[test]
fn refusals_after_an_opener_ask_for_nothing() {
    let tpl = SearchTemplate::new("https://s.test/?q=%s").unwrap();
    // Thousands of openers, and of hosts a mark then a closer ends, are
    // slices too.
    let opened = format!("{}C:\\Users\\alice", "[\u{201E} ".repeat(5_000));
    let hosts = format!("admin:{}", "x@router.lan\u{200B}\u{201D}".repeat(2_000));
    for s in [
        opened,
        hosts,
        "\"C:\\Users\\alice\\tax.pdf\".".into(),
        "\"C:\\x\",".into(),
        "[admin:hunter2@router]".into(),
        "{https://ghp_token@github.com/x}".into(),
        "\u{201E}admin:hunter2@router.lan\u{201C}".into(),
        "admin:hunter2@router.lan\u{200B}\u{3002}".into(),
        "`https://example.com/@evil.com`".into(),
        "[C:\\Users\\alice]".into(),
    ] {
        assert_eq!(asked(|| assert!(decide(&s, &tpl).is_err())), 0, "{:.20}", s);
    }
}

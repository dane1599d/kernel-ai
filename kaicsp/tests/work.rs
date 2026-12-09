//! Memory follows the policy, not the page: an over-long value, or one that
//! holds no policy, asks for nothing (one refused for too many sources or
//! policies may ask for what it read before the cap), a policy asks for its
//! text and its sources once, and no check allocates.

use kaicsp::{Inline, Kind, MAX_VALUE, PolicyList, Url};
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

const PAGE: Url<'static> = Url::new("https", "example.com", "", "/");

#[test]
fn refusals_and_policies_of_nothing_ask_for_nothing() {
    let huge = "img-src *".repeat(200_000);
    let commas = ",".repeat(MAX_VALUE);
    let unknown = "x-unknown a b c d;".repeat(3000);
    let bad_name = format!("script-src: 'self'; {}", "img-src *;".repeat(5000));
    let mut l = PolicyList::new(&PAGE);
    // Room for the list itself, so only the parsing is counted below.
    l.add_header("img-src *").unwrap();
    for v in [&huge, &commas, &unknown] {
        let n = asked(|| {
            let _ = l.add_header(v);
            let _ = l.add_report_only_header(v);
            let _ = l.add_meta(v);
        });
        assert_eq!(n, 0, "{:.16}", v);
    }
    // A malformed name keeps a policy that holds nothing but its flag.
    let mut l = PolicyList::new(&PAGE);
    l.add_header("img-src *").unwrap();
    assert_eq!(asked(|| l.add_header(&bad_name).unwrap()), 0);
    assert_eq!(l.policies().len(), 2);
}

#[test]
fn a_policy_asks_for_its_text_and_sources() {
    let srcs: String = (0..2000)
        .map(|i| format!(" https://h{i}.test/p/"))
        .collect();
    let header = format!("img-src{srcs}; script-src 'self' 'nonce-abc'");
    assert!(header.len() < MAX_VALUE);
    let mut l = PolicyList::new(&PAGE);
    let n = asked(|| l.add_header(&header).unwrap());
    // The text once, and 2002 sources grown by doubling: well under 256 KiB.
    assert!(n < header.len() + 256 * 1024, "{n}");
    // Sources that allow nothing are not kept.
    let junk = format!("img-src{srcs} bad^token");
    let mut l2 = PolicyList::new(&PAGE);
    let n = asked(|| l2.add_header(&junk).unwrap());
    assert!(n < 256 * 1024, "{n}");
    assert!(
        l2.policies()[0]
            .directive(kaicsp::Directive::ImgSrc)
            .unwrap()
            .is_empty()
    );
    // A list at its cap of policies, each near the value cap.
    let mut full = PolicyList::new(&PAGE);
    let one = format!("img-src https://a.test{}", " ".repeat(MAX_VALUE - 30));
    let n = asked(|| {
        for _ in 0..kaicsp::MAX_POLICIES {
            full.add_header(&one).unwrap();
        }
    });
    assert!(
        n < kaicsp::MAX_POLICIES * (MAX_VALUE + 4096) + 64 * 1024,
        "{n}"
    );
}

#[test]
fn checks_ask_for_nothing() {
    let srcs: String = (0..500).map(|i| format!(" https://h{i}.test/p/")).collect();
    let mut l = PolicyList::new(&PAGE);
    l.add_header(&format!(
        "default-src{srcs} 'self'; script-src 'nonce-abc' 'sha256-AAAA' 'sha384-AAAA' 'sha512-AAAA'; frame-ancestors 'self'; upgrade-insecure-requests"
    ))
    .unwrap();
    l.add_report_only_header("img-src 'none'").unwrap();
    let url = Url::new("http", "h499.test", "", "/p/x/y");
    let text = "x".repeat(100_000);
    let n = asked(|| {
        for _ in 0..100 {
            let up = l.upgrade(url);
            assert!(l.check(Kind::Image, &up, "").allowed);
            assert!(!l.check(Kind::Script, &up, "").allowed);
            assert!(l.check(Kind::Script, &up, "abc").allowed);
            assert!(!l.check_inline(Inline::Script, "", &text).allowed);
            assert!(l.check_ancestors(&[PAGE, PAGE]).allowed);
        }
    });
    assert_eq!(n, 0);
}

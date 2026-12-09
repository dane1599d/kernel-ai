//! Random input: the parser never panics, and every URL it gives serializes
//! to an href that parses back to the same URL (and the same href). The
//! setters keep that true of the URL they change.
mod common;
use weburl::{Limits, Url};

/// A URL API setter.
type Setter = fn(&mut Url, &str) -> Result<(), weburl::Error>;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "http:",
    "https:",
    "file:",
    "sc:",
    "ws:",
    "data:",
    "a+b:",
    "/",
    "//",
    "\\",
    "\\\\",
    "?",
    "#",
    "@",
    ":",
    ".",
    "..",
    "%2e",
    "%2E%2e",
    "%",
    "%4",
    "%41",
    "%00",
    "%ff",
    "[",
    "]",
    "::",
    "1",
    "0x",
    "0",
    "255",
    "256",
    "65536",
    "8080",
    "C:",
    "c|",
    "localhost",
    "xn--",
    "xn--bcher-kva",
    "a",
    "Z",
    "-",
    "\t",
    "\n",
    "\r",
    "\0",
    " ",
    "\u{1}",
    "\u{7f}",
    "\u{e9}",
    "\u{200b}",
    "\u{202e}",
    "\u{ffff}",
    "\u{10000}",
    "'",
    "\"",
    "<",
    ">",
    "^",
    "`",
    "{",
    "}",
    "|",
    ";",
    "=",
    "&",
    "+",
    ",",
    "$",
];

fn random_input(rng: &mut Rng) -> String {
    let n = rng.below(14);
    (0..n).map(|_| PIECES[rng.below(PIECES.len())]).collect()
}

/// `url` serializes to an href that reads back as `url`.
fn stable(url: &Url, what: &str) {
    let href = url.href();
    let again =
        Url::parse(&href).unwrap_or_else(|e| panic!("{what}: {href:?} does not parse: {e:?}"));
    assert_eq!(&again, url, "{what}: {href:?} reads back differently");
    assert_eq!(again.href(), href, "{what}");
}

/// `url`, which a setter made, serializes to an href that parses, and that
/// URL is [`stable`]. It may differ from `url`: the scheme setter does not
/// run the file host state, so `http://localhost/` made `file:` reads back
/// with an empty host.
fn settled(url: &Url, what: &str) {
    let href = url.href();
    let again =
        Url::parse(&href).unwrap_or_else(|e| panic!("{what}: {href:?} does not parse: {e:?}"));
    if again != *url {
        assert_eq!(
            url.scheme(),
            "file",
            "{what}: {href:?} reads back differently"
        );
    }
    stable(&again, what);
}

#[test]
fn random_urls_never_panic_and_read_back_as_themselves() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let bases = [
        None,
        Some(common::url("http://u:p@example.org:81/a/b?q#f")),
        Some(common::url("file:///C:/x/y")),
        Some(common::url("sc://h/a/b")),
        Some(common::url("sc:opaque")),
        Some(common::url("non-spec:/.//p")),
    ];
    let limits = Limits::default();
    let mut parsed = 0;
    for _ in 0..200_000 {
        let input = random_input(&mut rng);
        let base = bases[rng.below(bases.len())].as_ref();
        if let Ok(url) = Url::parse_with(&input, base, &limits) {
            parsed += 1;
            stable(&url, &input);
        }
    }
    assert!(
        parsed > 20_000,
        "only {parsed} parsed: the generator is too hostile to test round trips"
    );
}

#[test]
fn random_setters_never_panic_and_keep_the_url_valid() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let setters: [Setter; 9] = [
        Url::set_protocol,
        Url::set_username,
        Url::set_password,
        Url::set_host,
        Url::set_hostname,
        Url::set_port,
        Url::set_pathname,
        Url::set_search,
        Url::set_hash,
    ];
    let starts = [
        "http://u:p@example.org:81/a/b?q#f",
        "file:///C:/x",
        "sc://h/a",
        "sc:opaque?q#f",
        "non-spec:/",
        "ws://[::1]/",
    ];
    for _ in 0..100_000 {
        let mut url = common::url(starts[rng.below(starts.len())]);
        for _ in 0..1 + rng.below(3) {
            let value = random_input(&mut rng);
            let _ = setters[rng.below(setters.len())](&mut url, &value);
            settled(&url, &value);
        }
    }
}

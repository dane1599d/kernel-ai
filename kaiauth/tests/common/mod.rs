#![allow(dead_code)]
//! RFC 7616 section 3.9.1's data, and small helpers.

use kaiauth::{Challenge, Cred, Kind, Limits, Origin, Session, Store, parse_challenges};

pub const NONCE: &str = "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v";
pub const CNONCE: &str = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
pub const OPAQUE: &str = "FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS";
pub const REALM: &str = "http-auth@example.org";
pub const SHA256_RESPONSE: &str =
    "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1";
pub const MD5_RESPONSE: &str = "8ca523f5e9506fed4657c9700eebdbec";

pub fn lim() -> Limits {
    Limits::default()
}

pub fn origin(url: &str) -> Origin {
    Origin::parse(url).unwrap()
}

pub fn store_for(url: &str, realm: &str) -> Store {
    let mut s = Store::new();
    s.add(
        &origin(url),
        realm,
        Cred::password("Mufasa", "Circle of Life"),
    );
    s
}

pub fn chals(h: &[&str]) -> Vec<Challenge> {
    parse_challenges(h, &lim()).unwrap()
}

/// The RFC's challenge for `alg`, with the qop and opaque of the example.
pub fn digest_header(alg: &str) -> String {
    format!(
        "Digest realm=\"{REALM}\", qop=\"auth,auth-int\", algorithm={alg}, nonce=\"{NONCE}\", opaque=\"{OPAQUE}\""
    )
}

pub fn digest_session(url: &str, hdr: &str) -> Session {
    let o = origin(url);
    Session::start(
        &o,
        Kind::Server,
        &chals(&[hdr]),
        &store_for(url, REALM),
        CNONCE,
        &lim(),
    )
    .unwrap()
}

/// The `response=` of a Digest header.
pub fn response_of(h: &str) -> String {
    let at = h.find("response=\"").unwrap() + 10;
    h[at..at + h[at..].find('"').unwrap()].to_string()
}

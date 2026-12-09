//! weburl: the WHATWG URL Standard's parser, serializer and URL API setters
//! (P6 plan 4.1 B-13), for the crates that need a full URL: the HTTP client,
//! CalDAV and CardDAV, the browser's fetch.
//!
//! * [`Url::parse`] and [`Url::parse_with`] run the basic URL parser against
//!   an optional base: special and non-special schemes, credentials, IPv4 in
//!   all its forms (`0x7f.1`, `017700000001`, `2130706433`), IPv6 with `::`,
//!   opaque hosts, `file:` with Windows drive letters, `.`/`..`/`%2e` path
//!   segments, opaque paths, and the percent-encode sets of each component.
//! * [`Url::href`] (and [`Display`](core::fmt::Display)) is the URL
//!   serializer; the getters ([`Url::protocol`], [`Url::host`] and the rest)
//!   and setters ([`Url::set_protocol`] and the rest) are the URL API's.
//! * Every failure is a named [`Error`], never a panic. Input past
//!   [`Limits::max_len`] is refused before it is read, and every step is
//!   linear in the input except Punycode decoding, whose labels are capped.
//!
//! Where parsers disagree is where URL attacks come from, so the spec is
//! followed to the letter there: credentials, `\` in special URLs, tab and
//! newline removal, `..` and `%2e` normalisation, ports (0 is a port; above
//! 65535 is not), and overflowing IPv4 numbers. Not here yet: UTS 46 mapping
//! (a later row; a non-ASCII domain is [`Error::NeedsIdna`], and an `xn--`
//! label is decoded and refused for what shows without UTS 46's tables: no
//! Punycode, nothing or only ASCII decoded, a control or a noncharacter; the
//! rest of UTS 46's checks on it come with that row), the
//! `application/x-www-form-urlencoded` query object, and origins.

#![no_std]

extern crate alloc;

mod host;
mod parse;
pub mod percent;
pub mod punycode;
mod serialize;
mod setters;

use alloc::string::String;

pub use host::{Host, domain_to_unicode};

/// Why a URL did not parse. The names follow the URL Standard's validation
/// errors that are failures, and this crate's own limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The input is longer than [`Limits::max_len`].
    TooLong,
    /// A relative URL with no base, or a base with an opaque path.
    MissingSchemeNonRelativeUrl,
    /// A special URL with an empty host, or credentials with no host.
    HostMissing,
    /// A port with a non-digit in it.
    PortInvalid,
    /// A port above 65535.
    PortOutOfRange,
    /// A domain that is empty after mapping, or whose percent-decoding is
    /// not UTF-8.
    DomainToAscii,
    /// A domain with a forbidden domain code point.
    DomainInvalidCodePoint,
    /// A non-ASCII domain: it needs UTS 46 mapping, which is a later row.
    NeedsIdna,
    /// An opaque host with a forbidden host code point.
    HostInvalidCodePoint,
    /// An IPv4 address with more than four parts.
    Ipv4TooManyParts,
    /// An IPv4 part that is not a number.
    Ipv4NonNumericPart,
    /// An IPv4 part, or the whole address, out of range.
    Ipv4OutOfRangePart,
    /// `[` with no `]`.
    Ipv6Unclosed,
    /// A single `:` at the start of an IPv6 address.
    Ipv6InvalidCompression,
    /// More than eight IPv6 pieces.
    Ipv6TooManyPieces,
    /// `::` twice.
    Ipv6MultipleCompression,
    /// A code point that does not belong in an IPv6 address.
    Ipv6InvalidCodePoint,
    /// Fewer than eight IPv6 pieces and no `::`.
    Ipv6TooFewPieces,
    /// An embedded IPv4 address after the sixth piece.
    Ipv4InIpv6TooManyPieces,
    /// A bad code point in an embedded IPv4 address.
    Ipv4InIpv6InvalidCodePoint,
    /// An embedded IPv4 part above 255.
    Ipv4InIpv6OutOfRangePart,
    /// An embedded IPv4 address with fewer than four parts.
    Ipv4InIpv6TooFewParts,
    /// A setter's value that the spec refuses (the URL may already have been
    /// partly changed, as the spec's setters do).
    Refused,
}

/// Caps on the work a parse does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The longest input, in bytes, read at all. The setters hold their value
    /// to the default's. The URL it gives can be longer: percent-encoding
    /// makes a byte up to three, so an href is at most about three times this
    /// (plus a base's parts, for a relative input).
    pub max_len: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_len: 1 << 20 }
    }
}

/// A URL's path: opaque (`mailto:x`, `data:,x`) or a list of segments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Path {
    Opaque(String),
    /// The segments, each with the `/` before it: `["a", ""]` is `/a/`.
    List(String),
}

/// A parsed URL (URL Standard 4.1).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Url {
    scheme: String,
    username: String,
    password: String,
    host: Option<Host>,
    port: Option<u16>,
    path: Path,
    query: Option<String>,
    fragment: Option<String>,
}

/// The default port of a special scheme.
pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

/// Whether `scheme` is special.
pub fn is_special(scheme: &str) -> bool {
    matches!(scheme, "ftp" | "file" | "http" | "https" | "ws" | "wss")
}

impl Url {
    /// `input` as an absolute URL.
    pub fn parse(input: &str) -> Result<Url, Error> {
        Url::parse_with(input, None, &Limits::default())
    }

    /// `input` against `base`, under `limits`.
    pub fn parse_with(input: &str, base: Option<&Url>, limits: &Limits) -> Result<Url, Error> {
        if input.len() > limits.max_len {
            return Err(Error::TooLong);
        }
        let mut url = Url::empty();
        parse::run(input, base, &mut url, None)?;
        Ok(url)
    }

    pub(crate) fn empty() -> Url {
        Url {
            scheme: String::new(),
            username: String::new(),
            password: String::new(),
            host: None,
            port: None,
            path: Path::List(String::new()),
            query: None,
            fragment: None,
        }
    }

    /// The scheme, lowercase, without `:`.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Whether the scheme is special.
    pub fn special(&self) -> bool {
        is_special(&self.scheme)
    }

    /// The host, if any.
    pub fn host_parsed(&self) -> Option<&Host> {
        self.host.as_ref()
    }

    /// The port, unless it is absent or the scheme's default.
    pub fn port_number(&self) -> Option<u16> {
        self.port
    }

    /// The port, or the scheme's default.
    pub fn port_or_default(&self) -> Option<u16> {
        self.port.or_else(|| default_port(&self.scheme))
    }

    /// Whether the path is opaque.
    pub fn has_opaque_path(&self) -> bool {
        matches!(self.path, Path::Opaque(_))
    }

    /// The path's segments (none for an opaque path).
    pub fn path_segments(&self) -> impl Iterator<Item = &str> {
        let list = match &self.path {
            Path::List(s) => s.as_str(),
            Path::Opaque(_) => "",
        };
        list.split('/').skip(1)
    }

    /// The query, without `?`.
    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    /// The fragment, without `#`.
    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }

    /// Whether the URL includes credentials.
    pub fn includes_credentials(&self) -> bool {
        !self.username.is_empty() || !self.password.is_empty()
    }

    /// Whether the URL cannot have a username, password or port.
    pub fn cannot_have_credentials_or_port(&self) -> bool {
        matches!(self.host, None | Some(Host::Empty)) || self.scheme == "file"
    }
}

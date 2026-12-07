//! Origins and the part of a URL the rules here read (the URL standard's
//! origin, which the Fetch standard compares): scheme, host and port, and
//! whether the URL carries a user name or password.

use alloc::string::String;

/// An origin (URL standard, "origin"): a tuple of scheme, host and port, or
/// opaque. An opaque origin is the same as no other, itself included, so two of
/// them are never [`same_origin`], and it serializes as `null`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Opaque,
    Tuple {
        scheme: String,
        host: String,
        port: u16,
    },
}

impl Origin {
    /// The origin's serialization (HTML standard, "ASCII serialization of an
    /// origin"): `null`, or `scheme://host` with the port only when it is not
    /// the scheme's own.
    pub fn serialize(&self) -> String {
        match self {
            Origin::Opaque => "null".into(),
            Origin::Tuple { scheme, host, port } => {
                let mut out = alloc::format!("{scheme}://{host}");
                if default_port(scheme) != Some(*port) {
                    out.push_str(&alloc::format!(":{port}"));
                }
                out
            }
        }
    }

    /// The origin of `url`, opaque when it does not parse or its scheme has none.
    pub fn of(url: &str) -> Origin {
        parse_url(url).map_or(Origin::Opaque, |u| u.origin)
    }
}

/// Whether `a` and `b` are the same origin (HTML standard, "same origin"):
/// both tuples and equal. An opaque origin is never the same as another.
pub fn same_origin(a: &Origin, b: &Origin) -> bool {
    matches!((a, b), (Origin::Tuple { .. }, Origin::Tuple { .. })) && a == b
}

/// The default port of a special scheme (URL standard, "special scheme").
pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub origin: Origin,
    /// Lowercase.
    pub scheme: String,
    /// Lowercase; empty for a scheme with no authority.
    pub host: String,
    /// The port, the scheme's default when the URL has none; 0 with no authority.
    pub port: u16,
    /// A user name or password, or an `@` with neither (URL standard,
    /// "includes credentials" is a non-empty one; an empty one is refused).
    pub has_credentials: bool,
}

/// Longest URL read.
pub const MAX_URL: usize = 8192;

/// The scheme, host, port and origin of an absolute URL, or none when it is not
/// one this crate can read. It is stricter than the URL standard on purpose:
/// a space, control byte, backslash, percent sign in the host or non-ASCII byte
/// in the authority is refused, not repaired, so no two parsers can read one
/// string as two origins.
pub fn parse_url(url: &str) -> Option<ParsedUrl> {
    if url.len() > MAX_URL || url.bytes().any(|b| b <= 0x20 || b == 0x7f || b == b'\\') {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    let mut sb = scheme.bytes();
    if !sb.next()?.is_ascii_alphabetic()
        || !sb.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let special = default_port(&scheme).is_some();
    let Some(after) = rest.strip_prefix("//") else {
        // `data:`, `about:`, `mailto:`: no authority, opaque origin. A special
        // scheme with none is not a URL.
        return (!special).then(|| ParsedUrl {
            origin: Origin::Opaque,
            scheme,
            host: String::new(),
            port: 0,
            has_credentials: false,
        });
    };
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let authority = &after[..end];
    if !authority.is_ascii() {
        return None;
    }
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
        None => (None, authority),
    };
    let has_credentials = userinfo.is_some();
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let close = v6.find(']')?;
        let host = &v6[..close];
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let port = match &v6[close + 1..] {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (alloc::format!("[{}]", host.to_ascii_lowercase()), port)
    } else {
        let (host, port) = match hostport.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
        {
            return None;
        }
        (host.to_ascii_lowercase(), port)
    };
    let port = match port {
        None | Some("") => default_port(&scheme),
        Some(p) if p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => {
            Some(p.parse::<u16>().ok()?)
        }
        Some(_) => return None,
    };
    let origin = match (special, port) {
        (true, Some(port)) => Origin::Tuple {
            scheme: scheme.clone(),
            host: host.clone(),
            port,
        },
        _ => Origin::Opaque,
    };
    Some(ParsedUrl {
        origin,
        scheme,
        host,
        port: port.unwrap_or(0),
        has_credentials,
    })
}

/// The network partition key (Fetch 4.? "HTTP cache partitions", the HTML
/// standard's "network partition key"): the top-level site a response was
/// fetched for, and the frame's. A cache entry or a preflight answer belongs to
/// one, so a site cannot read, or probe for, what another's pages fetched. This
/// crate has no public-suffix list, so a "site" here is a whole origin: finer
/// than the spec, and never shared across more than it asks. An opaque origin
/// is no partition (its `null` would be every opaque origin's), so there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition(String);

impl Partition {
    pub fn new(top_level: &Origin, frame: &Origin) -> Option<Partition> {
        match (top_level, frame) {
            (Origin::Tuple { .. }, Origin::Tuple { .. }) => Some(Partition(alloc::format!(
                "{} {}",
                top_level.serialize(),
                frame.serialize()
            ))),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

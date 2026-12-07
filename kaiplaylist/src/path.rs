//! Paths and URLs: refused when unsafe, never repaired.

use crate::Limits;
use alloc::string::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    /// A `..` segment.
    Escapes,
    /// A leading `/`.
    Absolute,
    /// `C:` and the like.
    DriveLetter,
    Backslash,
    /// A control character, NUL among them.
    Control,
    /// A scheme other than `http` and `https`.
    Scheme,
    /// An `http` URL with no host, or with `user@` in front of it.
    Host,
    /// Longer than `Limits::max_path` (resolved).
    TooLong,
    /// The writer's: a path that reading would not give back as it is (`.`
    /// segments, doubled slashes).
    Unclean,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// Inside the playlist's folder: `/`-separated, resolved, no `.` or `..`.
    Local(String),
    /// An `http` or `https` URL. Nothing here fetches it.
    Remote(String),
}

fn scheme_chars(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic())
        && c.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `a/./b//c` as `a/b/c`; a `..` is refused. `abs` keeps a leading `/`.
fn squash(p: &str, abs: bool) -> Result<String, Refusal> {
    let mut out = String::with_capacity(p.len());
    if abs && p.starts_with('/') {
        out.push('/');
    }
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => return Err(Refusal::Escapes),
            s => {
                if !out.is_empty() && !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(s);
            }
        }
    }
    Ok(out)
}

/// The playlist's own folder: the same checks, but it may be absolute and may
/// be empty (the playlist is in the root).
pub fn clean_base(base: &str, l: &Limits) -> Result<String, Refusal> {
    if base.len() > l.max_path {
        return Err(Refusal::TooLong);
    }
    if base.chars().any(char::is_control) {
        return Err(Refusal::Control);
    }
    if base.contains('\\') {
        return Err(Refusal::Backslash);
    }
    squash(base, true)
}

/// What a playlist line names, resolved against `base` (from `clean_base`).
pub fn locate(raw: &str, base: &str, l: &Limits) -> Result<Location, Refusal> {
    if raw.is_empty() {
        return Err(Refusal::Empty);
    }
    if raw.len() > l.max_path {
        return Err(Refusal::TooLong);
    }
    if raw.chars().any(char::is_control) {
        return Err(Refusal::Control);
    }
    // A colon in the first segment is a scheme or a drive.
    let first = raw.split('/').next().unwrap_or("");
    if let Some((scheme, _)) = first.split_once(':') {
        if scheme.len() == 1 && scheme.as_bytes()[0].is_ascii_alphabetic() {
            return Err(Refusal::DriveLetter);
        }
        let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
        if !scheme_chars(scheme) || !web {
            return Err(Refusal::Scheme);
        }
        let rest = &raw[scheme.len() + 1..];
        let host = rest.strip_prefix("//").ok_or(Refusal::Host)?;
        let host = host.split(['/', '?', '#']).next().unwrap_or("");
        // No user name or password in front of the host.
        if host.is_empty() || host.contains('@') {
            return Err(Refusal::Host);
        }
        if raw.contains('\\') {
            return Err(Refusal::Backslash);
        }
        return Ok(Location::Remote(String::from(raw)));
    }
    if raw.contains('\\') {
        return Err(Refusal::Backslash);
    }
    if raw.starts_with('/') {
        return Err(Refusal::Absolute);
    }
    let rel = squash(raw, false)?;
    if rel.is_empty() {
        return Err(Refusal::Empty);
    }
    join(base, &rel, l).map(Location::Local)
}

/// `base` and `rel`, joined with one `/`.
pub fn join(base: &str, rel: &str, l: &Limits) -> Result<String, Refusal> {
    let sep = if base.is_empty() || base.ends_with('/') {
        0
    } else {
        1
    };
    if base.len() + sep + rel.len() > l.max_path {
        return Err(Refusal::TooLong);
    }
    let mut out = String::with_capacity(base.len() + sep + rel.len());
    out.push_str(base);
    if sep == 1 {
        out.push('/');
    }
    out.push_str(rel);
    Ok(out)
}

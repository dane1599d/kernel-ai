//! Reading a `Location` against the URL it came from.

use super::Refusal;
use crate::origin;
use alloc::string::String;

/// A `Location` read against the URL it came from, strictly (RFC 9110 10.2.2
/// takes a URI reference; the URL standard repairs many things this does not):
/// an absolute `http://` or `https://` URL, `//host/...`, `/path`, or a relative
/// path, `?query` or `#fragment`. Whitespace, a control byte or a backslash
/// anywhere, and a scheme without `//` (`http:host`, `javascript:`) are refused,
/// so no reading of a `Location` can end at another origin than this one names.
/// Dot segments are left as they are: they cannot change an origin.
pub fn resolve_location(base: &str, location: &str) -> Result<String, Refusal> {
    if location.is_empty()
        || location.len() > origin::MAX_URL
        || location
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(Refusal::Url);
    }
    let parsed = origin::parse_url(base).ok_or(Refusal::Url)?;
    let rest = base.split_once("://").map_or("", |(_, r)| r);
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let prefix = alloc::format!("{}://{}", parsed.scheme, &rest[..auth_end]);
    let path_query = rest[auth_end..].split('#').next().unwrap_or("");
    if let Some(i) = location.find([':', '/', '?', '#'])
        && location.as_bytes()[i] == b':'
    {
        // A scheme: only `http://` and `https://` forms.
        let lower = location[..i].to_ascii_lowercase();
        return if matches!(lower.as_str(), "http" | "https") && location[i..].starts_with("://") {
            Ok(location.into())
        } else {
            Err(Refusal::Url)
        };
    }
    Ok(if location.starts_with("//") {
        alloc::format!("{}:{location}", parsed.scheme)
    } else if location.starts_with('/') {
        alloc::format!("{prefix}{location}")
    } else if location.starts_with('?') {
        let path = path_query.split('?').next().unwrap_or("");
        alloc::format!("{prefix}{path}{location}")
    } else if location.starts_with('#') {
        alloc::format!("{prefix}{path_query}")
    } else {
        let path = path_query.split('?').next().unwrap_or("");
        let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
        let dir = if dir.is_empty() { "/" } else { dir };
        alloc::format!("{prefix}{dir}{location}")
    })
}

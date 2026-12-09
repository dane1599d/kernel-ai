//! What a file name and a claimed type may be.

use alloc::string::String;

/// Longest extension a package may claim or a name may have.
pub const MAX_EXT: usize = 16;
/// Longest MIME type.
pub const MAX_MIME: usize = 127;
/// Longest file name.
pub const MAX_NAME: usize = 255;

/// `ext` as a claim: plain ASCII letters, digits, `_`, `+` and `-`, lower case,
/// no dot. `""` and `"*"` are not claims.
pub fn claim_ext(ext: &str) -> Option<String> {
    let ok = !ext.is_empty()
        && ext.len() <= MAX_EXT
        && ext
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'));
    ok.then(|| ext.to_ascii_lowercase())
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#' | b'$' | b'&' | b'-' | b'^' | b'_' | b'.' | b'+'
                )
        })
}

/// `mime` as `type/subtype`, lower case: both tokens, no wildcard, no
/// parameters.
pub fn claim_mime(mime: &str) -> Option<String> {
    if mime.len() > MAX_MIME {
        return None;
    }
    let (t, s) = mime.split_once('/')?;
    (token(t) && token(s)).then(|| mime.to_ascii_lowercase())
}

/// A type that says nothing about what the content is.
pub fn generic(mime: &str) -> bool {
    matches!(
        mime,
        "application/octet-stream" | "application/unknown" | "unknown/unknown"
    )
}

/// Why a name is no file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadName {
    Empty,
    TooLong,
    /// A NUL, another control character, or a `/`.
    Bad,
}

/// The extension of `name`: what follows its last `.`, lower case, if that is
/// a plain claim-shaped run and not the whole name (`.profile` has none).
/// Anything else (a trailing dot or space, a look-alike dot, an odd byte)
/// leaves it with none: never an earlier extension in its place.
pub fn extension(name: &str) -> Result<Option<String>, BadName> {
    if name.is_empty() {
        return Err(BadName::Empty);
    }
    if name.len() > MAX_NAME {
        return Err(BadName::TooLong);
    }
    if name.chars().any(|c| c.is_control() || c == '/') || name == "." || name == ".." {
        return Err(BadName::Bad);
    }
    let Some(dot) = name.rfind('.') else {
        return Ok(None);
    };
    if dot == 0 {
        return Ok(None);
    }
    Ok(claim_ext(&name[dot + 1..]))
}

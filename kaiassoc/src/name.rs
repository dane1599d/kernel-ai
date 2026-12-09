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

/// What a name says besides its extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameInfo {
    /// What follows the last `.`, lower case, if that is a plain claim-shaped
    /// run and not the whole name (`.profile` has none).
    pub ext: Option<String>,
    /// The name looks like it ends in an extension it does not have: a
    /// trailing dot, space or invisible character after one, a look-alike dot
    /// before one, or an extension of look-alike letters. The real extension
    /// is whatever `ext` says (never an earlier one), and the shell is to ask.
    pub spoofed: bool,
    /// The name has a bidirectional control, which can reorder what is shown
    /// (`pic<RLO>gpj.html` is drawn as `pichtml.jpg`). The answer asks.
    pub bidi: bool,
}

fn bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// A character drawn like a full stop.
fn lookalike_dot(c: char) -> bool {
    matches!(
        c,
        '\u{2024}'
            | '\u{FF0E}'
            | '\u{3002}'
            | '\u{FE52}'
            | '\u{FF61}'
            | '\u{0701}'
            | '\u{0702}'
            | '\u{06D4}'
            | '\u{A4F8}'
    )
}

fn plain_ext(name: &str) -> Option<String> {
    let dot = name.rfind('.')?;
    if dot == 0 {
        return None;
    }
    claim_ext(&name[dot + 1..])
}

/// `name` read: its extension, and whether it is dressed up as another.
pub fn inspect(name: &str) -> Result<NameInfo, BadName> {
    if name.is_empty() {
        return Err(BadName::Empty);
    }
    if name.len() > MAX_NAME {
        return Err(BadName::TooLong);
    }
    if name.chars().any(|c| c.is_control() || c == '/') || name == "." || name == ".." {
        return Err(BadName::Bad);
    }
    let ext = plain_ext(name);
    // The tail a name can carry unseen, cut off before the other checks so
    // that they combine with it: `photo<ONE DOT LEADER>jpg<ZWSP>` is drawn as
    // `photo.jpg`.
    let trimmed = name.trim_end_matches(blank);
    let mut spoofed = trimmed.len() != name.len() && plain_ext(trimmed).is_some();
    spoofed |= plain_ext(trimmed).is_none() && looks_like_ext(trimmed);
    Ok(NameInfo {
        ext,
        spoofed,
        bidi: name.chars().any(bidi),
    })
}

/// A character that ends a name without showing: a dot, white space, what
/// draws nothing, the braille blank.
fn blank(c: char) -> bool {
    c == '.' || c.is_whitespace() || textsafe::draws_nothing(c) || c == '\u{2800}'
}

/// Whether `name` (with no unseen tail), which has no plain extension, is drawn
/// as if it had one: a look-alike dot before a plain run, or a tail after the
/// last dot of letters that only look like ASCII ones (full-width).
fn looks_like_ext(name: &str) -> bool {
    if name.chars().any(lookalike_dot) {
        let swapped: String = name
            .chars()
            .map(|c| if lookalike_dot(c) { '.' } else { c })
            .collect();
        if plain_ext(swapped.trim_end_matches(blank)).is_some() {
            return true;
        }
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => {
            let tail = &name[dot + 1..];
            !tail.is_empty()
                && !tail.is_ascii()
                && tail
                    .chars()
                    .all(|c| c.is_alphanumeric() || textsafe::draws_nothing(c))
        }
        _ => false,
    }
}

/// The extension of `name`: what follows its last `.`, lower case, if that is
/// a plain run and not the whole name. Anything else (a trailing dot or space,
/// a look-alike dot, an odd byte) leaves it with none: never an earlier
/// extension in its place.
pub fn extension(name: &str) -> Result<Option<String>, BadName> {
    inspect(name).map(|i| i.ext)
}

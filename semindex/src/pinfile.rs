//! The embedder's pin kept on the `index` volume (`kai-embedder-pin`): which
//! version of the file in `/embedder` was hashed whole and found to be the
//! pinned one, so a restart does not hash 639 MB again, and does not open the
//! index as keyword only and rebuild an embedding index for it.
//!
//! It is a hint, never the check: the model is made only from bytes read and
//! hashed again as mapped ([`crate::qwen::checked`]). A version that is not the
//! one written, in any field, is no pin. The file is read as hostile.
//!
//! ```text
//! embedder-pin 1
//! <64 hex digits of the pinned SHA-256> <object> <changed> <mtime> <size>
//! ```

use alloc::format;
use alloc::string::String;

/// The file's name in the `index` volume's root.
pub const FILE: &str = "kai-embedder-pin";
const HEAD: &str = "embedder-pin 1";
/// A pin file is at most this long; a longer one is read as no pin.
pub const MAX_LEN: usize = 256;

/// One version of the embedder's file, as `fs` states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub object: u64,
    pub changed: u64,
    pub mtime: u64,
    pub size: u64,
}

fn hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

/// The pin file's text for `version`, hashed to `sha`.
pub fn encode(version: Version, sha: &[u8; 32]) -> String {
    format!(
        "{HEAD}\n{} {} {} {} {}\n",
        hex(sha),
        version.object,
        version.changed,
        version.mtime,
        version.size
    )
}

/// The version `text` pins, if it pins `sha` (the pin shipped in this build):
/// `None` for anything else, a pin for another model, or a text that is not
/// exactly what [`encode`] writes.
pub fn parse(text: &[u8], sha: &[u8; 32]) -> Option<Version> {
    if text.len() > MAX_LEN {
        return None;
    }
    let text = core::str::from_utf8(text).ok()?;
    let rest = text.strip_prefix(HEAD)?.strip_prefix('\n')?;
    let line = rest.strip_suffix('\n')?;
    let mut words = line.split(' ');
    if words.next()? != hex(sha) {
        return None;
    }
    let mut number = || words.next()?.parse::<u64>().ok();
    let version = Version {
        object: number()?,
        changed: number()?,
        mtime: number()?,
        size: number()?,
    };
    // Only what `encode` writes: no other words, no leading zeros or signs.
    (words.next().is_none() && encode(version, sha) == text).then_some(version)
}

/// Whether `text` pins `sha` for exactly the version `now` the file has: every
/// field the same (the object, the generation that last changed it, its time and
/// its size), so a file that was written to or replaced since is hashed again.
pub fn pins(text: &[u8], sha: &[u8; 32], now: Version) -> bool {
    parse(text, sha) == Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: [u8; 32] = [7; 32];
    const V: Version = Version {
        object: 5,
        changed: 41,
        mtime: 1_700_000_000_000_000_000,
        size: 639_000_000,
    };

    #[test]
    fn a_pin_reads_back_as_written() {
        assert_eq!(parse(encode(V, &SHA).as_bytes(), &SHA), Some(V));
    }

    #[test]
    fn a_pin_holds_for_the_version_it_names_and_no_other() {
        let text = encode(V, &SHA);
        assert!(pins(text.as_bytes(), &SHA, V));
        assert!(!pins(text.as_bytes(), &[8; 32], V), "another model");
        // Each field alone: a file that was replaced or written to is another version.
        for now in [
            Version {
                object: V.object + 1,
                ..V
            },
            Version {
                changed: V.changed + 1,
                ..V
            },
            Version {
                mtime: V.mtime + 1,
                ..V
            },
            Version {
                size: V.size - 1,
                ..V
            },
        ] {
            assert!(!pins(text.as_bytes(), &SHA, now), "{now:?}");
        }
    }

    #[test]
    fn hostile_text_is_no_pin() {
        let good = encode(V, &SHA);
        for bad in [
            String::new(),
            good.replace("embedder-pin 1", "embedder-pin 2"),
            good.replace(' ', "  "),
            good.trim_end().into(),
            format!("{good}{good}"),
            good.replace("5 41", "+5 41"),
            good.replace("5 41", "05 41"),
            good.replace("639000000", "-1"),
            good.replace("639000000", "99999999999999999999999"),
            format!("{}\n", good.trim_end().rsplit_once(' ').unwrap().0),
            "x".repeat(MAX_LEN + 1),
        ] {
            assert_eq!(parse(bad.as_bytes(), &SHA), None, "{bad:?}");
        }
        assert_eq!(parse(&[0xff, 0xfe], &SHA), None);
        // Cut at every byte: never a pin, never a panic.
        for cut in 0..good.len() {
            assert_eq!(parse(&good.as_bytes()[..cut], &SHA), None, "{cut}");
        }
    }
}

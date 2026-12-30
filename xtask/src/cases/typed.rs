//! What a person types, as the QEMU `sendkey` names that type it on a US
//! keyboard.

/// The key that types `c`, Enter for a newline; `None` for one not listed.
pub(crate) const fn key(c: u8) -> Option<&'static str> {
    const PLAIN: &str = "0123456789abcdefghijklmnopqrstuvwxyz";
    let at = match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'z' => c - b'a' + 10,
        b'\n' => return Some("ret"),
        b' ' => return Some("spc"),
        b'-' => return Some("minus"),
        b'.' => return Some("dot"),
        b',' => return Some("comma"),
        b';' => return Some("semicolon"),
        b':' => return Some("shift-semicolon"),
        b'"' => return Some("shift-apostrophe"),
        b'(' => return Some("shift-9"),
        b')' => return Some("shift-0"),
        b'*' => return Some("shift-8"),
        b'_' => return Some("shift-minus"),
        b'[' => return Some("bracket_left"),
        b']' => return Some("bracket_right"),
        _ => return None,
    };
    let (_, from) = PLAIN.split_at(at as usize);
    Some(from.split_at(1).0)
}

/// The keys that type `line`, `N` bytes long, for [`typed!`].
pub(super) const fn keys<const N: usize>(line: &str) -> [&'static str; N] {
    let mut keys = [""; N];
    let mut at = 0;
    while at < N {
        keys[at] = key(line.as_bytes()[at]).expect("a character with no key");
        at += 1;
    }
    keys
}

/// A stage of a case's keys that types a line; one with no key for a character
/// does not build.
macro_rules! typed {
    ($line:literal) => {
        &$crate::cases::typed::keys::<{ $line.len() }>($line)
    };
}
pub(super) use typed;

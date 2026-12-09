//! Punycode (RFC 3492): the encoding of an IDNA `xn--` label's Unicode text.
//!
//! Decoding inserts each code point into the text so far, which costs the
//! square of the label's length; labels are capped at [`MAX_LABEL`] code
//! points (a DNS label is at most 63 bytes), and every step is checked for
//! overflow, so a hostile label is a `None`, never a panic or a long wait.

use alloc::string::String;
use alloc::vec::Vec;

/// The longest label, in code points, that is encoded or decoded.
pub const MAX_LABEL: usize = 255;

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 0x80;

fn adapt(delta: u32, points: u32, first: bool) -> u32 {
    let mut delta = if first { delta / DAMP } else { delta / 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + SKEW)
}

fn threshold(k: u32, bias: u32) -> u32 {
    if k <= bias {
        T_MIN
    } else if k >= bias + T_MAX {
        T_MAX
    } else {
        k - bias
    }
}

fn digit_value(b: u8) -> Option<u32> {
    match b {
        b'a'..=b'z' => Some(u32::from(b - b'a')),
        b'A'..=b'Z' => Some(u32::from(b - b'A')),
        b'0'..=b'9' => Some(u32::from(b - b'0') + 26),
        _ => None,
    }
}

fn digit(d: u32) -> char {
    char::from(if d < 26 {
        b'a' + d as u8
    } else {
        b'0' + (d - 26) as u8
    })
}

/// The Unicode text of a Punycode label (the part after `xn--`), or `None` if
/// it is not valid Punycode, is longer than [`MAX_LABEL`], or decodes to a
/// code point that is not a scalar value.
pub fn decode(input: &str) -> Option<Vec<char>> {
    if input.len() > MAX_LABEL || !input.is_ascii() {
        return None;
    }
    let bytes = input.as_bytes();
    // RFC 3492 6.2: the basic code points are those before the last
    // delimiter, and the delimiter is consumed only if there are some; one
    // at the start is not a delimiter, and is not a digit either.
    let (basic, rest) = match bytes.iter().rposition(|&b| b == b'-') {
        Some(at) if at > 0 => (&bytes[..at], &bytes[at + 1..]),
        _ => (&bytes[..0], bytes),
    };
    let mut out: Vec<char> = basic.iter().map(|&b| char::from(b)).collect();
    let (mut n, mut i, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    let mut pos = 0;
    while pos < rest.len() {
        let old_i = i;
        let mut w = 1u32;
        let mut k = BASE;
        loop {
            let d = digit_value(*rest.get(pos)?)?;
            pos += 1;
            i = i.checked_add(d.checked_mul(w)?)?;
            let t = threshold(k, bias);
            if d < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k = k.checked_add(BASE)?;
        }
        let len = u32::try_from(out.len() + 1).ok()?;
        bias = adapt(i - old_i, len, old_i == 0);
        n = n.checked_add(i / len)?;
        i %= len;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out)
}

/// `input` as Punycode (without `xn--`), or `None` if it is longer than
/// [`MAX_LABEL`] code points.
pub fn encode(input: &[char]) -> Option<String> {
    if input.len() > MAX_LABEL {
        return None;
    }
    let mut out = String::new();
    for &c in input.iter().filter(|c| c.is_ascii()) {
        out.push(c);
    }
    let basic = out.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    let total = input.len() as u32;
    while handled < total {
        let m = input
            .iter()
            .map(|&c| u32::from(c))
            .filter(|&c| c >= n)
            .min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in input {
            let c = u32::from(c);
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    /// RFC 3492 section 7.1's samples (some of them).
    const SAMPLES: [(&str, &str); 6] = [
        (
            "\u{644}\u{64A}\u{647}\u{645}\u{627}\u{628}\u{62A}\u{643}\u{644}\u{645}\u{648}\u{634}\u{639}\u{631}\u{628}\u{64A}\u{61F}",
            "egbpdaj6bu4bxfgehfvwxn",
        ),
        (
            "\u{4ED6}\u{4EEC}\u{4E3A}\u{4EC0}\u{4E48}\u{4E0D}\u{8BF4}\u{4E2D}\u{6587}",
            "ihqwcrb4cv8a8dqg056pqjye",
        ),
        (
            "Pro\u{10D}prost\u{11B}nemluv\u{ED}\u{10D}esky",
            "Proprostnemluvesky-uyb24dma41a",
        ),
        (
            "3\u{5E74}B\u{7D44}\u{91D1}\u{516B}\u{5148}\u{751F}",
            "3B-ww4c5e180e575a65lsy2b",
        ),
        ("-> $1.00 <-", "-> $1.00 <--"),
        ("b\u{FC}cher", "bcher-kva"),
    ];

    #[test]
    fn the_rfc_samples_round_trip() {
        for (text, code) in SAMPLES {
            let chars: Vec<char> = text.chars().collect();
            assert_eq!(encode(&chars).unwrap(), code);
            assert_eq!(
                decode(code).unwrap().iter().collect::<String>(),
                text.to_string()
            );
        }
    }

    #[test]
    fn bad_punycode_is_none() {
        for bad in ["a-!", "99999999999999", "zzzzzzzzzzzz", "\u{e9}", "a-b-c-9"] {
            let _ = decode(bad);
        }
        assert_eq!(decode("99999999999999"), None);
        assert_eq!(decode("ab-!"), None);
        assert!(decode(&"a".repeat(MAX_LABEL + 1)).is_none());
        // A delimiter at the start is not one (RFC 3492 6.2).
        assert_eq!(decode("-kva"), None);
        assert_eq!(decode("-"), None);
    }
}

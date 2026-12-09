//! Inline script and style: nonces (CSP3 6.7.2.2) and hashes (6.7.3.3), the
//! hash of the element's text taken with sha2 and compared in base64.

use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::source::{Alg, Src};

/// CSP3 6.7.2.2 "Does nonce match source list": an element's nonce that is
/// not empty and is exactly a nonce-source's value, compared in constant time.
pub(crate) fn nonce_matches(text: &str, srcs: &[Src], nonce: &str) -> bool {
    !nonce.is_empty()
        && srcs
            .iter()
            .any(|s| matches!(s, Src::Nonce(sp) if same(sp.of(text).as_bytes(), nonce.as_bytes())))
}

/// Equal bytes, in time that depends on the length only (XOR folded over
/// every byte, never stopping at the first that differs), so a page's script
/// cannot learn a nonce a byte at a time.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && core::hint::black_box(a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y))) == 0
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 with padding into `out`; the length written.
fn base64(bytes: &[u8], out: &mut [u8; 88]) -> usize {
    let mut n = 0;
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let v = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            out[n + k] = if k <= chunk.len() {
                B64[((v >> (18 - 6 * k)) & 63) as usize]
            } else {
                b'='
            };
        }
        n += 4;
    }
    n
}

/// The element's text and its digests in base64, each taken once when a
/// policy first asks for it.
pub(crate) struct Digests<'s> {
    text: &'s str,
    done: [Option<([u8; 88], usize)>; 3],
}

impl<'s> Digests<'s> {
    pub(crate) fn new(text: &'s str) -> Self {
        Self {
            text,
            done: [None; 3],
        }
    }

    fn get(&mut self, alg: Alg) -> &[u8] {
        let text = self.text.as_bytes();
        let (buf, len) = self.done[alg as usize].get_or_insert_with(|| {
            let mut out = [0; 88];
            let len = match alg {
                Alg::Sha256 => base64(&Sha256::digest(text), &mut out),
                Alg::Sha384 => base64(&Sha384::digest(text), &mut out),
                Alg::Sha512 => base64(&Sha512::digest(text), &mut out),
            };
            (out, len)
        });
        &buf[..*len]
    }
}

/// The hash step of CSP3 6.7.3.3: the policy's value, with `-` read as `+`
/// and `_` as `/`, identical to the base64 of the text's digest.
pub(crate) fn hash_matches(text: &str, srcs: &[Src], d: &mut Digests<'_>) -> bool {
    srcs.iter().any(|s| {
        let Src::Hash(alg, sp) = *s else {
            return false;
        };
        let want = sp.of(text).as_bytes();
        let have = d.get(alg);
        want.len() == have.len()
            && want.iter().zip(have).all(|(&w, &h)| {
                let w = match w {
                    b'-' => b'+',
                    b'_' => b'/',
                    w => w,
                };
                w == h
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> std::string::String {
        let mut out = [0; 88];
        let n = base64(bytes, &mut out);
        std::string::String::from_utf8(out[..n].to_vec()).unwrap()
    }

    #[test]
    fn base64_pads_as_the_standard_does() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foob"), "Zm9vYg==");
        assert_eq!(b64(&[0xfb, 0xff]), "+/8=");
        assert_eq!(b64(&[0u8; 64]).len(), 88);
    }

    #[test]
    fn nonces_compare_every_byte() {
        assert!(same(b"", b""));
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"xbc"));
        assert!(!same(b"abc", b"ab"));
        assert!(!same(b"ab", b"abc"));
        assert!(!same(b"abc", b"ABC"));
    }

    #[test]
    fn the_spec_example_digest() {
        let mut d = Digests::new("alert('Hello, world.');");
        assert_eq!(
            d.get(Alg::Sha256),
            b"qznLcsROx4GACP2dm0UCKCzCG+HiZ1guq6ZZDob/Tng="
        );
    }
}

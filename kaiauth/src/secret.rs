//! Secrets: bytes that are zeroed when dropped and never printed.

use alloc::vec::Vec;
use core::fmt;
use zeroize::Zeroize;

/// A password, a token, or something made from one. `Debug` shows nothing;
/// the bytes are overwritten when it is dropped.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(bytes: &[u8]) -> Secret {
        Secret(bytes.to_vec())
    }
    pub fn from_vec(v: Vec<u8>) -> Secret {
        Secret(v)
    }
    pub fn from_text(s: &str) -> Secret {
        Secret(s.as_bytes().to_vec())
    }
    /// The bytes. The caller must not log them.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Equality that does not stop at the first difference.
    pub fn ct_eq(&self, other: &[u8]) -> bool {
        ct_eq(&self.0, other)
    }
}

impl Clone for Secret {
    fn clone(&self) -> Secret {
        Secret(self.0.clone())
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// A header to send: the name and a value that carries a credential.
/// Zeroed on drop; `Debug` shows the name only.
#[derive(Clone)]
pub struct Header {
    name: &'static str,
    value: Secret,
}

impl Header {
    pub(crate) fn new(name: &'static str, value: Vec<u8>) -> Header {
        Header {
            name,
            value: Secret(value),
        }
    }
    /// `Authorization` or `Proxy-Authorization`.
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// The value (UTF-8, ASCII but for a realm echoed back). The caller must not log it.
    pub fn value(&self) -> &str {
        core::str::from_utf8(self.value.expose()).unwrap_or("")
    }
}

impl fmt::Debug for Header {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Header {{ name: {:?}, value: <redacted> }}", self.name)
    }
}

pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    d == 0
}

/// A growing buffer for something secret: when it must grow it copies into a
/// new one and overwrites the old, so no stale copy is left behind.
pub(crate) struct Out(Vec<u8>);

impl Out {
    pub(crate) fn with_capacity(n: usize) -> Out {
        Out(Vec::with_capacity(n))
    }
    pub(crate) fn put(&mut self, data: &[u8]) {
        if self.0.len() + data.len() > self.0.capacity() {
            let want = (self.0.capacity() * 2).max(self.0.len() + data.len());
            let mut bigger = Vec::with_capacity(want);
            bigger.extend_from_slice(&self.0);
            self.0.zeroize();
            self.0 = bigger;
        }
        self.0.extend_from_slice(data);
    }
    pub(crate) fn byte(&mut self, b: u8) {
        self.put(&[b]);
    }
    pub(crate) fn finish(mut self) -> Vec<u8> {
        core::mem::take(&mut self.0)
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

pub(crate) fn hex(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[usize::from(b >> 4)]);
        out.push(HEX[usize::from(b & 15)]);
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding (RFC 4648), into `out`.
pub(crate) fn base64(data: &[u8], out: &mut Out) {
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.byte(B64[(n >> 18) as usize & 63]);
        out.byte(B64[(n >> 12) as usize & 63]);
        out.byte(if c.len() > 1 {
            B64[(n >> 6) as usize & 63]
        } else {
            b'='
        });
        out.byte(if c.len() > 2 {
            B64[n as usize & 63]
        } else {
            b'='
        });
    }
}

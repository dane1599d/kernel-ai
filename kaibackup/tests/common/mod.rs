//! Helpers: a stream written by the encoder, and a raw builder that can write
//! what the encoder never would (with a correct root unless told otherwise).
#![allow(dead_code)]

use kaibackup::{Encoder, Error, Limits, Plan, verify};
use sha2::{Digest as _, Sha256};

pub fn lim() -> Limits {
    Limits::default()
}

/// A small tree: dir `d`, file `d/f` (two chunks), empty file `e`, symlink
/// `d/l` to `../e`.
pub fn sample(l: Limits) -> Vec<u8> {
    let mut out = vec![];
    let mut e = Encoder::new(l, |b| out.extend_from_slice(b));
    e.dir("d", 0o755, 1_700_000_000).unwrap();
    e.file("d/f", 0o644, -5, 10).unwrap();
    e.data(b"hello").unwrap();
    e.data(b"world").unwrap();
    e.file("e", 0o600, 0, 0).unwrap();
    e.symlink("d/l", "../e", 0o777, 7).unwrap();
    assert_eq!(e.finish().map(|f| f.0), Ok(4));
    out
}

pub fn plan(s: &[u8]) -> Result<Plan, Error> {
    verify(s, &lim())
}

pub fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

pub struct Raw {
    pub b: Vec<u8>,
    pub count: u64,
}

impl Raw {
    pub fn new() -> Self {
        let mut b = b"KAIBKUP\0".to_vec();
        b.extend_from_slice(&[1, 0, 0, 0]);
        Raw { b, count: 0 }
    }
    pub fn entry(&mut self, tag: u8, mode: u32, path: &[u8]) -> &mut Self {
        self.b.push(tag);
        self.b.extend_from_slice(&mode.to_le_bytes());
        self.b.extend_from_slice(&0i64.to_le_bytes());
        self.b.extend_from_slice(&(path.len() as u16).to_le_bytes());
        self.b.extend_from_slice(path);
        self.count += 1;
        self
    }
    pub fn dir(&mut self, path: &str) -> &mut Self {
        self.entry(1, 0o755, path.as_bytes())
    }
    pub fn file(&mut self, path: &str, size: u64) -> &mut Self {
        self.entry(2, 0o644, path.as_bytes());
        self.b.extend_from_slice(&size.to_le_bytes());
        self
    }
    pub fn link(&mut self, path: &str, target: &str) -> &mut Self {
        self.entry(3, 0o777, path.as_bytes());
        self.b
            .extend_from_slice(&(target.len() as u16).to_le_bytes());
        self.b.extend_from_slice(target.as_bytes());
        self
    }
    pub fn chunk(&mut self, data: &[u8]) -> &mut Self {
        self.b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        self.b.extend_from_slice(data);
        self.b.extend_from_slice(&sha(data));
        self
    }
    pub fn end(&self) -> Vec<u8> {
        self.end_with(self.count, None)
    }
    pub fn end_with(&self, count: u64, root: Option<[u8; 32]>) -> Vec<u8> {
        let mut v = self.b.clone();
        let root = root.unwrap_or_else(|| sha(&v));
        v.push(0xFE);
        v.extend_from_slice(&count.to_le_bytes());
        v.extend_from_slice(&root);
        v
    }
}

/// The error of a stream that must be refused.
pub fn refused(s: &[u8]) -> Error {
    plan(s).unwrap_err()
}

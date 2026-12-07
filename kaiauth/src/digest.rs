//! The Digest hash (RFC 7616): MD5 and SHA-256, plain and `-sess`.

use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::error::Error;
use crate::md5::Md5;
use crate::secret::{Secret, hex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alg {
    Md5,
    Md5Sess,
    Sha256,
    Sha256Sess,
}

impl Alg {
    pub(crate) fn parse(s: &str) -> Result<Alg, Error> {
        if s.eq_ignore_ascii_case("MD5") {
            Ok(Alg::Md5)
        } else if s.eq_ignore_ascii_case("MD5-sess") {
            Ok(Alg::Md5Sess)
        } else if s.eq_ignore_ascii_case("SHA-256") {
            Ok(Alg::Sha256)
        } else if s.eq_ignore_ascii_case("SHA-256-sess") {
            Ok(Alg::Sha256Sess)
        } else {
            Err(Error::UnknownAlgorithm)
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Alg::Md5 => "MD5",
            Alg::Md5Sess => "MD5-sess",
            Alg::Sha256 => "SHA-256",
            Alg::Sha256Sess => "SHA-256-sess",
        }
    }
    pub(crate) fn is_sess(self) -> bool {
        matches!(self, Alg::Md5Sess | Alg::Sha256Sess)
    }
    pub(crate) fn is_sha256(self) -> bool {
        matches!(self, Alg::Sha256 | Alg::Sha256Sess)
    }
    /// The lower-case hex of the hash of `parts` joined.
    pub(crate) fn h(self, parts: &[&[u8]]) -> Secret {
        let raw = Secret::from_vec(if self.is_sha256() {
            let mut h = Sha256::new();
            for p in parts {
                h.update(p);
            }
            let mut d = h.finalize();
            let v = d.iter().copied().collect();
            d.as_mut_slice().zeroize();
            v
        } else {
            let mut h = Md5::new();
            for p in parts {
                h.update(p);
            }
            let mut d = h.finish();
            let v = d.to_vec();
            d.zeroize();
            v
        });
        Secret::from_vec(hex(raw.expose()))
    }
}

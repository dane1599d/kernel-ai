//! Credentials as bytes the caller passes in.

use alloc::vec::Vec;
use core::fmt;

/// Bytes that must not be printed, compared or copied: a user name, a
/// password, a token. `Debug` shows that there is one and nothing of it; the
/// bytes are overwritten on drop. There is no way to read them back out of the
/// crate, only to send them.
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Secret(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Self {
        Secret(bytes.to_vec())
    }

    pub(crate) fn expose(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Overwrite `bytes` with zeros, and keep the optimizer from dropping it.
pub(crate) fn wipe(bytes: &mut Vec<u8>) {
    for b in bytes.iter_mut() {
        *b = 0;
    }
    core::hint::black_box(&bytes);
    bytes.clear();
}

/// A user name and a password.
pub struct Credentials {
    pub user: Secret,
    pub pass: Secret,
}

impl Credentials {
    pub fn new(user: &[u8], pass: &[u8]) -> Self {
        Credentials {
            user: Secret::from_slice(user),
            pass: Secret::from_slice(pass),
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(<redacted>)")
    }
}

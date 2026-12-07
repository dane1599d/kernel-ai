//! Credentials, kept by protection space: an origin and a realm.

use alloc::string::String;
use alloc::vec::Vec;

use crate::origin::Origin;
use crate::secret::Secret;

/// What to prove with.
#[derive(Clone, Debug)]
pub enum Cred {
    /// A user name and password (Basic, Digest).
    Password { user: Secret, password: Secret },
    /// A bearer token (RFC 6750).
    Token(Secret),
}

impl Cred {
    pub fn password(user: &str, password: &str) -> Cred {
        Cred::Password {
            user: Secret::from_text(user),
            password: Secret::from_text(password),
        }
    }
    pub fn token(token: &str) -> Cred {
        Cred::Token(Secret::from_text(token))
    }
}

/// Credentials by protection space. A credential is found for exactly the
/// origin and realm it was stored under, never for another.
#[derive(Debug, Default)]
pub struct Store {
    entries: Vec<(Origin, String, Cred)>,
}

impl Store {
    pub fn new() -> Store {
        Store::default()
    }
    /// Stores `cred` for `realm` at `origin` (a Bearer challenge with no
    /// realm is the realm `""`), replacing what was there.
    pub fn add(&mut self, origin: &Origin, realm: &str, cred: Cred) {
        match self
            .entries
            .iter_mut()
            .find(|(o, r, _)| o == origin && r == realm)
        {
            Some(e) => e.2 = cred,
            None => self.entries.push((origin.clone(), realm.into(), cred)),
        }
    }
    pub fn find(&self, origin: &Origin, realm: &str) -> Option<&Cred> {
        self.entries
            .iter()
            .find(|(o, r, _)| o == origin && r == realm)
            .map(|e| &e.2)
    }
    pub fn remove(&mut self, origin: &Origin, realm: &str) -> bool {
        let n = self.entries.len();
        self.entries
            .retain(|(o, r, _)| !(o == origin && r == realm));
        self.entries.len() != n
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

//! Errors and limits. No error carries a user name, a password or a token.

/// Why a header was refused, a scheme not used or a reply not believed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    // Reading challenges
    /// A quoted string with no closing quote.
    Unterminated,
    /// A quoted string ending in a backslash.
    TrailingBackslash,
    /// A control character, or a byte that does not belong there.
    BadChar,
    /// The same parameter twice in one challenge.
    DuplicateParam,
    /// A scheme, parameter name or value with nothing in it.
    EmptyToken,
    /// Not the grammar of RFC 9110 section 11.
    Malformed(&'static str),
    /// Something over its limit.
    TooLong(&'static str),
    /// More of something than the limit.
    TooMany(&'static str),
    // Choosing and building
    /// No challenge at all.
    NoChallenge,
    /// Only schemes this does not speak.
    NoSupportedScheme,
    /// No credentials for this origin and realm.
    NoCredentials,
    /// Basic and Bearer send the secret in the clear: they need https (or a
    /// loopback address).
    NeedsHttps,
    /// A Basic or Digest challenge without a realm.
    NoRealm,
    /// A Digest algorithm other than MD5, MD5-sess, SHA-256, SHA-256-sess.
    UnknownAlgorithm,
    /// A qop list without `auth`.
    UnknownQop,
    /// A `-sess` algorithm needs a qop.
    SessNeedsQop,
    /// A charset other than UTF-8.
    UnknownCharset,
    /// A missing, empty or over-long nonce or opaque.
    BadNonce,
    /// A user name that Basic or Digest cannot carry.
    BadUser,
    /// A password with a control character, or a token that is not token68.
    BadSecret,
    /// A method or request target that cannot be put in a header.
    BadRequest,
    /// The caller's cnonce is under 8 or over 128 characters, or has a
    /// character that cannot go in a header.
    BadCnonce,
    /// These credentials belong to another origin.
    OtherOrigin,
    /// The nonce count is used up: ask for a new nonce.
    Exhausted,
    // Reading Authentication-Info
    /// Not parameters, or a value that does not fit.
    BadInfo,
    /// The server's `rspauth` is not what it should be.
    BadRspauth,
}

/// Bounds on what a hostile server can make this do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// One header value (8192).
    pub max_header: usize,
    /// Challenges over all the headers read (8).
    pub max_challenges: usize,
    /// Parameters in one challenge (16).
    pub max_params: usize,
    /// One value, after unquoting (512).
    pub max_value: usize,
    /// A nonce or opaque (256).
    pub max_nonce: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_header: 8192,
            max_challenges: 8,
            max_params: 16,
            max_value: 512,
            max_nonce: 256,
        }
    }
}

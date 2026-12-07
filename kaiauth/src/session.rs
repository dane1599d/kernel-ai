//! Choosing a scheme from the challenges, building `Authorization`, reading
//! what comes back.

use alloc::string::String;
use alloc::vec::Vec;

use crate::chal::{Challenge, parse_challenges, parse_params};
use crate::digest::Alg;
use crate::error::{Error, Limits};
use crate::origin::Origin;
use crate::secret::{Header, Out, Secret, base64, ct_eq, hex};
use crate::store::{Cred, Store};

/// Whose credentials: the origin server's (`401`, `Authorization`) or a
/// proxy's (`407`, `Proxy-Authorization`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Server,
    Proxy,
}

impl Kind {
    fn header(self) -> &'static str {
        match self {
            Kind::Server => "Authorization",
            Kind::Proxy => "Proxy-Authorization",
        }
    }
    fn status(self) -> u16 {
        match self {
            Kind::Server => 401,
            Kind::Proxy => 407,
        }
    }
}

/// The scheme in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Basic,
    Bearer,
    /// With the algorithm's name (`SHA-256`, `MD5`, ...).
    Digest(&'static str),
}

/// What to do after a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Not a challenge: carry on.
    Done,
    /// A stale nonce: send the request again with [`Session::authorize`].
    Retry,
    /// The credentials were refused: do not send them again.
    Rejected,
}

struct Dig {
    alg: Alg,
    nonce: String,
    opaque: Option<String>,
    qop: bool,
    userhash: bool,
    cnonce: String,
    nc: u32,
    ha1_base: Secret,
    ha1: Secret,
    last: Option<(String, u32)>,
}

enum Flavor {
    Basic,
    Bearer,
    Digest(Dig),
}

/// A protection space being used: the credentials, the scheme and, for
/// Digest, the nonce and its count.
pub struct Session {
    kind: Kind,
    origin: Origin,
    realm: String,
    cred: Cred,
    lim: Limits,
    flavor: Flavor,
    stale_used: bool,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session")
            .field("kind", &self.kind)
            .field("origin", &self.origin)
            .field("scheme", &self.scheme())
            .finish()
    }
}

/// Digest parameters of a challenge, checked.
struct DParams {
    alg: Alg,
    nonce: String,
    opaque: Option<String>,
    qop: bool,
    userhash: bool,
}

fn digest_params(c: &Challenge, lim: &Limits) -> Result<DParams, Error> {
    let alg = match c.param("algorithm") {
        None => Alg::Md5,
        Some(a) => Alg::parse(a)?,
    };
    check_charset(c)?;
    let nonce = c.param("nonce").ok_or(Error::BadNonce)?;
    if nonce.is_empty() || nonce.len() > lim.max_nonce {
        return Err(Error::BadNonce);
    }
    let opaque = match c.param("opaque") {
        Some(o) if o.len() > lim.max_nonce => return Err(Error::BadNonce),
        o => o.map(String::from),
    };
    let qop = match c.param("qop") {
        Some(list) => {
            if !list
                .split(',')
                .any(|q| q.trim().eq_ignore_ascii_case("auth"))
            {
                return Err(Error::UnknownQop);
            }
            true
        }
        None => {
            if alg.is_sess() {
                return Err(Error::SessNeedsQop);
            }
            false
        }
    };
    let userhash = match c.param("userhash") {
        None => false,
        Some(v) if v.eq_ignore_ascii_case("true") => true,
        Some(v) if v.eq_ignore_ascii_case("false") => false,
        Some(_) => return Err(Error::Malformed("userhash is true or false")),
    };
    Ok(DParams {
        alg,
        nonce: nonce.into(),
        opaque,
        qop,
        userhash,
    })
}

fn check_charset(c: &Challenge) -> Result<(), Error> {
    match c.param("charset") {
        Some(cs) if !cs.eq_ignore_ascii_case("UTF-8") => Err(Error::UnknownCharset),
        _ => Ok(()),
    }
}

/// The caller's cnonce, used as given: 8 to 128 printable ASCII characters
/// with no quote or backslash.
fn cnonce_text(cnonce: &str) -> Result<String, Error> {
    if !(8..=128).contains(&cnonce.len())
        || !cnonce
            .bytes()
            .all(|b| (0x21..=0x7E).contains(&b) && b != b'"' && b != b'\\')
    {
        return Err(Error::BadCnonce);
    }
    Ok(cnonce.into())
}

fn tier(c: &Challenge, store: &Store, origin: &Origin) -> Result<Option<u8>, Error> {
    Ok(match c.scheme() {
        "digest" => match c.param("algorithm").map(Alg::parse).unwrap_or(Ok(Alg::Md5)) {
            Ok(a) if a.is_sha256() => Some(3),
            Ok(_) => Some(2),
            Err(e) => return Err(e),
        },
        "basic" => Some(1),
        "bearer" => match store.find(origin, c.realm().unwrap_or("")) {
            Some(Cred::Token(_)) => Some(4),
            _ => None,
        },
        _ => None,
    })
}

impl Session {
    /// Picks the strongest scheme the challenges offer and builds the
    /// session: Bearer (when a token is held), else Digest with SHA-256, else
    /// Digest with MD5, else Basic. Basic is never taken when a Digest
    /// challenge is there. `cnonce` is fresh random text from the caller's
    /// CSPRNG, used as given by Digest: 8 to 128 printable ASCII characters,
    /// none a space, quote or backslash (hex or base64 of 8 or more random
    /// bytes will do).
    pub fn start(
        origin: &Origin,
        kind: Kind,
        challenges: &[Challenge],
        store: &Store,
        cnonce: &str,
        lim: &Limits,
    ) -> Result<Session, Error> {
        if challenges.is_empty() {
            return Err(Error::NoChallenge);
        }
        let mut best = 0u8;
        let mut unknown_alg = false;
        let mut tiers: Vec<u8> = Vec::with_capacity(challenges.len());
        for c in challenges {
            match tier(c, store, origin) {
                Ok(t) => tiers.push(t.unwrap_or(0)),
                Err(_) => {
                    unknown_alg = true;
                    tiers.push(0);
                }
            }
            best = best.max(*tiers.last().unwrap_or(&0));
        }
        if best == 0 || (best <= 1 && unknown_alg) {
            return Err(if unknown_alg {
                Error::UnknownAlgorithm
            } else {
                Error::NoSupportedScheme
            });
        }
        let mut first_err = None;
        for (c, t) in challenges.iter().zip(&tiers) {
            if *t != best {
                continue;
            }
            match Session::build(origin, kind, c, store, cnonce, lim) {
                Ok(s) => return Ok(s),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        Err(first_err.unwrap_or(Error::NoSupportedScheme))
    }

    fn build(
        origin: &Origin,
        kind: Kind,
        c: &Challenge,
        store: &Store,
        cnonce: &str,
        lim: &Limits,
    ) -> Result<Session, Error> {
        let scheme = c.scheme();
        let realm = match (scheme, c.realm()) {
            ("bearer", r) => r.unwrap_or(""),
            (_, Some(r)) => r,
            (_, None) => return Err(Error::NoRealm),
        };
        if matches!(scheme, "basic" | "bearer") && !(origin.is_https() || origin.is_loopback()) {
            return Err(Error::NeedsHttps);
        }
        let cred = store
            .find(origin, realm)
            .ok_or(Error::NoCredentials)?
            .clone();
        let flavor = match (scheme, &cred) {
            ("basic", Cred::Password { .. }) => {
                check_charset(c)?;
                Flavor::Basic
            }
            ("bearer", Cred::Token(t)) => {
                check_token68(t)?;
                Flavor::Bearer
            }
            ("digest", Cred::Password { .. }) => {
                let p = digest_params(c, lim)?;
                let cn = cnonce_text(cnonce)?;
                let mut d = Dig {
                    alg: p.alg,
                    nonce: p.nonce,
                    opaque: p.opaque,
                    qop: p.qop,
                    userhash: p.userhash,
                    cnonce: cn,
                    nc: 0,
                    ha1_base: Secret::new(b""),
                    ha1: Secret::new(b""),
                    last: None,
                };
                d.refresh(realm, &cred);
                Flavor::Digest(d)
            }
            _ => return Err(Error::NoCredentials),
        };
        Ok(Session {
            kind,
            origin: origin.clone(),
            realm: realm.into(),
            cred,
            lim: *lim,
            flavor,
            stale_used: false,
        })
    }

    pub fn scheme(&self) -> Scheme {
        match &self.flavor {
            Flavor::Basic => Scheme::Basic,
            Flavor::Bearer => Scheme::Bearer,
            Flavor::Digest(d) => Scheme::Digest(d.alg.name()),
        }
    }
    pub fn origin(&self) -> &Origin {
        &self.origin
    }
    pub fn realm(&self) -> &str {
        &self.realm
    }

    /// The header for a request `method` `target` (the request target as sent:
    /// path and query, printable ASCII) to `to`. Only to the origin this
    /// session belongs to: another is [`Error::OtherOrigin`], so credentials
    /// do not follow a redirect elsewhere. Each call uses the next nonce count.
    pub fn authorize(&mut self, to: &Origin, method: &str, target: &str) -> Result<Header, Error> {
        if *to != self.origin {
            return Err(Error::OtherOrigin);
        }
        if method.is_empty()
            || !method
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(Error::BadRequest);
        }
        if target.is_empty() || !target.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
            return Err(Error::BadRequest);
        }
        let name = self.kind.header();
        let mut v = Out::with_capacity(256);
        match &mut self.flavor {
            Flavor::Basic => {
                if !(self.origin.is_https() || self.origin.is_loopback()) {
                    return Err(Error::NeedsHttps);
                }
                let Cred::Password { user, password } = &self.cred else {
                    return Err(Error::NoCredentials);
                };
                let u = user.expose();
                if u.contains(&b':') || has_ctl(u) || has_ctl(password.expose()) {
                    return Err(Error::BadUser);
                }
                let mut raw = Vec::with_capacity(u.len() + 1 + password.len());
                raw.extend_from_slice(u);
                raw.push(b':');
                raw.extend_from_slice(password.expose());
                let raw = Secret::from_vec(raw);
                v.put(b"Basic ");
                base64(raw.expose(), &mut v);
            }
            Flavor::Bearer => {
                if !(self.origin.is_https() || self.origin.is_loopback()) {
                    return Err(Error::NeedsHttps);
                }
                let Cred::Token(t) = &self.cred else {
                    return Err(Error::NoCredentials);
                };
                check_token68(t)?;
                v.put(b"Bearer ");
                v.put(t.expose());
            }
            Flavor::Digest(d) => {
                let Cred::Password { user, .. } = &self.cred else {
                    return Err(Error::NoCredentials);
                };
                d.write(&mut v, &self.realm, user, method, target)?;
            }
        }
        Ok(Header::new(name, v.finish()))
    }

    /// Reads a reply's status and challenges. A `401` (`407` for a proxy)
    /// with `stale=true` on a Digest challenge of this realm means the nonce
    /// went out of date, not that the password is wrong: [`Next::Retry`], once
    /// (until a reply that is not a challenge). Any other challenge means the
    /// credentials were refused. `cnonce` is fresh text for the retry, as for [`Session::start`].
    pub fn next(
        &mut self,
        status: u16,
        www_authenticate: &[&str],
        cnonce: &str,
    ) -> Result<Next, Error> {
        if status != self.kind.status() {
            self.stale_used = false;
            return Ok(Next::Done);
        }
        let Flavor::Digest(d) = &self.flavor else {
            return Ok(Next::Rejected);
        };
        let alg = d.alg;
        let chals = parse_challenges(www_authenticate, &self.lim)?;
        // The challenge for this realm with the algorithm we are using (a
        // server may list several, and the first need not be ours).
        let Some(c) = chals.iter().find(|c| {
            c.scheme() == "digest"
                && c.realm() == Some(self.realm.as_str())
                && c.param("algorithm").map_or(Ok(Alg::Md5), Alg::parse) == Ok(alg)
        }) else {
            return Ok(Next::Rejected);
        };
        let stale = c
            .param("stale")
            .is_some_and(|s| s.eq_ignore_ascii_case("true"));
        if !stale || self.stale_used {
            return Ok(Next::Rejected);
        }
        let p = digest_params(c, &self.lim)?;
        let cn = cnonce_text(cnonce)?;
        if let Flavor::Digest(d) = &mut self.flavor {
            if d.nonce != p.nonce {
                d.nc = 0;
            }
            d.nonce = p.nonce;
            d.opaque = p.opaque;
            d.qop = p.qop;
            d.userhash = p.userhash;
            d.cnonce = cn;
            d.last = None;
            d.refresh(&self.realm, &self.cred);
        }
        self.stale_used = true;
        Ok(Next::Retry)
    }

    /// Checks an `Authentication-Info` header of a reply to the last request
    /// (Digest only; others are not looked at). A `rspauth` that is not what
    /// the server must compute from the secret is [`Error::BadRspauth`]: the
    /// reply did not come from the server that holds it. A `nextnonce` is
    /// taken for the next request.
    pub fn check_info(&mut self, header: &str) -> Result<(), Error> {
        let Flavor::Digest(d) = &mut self.flavor else {
            return Ok(());
        };
        let params = parse_params(header, &self.lim).map_err(|_| Error::BadInfo)?;
        let get = |n: &str| params.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        if let Some(rsp) = get("rspauth") {
            let (uri, nc) = d.last.as_ref().ok_or(Error::BadRspauth)?;
            if !d.qop {
                return Err(Error::BadRspauth);
            }
            let nc8 = nc_hex(*nc);
            if get("qop").is_some_and(|q| !q.eq_ignore_ascii_case("auth"))
                || get("cnonce").is_some_and(|c| c != d.cnonce)
                || get("nc").is_some_and(|n| !n.eq_ignore_ascii_case(&nc8))
            {
                return Err(Error::BadRspauth);
            }
            let ha2 = d.alg.h(&[b":", uri.as_bytes()]);
            let want = d.alg.h(&[
                d.ha1.expose(),
                b":",
                d.nonce.as_bytes(),
                b":",
                nc8.as_bytes(),
                b":",
                d.cnonce.as_bytes(),
                b":auth:",
                ha2.expose(),
            ]);
            let got = rsp.to_ascii_lowercase();
            if !ct_eq(want.expose(), got.as_bytes()) {
                return Err(Error::BadRspauth);
            }
        }
        if let Some(n) = get("nextnonce") {
            if n.is_empty() || n.len() > self.lim.max_nonce {
                return Err(Error::BadInfo);
            }
            // The count restarts only for a nonce that is new. HA1 of a -sess
            // algorithm stays as the session began it (RFC 7616 section 3.4.2).
            if d.nonce != n {
                d.nonce = n.into();
                d.nc = 0;
            }
            d.last = None;
        }
        Ok(())
    }
}

impl Dig {
    fn refresh(&mut self, realm: &str, cred: &Cred) {
        let Cred::Password { user, password } = cred else {
            return;
        };
        self.ha1_base = self.alg.h(&[
            user.expose(),
            b":",
            realm.as_bytes(),
            b":",
            password.expose(),
        ]);
        self.ha1 = if self.alg.is_sess() {
            self.alg.h(&[
                self.ha1_base.expose(),
                b":",
                self.nonce.as_bytes(),
                b":",
                self.cnonce.as_bytes(),
            ])
        } else {
            self.ha1_base.clone()
        };
    }

    fn write(
        &mut self,
        v: &mut Out,
        realm: &str,
        user: &Secret,
        method: &str,
        uri: &str,
    ) -> Result<(), Error> {
        let u = user.expose();
        if has_ctl(u) {
            return Err(Error::BadUser);
        }
        let nc = self.nc.checked_add(1).ok_or(Error::Exhausted)?;
        let nc8 = nc_hex(nc);
        let ha2 = self.alg.h(&[method.as_bytes(), b":", uri.as_bytes()]);
        let response = if self.qop {
            self.alg.h(&[
                self.ha1.expose(),
                b":",
                self.nonce.as_bytes(),
                b":",
                nc8.as_bytes(),
                b":",
                self.cnonce.as_bytes(),
                b":auth:",
                ha2.expose(),
            ])
        } else {
            self.alg.h(&[
                self.ha1.expose(),
                b":",
                self.nonce.as_bytes(),
                b":",
                ha2.expose(),
            ])
        };
        v.put(b"Digest ");
        if self.userhash {
            let uh = self.alg.h(&[u, b":", realm.as_bytes()]);
            quoted(v, b"username", uh.expose());
        } else if u.iter().all(|b| (0x20..0x7F).contains(b)) {
            quoted(v, b"username", u);
        } else {
            v.put(b"username*=UTF-8''");
            for &b in u {
                if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
                    v.byte(b);
                } else {
                    v.byte(b'%');
                    v.byte(b"0123456789ABCDEF"[usize::from(b >> 4)]);
                    v.byte(b"0123456789ABCDEF"[usize::from(b & 15)]);
                }
            }
        }
        v.put(b", ");
        quoted(v, b"realm", realm.as_bytes());
        v.put(b", ");
        quoted(v, b"uri", uri.as_bytes());
        v.put(b", algorithm=");
        v.put(self.alg.name().as_bytes());
        v.put(b", ");
        quoted(v, b"nonce", self.nonce.as_bytes());
        if self.qop {
            v.put(b", nc=");
            v.put(nc8.as_bytes());
            v.put(b", ");
            quoted(v, b"cnonce", self.cnonce.as_bytes());
            v.put(b", qop=auth");
        }
        v.put(b", ");
        quoted(v, b"response", response.expose());
        if let Some(o) = &self.opaque {
            v.put(b", ");
            quoted(v, b"opaque", o.as_bytes());
        }
        if self.userhash {
            v.put(b", userhash=true");
        }
        self.nc = nc;
        self.last = Some((uri.into(), nc));
        Ok(())
    }
}

fn nc_hex(nc: u32) -> String {
    String::from_utf8(hex(&nc.to_be_bytes())).unwrap_or_default()
}

/// `name="value"` with `"` and `\` escaped.
fn quoted(v: &mut Out, name: &[u8], value: &[u8]) {
    v.put(name);
    v.put(b"=\"");
    for &b in value {
        if b == b'"' || b == b'\\' {
            v.byte(b'\\');
        }
        v.byte(b);
    }
    v.byte(b'"');
}

fn has_ctl(b: &[u8]) -> bool {
    b.iter().any(|&c| c < 0x20 || c == 0x7F)
}

/// token68 (RFC 7235): letters, digits, `-._~+/` and trailing `=`.
fn check_token68(t: &Secret) -> Result<(), Error> {
    let b = t.expose();
    let body = b.iter().take_while(|&&c| c != b'=').count();
    if b.is_empty()
        || body == 0
        || !b[..body]
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || b"-._~+/".contains(&c))
        || !b[body..].iter().all(|&c| c == b'=')
    {
        return Err(Error::BadSecret);
    }
    Ok(())
}

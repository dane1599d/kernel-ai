//! HTTP Strict Transport Security, after RFC 6797: reading the
//! `Strict-Transport-Security` header (6.1), keeping the hosts it names (8.1),
//! telling whether a host is one (8.2) and upgrading a URL to match (8.3). There
//! is no preload list: a host is known only from a header this store was given.
//!
//! A header that does not follow the grammar is ignored whole (6.1: the user
//! agent must ignore it), a `max-age` too large is held to [`MAX_AGE_CAP`], and
//! the store holds at most [`MAX_HOSTS`] hosts, the one expiring first going
//! first.

use crate::headers::{self, Headers};
use crate::origin;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// The longest a host is kept: two years. RFC 6797 11.2 lets a user agent limit
/// a policy's life; a header may say more (the preload list asks for a year),
/// and a number of any size is read, then held to this.
pub const MAX_AGE_CAP: u64 = 2 * 365 * 86_400;
/// Hosts kept.
pub const MAX_HOSTS: usize = 1024;
/// Hosts kept under one registrable-looking domain (its last two labels, until
/// this crate has a public-suffix list): a site, or one that has got a
/// certificate for many names, cannot fill the store alone.
pub const MAX_PER_DOMAIN: usize = 64;
/// A `Strict-Transport-Security` value longer than this is refused unread.
pub const MAX_HEADER: usize = 2048;

/// A policy read from a header (RFC 6797 6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Seconds, already held to [`MAX_AGE_CAP`]; 0 removes the host (6.1.1).
    pub max_age: u64,
    pub include_subdomains: bool,
}

/// Why a header or a host was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No `Strict-Transport-Security` line.
    Absent,
    /// Over [`MAX_HEADER`].
    TooLong,
    /// Not the grammar of 6.1: a directive given twice, a `max-age` that is
    /// missing or not digits, an `includeSubDomains` with a value, a member
    /// that is not a directive.
    Syntax,
    /// Not received over secure transport (8.1: it must be ignored).
    Insecure,
    /// Received over a connection with certificate errors (8.1).
    CertErrors,
    /// More than 128 directives: too many to read whole, so the header is
    /// ignored (6.1), never read as a shorter one.
    TooMany,
    /// The store is full ([`MAX_HOSTS`]) of hosts that have not ended. A new host
    /// is refused; one known is never evicted to make room, or a page of another
    /// origin could flush what the person's own sites asked for.
    Full,
    /// [`MAX_PER_DOMAIN`] hosts of this domain are kept already.
    DomainFull,
    /// The host is an IP address (8.1: it must be ignored).
    IpHost,
    /// Not a host name.
    Host,
}

/// Reads one `Strict-Transport-Security` value (RFC 6797 6.1). Directive names
/// are not case sensitive; a value is a token or a quoted string (6.1.1);
/// unknown directives are skipped (6.1: they must be ignored); a name given twice
/// refuses the header.
pub fn parse(value: &str) -> Result<Policy, Refused> {
    if value.len() > MAX_HEADER {
        return Err(Refused::TooLong);
    }
    let mut max_age: Option<u64> = None;
    let mut include = false;
    let mut seen: Vec<String> = Vec::new();
    // The grammar separates directives with `;` (not `,`), and allows empty ones.
    let members = headers::split_at_outside_quotes(value, b';').ok_or(Refused::TooMany)?;
    for member in members {
        let d = headers::directive(member);
        if !d.valid {
            return Err(Refused::Syntax);
        }
        if seen.contains(&d.name) {
            return Err(Refused::Syntax);
        }
        seen.push(d.name.clone());
        match d.name.as_str() {
            "max-age" => {
                let n = d
                    .value
                    .as_deref()
                    .and_then(headers::delta_seconds)
                    .ok_or(Refused::Syntax)?;
                max_age = Some(n.min(MAX_AGE_CAP));
            }
            "includesubdomains" => {
                if d.value.is_some() {
                    return Err(Refused::Syntax);
                }
                include = true;
            }
            _ => {}
        }
    }
    Ok(Policy {
        max_age: max_age.ok_or(Refused::Syntax)?,
        include_subdomains: include,
    })
}

/// A host name as the store keys it: ASCII, lowercase, no trailing dot, labels
/// of letters, digits, hyphen (not first or last) and underscore, 253 bytes at
/// most. An IPv6 literal or one whose last label is all digits (an IPv4
/// address) is [`Refused::IpHost`].
pub fn normalize_host(host: &str) -> Result<String, Refused> {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.starts_with('[') || host.contains(':') {
        return Err(Refused::IpHost);
    }
    if host.is_empty() || host.len() > 253 || !host.is_ascii() {
        return Err(Refused::Host);
    }
    let host = host.to_ascii_lowercase();
    for label in host.split('.') {
        let ok = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return Err(Refused::Host);
        }
    }
    if ends_in_number(&host) {
        return Err(Refused::IpHost);
    }
    Ok(host)
}

/// The URL standard's "ends in a number": the last label is all digits, or `0x`
/// and hex digits (a single-label `0x7f000001` is an IPv4 address to a resolver).
fn ends_in_number(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or("");
    let hex = last
        .strip_prefix("0x")
        .or_else(|| last.strip_prefix("0X"))
        .is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    hex || (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
}

/// A host as a lookup reads it (8.2): lowercase, one trailing dot dropped, and
/// nothing else judged. A name [`normalize_host`] would refuse is still walked
/// up to its parents, since `-x.example.test` is a subdomain of a host that
/// asked for its subdomains and must not be sent in the clear. An IP address is
/// [`Refused::IpHost`] (8.1: HSTS is for names), and one too long to be a name is
/// [`Refused::Host`].
fn lookup_host(host: &str) -> Result<String, Refused> {
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.starts_with('[') || host.contains(':') {
        return Err(Refused::IpHost);
    }
    if host.is_empty() || host.len() > 1024 {
        return Err(Refused::Host);
    }
    let host = host.to_ascii_lowercase();
    if ends_in_number(&host) {
        return Err(Refused::IpHost);
    }
    Ok(host)
}

/// The last two labels of a host: the domain the per-domain cap counts.
fn domain_of(host: &str) -> &str {
    let mut dots = host.rmatch_indices('.');
    dots.next();
    match dots.next() {
        Some((i, _)) => &host[i + 1..],
        None => host,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Known {
    expires: u64,
    include_subdomains: bool,
}

/// What a URL becomes (RFC 6797 8.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    /// Left as it is.
    No,
    /// `http` to `https` (`ws` to `wss`): `port` is the explicit port to keep,
    /// none for the scheme's own, 443.
    Secure { port: Option<u16> },
    /// The URL (or its host) could not be read, so it is not known to be safe
    /// to send: the caller refuses the load, never sends it as it is.
    Unreadable,
}

/// The known HSTS hosts.
#[derive(Debug, Default)]
pub struct Store {
    hosts: BTreeMap<String, Known>,
}

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    /// The hosts kept, with their end time and `includeSubDomains`, for the
    /// caller to save.
    pub fn entries(&self) -> impl Iterator<Item = (&str, u64, bool)> {
        self.hosts
            .iter()
            .map(|(h, k)| (h.as_str(), k.expires, k.include_subdomains))
    }

    /// A host the caller read from its own saved copy. Held to the same bounds
    /// as one from a header, so a saved file cannot grow the store past them.
    pub fn restore(&mut self, host: &str, expires: u64, include_subdomains: bool, now: u64) {
        if let Ok(host) = normalize_host(host) {
            let expires = expires.min(now.saturating_add(MAX_AGE_CAP));
            if expires > now {
                let _ = self.insert(
                    host,
                    Known {
                        expires,
                        include_subdomains,
                    },
                    now,
                );
            }
        }
    }

    /// RFC 6797 8.1: the response from `host` had `headers`. Only the first
    /// `Strict-Transport-Security` line counts, and only one received over
    /// secure transport with no certificate errors, from a host name and not an
    /// IP address (8.1, 8.1.1). `max-age=0` forgets the host (6.1.1). A host a
    /// known parent already covers, for as long, is not added (it would only use
    /// room); a full store, or a full domain, refuses a new host.
    pub fn note(
        &mut self,
        host: &str,
        headers: &Headers,
        secure: bool,
        cert_errors: bool,
        now: u64,
    ) -> Result<Policy, Refused> {
        if !secure {
            return Err(Refused::Insecure);
        }
        if cert_errors {
            return Err(Refused::CertErrors);
        }
        let host = normalize_host(host)?;
        let value = headers
            .first("strict-transport-security")
            .ok_or(Refused::Absent)?;
        let policy = parse(value)?;
        if policy.max_age == 0 {
            self.hosts.remove(&host);
        } else {
            let known = Known {
                expires: now.saturating_add(policy.max_age),
                include_subdomains: policy.include_subdomains,
            };
            self.insert(host, known, now)?;
        }
        Ok(policy)
    }

    fn insert(&mut self, host: String, known: Known, now: u64) -> Result<(), Refused> {
        self.hosts.retain(|_, k| k.expires > now);
        // Covered: a parent that has `includeSubDomains` and lasts as long
        // already makes this host known, so it is not kept as well.
        let mut parent = host.as_str();
        while let Some((_, rest)) = parent.split_once('.') {
            parent = rest;
            if self
                .hosts
                .get(parent)
                .is_some_and(|k| k.include_subdomains && k.expires >= known.expires)
            {
                self.hosts.remove(&host);
                return Ok(());
            }
        }
        if !self.hosts.contains_key(&host) {
            if self.hosts.len() >= MAX_HOSTS {
                return Err(Refused::Full);
            }
            let domain = domain_of(&host);
            if self.hosts.keys().filter(|h| domain_of(h) == domain).count() >= MAX_PER_DOMAIN {
                return Err(Refused::DomainFull);
            }
        }
        self.hosts.insert(host, known);
        Ok(())
    }

    /// RFC 6797 8.2: whether `host` is a known HSTS host at `now`: a match for
    /// the host itself, or for a parent domain that has `includeSubDomains`. The
    /// walk up reads every label as it is, whatever it looks like: a name this
    /// store would not keep is still a subdomain of one it does (it fails
    /// closed). An IP address, or one too long to be a name, never is.
    pub fn is_known(&self, host: &str, now: u64) -> bool {
        let Ok(host) = lookup_host(host) else {
            return false;
        };
        let mut name = host.as_str();
        let mut own = true;
        loop {
            if let Some(k) = self.hosts.get(name)
                && k.expires > now
                && (own || k.include_subdomains)
            {
                return true;
            }
            match name.split_once('.') {
                Some((_, rest)) => name = rest,
                None => return false,
            }
            own = false;
        }
    }

    /// RFC 6797 8.3: a URL of scheme `scheme` (lowercase) to `host` and the
    /// explicit `port` it names, if any. For a known host, `http` becomes
    /// `https` and port 80, named or not, becomes 443; any other named port is
    /// kept. Other schemes are not changed. A host that is not a name or an
    /// address is [`Upgrade::Unreadable`] for `http` and `ws`.
    pub fn upgrade(&self, scheme: &str, host: &str, port: Option<u16>, now: u64) -> Upgrade {
        if !matches!(scheme, "http" | "ws") {
            return Upgrade::No;
        }
        match lookup_host(host) {
            Err(Refused::IpHost) => return Upgrade::No,
            Err(_) => return Upgrade::Unreadable,
            Ok(_) => {}
        }
        if !self.is_known(host, now) {
            return Upgrade::No;
        }
        Upgrade::Secure {
            port: port.filter(|&p| p != 80),
        }
    }

    /// RFC 6797 8.4 and 12.1: a secure-transport failure for a known host (an
    /// untrusted or expired certificate, a name mismatch) ends the connection,
    /// and the person is not offered a way past it.
    pub fn may_click_through(&self, host: &str, now: u64) -> bool {
        !self.is_known(host, now)
    }
}

/// `upgrade` for a URL string, so a caller does not split it. A URL this crate
/// cannot read is [`Upgrade::Unreadable`], never "no upgrade": a string a
/// browser might read as `http://bank.test/` (`http:\\bank.test\\`, a tab in
/// the scheme) must not go out as it is because this parser said nothing.
pub fn upgrade_url(store: &Store, url: &str, now: u64) -> Upgrade {
    match origin::parse_url(url) {
        Some(u) if !u.host.is_empty() => {
            let explicit = url
                .split_once("://")
                .map(|(_, r)| r.split(['/', '?', '#']).next().unwrap_or(""))
                .and_then(|a| a.rsplit('@').next())
                .and_then(|hp| hp.rsplit_once(':'))
                .and_then(|(_, p)| p.parse::<u16>().ok());
            store.upgrade(&u.scheme, &u.host, explicit, now)
        }
        Some(_) => Upgrade::No,
        None => Upgrade::Unreadable,
    }
}

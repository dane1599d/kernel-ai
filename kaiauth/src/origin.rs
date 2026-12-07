//! An origin (scheme, host, port): where credentials may go.
//!
//! kainet's `Url` is https-only with DNS names only, so it cannot say
//! `http://localhost` or `http://[::1]`, which Basic must be allowed on; and
//! it would bring a whole TLS stack. This is the small part needed here.

use alloc::string::String;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Origin {
    https: bool,
    host: String,
    port: u16,
}

/// Why a URL is not an origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginError {
    Scheme,
    Host,
    Port,
    /// A user or password in the URL.
    UserInfo,
}

impl Origin {
    /// The origin of `url` (`http://` or `https://`; the path, query and
    /// fragment are not looked at; user information is refused).
    pub fn parse(url: &str) -> Result<Origin, OriginError> {
        let (https, rest) = if let Some(r) = strip_ci(url, "https://") {
            (true, r)
        } else if let Some(r) = strip_ci(url, "http://") {
            (false, r)
        } else {
            return Err(OriginError::Scheme);
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let auth = &rest[..end];
        if auth.contains('@') {
            return Err(OriginError::UserInfo);
        }
        let bracketed = auth.starts_with('[');
        let (host, port) = if bracketed {
            let close = auth.find(']').ok_or(OriginError::Host)?;
            let after = &auth[close + 1..];
            if after.is_empty() {
                (&auth[..=close], None)
            } else {
                (
                    &auth[..=close],
                    Some(after.strip_prefix(':').ok_or(OriginError::Host)?),
                )
            }
        } else {
            match auth.rsplit_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (auth, None),
            }
        };
        if host.is_empty() || host.len() > 253 {
            return Err(OriginError::Host);
        }
        let ok = if bracketed {
            host.len() > 2
                && host[1..host.len() - 1]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        } else {
            host.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        };
        if !ok {
            return Err(OriginError::Host);
        }
        let port = match port {
            None => {
                if https {
                    443
                } else {
                    80
                }
            }
            Some(p) => {
                if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(OriginError::Port);
                }
                match p.parse::<u16>() {
                    Ok(0) | Err(_) => return Err(OriginError::Port),
                    Ok(n) => n,
                }
            }
        };
        Ok(Origin {
            https,
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    pub fn is_https(&self) -> bool {
        self.https
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `localhost`, `127.0.0.0/8` and `[::1]`.
    pub fn is_loopback(&self) -> bool {
        let h = self.host.as_str();
        if h == "localhost" || h == "[::1]" || h.ends_with(".localhost") {
            return true;
        }
        let mut parts = h.split('.');
        let first = parts.next();
        let rest: alloc::vec::Vec<&str> = parts.collect();
        first == Some("127")
            && rest.len() == 3
            && rest.iter().all(|p| {
                !p.is_empty()
                    && p.len() <= 3
                    && p.bytes().all(|b| b.is_ascii_digit())
                    && p.parse::<u16>().is_ok_and(|n| n < 256)
            })
    }

    /// May a request carrying credentials sent to `self` follow a redirect
    /// to `to`? Only to the very same origin: another host, port or scheme
    /// (a downgrade to http, or an upgrade) starts without them.
    pub fn keeps_credentials_to(&self, to: &Origin) -> bool {
        self == to
    }
}

fn strip_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

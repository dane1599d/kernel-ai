//! The URL serializer (URL Standard 4.5) and the URL API's getters (6.1).

use alloc::format;
use alloc::string::{String, ToString};
use core::fmt::{self, Write};

use crate::{Path, Url};

impl fmt::Display for Url {
    /// The URL serializer, fragment included.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.serialize(f, true)
    }
}

impl Url {
    /// The URL serializer, with the fragment or without it (the spec's
    /// "exclude fragment").
    fn serialize(&self, f: &mut impl Write, fragment: bool) -> fmt::Result {
        f.write_str(&self.scheme)?;
        f.write_char(':')?;
        if let Some(host) = &self.host {
            f.write_str("//")?;
            if self.includes_credentials() {
                f.write_str(&self.username)?;
                if !self.password.is_empty() {
                    f.write_char(':')?;
                    f.write_str(&self.password)?;
                }
                f.write_char('@')?;
            }
            write!(f, "{host}")?;
            if let Some(port) = self.port {
                write!(f, ":{port}")?;
            }
        } else if matches!(&self.path, Path::List(s) if s.starts_with("//")) {
            // A path whose first segment is empty would read back as a host.
            f.write_str("/.")?;
        }
        f.write_str(self.path_str())?;
        if let Some(q) = &self.query {
            f.write_char('?')?;
            f.write_str(q)?;
        }
        if let Some(h) = self.fragment.as_ref().filter(|_| fragment) {
            f.write_char('#')?;
            f.write_str(h)?;
        }
        Ok(())
    }

    fn path_str(&self) -> &str {
        match &self.path {
            Path::Opaque(s) | Path::List(s) => s,
        }
    }

    /// The URL serializer: the whole URL.
    pub fn href(&self) -> String {
        self.to_string()
    }

    /// The URL serializer with "exclude fragment" set: the URL without `#`
    /// and its fragment, as Fetch sends it and a `Referer` is made from.
    pub fn href_without_fragment(&self) -> String {
        let mut out = String::new();
        let _ = self.serialize(&mut out, false);
        out
    }

    /// The scheme and `:`.
    pub fn protocol(&self) -> String {
        format!("{}:", self.scheme)
    }

    /// The username, percent-encoded.
    pub fn username(&self) -> &str {
        &self.username
    }

    /// The password, percent-encoded.
    pub fn password(&self) -> &str {
        &self.password
    }

    /// The host and, when there is one, `:` and the port; `""` with no host.
    pub fn host(&self) -> String {
        match (&self.host, self.port) {
            (None, _) => String::new(),
            (Some(h), None) => h.to_string(),
            (Some(h), Some(p)) => format!("{h}:{p}"),
        }
    }

    /// The host alone; `""` with no host.
    pub fn hostname(&self) -> String {
        self.host
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    /// The port as text; `""` when absent or the scheme's default.
    pub fn port(&self) -> String {
        self.port.map(|p| p.to_string()).unwrap_or_default()
    }

    /// The URL path serializer: an opaque path, or `/` and each segment.
    pub fn pathname(&self) -> &str {
        self.path_str()
    }

    /// `?` and the query; `""` if it is absent or empty.
    pub fn search(&self) -> String {
        match self.query.as_deref() {
            None | Some("") => String::new(),
            Some(q) => format!("?{q}"),
        }
    }

    /// `#` and the fragment; `""` if it is absent or empty.
    pub fn hash(&self) -> String {
        match self.fragment.as_deref() {
            None | Some("") => String::new(),
            Some(h) => format!("#{h}"),
        }
    }
}

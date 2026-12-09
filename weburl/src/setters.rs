//! The URL API's setters (URL Standard 6.1). Each runs the basic URL parser
//! on this URL from the state the spec gives. As in the spec, a setter whose
//! steps end in a plain return leaves what it was given ignored, or partly
//! applied (`host = "example.com:"` sets the host and keeps the port), and
//! one that ends in failure may also have changed part of the URL first; the
//! URL is a valid URL either way. Each value is held to the default
//! [`Limits::max_len`].
//!
//! A URL a setter made serializes to an href that parses, but not always back
//! to the same URL: `protocol = "file"` on `http://localhost/` gives
//! `file://localhost/`, which parses with an empty host (`file:///`), since
//! the file host state empties `localhost` and the scheme setter does not run
//! it. Browsers do the same. Parsing that href again gives the same URL.

use alloc::format;
use alloc::string::String;

use crate::parse::{self, State};
use crate::percent::{self, Set};
use crate::{Error, Limits, Url};

fn check(value: &str) -> Result<(), Error> {
    if value.len() > Limits::default().max_len {
        return Err(Error::TooLong);
    }
    Ok(())
}

impl Url {
    /// The `href` setter: the whole URL, parsed afresh; on failure this URL
    /// is left as it was.
    pub fn set_href(&mut self, value: &str) -> Result<(), Error> {
        *self = Url::parse(value)?;
        Ok(())
    }

    /// The `protocol` setter. A special scheme does not become a non-special
    /// one or the reverse, nor `file` when there are credentials or a port.
    pub fn set_protocol(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        parse::run(&format!("{value}:"), None, self, Some(State::SchemeStart))
    }

    /// The `username` setter: ignored when the URL cannot have one.
    pub fn set_username(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if !self.cannot_have_credentials_or_port() {
            self.username = String::new();
            percent::encode_str(value, Set::Userinfo, &mut self.username);
        }
        Ok(())
    }

    /// The `password` setter: ignored when the URL cannot have one.
    pub fn set_password(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if !self.cannot_have_credentials_or_port() {
            self.password = String::new();
            percent::encode_str(value, Set::Userinfo, &mut self.password);
        }
        Ok(())
    }

    /// The `host` setter: a host and optionally `:port`; ignored for an
    /// opaque path.
    pub fn set_host(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if self.has_opaque_path() {
            return Ok(());
        }
        parse::run(value, None, self, Some(State::Host))
    }

    /// The `hostname` setter: a host alone (a `:` is refused); ignored for an
    /// opaque path.
    pub fn set_hostname(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if self.has_opaque_path() {
            return Ok(());
        }
        parse::run(value, None, self, Some(State::Hostname))
    }

    /// The `port` setter: `""` removes the port; leading digits are taken
    /// (`"8080stuff"` is 8080); ignored when the URL cannot have a port.
    pub fn set_port(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if self.cannot_have_credentials_or_port() {
            return Ok(());
        }
        if value.is_empty() {
            self.port = None;
            return Ok(());
        }
        parse::run(value, None, self, Some(State::Port))
    }

    /// The `pathname` setter: ignored for an opaque path.
    pub fn set_pathname(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if self.has_opaque_path() {
            return Ok(());
        }
        self.empty_path();
        parse::run(value, None, self, Some(State::PathStart))
    }

    /// The `search` setter: `""` removes the query; one leading `?` is
    /// dropped.
    pub fn set_search(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if value.is_empty() {
            self.query = None;
            return Ok(());
        }
        self.query = Some(String::new());
        parse::run(
            value.strip_prefix('?').unwrap_or(value),
            None,
            self,
            Some(State::Query),
        )
    }

    /// The `hash` setter: `""` removes the fragment; one leading `#` is
    /// dropped.
    pub fn set_hash(&mut self, value: &str) -> Result<(), Error> {
        check(value)?;
        if value.is_empty() {
            self.fragment = None;
            return Ok(());
        }
        self.fragment = Some(String::new());
        parse::run(
            value.strip_prefix('#').unwrap_or(value),
            None,
            self,
            Some(State::Fragment),
        )
    }
}

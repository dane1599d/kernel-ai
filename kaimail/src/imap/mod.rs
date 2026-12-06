//! An IMAP4rev2 client (RFC 9051) as a state machine over byte streams. The
//! caller writes what [`Imap::take_output`] returns to its socket and passes
//! what it reads to [`Imap::feed`]; each response comes out of
//! [`Imap::poll`]. One command is outstanding at a time (and `DONE` ends an
//! `IDLE`). The server's bytes are bounded by [`Config`]: a line, a literal
//! and a whole response over its ceiling is an error at once, and after any
//! error the connection is dead and every call fails: the caller drops it.
//!
//! A credential is sent only when `Config::secure` says the channel is
//! protected, and never when the server lists `LOGINDISABLED`. Nothing is
//! logged, and `Debug` for [`Imap`] shows state and sizes, never the buffers.

mod cmd;
mod parse;
mod types;

pub use types::*;

use crate::Error;
use crate::secret::{Credentials, Secret, wipe};
use crate::text::base64_encode;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// The ceilings and the channel's nature.
#[derive(Clone, Debug)]
pub struct Config {
    /// The caller's word that the channel is encrypted (TLS), so a credential
    /// may cross it.
    pub secure: bool,
    /// One response line (literals not counted).
    pub max_line: usize,
    /// One literal.
    pub max_literal: usize,
    /// One response: its lines and literals together.
    pub max_response: usize,
    /// Nesting of parenthesized lists.
    pub max_depth: usize,
    /// Values in one response.
    pub max_items: usize,
}

impl Config {
    pub fn new(secure: bool) -> Config {
        Config {
            secure,
            max_line: 16 * 1024,
            max_literal: 4 * 1024 * 1024,
            max_response: 16 * 1024 * 1024,
            max_depth: 16,
            max_items: 100_000,
        }
    }
}

/// Where the connection is (RFC 9051 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Waiting for the server's greeting.
    Greeting,
    NotAuthenticated,
    Authenticated,
    /// A mailbox is selected.
    Selected,
    /// After `BYE` or `LOGOUT`: nothing more is sent.
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Login,
    Auth,
    Select,
    Idle,
    Other,
    Logout,
}

struct Pending {
    tag: String,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IdleState {
    No,
    /// `IDLE` sent, no `+` yet.
    Sent,
    Idling,
    /// `DONE` sent.
    Done,
}

/// The client.
pub struct Imap {
    cfg: Config,
    state: State,
    input: Vec<u8>,
    out: Vec<u8>,
    events: VecDeque<Response>,
    pending: Option<Pending>,
    tag: u32,
    caps: Vec<String>,
    idle: IdleState,
    /// The answer to the server's `+` of an AUTHENTICATE, when no initial
    /// response was sent with the command.
    auth_line: Option<Secret>,
    dead: bool,
    /// The server said BYE: it is closing, so an end of stream is expected.
    bye: bool,
}

impl fmt::Debug for Imap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Imap")
            .field("state", &self.state)
            .field("pending", &self.pending.as_ref().map(|p| p.kind.clone()))
            .field("input_bytes", &self.input.len())
            .field("output_bytes", &self.out.len())
            .field("events", &self.events.len())
            .field("dead", &self.dead)
            .finish()
    }
}

impl Drop for Imap {
    fn drop(&mut self) {
        wipe(&mut self.out);
    }
}

impl Imap {
    pub fn new(cfg: Config) -> Imap {
        Imap {
            cfg,
            state: State::Greeting,
            input: Vec::new(),
            out: Vec::new(),
            events: VecDeque::new(),
            pending: None,
            tag: 0,
            caps: Vec::new(),
            idle: IdleState::No,
            auth_line: None,
            dead: false,
            bye: false,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// The capabilities the server has announced, upper-cased.
    pub fn capabilities(&self) -> &[String] {
        &self.caps
    }

    pub fn has_capability(&self, name: &str) -> bool {
        self.caps.iter().any(|c| c.eq_ignore_ascii_case(name))
    }

    /// Bytes to write to the server. The caller owns them, and with them any
    /// credential a command carried: it should not keep them.
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    /// The next response the server has sent, in order.
    pub fn poll(&mut self) -> Option<Response> {
        self.events.pop_front()
    }

    /// Bytes read from the server, in any pieces. Whole responses become
    /// events; the state follows them. An error is final.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.dead {
            return Err(Error::State("the connection is closed"));
        }
        self.input.extend_from_slice(data);
        let r = self.drain();
        if r.is_err() {
            self.kill();
        }
        r
    }

    /// The stream ended. It may, after a `BYE` or `LOGOUT`; with half a response
    /// or a command unanswered it is [`Error::Truncated`].
    pub fn finish(&mut self) -> Result<(), Error> {
        let clean = self.input.is_empty()
            && (self.state == State::Closed || self.bye || self.pending.is_none());
        self.kill();
        if clean { Ok(()) } else { Err(Error::Truncated) }
    }

    fn kill(&mut self) {
        self.dead = true;
        self.input.clear();
        wipe(&mut self.out);
        self.auth_line = None;
    }

    fn drain(&mut self) -> Result<(), Error> {
        while let Some(n) = parse::frame(&self.input, &self.cfg)? {
            let resp = parse::response(&self.input[..n], &self.cfg)?;
            self.input.drain(..n);
            self.apply(resp)?;
        }
        Ok(())
    }

    fn apply(&mut self, resp: Response) -> Result<(), Error> {
        match &resp {
            Response::Untagged(Untagged::Status { status, code, .. }) => {
                if let Some(c) = code.as_ref().filter(|c| c.name == "CAPABILITY") {
                    self.caps = c.arg.split_whitespace().map(String::from).collect();
                }
                match (self.state, status) {
                    (State::Greeting, Status::Ok) => self.state = State::NotAuthenticated,
                    (State::Greeting, Status::PreAuth) => self.state = State::Authenticated,
                    (State::Greeting, _) => {
                        self.bye = true;
                        self.state = State::Closed;
                    }
                    (_, Status::Bye) => {
                        self.bye = true;
                        self.state = State::Closed;
                    }
                    _ => {}
                }
            }
            Response::Untagged(_) if self.state == State::Greeting => {
                return Err(Error::Protocol("no greeting"));
            }
            Response::Untagged(Untagged::Capability(c)) => self.caps = c.clone(),
            Response::Untagged(_) => {}
            Response::Continuation(_) => self.continuation()?,
            Response::Tagged {
                tag, status, code, ..
            } => {
                if self.state == State::Greeting {
                    return Err(Error::Protocol("no greeting"));
                }
                let p = self
                    .pending
                    .take()
                    .filter(|p| &p.tag == tag)
                    .ok_or(Error::Protocol("a tag no command is waiting on"))?;
                self.idle = IdleState::No;
                self.auth_line = None;
                let ok = *status == Status::Ok;
                match p.kind {
                    Kind::Login | Kind::Auth if ok => {
                        // A new capability list is the server's to give.
                        match code {
                            Some(c) if c.name == "CAPABILITY" => {
                                self.caps = c.arg.split_whitespace().map(String::from).collect();
                            }
                            _ => self.caps.clear(),
                        }
                        self.state = State::Authenticated;
                    }
                    Kind::Select => {
                        self.state = if ok {
                            State::Selected
                        } else {
                            State::Authenticated
                        };
                    }
                    Kind::Logout if self.state != State::Closed => {
                        self.state = State::Closed;
                    }
                    _ => {}
                }
            }
        }
        self.events.push_back(resp);
        Ok(())
    }

    /// The server's `+`.
    fn continuation(&mut self) -> Result<(), Error> {
        let Some(p) = &self.pending else {
            return Err(Error::Protocol("a continuation with no command"));
        };
        match p.kind {
            Kind::Auth => match self.auth_line.take() {
                Some(line) => {
                    self.out.extend_from_slice(line.expose());
                    self.out.extend_from_slice(b"\r\n");
                }
                None => {
                    // Asked again: the credential was refused. Cancel.
                    self.out.extend_from_slice(b"*\r\n");
                }
            },
            Kind::Idle if self.idle == IdleState::Sent => self.idle = IdleState::Idling,
            _ => return Err(Error::Protocol("an unexpected continuation")),
        }
        Ok(())
    }

    fn next_tag(&mut self) -> String {
        self.tag += 1;
        alloc::format!("k{:04}", self.tag)
    }

    /// Begin a command: `allowed` states, nothing pending, then its tag.
    fn begin(&mut self, allowed: &[State], kind: Kind) -> Result<String, Error> {
        if self.dead || self.state == State::Closed {
            return Err(Error::State("the connection is closed"));
        }
        if self.pending.is_some() {
            return Err(Error::State("a command is already pending"));
        }
        if !allowed.contains(&self.state) {
            return Err(Error::State("not allowed in this state"));
        }
        let tag = self.next_tag();
        self.pending = Some(Pending {
            tag: tag.clone(),
            kind,
        });
        Ok(tag)
    }

    /// Send `tag SP rest CRLF`; `rest` was built by `cmd`, which refuses CR, LF
    /// and NUL.
    fn send(&mut self, tag: &str, rest: &[u8]) {
        self.out.extend_from_slice(tag.as_bytes());
        self.out.push(b' ');
        self.out.extend_from_slice(rest);
        self.out.extend_from_slice(b"\r\n");
    }

    /// Build a command's arguments first, so a refused one leaves no command
    /// pending.
    fn command(
        &mut self,
        allowed: &[State],
        kind: Kind,
        build: impl FnOnce() -> Result<Vec<u8>, Error>,
    ) -> Result<String, Error> {
        let mut rest = build()?;
        let r = self.begin(allowed, kind);
        let out = r.inspect(|tag| self.send(tag, &rest));
        wipe(&mut rest);
        out
    }

    fn check_secure(&self) -> Result<(), Error> {
        if self.cfg.secure {
            Ok(())
        } else {
            Err(Error::InsecureChannel)
        }
    }

    /// `LOGIN user pass`. Refused unless the channel is protected, and when
    /// the server lists `LOGINDISABLED`.
    pub fn login(&mut self, cred: &Credentials) -> Result<String, Error> {
        self.check_secure()?;
        if self.has_capability("LOGINDISABLED") {
            return Err(Error::InsecureChannel);
        }
        self.command(&[State::NotAuthenticated], Kind::Login, || {
            let mut v = b"LOGIN ".to_vec();
            v.extend(cmd::quote(cred.user.expose())?);
            v.push(b' ');
            v.extend(cmd::quote(cred.pass.expose())?);
            Ok(v)
        })
    }

    /// `AUTHENTICATE PLAIN` (RFC 4616). With `SASL-IR` the credential rides on
    /// the command; without it, it answers the server's `+`.
    pub fn authenticate_plain(&mut self, cred: &Credentials) -> Result<String, Error> {
        self.check_secure()?;
        let (user, pass) = (cred.user.expose(), cred.pass.expose());
        if user.contains(&0) || pass.contains(&0) {
            return Err(Error::Injection("NUL in a credential"));
        }
        let mut raw = Vec::with_capacity(user.len() + pass.len() + 2);
        raw.push(0);
        raw.extend_from_slice(user);
        raw.push(0);
        raw.extend_from_slice(pass);
        let encoded = Secret::new(base64_encode(&raw).into_bytes());
        wipe(&mut raw);
        let inline = self.has_capability("SASL-IR");
        let tag = self.command(&[State::NotAuthenticated], Kind::Auth, || {
            let mut v = b"AUTHENTICATE PLAIN".to_vec();
            if inline {
                v.push(b' ');
                v.extend_from_slice(encoded.expose());
            }
            Ok(v)
        })?;
        if !inline {
            self.auth_line = Some(encoded);
        }
        Ok(tag)
    }

    pub fn capability(&mut self) -> Result<String, Error> {
        self.command(
            &[
                State::NotAuthenticated,
                State::Authenticated,
                State::Selected,
            ],
            Kind::Other,
            || Ok(b"CAPABILITY".to_vec()),
        )
    }

    pub fn noop(&mut self) -> Result<String, Error> {
        self.command(
            &[
                State::NotAuthenticated,
                State::Authenticated,
                State::Selected,
            ],
            Kind::Other,
            || Ok(b"NOOP".to_vec()),
        )
    }

    /// `LIST reference pattern`.
    pub fn list(&mut self, reference: &str, pattern: &str) -> Result<String, Error> {
        self.command(
            &[State::Authenticated, State::Selected],
            Kind::Other,
            || {
                let mut v = b"LIST ".to_vec();
                v.extend(cmd::quote(reference.as_bytes())?);
                v.push(b' ');
                v.extend(cmd::quote(pattern.as_bytes())?);
                Ok(v)
            },
        )
    }

    /// `SELECT mailbox`, or `EXAMINE` (read only) when `read_only`.
    pub fn select(&mut self, mailbox: &str, read_only: bool) -> Result<String, Error> {
        self.command(
            &[State::Authenticated, State::Selected],
            Kind::Select,
            || {
                let mut v = if read_only {
                    b"EXAMINE ".to_vec()
                } else {
                    b"SELECT ".to_vec()
                };
                v.extend(cmd::quote(mailbox.as_bytes())?);
                Ok(v)
            },
        )
    }

    /// `FETCH set attrs`, or `UID FETCH` when `uid`. `set` is numbers, `*`,
    /// `:` and `,` only.
    pub fn fetch(&mut self, set: &str, attrs: &[FetchAttr], uid: bool) -> Result<String, Error> {
        self.command(&[State::Selected], Kind::Other, || {
            let mut v = if uid {
                b"UID FETCH ".to_vec()
            } else {
                b"FETCH ".to_vec()
            };
            v.extend(cmd::sequence_set(set)?);
            v.push(b' ');
            v.extend(cmd::fetch_attrs(attrs)?);
            Ok(v)
        })
    }

    /// `IDLE` (RFC 2177, in RFC 9051): the server pushes changes until
    /// [`Imap::done`]. The caller ends and restarts it well inside the
    /// server's 30-minute limit.
    pub fn idle(&mut self) -> Result<String, Error> {
        let tag = self.command(&[State::Authenticated, State::Selected], Kind::Idle, || {
            Ok(b"IDLE".to_vec())
        })?;
        self.idle = IdleState::Sent;
        Ok(tag)
    }

    /// `DONE`, after the server's `+ idling`.
    pub fn done(&mut self) -> Result<(), Error> {
        if self.dead || self.idle != IdleState::Idling {
            return Err(Error::State("not idling"));
        }
        self.idle = IdleState::Done;
        self.out.extend_from_slice(b"DONE\r\n");
        Ok(())
    }

    pub fn logout(&mut self) -> Result<String, Error> {
        self.command(
            &[
                State::NotAuthenticated,
                State::Authenticated,
                State::Selected,
            ],
            Kind::Logout,
            || Ok(b"LOGOUT".to_vec()),
        )
    }
}

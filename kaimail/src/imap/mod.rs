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
#[cfg(test)]
mod tests;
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
    Enable,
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
    framer: parse::Framer,
    out: Vec<u8>,
    events: VecDeque<Response>,
    pending: Option<Pending>,
    tag: u32,
    caps: Vec<String>,
    idle: IdleState,
    /// The answer to the server's `+` of an AUTHENTICATE, when no initial
    /// response was sent with the command.
    auth_line: Option<Secret>,
    /// The capabilities before a LOGIN or AUTHENTICATE: the server may announce
    /// new ones with its answer, and a refused one leaves these.
    saved_caps: Option<Vec<String>>,
    /// What an `ENABLE` the server accepted turned on: IMAP4rev2, UTF8=ACCEPT.
    rev2: bool,
    utf8_accept: bool,
    /// What the answers to the `ENABLE` pending say, taken when it succeeds.
    staged: (bool, bool),
    /// Bytes moved by compaction of the input, over the client's life.
    #[cfg(test)]
    moved: usize,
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
            framer: parse::Framer::default(),
            out: Vec::new(),
            events: VecDeque::new(),
            pending: None,
            tag: 0,
            caps: Vec::new(),
            idle: IdleState::No,
            auth_line: None,
            saved_caps: None,
            rev2: false,
            utf8_accept: false,
            staged: (false, false),
            #[cfg(test)]
            moved: 0,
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
        self.saved_caps = None;
    }

    fn drain(&mut self) -> Result<(), Error> {
        // Responses are taken by advancing `start`; the bytes after them move
        // once, at the end, not once per response.
        let mut start = 0;
        while let Some(n) = self.framer.frame(&self.input[start..], &self.cfg)? {
            let resp = parse::response(&self.input[start..start + n], &self.cfg)?;
            start += n;
            self.apply(resp)?;
        }
        if start > 0 {
            #[cfg(test)]
            {
                self.moved += self.input.len() - start;
            }
            self.input.drain(..start);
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
            Response::Untagged(Untagged::Enabled(e)) => {
                // Only an ENABLE that is pending can be answered with it.
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.kind == Kind::Enable)
                {
                    let has = |n: &str| e.iter().any(|c| c.eq_ignore_ascii_case(n));
                    self.staged.0 |= has("IMAP4rev2");
                    self.staged.1 |= has("UTF8=ACCEPT");
                } else {
                    return Err(Error::Protocol("ENABLED with no ENABLE pending"));
                }
            }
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
                let staged = core::mem::take(&mut self.staged);
                if p.kind == Kind::Enable && ok {
                    self.rev2 |= staged.0;
                    self.utf8_accept |= staged.1;
                }
                // The capabilities set aside when a credential went out: a
                // refusal changes nothing, so they stand again.
                if let Some(saved) = self.saved_caps.take() {
                    if ok {
                        if let Some(c) = code.as_ref().filter(|c| c.name == "CAPABILITY") {
                            self.caps = c.arg.split_whitespace().map(String::from).collect();
                        }
                    } else if self.caps.is_empty() {
                        self.caps = saved;
                    }
                }
                // After a BYE nothing moves the state: the server is closing.
                if self.state != State::Closed {
                    match p.kind {
                        Kind::Login | Kind::Auth if ok => self.state = State::Authenticated,
                        Kind::Select => {
                            self.state = if ok {
                                State::Selected
                            } else {
                                State::Authenticated
                            };
                        }
                        Kind::Logout => self.state = State::Closed,
                        _ => {}
                    }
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
        if self.bye {
            // The server said it is closing: nothing more is written to it.
            self.auth_line = None;
            return Ok(());
        }
        match p.kind {
            Kind::Auth => match self.auth_line.take() {
                Some(line) => {
                    self.out.reserve(line.expose().len() + 2);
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
    /// and NUL. The room is made first, so no older, smaller buffer of it is
    /// left behind to be freed unwiped.
    fn send(&mut self, tag: &str, rest: &[u8]) {
        self.out.reserve(tag.len() + rest.len() + 3);
        self.out.extend_from_slice(tag.as_bytes());
        self.out.push(b' ');
        self.out.extend_from_slice(rest);
        self.out.extend_from_slice(b"\r\n");
    }

    /// Build a command's arguments first, so a refused one leaves no command
    /// pending. The buffer holds what may be a credential, and is wiped.
    fn command(
        &mut self,
        allowed: &[State],
        kind: Kind,
        build: impl FnOnce(&mut Vec<u8>) -> Result<(), Error>,
    ) -> Result<String, Error> {
        let mut rest = Vec::new();
        let r = build(&mut rest)
            .and_then(|()| self.begin(allowed, kind))
            .inspect(|tag| self.send(tag, &rest));
        wipe(&mut rest);
        r
    }

    fn check_secure(&self) -> Result<(), Error> {
        if self.cfg.secure {
            Ok(())
        } else {
            Err(Error::InsecureChannel)
        }
    }

    /// May a client send a quoted string holding UTF-8? RFC 9051 4.3 allows
    /// it once IMAP4rev2 is in effect: the server lists IMAP4rev2 and not
    /// IMAP4rev1, or it has answered `ENABLE IMAP4rev2` (or `UTF8=ACCEPT`)
    /// with `* ENABLED`. A server that lists both is in rev1 until then, and
    /// rev1 has modified UTF-7 where this has UTF-8, which this client does not
    /// read or write: it refuses.
    fn utf8(&self) -> bool {
        self.rev2
            || self.utf8_accept
            || (self.has_capability("IMAP4REV2") && !self.has_capability("IMAP4REV1"))
    }

    /// The capabilities are the server's to restate when a credential is
    /// accepted; until then they are set aside, and come back if it is refused.
    fn set_caps_aside(&mut self) {
        self.saved_caps = Some(core::mem::take(&mut self.caps));
    }

    /// `LOGIN user pass`. Refused unless the channel is protected, and when
    /// the server lists `LOGINDISABLED`. A non-ASCII user or password needs a
    /// server that lists `IMAP4rev2`, and is UTF-8.
    pub fn login(&mut self, cred: &Credentials) -> Result<String, Error> {
        self.check_secure()?;
        if self.has_capability("LOGINDISABLED") {
            return Err(Error::InsecureChannel);
        }
        let utf8 = self.utf8();
        let tag = self.command(&[State::NotAuthenticated], Kind::Login, |v| {
            let (user, pass) = (cred.user.expose(), cred.pass.expose());
            v.reserve(cmd::quoted_len(user)? + cmd::quoted_len(pass)? + 7);
            v.extend_from_slice(b"LOGIN ");
            cmd::quote(user, utf8, v)?;
            v.push(b' ');
            cmd::quote(pass, utf8, v)
        })?;
        self.set_caps_aside();
        Ok(tag)
    }

    /// `AUTHENTICATE PLAIN` (RFC 4616). With `SASL-IR` the credential rides on
    /// the command; without it, it answers the server's `+`. Refused unless
    /// the channel is protected, when the server lists `LOGINDISABLED`, and
    /// unless it lists `AUTH=PLAIN` (call [`Imap::capability`] first if the
    /// greeting did not).
    pub fn authenticate_plain(&mut self, cred: &Credentials) -> Result<String, Error> {
        self.check_secure()?;
        if self.has_capability("LOGINDISABLED") {
            return Err(Error::InsecureChannel);
        }
        if !self.has_capability("AUTH=PLAIN") {
            return Err(Error::Unsupported("the server does not offer AUTH=PLAIN"));
        }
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
        let tag = self.command(&[State::NotAuthenticated], Kind::Auth, |v| {
            v.reserve(19 + encoded.expose().len());
            v.extend_from_slice(b"AUTHENTICATE PLAIN");
            if inline {
                v.push(b' ');
                v.extend_from_slice(encoded.expose());
            }
            Ok(())
        })?;
        if !inline {
            self.auth_line = Some(encoded);
        }
        self.set_caps_aside();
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
            |v| {
                v.extend_from_slice(b"CAPABILITY");
                Ok(())
            },
        )
    }

    /// `ENABLE capability...` (RFC 5161), in the authenticated state. What the
    /// server enables comes back as `* ENABLED`, and is remembered:
    /// `enable(&["IMAP4rev2"])` puts a dual-version server in rev2, after
    /// which non-ASCII mailbox names can be sent as UTF-8.
    pub fn enable(&mut self, caps: &[&str]) -> Result<String, Error> {
        let atom = |c: &&str| {
            !c.is_empty()
                && c.len() <= 64
                && c.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"=-.".contains(&b))
        };
        if caps.is_empty() || caps.len() > 8 || !caps.iter().all(atom) {
            return Err(Error::Malformed("capability names"));
        }
        self.command(&[State::Authenticated], Kind::Enable, |v| {
            v.extend_from_slice(b"ENABLE");
            for c in caps {
                v.push(b' ');
                v.extend_from_slice(c.as_bytes());
            }
            Ok(())
        })
    }

    pub fn noop(&mut self) -> Result<String, Error> {
        self.command(
            &[
                State::NotAuthenticated,
                State::Authenticated,
                State::Selected,
            ],
            Kind::Other,
            |v| {
                v.extend_from_slice(b"NOOP");
                Ok(())
            },
        )
    }

    /// `LIST reference pattern`.
    pub fn list(&mut self, reference: &str, pattern: &str) -> Result<String, Error> {
        let utf8 = self.utf8();
        self.command(&[State::Authenticated, State::Selected], Kind::Other, |v| {
            v.extend_from_slice(b"LIST ");
            cmd::quote(reference.as_bytes(), utf8, v)?;
            v.push(b' ');
            cmd::quote(pattern.as_bytes(), utf8, v)
        })
    }

    /// `SELECT mailbox`, or `EXAMINE` (read only) when `read_only`.
    pub fn select(&mut self, mailbox: &str, read_only: bool) -> Result<String, Error> {
        let utf8 = self.utf8();
        self.command(
            &[State::Authenticated, State::Selected],
            Kind::Select,
            |v| {
                v.extend_from_slice(if read_only { b"EXAMINE " } else { b"SELECT " });
                cmd::quote(mailbox.as_bytes(), utf8, v)
            },
        )
    }

    /// `FETCH set attrs`, or `UID FETCH` when `uid`. `set` is numbers from 1 to
    /// 2^32-1 (no leading zero) and `*`, joined by `:` and `,`.
    pub fn fetch(&mut self, set: &str, attrs: &[FetchAttr], uid: bool) -> Result<String, Error> {
        self.command(&[State::Selected], Kind::Other, |v| {
            v.extend_from_slice(if uid { b"UID FETCH " } else { b"FETCH " });
            cmd::sequence_set(set, v)?;
            v.push(b' ');
            cmd::fetch_attrs(attrs, v)
        })
    }

    /// `IDLE` (RFC 2177, in RFC 9051): the server pushes changes until
    /// [`Imap::done`]. The caller ends and restarts it well inside the
    /// server's 30-minute limit.
    pub fn idle(&mut self) -> Result<String, Error> {
        let tag = self.command(&[State::Authenticated, State::Selected], Kind::Idle, |v| {
            v.extend_from_slice(b"IDLE");
            Ok(())
        })?;
        self.idle = IdleState::Sent;
        Ok(tag)
    }

    /// `DONE`, after the server's `+ idling`.
    pub fn done(&mut self) -> Result<(), Error> {
        if self.dead || self.bye || self.idle != IdleState::Idling {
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
            |v| {
                v.extend_from_slice(b"LOGOUT");
                Ok(())
            },
        )
    }
}

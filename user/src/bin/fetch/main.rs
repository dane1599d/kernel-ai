//! The `fetch` service (P5 task 12): the HTTPS requests of apps, through
//! comphost, and of the agent, through the shell, each made on the caller's
//! own `NetDest`, moved in with the call. `fetch` holds no destination of its
//! own: it closes NET's startup handle at once, and each caller's handle when
//! that call ends. The kernel decides where a handle reaches. `fetch` asks it
//! with RESOLVE_ON before it follows a redirect, and a redirect to a host the
//! handle does not reach comes back unfollowed, for the caller to ask about
//! that host and call again with a handle for it (`kainet::fetch::serve_within`).
//!
//! A call is `kainet::wire`'s request line with one `NetDest` (RESOLVE and
//! CONNECT) moved in. The answer is `kainet::wire`'s, and a body, if any,
//! comes in an `Shm` of [`BODY_PAGES`] that `fetch` makes and moves back, so
//! it never writes into memory a caller sized. One call is served at a time,
//! each within [`DEADLINE_NS`]; the callers queue in the kernel.
//!
//! A caller that cannot wait that long (comphost, which runs an app on its one
//! thread) starts a request instead (`kainet::later`): `fetch` answers
//! `started` at once, makes the request, and keeps the answer for the caller's
//! `take`. That costs `fetch` what it keeps (`later::Keep`): at most
//! `later::MAX_KEPT` answers, one a caller, each with its body's `Shm`
//! (64 KiB), for at most `later::KEEP_NS` unless taken; a take of one let go
//! is answered `gone`. While it makes a started request, other calls wait in the
//! kernel as they do for a plain one.
//!
//! A POST (`kainet::wire::Post`, for the shell's held sends) is a plain call
//! only, its text inline: `post <url> len=<n>`, a newline and the body, at most
//! `wire::MAX_POST`. It is made once, never redirected and never tried again
//! (`kainet::fetch::post_within`).
//!
//! **Only the shell posts.** `fetch` runs in two roles, each its own plan line
//! and process: `fetch` (`kabi::plan::FETCH`) serves GET and HEAD, plain or
//! started, and refuses every POST; `send` (`kabi::plan::SEND`, `role=post`)
//! serves a POST and refuses everything else. Only a shell line names `send`
//! in `uses=`, so the kernel gives no other process a route to it: comphost,
//! the apps' host, reaches `fetch` alone.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP, MAX_TRANSFER, RecvInfo, Rights};
use kainet::fetch::{self, Error, MAX_BODY};
use kainet::http::TlsConnect;
use kainet::later::{self, Message};
use kainet::wire::{self, Ask, Head, Post};
use rustls::ClientConfig;
use user::tls::{self, NetDial};
use user::{println, sys};

user::entry!(main);

/// The body's `Shm`: [`MAX_BODY`] bytes.
const BODY_PAGES: u64 = (MAX_BODY / PAGE) as u64;
const PAGE: usize = 4096;
/// How long one call may take, redirects within its handle included.
const DEADLINE_NS: u64 = 30_000_000_000;
/// How long a receive waits before it looks again.
const IDLE_MS: u64 = 60_000;
/// Which calls this `fetch` serves: its plan line's `role=`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// GET and HEAD, plain or started; never a POST.
    Fetch,
    /// A POST, and nothing else (`kabi::plan::SEND`).
    Send,
}

impl Role {
    fn of(args: &str) -> Self {
        match user::arg(args, "role") == Some(kabi::plan::SEND_ROLE) {
            true => Role::Send,
            false => Role::Fetch,
        }
    }

    /// Why this role refuses a call of the other kind.
    fn refusal(self) -> String {
        let why = match self {
            Role::Fetch => "this fetch takes no post: the shell's send service makes them",
            Role::Send => "the send service takes only a post",
        };
        wire::answer(&Err(Error::Refused(fetch::why(why))))
    }
}

/// The longest message `fetch` reads: a start, or a POST with its body.
const MAX_READ: usize = match wire::MAX_POST > later::MAX_MESSAGE {
    true => wire::MAX_POST,
    false => later::MAX_MESSAGE,
};
// A POST's body travels inline, so the longest one must fit one message.
const _: () = assert!(wire::MAX_POST <= kabi::MAX_MESSAGE);

/// Closes every `NetDest` this process started with. Since #779 NET brings
/// none; kept so a plan line that adds one never leaves `fetch` a destination
/// of its own.
fn close_own_destinations() {
    let mut list = [HandleInfo::default(); MAX_STARTUP];
    let count = sys::startup(&mut list).map_or(0, |n| n.min(list.len()));
    for info in &list[..count] {
        if info.kind() == Some(Kind::NetDest) {
            let _ = sys::handle_close(Handle(info.handle));
        }
    }
}

/// The one `NetDest` a call moved in, with RESOLVE and CONNECT.
fn destination(moved: &[Handle]) -> Option<Handle> {
    let [dest] = moved else {
        return None;
    };
    let info = sys::handle_info(*dest).ok()?;
    let needed = Rights::RESOLVE.bits() | Rights::CONNECT.bits();
    (info.kind() == Some(Kind::NetDest) && info.rights & needed == needed).then_some(*dest)
}

/// Lets go of the handles a call moved in.
fn close_all(moved: &[Handle]) {
    for handle in moved {
        let _ = sys::handle_close(*handle);
    }
}

/// The head of what was served, and its body.
type Parts = (Result<Head, Error>, Vec<u8>);

fn parts(served: Result<fetch::Served, Error>) -> Parts {
    match served {
        Ok(served) => (Ok(Head::of(&served)), served.response.body),
        Err(error) => (Err(error), Vec::new()),
    }
}

/// What `request` comes to on the caller's `moved` handle: the head, and the
/// body if there is one.
fn serve(config: &Arc<ClientConfig>, request: &[u8], moved: &[Handle]) -> Parts {
    let ask = match core::str::from_utf8(request).map_err(|_| "the request is not UTF-8") {
        Ok(text) => Ask::parse(text),
        Err(why) => Err(why),
    };
    let ask = match ask {
        Ok(ask) => ask,
        Err(why) => return (Err(Error::BadUrl(fetch::why(why))), Vec::new()),
    };
    parts(on_handle(
        config,
        moved,
        |allow, connect, clock, deadline| {
            fetch::serve_within(&ask.request, ask.hops, allow, connect, clock, deadline)
        },
    ))
}

/// What a POST in `request` comes to on the caller's `moved` handle, made
/// once, under the same checks as a GET: the URL's host must be one the handle
/// reaches (RESOLVE_ON), on port 443, and TLS checks its certificate.
fn serve_post(config: &Arc<ClientConfig>, request: &[u8], moved: &[Handle]) -> Parts {
    let post = match Post::parse(request) {
        Ok(post) => post,
        Err(why) => return (Err(Error::BadUrl(fetch::why(why))), Vec::new()),
    };
    parts(on_handle(
        config,
        moved,
        |allow, connect, clock, deadline| {
            fetch::post_within(
                &post.url,
                post.body.as_bytes(),
                allow,
                connect,
                clock,
                deadline,
            )
        },
    ))
}

/// Runs `call` on the caller's one moved `NetDest`: with whether the handle
/// reaches a host, a TLS connection on it, the clock and the call's deadline.
fn on_handle(
    config: &Arc<ClientConfig>,
    moved: &[Handle],
    call: impl FnOnce(
        &dyn Fn(&str, u16) -> bool,
        &mut TlsConnect<NetDial>,
        &dyn Fn() -> u64,
        u64,
    ) -> Result<fetch::Served, Error>,
) -> Result<fetch::Served, Error> {
    let Some(dest) = destination(moved) else {
        return Err(Error::Refused(
            "no destination was moved in with the call".to_string(),
        ));
    };
    // Whether the handle reaches a host: the kernel's word, through RESOLVE_ON.
    // A name that does not resolve is the dial's to report, not a refusal.
    let allow = |host: &str, port: u16| {
        let mut addrs = [[0u8; 4]; kabi::net::MAX_ADDRESSES];
        port == fetch::PORT
            && !matches!(
                sys::resolve_on(dest, host, &mut addrs),
                Err(kabi::Error::Permission)
            )
    };
    let clock = || sys::time_ns();
    let deadline = clock().saturating_add(DEADLINE_NS);
    // Every wait on the network ends by the call's deadline too, so a peer
    // that trickles bytes cannot hold `fetch`, and the callers behind it,
    // past it (K's review).
    let mut connect = TlsConnect {
        config: Arc::clone(config),
        dial: NetDial {
            dest,
            bulk: false,
            deadline_ns: deadline,
        },
    };
    call(&allow, &mut connect, &clock, deadline)
}

/// A new `Shm` holding `body`.
fn body_shm(body: &[u8]) -> Result<Handle, kabi::Error> {
    let shm = sys::shm_create(BODY_PAGES)?;
    let address = match sys::shm_map(shm, true) {
        Ok(address) => address,
        Err(error) => {
            let _ = sys::handle_close(shm);
            return Err(error);
        }
    };
    let len = body.len().min(MAX_BODY);
    // SAFETY: `fetch` made the `Shm` just now, [`BODY_PAGES`] pages, and the
    // kernel mapped all of them read-write at `address`; nothing else holds
    // it yet, and `len` is at most their size. The slice is not used after
    // the unmap.
    let mapped = unsafe { core::slice::from_raw_parts_mut(address as *mut u8, MAX_BODY) };
    mapped[..len].copy_from_slice(&body[..len]);
    let _ = sys::shm_unmap(address);
    Ok(shm)
}

/// What a request comes to, as `fetch` replies it: the answer's text and the
/// body's `Shm`, if there is a body. The caller's handles are closed: they are
/// used up with the request.
fn made(config: &Arc<ClientConfig>, request: &[u8], moved: &[Handle]) -> (String, Option<Handle>) {
    let parts = match request.len() > wire::MAX_ASK {
        true => (
            Err(Error::BadUrl(fetch::why("the request is too long"))),
            Vec::new(),
        ),
        false => serve(config, request, moved),
    };
    answered(parts, moved)
}

/// What a POST comes to, as `fetch` replies it, as [`made`]: only in the send
/// role, which only the shell has a route to.
fn posted(
    config: &Arc<ClientConfig>,
    request: &[u8],
    moved: &[Handle],
) -> (String, Option<Handle>) {
    answered(serve_post(config, request, moved), moved)
}

/// The answer's text and the body's `Shm` for what a call came to; the
/// caller's handles are closed.
fn answered(parts: Parts, moved: &[Handle]) -> (String, Option<Handle>) {
    let (mut result, body) = parts;
    close_all(moved);
    let shm = match (&result, body.is_empty()) {
        (Ok(_), false) => match body_shm(&body) {
            Ok(shm) => Some(shm),
            Err(error) => {
                println!("fetch: no Shm for a body: {error:?}");
                result = Err(Error::Http(fetch::why("fetch had no room for the body")));
                None
            }
        },
        _ => None,
    };
    (wire::answer(&result), shm)
}

/// Replies `answer`, moving `shm` with it; an `Shm` that did not move is let go.
fn reply(answer: &str, shm: Option<Handle>) {
    if let Err((_, Some(shm))) = try_reply(answer, shm) {
        let _ = sys::handle_close(shm);
    }
}

/// Whether `handle` is still an `Shm` in `fetch`'s table: a failed reply may
/// have taken it out before it failed.
fn is_shm(handle: Handle) -> bool {
    sys::handle_info(handle).is_ok_and(|i| i.kind() == Some(Kind::Shm))
}

/// Replies `answer`, moving `shm` with it; on a failure, the error and `shm`
/// are handed back, `shm` still `fetch`'s unless the kernel took it before
/// the reply failed ([`is_shm`]).
fn try_reply(answer: &str, shm: Option<Handle>) -> Result<(), (kabi::Error, Option<Handle>)> {
    let sent = match shm {
        Some(shm) => sys::reply_h(answer.as_bytes(), &[shm]),
        None => sys::reply_h(answer.as_bytes(), &[]),
    };
    sent.map(|_| ()).map_err(|error| {
        println!("fetch: a reply failed: {error:?}");
        (error, shm)
    })
}

/// An answer kept for a caller's take (`kainet::later`): its line and body.
type Kept = (String, Option<Handle>);

/// Closes the bodies of answers let go untaken.
fn close_let_go(dropped: Vec<Kept>) {
    for (_, shm) in dropped {
        if let Some(shm) = shm {
            let _ = sys::handle_close(shm);
        }
    }
}

fn main() -> i32 {
    // The roots first: BOOT_READ of `netroots/` needs NET in this line's
    // ceiling (no handle: `fetch` holds a destination only during a call).
    // NET_TIME is asked during a call, on the caller's handle.
    let config = match tls::config() {
        Ok(config) => config,
        Err(error) => {
            println!("fetch: no TLS configuration: {error:?}");
            return 1;
        }
    };
    close_own_destinations();
    let role = Role::of(&user::args());
    match role {
        Role::Fetch => println!("fetch: ready"),
        Role::Send => println!("fetch: ready to send, for the shell alone"),
    }
    // Room for the longest start or POST, and a byte to spare.
    let mut request = alloc::vec![0u8; MAX_READ + 1];
    let mut keep = later::Keep::<Kept>::default();
    loop {
        let mut info = RecvInfo::default();
        let len = match sys::recv_h(&mut request, IDLE_MS, &mut info) {
            Ok(len) => len,
            Err(kabi::Error::TimedOut) => {
                close_let_go(keep.expire(sys::time_ns()));
                continue;
            }
            Err(error) => {
                println!("fetch: a receive failed: {error:?}");
                sys::sleep_ms(10);
                continue;
            }
        };
        close_let_go(keep.expire(sys::time_ns()));
        let count = (info.handle_count as usize).min(MAX_TRANSFER);
        let moved: Vec<Handle> = info.handles[..count].iter().map(|&h| Handle(h)).collect();
        // `recv_h` gives the message's whole length but copies only what the
        // buffer holds: a longer message is refused whole, never read cut
        // short (#831). A POST may be longer than a start.
        let is_post = Post::is_post(&request[..len.min(request.len())]);
        let limit = match is_post {
            true => wire::MAX_POST,
            false => later::MAX_MESSAGE,
        };
        if len > limit {
            close_all(&moved);
            reply(&later::too_long(), None);
            continue;
        }
        // Each role serves its own kind of call and refuses the other's.
        if is_post != (role == Role::Send) {
            close_all(&moved);
            reply(&role.refusal(), None);
            continue;
        }
        // A POST is a plain call, made once.
        if is_post {
            let (answer, shm) = posted(&config, &request[..len], &moved);
            reply(&answer, shm);
            continue;
        }
        let text = core::str::from_utf8(&request[..len]).unwrap_or("");
        match Message::parse(text) {
            // A plain request: answered when it is made.
            None => {
                let (answer, shm) = made(&config, &request[..len], &moved);
                reply(&answer, shm);
            }
            // Started at once, made, and kept for the caller's take.
            Some(Ok(Message::Start { id, ask })) => {
                reply(later::STARTED, None);
                let (answer, shm) = made(&config, ask.text().as_bytes(), &moved);
                close_let_go(keep.put(info.caller_pid, id, (answer, shm), sys::time_ns()));
            }
            Some(Ok(Message::Take { id })) => {
                close_all(&moved);
                // A reply that never reached the caller because its call
                // was withdrawn at its timeout after `fetch` took it (the
                // kernel's NotFound) puts back what the take found, for the
                // caller's next take. A caller gone after the kernel took the
                // body to move drops it with the reply: the answer is lost,
                // told as `gone`. Any other failure would fail the same way
                // again, so it is not put back, and the body is let go.
                let lost = match keep.take(info.caller_pid, id) {
                    later::Taken::Answer((answer, shm)) => match try_reply(&answer, shm) {
                        Ok(()) => None,
                        Err((kabi::Error::NotFound, Some(h))) if !is_shm(h) => {
                            Some(later::Taken::Gone)
                        }
                        Err((kabi::Error::NotFound, shm)) => {
                            Some(later::Taken::Answer((answer, shm)))
                        }
                        Err((_, shm)) => {
                            if let Some(shm) = shm {
                                let _ = sys::handle_close(shm);
                            }
                            None
                        }
                    },
                    later::Taken::Gone => match try_reply(later::GONE, None) {
                        Err((kabi::Error::NotFound, _)) => Some(later::Taken::Gone),
                        _ => None,
                    },
                    later::Taken::None => {
                        reply(later::NONE, None);
                        None
                    }
                };
                if let Some(taken) = lost {
                    let now = sys::time_ns();
                    close_let_go(keep.untake(info.caller_pid, id, taken, now));
                }
            }
            Some(Err(why)) => {
                close_all(&moved);
                reply(&wire::answer(&Err(Error::BadUrl(fetch::why(why)))), None);
            }
        }
    }
}

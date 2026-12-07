//! A test fixture for the `agent-pkg-run` boot case (row P3), never shipped:
//! an agent whose manifest's `actions` holds `fs_list` alone. When it starts
//! it asks for one `kai:app` effect outside that ceiling, `process_stop` of
//! `build-3`, and logs what came of it. The case sees the shell refuse it at
//! the one door, before any tier: no card, no ask, nothing stopped.
//!
//! The same component is `agentask`'s too, the `agent-pkg-install` case's
//! (P4d): its manifest's `actions` holds `process_stop`, so the effect is
//! admitted and asks on the person's card. `kai:agent` gives a component no
//! name of its own, so both packages log as `agentfix:`.
//!
//! From `kai:agent@0.1.1` it fetches too (P5 task 14, the `agent-net-fetch`
//! case), one request at a time, each after the last's answer: first
//! [`OFF_RECORD`], a host its manifest's `net` line leaves out; then
//! [`REDIRECTED`], which redirects off that network; then [`SLOW`], whose
//! body the mock trickles, so the case can end the agent mid-request; then
//! [`DAY`] again and again until a request is refused, its day's bytes
//! spent, or [`MAX_FETCHES`] were made. Each answer is one log line. Under a line that gives it no
//! network, each is refused at once by its host's name.
//!
//! Only test images carry its packages (`xtask`'s `components::agents`).

/// The effect the fixture asks for: a row its manifest does not hold.
pub const ROW: &str = "process_stop";
/// Its arguments, as a WAVE record.
pub const ARGS: &str = "{name: \"build-3\"}";

/// A host its manifest's `net` line (`hosts:kai.test`) does not name.
pub const OFF_RECORD: &str = "https://example.org/agentfix";
/// A path on its network that the case's mock redirects to [`OFF_RECORD`]'s
/// host.
pub const REDIRECTED: &str = "https://updates.kai.test/away";
/// A file on its network whose body comes slowly.
pub const SLOW: &str = "https://updates.kai.test/slow";
/// A file on its network, fetched until its day's bytes are spent.
pub const DAY: &str = "https://updates.kai.test/day";
/// The most requests it makes.
pub const MAX_FETCHES: u32 = 48;

/// The URL of fetch `n`, counting from 0.
pub fn url(n: u32) -> &'static str {
    match n {
        0 => OFF_RECORD,
        1 => REDIRECTED,
        2 => SLOW,
        _ => DAY,
    }
}

#[cfg(target_family = "wasm")]
mod bind {
    use super::{ARGS, MAX_FETCHES, ROW, url};
    use core::sync::atomic::{AtomicU32, Ordering};

    wit_bindgen::generate!({
        world: "kai:agent/agent",
        path: [
            "../../wit/kai-live",
            "../../wit/kai-app",
            "../../wit/kai-net",
            "../../wit/kai-agent",
        ],
        generate_all,
    });

    use exports::kai::agent::run::{Event, Guest};
    use exports::kai::net::responses::{Error, Guest as Responses, Response};
    use kai::app::effects::{ActionCall, Effect};
    use kai::app::log::write;
    use kai::net::http::{Method, Request};

    struct Fixture;

    /// The fetch on its way, counting from 0.
    static FETCH: AtomicU32 = AtomicU32::new(0);

    fn fetch(n: u32) {
        FETCH.store(n, Ordering::Relaxed);
        let request = Request {
            url: url(n).into(),
            method: Method::Get,
            range: None,
        };
        kai::net::http::fetch(&request);
    }

    fn said(error: &Error) -> String {
        match error {
            Error::Refused(host) => format!("refused {host}"),
            Error::BadUrl(why) => format!("bad url {why}"),
            Error::Tls(why) => format!("tls {why}"),
            Error::Http(why) => format!("http {why}"),
            Error::TooLarge => "too large".into(),
            Error::Timeout => "timeout".into(),
            Error::Truncated => "truncated".into(),
        }
    }

    impl Responses for Fixture {
        fn on_response(_ticket: u32, outcome: Result<Response, Error>) {
            let n = FETCH.load(Ordering::Relaxed);
            let at = url(n);
            let refused = matches!(outcome, Err(Error::Refused(_)));
            match &outcome {
                Ok(got) => write(&format!(
                    "agentfix: fetch {n} {at}: {} with {} bytes",
                    got.status,
                    got.body.len()
                )),
                Err(error) => write(&format!("agentfix: fetch {n} {at}: {}", said(error))),
            }
            // The two off its network are refused by design; past them, a
            // refusal is its day's bytes spent.
            if n >= 2 && refused {
                write(&format!(
                    "agentfix: refused after {} fetches of its day",
                    n - 2
                ));
                return;
            }
            if n + 1 < MAX_FETCHES {
                fetch(n + 1);
            }
        }
    }

    impl Guest for Fixture {
        fn start() {
            let call = ActionCall {
                name: ROW.into(),
                args: ARGS.into(),
            };
            let ticket = kai::app::effects::request(&Effect::Call(call));
            write(&format!("agentfix: wants {ROW} as effect {ticket}"));
            fetch(0);
        }

        fn on_event(event: Event) {
            if let Event::EffectDone(done) = event {
                let line = match done.outcome {
                    Ok(text) => format!("agentfix: effect {} ran: {text}", done.ticket),
                    Err(why) => format!("agentfix: effect {} refused: {why}", done.ticket),
                };
                write(&line);
            }
        }

        fn stop() {}
    }

    export!(Fixture);
}

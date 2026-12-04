//! `status`: the local model's state and speed and nothing else, for `maint`
//! (through the shell). `health` also describes the model, reads the engine and
//! asks a server, which can take seconds (its `GET /health`); this reads the
//! fields `health` ends with and asks nobody, so it answers at once and keeps the
//! model's turn free.

use super::Backends;
use alloc::format;
use alloc::string::String;
use llmproto::health::{State, Status};

/// The model's state now and its last answer's speed, as `health` ends with them.
pub(super) fn of(backends: &Backends) -> Status {
    Status {
        state: match (&backends.local, &backends.server) {
            (Some(Ok(_)), _) if backends.warming => State::Warming,
            (Some(Ok(_)), _) => State::Ready,
            (Some(Err(_)), _) => State::Failed,
            (None, Some(_)) => State::Remote,
            (None, None) => State::NoModel,
        },
        tps10: match &backends.local {
            Some(Ok(local)) => local.tps10(),
            _ => 0,
        },
    }
}

/// The reply to `status`: `ok status state=ready tps10=85`.
pub(super) fn reply(backends: &Backends) -> String {
    format!("ok {}", of(backends).line())
}

/// `status`'s reply while an agent's job runs, from the `health` reply made then:
/// its status, whatever words come before it.
pub(super) fn from_health(health: &str) -> String {
    match Status::of(health) {
        Some(status) => format!("ok {}", status.line()),
        None => String::from("err the model's status is not known"),
    }
}

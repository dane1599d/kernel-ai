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
//! Only test images carry its packages (`xtask`'s `components::agents`).

/// The effect the fixture asks for: a row its manifest does not hold.
pub const ROW: &str = "process_stop";
/// Its arguments, as a WAVE record.
pub const ARGS: &str = "{name: \"build-3\"}";

#[cfg(target_family = "wasm")]
mod bind {
    use super::{ARGS, ROW};

    wit_bindgen::generate!({
        world: "kai:agent/agent",
        path: ["../../wit/kai-live", "../../wit/kai-app", "../../wit/kai-agent"],
        generate_all,
    });

    use exports::kai::agent::run::{Event, Guest};
    use kai::app::effects::{ActionCall, Effect};
    use kai::app::log::write;

    struct Fixture;

    impl Guest for Fixture {
        fn start() {
            let call = ActionCall {
                name: ROW.into(),
                args: ARGS.into(),
            };
            let ticket = kai::app::effects::request(&Effect::Call(call));
            write(&format!("agentfix: wants {ROW} as effect {ticket}"));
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

//! Terminal commands for the local model: `:setup`, how to set one up, and
//! `:model`, the machine check, the model found and one timed test prompt.
//! The kernel reads only the CPU and its own memory; the model's name, licence and
//! speed come from the llm service, which parses the file in ring 3.

use crate::{llm, log, memory, model};
use llmproto::chat::SETUP;
use llmproto::text::printable;

pub const HELP: &[(&str, &str)] = &[
    (":model", "the machine, the model and a timed test prompt"),
    (":setup", "how to set up a local AI model"),
];

const LINE_CHARS: usize = 160;

/// Runs `command` if it is one of these; false otherwise.
pub fn run(command: &str, rest: &str) -> bool {
    match (command, rest) {
        ("setup", "") => SETUP.iter().for_each(|line| log!("{line}")),
        ("model", "") => model_command(),
        ("setup" | "model", _) => log!("usage: :{command}"),
        _ => return false,
    }
    true
}

fn model_command() {
    machine();
    let Some(held) = model::get() else {
        match model::rejected() {
            Some(why) => log!("model: the kai-model disk was attached but not kept: {why}"),
            None => {
                log!("model: no model disk is attached");
                SETUP.iter().for_each(|line| log!("{line}"));
            }
        }
        return;
    };
    log!("model disk: {} bytes held in memory", held.len());
    log!("(loading the model's details and timing a test prompt...)");
    match llm::model_report() {
        Ok(report) => {
            for line in report.lines() {
                log!("{}", printable(line, LINE_CHARS, 1));
            }
        }
        Err(error) => log!("model: {error}"),
    }
}

/// The machine check: the hypervisor, the vector state ring 3 gets, and memory.
fn machine() {
    let cpu = cpufeat::Features::detect();
    log!("machine: {}", crate::fpu::hypervisor(&cpu));
    let state = crate::fpu::state_name();
    let tier = if cpu.avx2_fma() {
        "the engine's avx2+fma tier"
    } else {
        "only the engine's baseline tier (no AVX2 and FMA)"
    };
    log!(
        "vector state: {state} on in ring 3 (XCR0 {:#x}), so {tier} can run",
        crate::fpu::xcr0()
    );
    let (free, total) = memory::with(|m| (m.free_frames(), m.total_frames()));
    log!(
        "memory: {} of {} MiB free",
        free * 4 / 1024,
        total * 4 / 1024
    );
}

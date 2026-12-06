//! `cargo xtask latency --local ID [--store DIR] [--agents N] [--agent-max N] [--accel kvm]
//! [--cpus N] [--timeout SECS]`: spike S02-2's baseline (ADR 0002, P1 plan section 5). Boots
//! `test=latency` with the catalog model on the `kai-model` disk and types
//! [`REQUESTS`] at the terminal, one at each `latency: ready for keys`. The kernel
//! times each by its own clock, Enter to the busy sign and Enter to the reply on
//! screen, and logs `latency:` lines, which this prints again at the end.
//! It boots twice on one data disk, so the second boot's first request shows the
//! KV files the first boot saved in `kai-cache` (S10-3). `tune-model.yml` runs it
//! on a KVM runner (mode `latency`); never on a PC without the founder's OK.
//!
//! `--agents N` (at most 2) is S13-1's foreground half: from request 2 on, N
//! background agents keep decoding while the requests are typed
//! (`kernel/src/latency_agents.rs`), so their medians read against S02-2's alone.
//! `tune-model.yml`'s mode `latency-agents` runs both, one after the other.
//! `--agent-max N` caps each agent's answer at N tokens (`latency.agent_max=N`),
//! so answers finish within the run and their tokens per idle second are logged.

use crate::cases::{TestCase, case};
use crate::disk::ModelDisk;
use crate::tune::boot::{Booter, split};
use std::time::Duration;

/// Plain requests, on the act path since task 7 (scripts before): three reads and
/// two policy switches, each of which names the policy, so all run at once.
pub const REQUESTS: [&str; 5] = [
    "how many cpus are there",
    "switch to round robin",
    "how much memory is free",
    "go back to interactive",
    "how long has the system been up",
];

/// Boots, one after another on one data disk: the second shows the first
/// request with the KV files the first wrote (S10-3).
const BOOTS: usize = 2;

/// Room for the model to load and cache its prompt, and for five requests of up
/// to two rounds each.
const LEAST: Duration = Duration::from_secs(1_800);

const USAGE: &str = "usage: cargo xtask latency --local ID [--store DIR] [--agents N] \
                     [--agent-max N] [--accel kvm] [--cpus N] [--timeout SECS]";

/// Guest memory for the latency boot with a model disk needing `model_mib`
/// (`kabi::model::guest_mib`), and `--mem`'s `asked`: what every boot case with a
/// model disk gets (`cases::with_case_room`), the case floor under the model's
/// share. `guest_mib` alone is the 512 MiB base under it, which the boot's own
/// modules have outgrown beside the kernel's reserve for the services: run
/// 46661869904 had 3830 MiB free on 4160 MiB for a model of 2382 MiB and a
/// reserve of 1481 MiB, and the model was refused (S13-1, 2026-12-01).
fn memory_mib(model_mib: u64, asked: Option<u64>) -> u64 {
    asked
        .unwrap_or(0)
        .max(crate::cases::with_case_room(model_mib))
}

/// The kernel's command line, and the line that says the agents run, for
/// `agents` background agents (0 is S02-2's baseline), each answer at most
/// `max` tokens if named. Either way llm logs the gap from each answer to the
/// shell's next call (`llm.hold_log=1`), in the log alone.
fn latency_case(
    agents: &str,
    max: Option<&str>,
) -> Result<(&'static str, &'static [&'static str]), String> {
    let n: usize = agents.parse().map_err(|_| USAGE)?;
    let max = match max {
        None => String::new(),
        Some(word) => match word.parse::<u32>() {
            Ok(m) if m > 0 && n > 0 => format!(" latency.agent_max={m}"),
            Ok(m) if m > 0 => return Err("--agent-max needs --agents".into()),
            _ => return Err(format!("--agent-max takes tokens above 0, not {word:?}")),
        },
    };
    if n > kabi::model::LATENCY_MAX_AGENTS {
        return Err(format!(
            "--agents is at most {}",
            kabi::model::LATENCY_MAX_AGENTS
        ));
    }
    if n == 0 {
        return Ok(("test=latency llm.hold_log=1", &["latency: done"]));
    }
    let cmdline = format!("test=latency latency.agents={n}{max} llm.hold_log=1").leak();
    let decoding = format!("latency: {n} agents decoding while the requests are typed").leak();
    Ok((cmdline, vec![&*decoding, "latency: done"].leak()))
}

/// QEMU `sendkey` names that type `text` and press Enter.
fn keys(text: &str) -> Result<&'static [&'static str], String> {
    let mut names = Vec::with_capacity(text.len() + 1);
    for c in text.chars() {
        let name: &'static str = match c {
            ' ' => "spc",
            'a'..='z' | '0'..='9' => String::from(c).leak(),
            other => return Err(format!("no key name for {other:?}")),
        };
        names.push(name);
    }
    names.push("ret");
    Ok(names.leak())
}

pub fn main(args: &[String]) -> Result<(), String> {
    let (own, rest) = split(args, &["--local", "--store", "--agents", "--agent-max"]);
    let value = |name: &str| own.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let id = value("--local").ok_or(USAGE)?;
    let path = crate::models::stored(&id, value("--store").as_deref())?;
    let disk = ModelDisk::open(&path)?.with_sha256(crate::models::sha256(&id)?);
    println!("xtask: {}", disk.describe());
    let stages: Vec<&'static [&'static str]> =
        REQUESTS.iter().map(|r| keys(r)).collect::<Result<_, _>>()?;
    let (cmdline, expect) = latency_case(
        &value("--agents").unwrap_or_else(|| "0".into()),
        value("--agent-max").as_deref(),
    )?;
    let latency = TestCase {
        keys: stages.leak(),
        expect,
        server: false,
        ..case("latency", cmdline)
    };
    let booter = Booter::build(&rest)?;
    let cmdline = format!("{} {}", latency.cmdline, disk.cmdline());
    let firmware = booter.prepare(&cmdline)?;
    let monitor = crate::qemu::free_port()?;
    let mut sizing = crate::qemu::run_sizing(booter.accel, booter.options.sizing, true);
    sizing.mem_mib = Some(memory_mib(disk.memory_mib(), sizing.mem_mib));
    let mut qemu_args = crate::qemu::args(&firmware, booter.accel, true, Some(&disk), sizing);
    // A fresh GPT data disk with an empty kai-cache, kept for the second boot.
    let data = crate::blklog::Data {
        nvme: false,
        log: None,
        gpt: true,
    };
    crate::blklog::prepare(booter.target(), data)?;
    qemu_args.extend(crate::blklog::qemu_args(data));
    qemu_args.push("-monitor".into());
    qemu_args.push(format!("tcp:127.0.0.1:{monitor},server=on,wait=off"));
    println!(
        "xtask: latency: {} {}",
        booter.qemu.display(),
        qemu_args.join(" ")
    );
    let run = crate::qemu::TestRun {
        case: &latency,
        accel: booter.accel,
        timeout: booter.options.timeout.max(LEAST),
        monitor,
        qmp: None,
        exact: Vec::new(),
        contains: Vec::new(),
        cut: None,
        capture: None,
    };
    for boot in 1..=BOOTS {
        println!("xtask: latency: boot {boot} of {BOOTS}");
        crate::qemu::run_test(&booter.qemu, &qemu_args, booter.target(), &run)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_types_as_keys_and_names_what_it_changes() {
        for request in REQUESTS {
            let typed = keys(request).unwrap();
            assert_eq!(typed.len(), request.len() + 1);
            assert_eq!(typed.last(), Some(&"ret"));
        }
        // A switch the request does not name would ask, and wait for an answer.
        assert!(
            REQUESTS
                .iter()
                .all(|r| !r.contains("switch") || r.contains("round robin"))
        );
        assert!(keys("Upper").is_err());
    }

    /// Run 46661869904's own numbers: the boot took 330 MiB of 4160 before the
    /// model's check (3830 free), which needs the model's 2382 MiB and 1481 MiB
    /// for the services. `guest_mib` was 4160 then, 33 MiB short; since #1844 it
    /// fits alone: 4416, and 4544 since `index` joined the system plan (its
    /// line twice in the reserve, 160 MiB more). The case floor fits with room for the boot to
    /// grow, and `--mem` may ask for more.
    #[test]
    fn the_boot_has_room_for_the_model_and_the_services() {
        let model = crate::disk::memory_mib_for(2_497_281_120);
        assert_eq!(model, 4544);
        let (boot, needed, reserve) = (4160 - 3830, 2382, 1481 + 160);
        assert!(model - boot >= needed + reserve, "guest_mib alone fits");
        let vm = memory_mib(model, None);
        assert!(vm - boot >= needed + reserve + 256, "{vm} MiB");
        assert_eq!(vm, crate::cases::with_case_room(model));
        assert_eq!(memory_mib(model, Some(8192)), 8192);
        assert_eq!(memory_mib(model, Some(1024)), vm);
    }

    #[test]
    fn agents_go_on_the_command_line_and_are_at_most_two() {
        assert_eq!(
            latency_case("0", None).unwrap().0,
            "test=latency llm.hold_log=1"
        );
        let (cmdline, expect) = latency_case("2", None).unwrap();
        assert_eq!(cmdline, "test=latency latency.agents=2 llm.hold_log=1");
        assert_eq!(
            kabi::model::llm_test_words(cmdline, true),
            [("hold_log", 1)]
        );
        assert_eq!(kabi::model::latency_agents(cmdline), 2);
        assert_eq!(kabi::model::latency_agent_max(cmdline), None);
        assert!(expect[0].contains("2 agents decoding"));
        assert!(latency_case("3", None).is_err());
        assert!(latency_case("x", None).is_err());
    }

    #[test]
    fn agent_max_goes_on_the_command_line_with_agents_only() {
        let (cmdline, _) = latency_case("2", Some("32")).unwrap();
        assert_eq!(
            cmdline,
            "test=latency latency.agents=2 latency.agent_max=32 llm.hold_log=1"
        );
        assert_eq!(kabi::model::latency_agents(cmdline), 2);
        assert_eq!(kabi::model::latency_agent_max(cmdline), Some(32));
        for bad in ["0", "-1", "lots", ""] {
            assert!(latency_case("2", Some(bad)).is_err(), "{bad:?}");
        }
        assert!(latency_case("0", Some("32")).is_err());
    }
}

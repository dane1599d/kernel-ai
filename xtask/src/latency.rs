//! `cargo xtask latency --local ID [--store DIR] [--agents N] [--accel kvm]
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
                     [--accel kvm] [--cpus N] [--timeout SECS]";

/// The kernel's command line, and the line that says the agents run, for
/// `agents` background agents (0 is S02-2's baseline).
fn latency_case(agents: &str) -> Result<(&'static str, &'static [&'static str]), String> {
    let n: usize = agents.parse().map_err(|_| USAGE)?;
    if n > kabi::model::LATENCY_MAX_AGENTS {
        return Err(format!(
            "--agents is at most {}",
            kabi::model::LATENCY_MAX_AGENTS
        ));
    }
    if n == 0 {
        return Ok(("test=latency", &["latency: done"]));
    }
    let cmdline = format!("test=latency latency.agents={n}").leak();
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
    let (own, rest) = split(args, &["--local", "--store", "--agents"]);
    let value = |name: &str| own.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let id = value("--local").ok_or(USAGE)?;
    let path = crate::models::stored(&id, value("--store").as_deref())?;
    let disk = ModelDisk::open(&path)?.with_sha256(crate::models::sha256(&id)?);
    println!("xtask: {}", disk.describe());
    let stages: Vec<&'static [&'static str]> =
        REQUESTS.iter().map(|r| keys(r)).collect::<Result<_, _>>()?;
    let (cmdline, expect) = latency_case(&value("--agents").unwrap_or_else(|| "0".into()))?;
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
    let sizing = crate::qemu::run_sizing(booter.accel, booter.options.sizing, true);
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

    #[test]
    fn agents_go_on_the_command_line_and_are_at_most_two() {
        assert_eq!(latency_case("0").unwrap().0, "test=latency");
        let (cmdline, expect) = latency_case("2").unwrap();
        assert_eq!(cmdline, "test=latency latency.agents=2");
        assert_eq!(kabi::model::latency_agents(cmdline), 2);
        assert!(expect[0].contains("2 agents decoding"));
        assert!(latency_case("3").is_err());
        assert!(latency_case("x").is_err());
    }
}

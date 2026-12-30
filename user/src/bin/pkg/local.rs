//! `cc build`'s requests (P4 task 13): the device's `local` repository
//! ([`kaipkg::local`]) as the shell reaches it, through its `uses=pkg` route.
//!
//! - `local-next <component>`: the version the next build takes, `ok <version>`;
//!   read-only, from any caller.
//! - `opens [<name>]`, from the shell only: whether an app called that, or
//!   any at all, starts here once installed: `ok yes`, `ok no`, or `ok no
//!   <why>` for a name it may not have or one app too many. Asked before an
//!   app is built.
//! - `local <component> sha256 <hex>`, from the shell only, with the
//!   artifact's File handle moved by CALL_H, and nothing else: refused unless
//!   the bytes read are the ones `cc` built, by that hash (C on #626), then
//!   published into `local`, signed by the
//!   device key, checked, installed as a new generation and started; `ok <name>
//!   <version> generation <n> from <parent>`, which the shell's undo switches
//!   back to, and ` started` after it only if the app runs now. An app the
//!   plan would not run, for its name or the limit, is not installed; one
//!   whose start fails is, without that ` started`. `pkg` reads that one file
//!   through its handle and no other.
//! - `app-remove <name>`, from the shell only: an app built here, removed as a
//!   new generation, and ended; `ok generation <n> from <parent>`.
//! - `switch-back <to> <from>`, from the shell only: its undo of such an
//!   install or remove, back to `<from>`'s parent `<to>`, only while `<from>`
//!   is still current; each app it takes out ends (`withdraw`), and each it
//!   puts back starts; `ok generation <n>`.
//!
//! - `agent-manifest`, `agent-install`, `agent-remove` and `agent-run`, from
//!   the shell only: packaged agents from the image's signed repository
//!   ([`agent`], P4b) or the online catalogue's ([`agent_mirror`]), and
//!   `agent-list` (P4c-1); `install-agent`, a test
//!   boot's from a file (P3).
//!
//! Anything that fails is `err <why>`. Every other holder of a `uses=pkg`
//! route (the desktop's catalogue, say) reads, never installs or switches.

pub(crate) mod agent;
pub(crate) mod agent_mirror;

use super::{
    BootRepo, CALL_MS, Calls, IMAGE_NAMES, KNOWN, NoLedger, now, start_apps, supervisor,
    withdraw_apps,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use kabi::Error;
use kabi::handle::{Handle, Kind};
use kaipkg::fsvol::FsVolume;
use kaipkg::local;
use kaipkg::sign::Key;
use kaipkg::store::{self, Ctx, Store, Volume};
use sha2::{Digest, Sha256};
use user::{println, sys};

/// The action a `local` install or a switch back is, until `pkg` holds
/// `/system/log` (P2 task 12) and takes the shell's log id with the request.
const ACTION: u64 = 3;
/// The one process that may install from `local` or switch back.
const SHELL: &str = "shell";

/// `text`'s answer, from process `caller`, if it is one of these requests,
/// else None.
pub(crate) fn answer(
    vol: &mut FsVolume<Calls>,
    text: &str,
    handles: &[Handle],
    caller: u64,
) -> Option<String> {
    let (verb, rest) = text.split_once(' ').unwrap_or((text, ""));
    let answer = match verb {
        "local-next" => next(vol, rest),
        "opens" | "local" | "switch-back" | "install-agent" | "agent-manifest"
        | "agent-install" | "agent-remove" | "agent-run" | "agent-list" | "app-remove"
            if !from_shell(caller) =>
        {
            Err(format!("only the shell may ask for {verb}"))
        }
        "install-agent" => agent::install(vol, rest, handles),
        "agent-manifest" => agent::manifest(vol, rest),
        "agent-install" => agent::install_signed(vol, rest),
        "agent-remove" => agent::remove(vol, rest, false),
        "app-remove" => agent::remove(vol, rest, true),
        "agent-run" => agent::run_installed(vol, rest),
        "agent-list" => agent::list(vol),
        "opens" => opens(rest),
        "local" => install(vol, rest, handles),
        "switch-back" => switch_back(vol, rest),
        _ => return None,
    };
    Some(answer.unwrap_or_else(|why| format!("err {why}")))
}

/// Whether `pid` is the shell, by the name the kernel gave it from its plan
/// line.
fn from_shell(pid: u64) -> bool {
    let Ok(metrics) = sys::metrics() else {
        return false;
    };
    let count = (metrics.process_count as usize).min(metrics.processes.len());
    metrics.processes[..count]
        .iter()
        .any(|p| p.pid == pid && pid != 0 && p.name() == SHELL)
}

/// `opens [<name>]`: a name no package may have is answered here, since the
/// supervisor's request takes no space or capital.
fn opens(name: &str) -> Result<String, String> {
    let why = match name.is_empty() || kabi::pkgname::is_valid(name) {
        true => not_started_here(name, true)?,
        false => supervise::BAD_NAME.strip_prefix("err "),
    };
    Ok(match why {
        None => "ok yes".into(),
        // Said to the person: the rest is only that no plan line runs it.
        Some(why) if why == NO_SERVICE => "ok no".into(),
        Some(why) => format!("ok no {why}"),
    })
}

/// Why no app starts that the plan has no line for.
const NO_SERVICE: &str = "this system plans no service for it";

/// The SHA-256 of each package built on this device: only these may run on the
/// plan's `start=local` line. None if `local` does not verify.
pub(crate) fn built_here(vol: &mut dyn Volume) -> Vec<kaipkg::Sha> {
    let shas = match local::saved_key(vol) {
        Ok(Some(key)) => local::shas(vol, &key, kaipkg::PROVIDED),
        Ok(None) => return Vec::new(),
        Err(why) => Err(why),
    };
    shas.unwrap_or_else(|why| {
        println!("pkg: no app built here starts: {why}");
        Vec::new()
    })
}

/// Why no package may start `service` on this system, as the supervisor's plan
/// has it; `None` when one may. `built_here`: the package is `local`'s.
pub(crate) fn not_started_here(
    service: &str,
    built_here: bool,
) -> Result<Option<&'static str>, String> {
    let ask = match built_here {
        true => format!("{} {service}", supervise::MAY_RUN_LOCAL),
        false => supervise::encode_may_run(service),
    };
    let ask = ask.trim_end();
    let mut reply = [0u8; 256];
    let len = sys::call_route(supervisor(), ask.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("the supervisor did not answer {service}'s may-run: {e:?}"))?;
    match core::str::from_utf8(&reply[..len.min(reply.len())]).unwrap_or("") {
        "ok" => Ok(None),
        supervise::NOT_FROM_PKG => Ok(Some("its plan line runs the image's version")),
        supervise::NOT_PLANNED => Ok(Some(NO_SERVICE)),
        supervise::RESERVED => Ok(supervise::RESERVED.strip_prefix("err ")),
        supervise::BAD_PART => Ok(supervise::BAD_PART.strip_prefix("err ")),
        supervise::FULL => Ok(supervise::FULL.strip_prefix("err ")),
        other => Err(format!(
            "the supervisor refused {service}'s may-run: {other}"
        )),
    }
}

/// How often a run is asked again while the version before it still ends.
const RUN_TRIES: u32 = 20;

/// The supervisor's answer to `run`, of a package built on this device or not.
pub(crate) fn run(run: supervise::Run, built_here: bool) -> Result<String, String> {
    let ask = match built_here {
        true => run.encode_local(),
        false => run.encode(),
    };
    let mut reply = [0u8; 256];
    let mut tries = 0;
    loop {
        let len = sys::call_route(supervisor(), ask.as_bytes(), &mut reply, CALL_MS)
            .map_err(|e| format!("the supervisor did not answer {}'s run: {e:?}", run.name))?;
        let said = core::str::from_utf8(&reply[..len.min(reply.len())]).unwrap_or("");
        // The version it replaces was withdrawn, and takes a moment to end.
        if said != supervise::RUNS_ANOTHER || tries == RUN_TRIES {
            return Ok(said.into());
        }
        tries += 1;
        sys::sleep_ms(supervise::WITHDRAW_RETRY_MS);
    }
}

/// `local-next <component>`: a question any caller may ask, so it makes no
/// device key; with none, `local` holds no build.
fn next(vol: &mut FsVolume<Calls>, component: &str) -> Result<String, String> {
    let key = local::saved_key(vol)?;
    let version = local::next(vol, key.as_ref(), kaipkg::PROVIDED, component)?;
    Ok(format!("ok {version}"))
}

/// `local <component> sha256 <hex>`: the artifact through its File handle, at
/// most 1 MiB, named `component` by its own manifest, whose SHA-256 is `hex`.
fn install(vol: &mut FsVolume<Calls>, rest: &str, handles: &[Handle]) -> Result<String, String> {
    let Some((component, sha)) = rest
        .split_once(' ')
        .and_then(|(component, rest)| Some((component, rest.strip_prefix("sha256 ")?)))
    else {
        return Err("local takes <component> sha256 <hex>".into());
    };
    let [file] = handles else {
        return Err("local takes the artifact's File handle and nothing else".into());
    };
    let info = sys::handle_info(*file).map_err(|e| format!("the handle: {e:?}"))?;
    if info.kind() != Some(Kind::File) {
        return Err("local takes a File handle, not another kind".into());
    }
    let artifact = vol.read_handle(*file, kabi::live::MAX_ARTIFACT as u64)?;
    // These bytes, and only these, are signed and installed: the ones cc built.
    let read: String = Sha256::digest(&artifact)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if read != sha {
        return Err(format!(
            "the artifact is not the one cc built (sha256 {read}, not {sha}), so it is not installed"
        ));
    }
    let manifest = livecore::artifact::parse(&artifact)?.manifest;
    if manifest.component != component {
        return Err(format!(
            "the artifact is component {}, not {component}",
            manifest.component
        ));
    }
    // Before anything is signed: what could not open is not installed.
    if let Some(why) = not_started_here(component, true)? {
        return Err(why.into());
    }
    let key = local::device_key(vol, entropy)?;
    let taken = taken(vol, &key)?;
    let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
    let time = now(vol);
    let published = local::publish(vol, &key, &artifact, &taken, kaipkg::PROVIDED, time)?;
    let checked = local::check(vol, &key, kaipkg::PROVIDED)?;
    if let Some((path, why)) = checked.refused.first() {
        return Err(format!("local's {path} is refused: {why}"));
    }
    let mut ledger = NoLedger;
    let mut cx = Ctx {
        vol,
        ledger: &mut ledger,
        now: time,
        action: ACTION,
    };
    let n = local::install(
        &Store::default(),
        &mut cx,
        &checked,
        &published,
        kaipkg::PROVIDED,
    )
    .map_err(|e| format!("{e:?}"))?;
    // The switch is made: the reply says so, with its generation and its
    // parent for the shell's undo, even if starting the app fails or the
    // parent cannot be read (then the shell has no undo to offer).
    let parent = store::generation(vol, n).ok().map(|g| g.parent);
    // The version it replaces ends first.
    if let Some(parent) = parent {
        end_apps(vol, parent, n);
    }
    let lines = start_apps(vol, n).unwrap_or_else(|why| {
        println!("pkg: generation {n} is current, but not started: {why}");
        Vec::new()
    });
    for line in &lines {
        println!("pkg: started from local: {line}");
    }
    let own = format!("{} {}", published.name, published.version);
    let started = match lines.iter().any(|l| l.starts_with(&format!("{own} as "))) {
        true => " started",
        false => "",
    };
    Ok(match parent {
        Some(parent) => format!("ok {own} generation {n} from {parent}{started}"),
        None => format!("ok {own} generation {n}"),
    })
}

/// The names a build cannot take: every package the image's repository holds,
/// every one the mirror listed when this device last trusted it, and every one
/// installed that `local` did not build (`local::foreign`). If the image's names cannot
/// be read, nothing is published.
fn taken(vol: &mut FsVolume<Calls>, key: &Key) -> Result<Vec<String>, String> {
    let (_, mirror) = KNOWN.lock().clone();
    let image = IMAGE_NAMES.lock().clone();
    let mut taken: Vec<String> = match image.is_empty() {
        false => image,
        true => image_names()?,
    };
    match mirror.is_empty() {
        false => taken.extend(mirror.iter().map(|i| i.name.clone())),
        true => taken.extend(kaipkg::mirror::cached_names(vol)?),
    }
    let built = local::shas(vol, key, kaipkg::PROVIDED)?;
    let current = store::current(vol)?;
    let installed = store::generation(vol, current)?.packages;
    taken.extend(local::foreign(&installed, &built));
    Ok(taken)
}

/// Every package name the image's repository lists, read again from the boot
/// bundle: those it keeps, and those it refuses too.
fn image_names() -> Result<Vec<String>, String> {
    let checked = kaipkg::image::check(&mut BootRepo, kaipkg::PROVIDED)
        .map_err(|why| format!("the image's names cannot be read: {why}"))?;
    Ok(kaipkg::image::names(&checked))
}

/// `switch-back <to> <from>`: compare-and-set on `current`, back to its parent
/// only, as the shell's undo of an install is.
fn switch_back(vol: &mut FsVolume<Calls>, rest: &str) -> Result<String, String> {
    let numbers: Vec<u64> = rest
        .split(' ')
        .map(|n| {
            n.parse::<u64>()
                .map_err(|_| "switch-back takes <to> <from>")
        })
        .collect::<Result<_, _>>()?;
    let [to, from] = numbers[..] else {
        return Err("switch-back takes <to> <from>".into());
    };
    let current = store::current(vol)?;
    if current != from {
        return Err(format!(
            "generation {current} is current, not {from}: nothing switched"
        ));
    }
    let parent = store::generation(vol, from)?.parent;
    if to != parent {
        return Err(format!(
            "generation {from}'s parent is {parent}, not {to}: nothing switched"
        ));
    }
    let time = now(vol);
    let mut ledger = NoLedger;
    let mut cx = Ctx {
        vol,
        ledger: &mut ledger,
        now: time,
        action: ACTION,
    };
    let n = Store::default()
        .rollback(&mut cx, to)
        .map_err(|e| format!("{e:?}"))?;
    println!("pkg: switched back from generation {from} to {to}'s packages as generation {n}");
    end_apps(vol, from, n);
    match start_apps(vol, n) {
        Ok(lines) => {
            for line in lines {
                println!("pkg: runs from generation {n}: {line}");
            }
        }
        Err(why) => println!("pkg: generation {n} is current, but not started: {why}"),
    }
    Ok(format!("ok generation {n}"))
}

/// Ends each app generation `from` had and `n`, current now, has not; one that
/// does not end is shown, never hidden.
fn end_apps(vol: &mut FsVolume<Calls>, from: u64, n: u64) {
    match withdraw_apps(vol, from, n) {
        Ok(ended) => {
            for line in ended {
                println!("pkg: ended, undone: {line}");
            }
        }
        Err(why) => println!("pkg: generation {n} is current, but its undone apps run on: {why}"),
    }
}

/// The device key's seed: ENTROPY's, and none without a hardware source, so no
/// key is made from a guessable one.
fn entropy() -> Result<[u8; 32], String> {
    let mut seed = [0u8; 32];
    match sys::entropy(&mut seed) {
        Ok(32) => Ok(seed),
        Ok(n) => Err(format!("ENTROPY gave {n} bytes, not 32")),
        Err(Error::NoEntropy) => Err("no entropy source: the device key is not made".to_string()),
        Err(e) => Err(format!("ENTROPY: {e:?}")),
    }
}

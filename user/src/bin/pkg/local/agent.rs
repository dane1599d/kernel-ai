//! Packaged agents in `pkg` (rows P3 and P4b; ADR 0013 §6). Every request is
//! the shell's alone (`from_shell`), and every path that admits an agent's
//! bytes reads them as hostile first (`kaiagent::package::check`): the
//! image's offers at boot, an install, a run of an installed one.
//!
//! - **Offers**: the image's agent packages are never part of generation 1
//!   (`kaipkg::image::Checked::agents`). Each one that checks as an agent,
//!   whose index grant is its count of actions, is listed in the catalogue
//!   ([`offer`]); the rest are refused by name.
//! - `agent-manifest <name>`: the installed agent's, else the image's offer's,
//!   else the online catalogue's held one's ([`super::agent_mirror`]),
//!   checked manifest, `ok <name> sha256=<hex> place=<installed|image|mirror>
//!   may-run=<yes|no|net>` and the manifest's text on the lines after (`net`:
//!   its line would run it, but not with the manifest's network). The shell
//!   asks with it, mints a badge only for a `may-run=yes`, and installs that
//!   sha256 and no other.
//! - `agent-manifest <name> sha256=<hex>`: the same, except that an agent not
//!   installed now whose object at that sha256 the store still holds, as an
//!   earlier generation left it, answers `place=stored` from that object: what
//!   the shell's undo of a remove switches back to, with nothing fetched, so
//!   an agent whose offer was taken at its install can still come back.
//! - `agent-install <name> sha256=<hex> badge=<n>`: the image's package of
//!   that SHA-256, fetched again under metadata verified now, or the online
//!   catalogue's bytes held since its listing at that SHA-256, and checked,
//!   installed as a new generation and run under the badge; if it cannot run,
//!   the generation is switched back. `ok <name> generation <n> from <parent>
//!   as <label>`. Only signed packages: never a file.
//! - `agent-remove <name>`: an installed agent's package removed as a new
//!   generation, and the agent withdrawn. `ok generation <n> from <parent>`.
//!   The shell's undo is `switch-back`, then `agent-run`. `app-remove <name>`
//!   is the same for an app built here, which `switch-back` alone undoes.
//! - `agent-list`: each agent the current generation installs, by its
//!   header's kind, as `<name> <sha256>` lines after `ok`: what the shell
//!   reconciles its roster with at start (P4c-1).
//! - `agent-run <name> badge=<n>`: the installed agent run under the badge,
//!   as at start and after an undo: its stored object checked again first.
//! - `install-agent <name> badge=<n>` (P3), with the package's File handle,
//!   in a test boot only: a test's agent, never a signed one.
//!
//! Running is the OS's own path: the supervisor is told the badge first
//! (`installed-agent`, which it takes only from this process and only for an
//! `agent=pkg` line), then the component is added as a package version
//! (COMP_ADD), and `run <name> version=<label> agent=<n>` starts it.

use super::super::{BootRepo, CALL_MS, KNOWN, Memory, NoLedger, app_artifact, now, supervisor};
use super::ACTION;
use super::agent_mirror;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use kabi::handle::{Handle, Kind};
use kaiagent::package::Checked;
use kaipkg::fsvol::FsVolume;
use kaipkg::header::{Header, Kind as PackageKind};
use kaipkg::index::Index;
use kaipkg::resolve::Entry;
use kaipkg::store::{self, Ctx, Store, Volume};
use user::{println, sys};

/// The plan word a test boot's `pkg` line carries (`kabi::plan::TEST_WORD`).
pub(crate) const TEST_BOOT: &str = "test.boot";
/// The bytes of an object `agent-list` reads for its header.
const HEAD_BYTES: u32 = 4096;
/// The most bytes an agent package may be: its component and a header.
pub(crate) const MAX_PACKAGE: u64 = kabi::live::MAX_ARTIFACT as u64 + 64 * 1024;

type Vol = FsVolume<super::super::Calls>;

/// Lists each of the image's `agents` that checks as an agent package, and
/// whose index grant is its manifest's count of actions, as an offer.
pub(crate) fn offer(agents: &[(Entry, Vec<u8>, Index)]) {
    for (entry, bytes, index) in agents {
        let checked = kaiagent::package::offered(bytes, &index.grants);
        match checked {
            Ok(_) => KNOWN.lock().0.push(index.clone()),
            Err(why) => println!("pkg: the image's agent {} is refused: {why}", entry.name),
        }
    }
}

/// `agent-manifest <name> [sha256=<hex>]`.
pub(crate) fn manifest(vol: &mut Vol, rest: &str) -> Result<String, String> {
    let (name, at) = match rest.split_once(' ') {
        None => (rest, None),
        Some((name, sha)) => {
            let sha = sha
                .strip_prefix("sha256=")
                .and_then(kaipkg::unhex)
                .ok_or("agent-manifest takes <name> [sha256=<64 hex digits>]")?;
            (name, Some(sha))
        }
    };
    let held = match at {
        Some(sha) => kept(vol, &sha)?,
        None => None,
    };
    let (bytes, place) = match (installed(vol, name)?, held) {
        (Some(bytes), _) => (bytes, "installed"),
        (None, Some(bytes)) => (bytes, "stored"),
        (None, None) => match (offered(name), agent_mirror::bytes(name)) {
            (Ok(sha), _) => (kaipkg::image::fetch(&mut BootRepo, name, &sha)?.1, "image"),
            (Err(_), Some(bytes)) => (bytes, "mirror"),
            (Err(why), None) => return Err(why),
        },
    };
    let checked = check(&bytes, name)?;
    // The manifest's network is held to the line before the card shows it.
    let manifest = &checked.manifest;
    let dest = manifest.net.as_ref().map(ToString::to_string);
    let net = dest.as_deref().map(|dest| supervise::agentnet::AgentNet {
        dest,
        mib: manifest.net_budget.mib_per_day,
    });
    let runs = may_run(name, net)?;
    Ok(format!(
        "ok {name} sha256={} place={place} may-run={runs}\n{}",
        kaipkg::hex(&kaipkg::sha256(&bytes)),
        checked.manifest.format()
    ))
}

/// `agent-install <name> sha256=<hex> badge=<n>`.
pub(crate) fn install_signed(vol: &mut Vol, rest: &str) -> Result<String, String> {
    let mut words = rest.split(' ');
    let (Some(name), Some(sha), Some(badge), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return Err("agent-install takes <name> sha256=<hex> badge=<n>".into());
    };
    let sha = sha
        .strip_prefix("sha256=")
        .and_then(kaipkg::unhex)
        .ok_or("agent-install takes sha256=<64 hex digits>")?;
    let text = format!("{} {name} {badge}", supervise::InstalledAgent::VERB);
    let agent = caller_agent(&text).ok_or("agent-install takes badge=<n>")?;
    if stored(vol, name)?.is_some() {
        return Err(format!("{name} is installed already"));
    }
    // Only what the image offers, which passed `offer`'s checks, or the bytes
    // the online catalogue's listing pinned: not another version of it, nor
    // one whose index grant is not its count of actions.
    let (entry, bytes) = match offered(name) {
        Ok(offered) if offered != sha => {
            return Err(format!("the image offers {name} at another sha256"));
        }
        Ok(_) => kaipkg::image::fetch(&mut BootRepo, name, &sha)?,
        Err(why) if !agent_mirror::holds(name) => return Err(why),
        Err(_) => agent_mirror::take(name, &sha)?,
    };
    let checked = check(&bytes, name)?;
    let store = Store::default();
    let mut ledger = NoLedger;
    let time = now(vol);
    let mut cx = Ctx {
        vol,
        ledger: &mut ledger,
        now: time,
        action: ACTION,
    };
    let parent = store::current(cx.vol)?;
    let mut source = Memory {
        bytes: &bytes,
        pieces: 0,
    };
    let n = store
        .install_agent(&mut cx, &mut source, entry, kaipkg::PROVIDED)
        .map_err(|why| format!("{name} is not installed: {why:?}"))?;
    match run(&agent, &checked, &bytes) {
        Ok(label) => Ok(format!("ok {name} generation {n} from {parent} as {label}")),
        // Not run: the generation that holds it goes too, and a run the
        // supervisor recorded though its answer never came is withdrawn.
        Err(why) => {
            let back = match store.rollback(&mut cx, parent) {
                Ok(m) => format!(
                    "generation {m} puts {parent}'s packages back; {}",
                    ended(super::super::withdraw_apps(cx.vol, n, m))
                ),
                Err(e) => format!("not switched back: {e:?}"),
            };
            Err(format!("{name} did not run ({why}); {back}"))
        }
    }
}

/// `agent-remove <name>`, or, for an `app` built here, `app-remove <name>`.
pub(crate) fn remove(vol: &mut Vol, name: &str, app: bool) -> Result<String, String> {
    // By its header's kind, not the full check: an agent a newer check
    // refuses can still be removed.
    let removable = stored(vol, name)?.is_some_and(|object| match app {
        true => super::built_here(vol).contains(&kaipkg::sha256(&object)),
        false => is_agent(&object),
    });
    if !removable {
        let what = if app { "app built here" } else { "agent" };
        return Err(format!("{name} is not an installed {what}"));
    }
    let store = Store::default();
    let mut ledger = NoLedger;
    let time = now(vol);
    let mut cx = Ctx {
        vol,
        ledger: &mut ledger,
        now: time,
        action: ACTION,
    };
    let parent = store::current(cx.vol)?;
    let n = store
        .remove(&mut cx, &[], kaipkg::PROVIDED, &[], name)
        .map_err(|why| format!("{name} is not removed: {why:?}"))?;
    // The switch is made: what could not be withdrawn is said, not an error.
    let ended = ended(super::super::withdraw_apps(cx.vol, parent, n));
    Ok(format!("ok generation {n} from {parent}; {ended}"))
}

/// What a withdraw ended, or why it could not, in words.
fn ended(withdrawn: Result<Vec<String>, String>) -> String {
    match withdrawn {
        Ok(ended) if ended.is_empty() => String::from("nothing was running"),
        Ok(ended) => format!("withdrawn: {}", ended.join(", ")),
        Err(why) => format!("not withdrawn: {why}"),
    }
}

/// `agent-list`.
pub(crate) fn list(vol: &mut Vol) -> Result<String, String> {
    let current = store::current(vol)?;
    let mut out = String::from("ok");
    for package in store::generation(vol, current)?.packages {
        let path = store::object_path(&package.sha);
        let gone = || format!("{}'s object is not in the store", package.name);
        // Its header from the object's first bytes; all of it only when the
        // header runs past them (rc82: not every object whole).
        let head = vol.read_head(&path, HEAD_BYTES)?.ok_or_else(gone)?;
        let agent = match kaipkg::bundle::header_of(&head) {
            Ok(Some(header)) => header_is_agent(header),
            Ok(None) => is_agent(&vol.read(&path)?.ok_or_else(gone)?),
            Err(_) => false,
        };
        if agent {
            out.push_str(&format!("\n{} {}", package.name, kaipkg::hex(&package.sha)));
        }
    }
    Ok(out)
}

/// `agent-run <name> badge=<n>`.
pub(crate) fn run_installed(vol: &mut Vol, rest: &str) -> Result<String, String> {
    let text = format!("{} {rest}", supervise::InstalledAgent::VERB);
    let agent = caller_agent(&text).ok_or("agent-run takes <name> badge=<n>")?;
    let bytes = installed(vol, agent.name)?
        .ok_or_else(|| format!("{} is not an installed agent", agent.name))?;
    let checked = check(&bytes, agent.name)?;
    let label = run(&agent, &checked, &bytes)?;
    Ok(format!("ok {} as {label}", agent.name))
}

/// The service and component a withdraw of package `name` names: an app's,
/// or an agent's (its own name), or none for anything else.
pub(crate) fn service(
    vol: &mut dyn Volume,
    name: &str,
    sha: &kaipkg::Sha,
) -> Result<Option<(String, Vec<u8>)>, String> {
    if let Some(app) = app_artifact(vol, name, sha)? {
        return Ok(Some(app));
    }
    let object = vol
        .read(&store::object_path(sha))?
        .ok_or_else(|| format!("{name}'s object is not in the store"))?;
    // By its header's kind: an agent a newer check refuses still ends.
    if !is_agent(&object) {
        return Ok(None);
    }
    Ok(component(&object).map(|bytes| (name.to_string(), bytes.to_vec())))
}

/// `install-agent <name> badge=<n>` (P3), from the shell, with the package's
/// File handle, in a test boot only: `ok <name> as <label>`, or why not.
pub(crate) fn install(vol: &mut Vol, rest: &str, handles: &[Handle]) -> Result<String, String> {
    if !test_boot() {
        return Err("a package from a file installs only in a test boot".into());
    }
    let text = format!("{} {rest}", supervise::InstalledAgent::VERB);
    let agent = caller_agent(&text).ok_or("install-agent takes <name> badge=<n>")?;
    let [file] = handles else {
        return Err("install-agent takes the package's File handle and nothing else".into());
    };
    let info = sys::handle_info(*file).map_err(|e| format!("the handle: {e:?}"))?;
    if info.kind() != Some(Kind::File) {
        return Err("install-agent takes a File handle, not another kind".into());
    }
    let package = vol.read_handle(*file, MAX_PACKAGE)?;
    // Read as hostile, before anything is added.
    let checked = check(&package, agent.name)?;
    let label = run(&agent, &checked, &package)?;
    Ok(format!("ok {} as {label}", agent.name))
}

/// Whether this `pkg` was started in a test boot: the kernel left its
/// `test.boot` word in.
fn test_boot() -> bool {
    let mut args = [0u8; kabi::MAX_ARGS];
    let len = sys::args(&mut args).unwrap_or(0);
    let args = core::str::from_utf8(&args[..len.min(args.len())]).unwrap_or("");
    args.split(' ').any(|word| word == TEST_BOOT)
}

/// `package` checked as an agent package named `name`.
fn check(package: &[u8], name: &str) -> Result<Checked, String> {
    let checked = kaiagent::package::check(package)?;
    if checked.header.name != name {
        return Err(format!(
            "the package is {}, not {name}",
            checked.header.name
        ));
    }
    Ok(checked)
}

/// Package `name`'s object, if the current generation installs it.
fn stored(vol: &mut dyn Volume, name: &str) -> Result<Option<Vec<u8>>, String> {
    let current = store::current(vol)?;
    let Some(package) = store::generation(vol, current)?
        .packages
        .into_iter()
        .find(|p| p.name == name)
    else {
        return Ok(None);
    };
    let object = vol
        .read(&store::object_path(&package.sha))?
        .ok_or_else(|| format!("{name}'s object is not in the store"))?;
    Ok(Some(object))
}

/// The agent object at `sha`, if the store holds it whole: [`manifest`]'s
/// check then reads it as hostile, and as the name asked for.
fn kept(vol: &mut dyn Volume, sha: &kaipkg::Sha) -> Result<Option<Vec<u8>>, String> {
    let object = vol.read(&store::object_path(sha))?;
    Ok(object.filter(|bytes| kaipkg::sha256(bytes) == *sha && is_agent(bytes)))
}

/// Whether `object`'s own header says `kind agent`.
fn is_agent(object: &[u8]) -> bool {
    let files = kaipkg::bundle::files(object);
    files.is_ok_and(|files| {
        files
            .first()
            .is_some_and(|(_, header)| header_is_agent(header))
    })
}

/// Whether header file `header` says `kind agent`.
fn header_is_agent(header: &[u8]) -> bool {
    let header = core::str::from_utf8(header)
        .ok()
        .and_then(|text| Header::parse_with(text, true).ok());
    header.is_some_and(|h| h.kind == PackageKind::Agent)
}

/// Agent `name`'s object, if the current generation installs it as one that
/// checks as an agent package now.
fn installed(vol: &mut dyn Volume, name: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(object) = stored(vol, name)? else {
        return Ok(None);
    };
    match kaiagent::package::check(&object) {
        Ok(_) => Ok(Some(object)),
        // Still an error, so no agent of an installed app's name is offered.
        Err(_) if !is_agent(&object) => Err(format!(
            "no agent called {name}: the package of that name is no agent"
        )),
        Err(_) => Err(format!("{name} is installed, and not as an agent")),
    }
}

/// The SHA-256 the image offers agent `name` at ([`offer`]).
fn offered(name: &str) -> Result<kaipkg::Sha, String> {
    KNOWN
        .lock()
        .0
        .iter()
        .find(|i| i.name == name && i.kind == "agent")
        .map(|i| i.sha)
        .ok_or_else(|| format!("no agent called {name} is installed or offered"))
}

/// Whether the supervisor would run agent `name` from a package: its plan
/// line says `start=pkg agent=pkg` (`may-run-agent`).
fn may_run(name: &str, net: Option<supervise::agentnet::AgentNet>) -> Result<&'static str, String> {
    let ask = supervise::encode_may_run_agent(name, net);
    let mut reply = [0u8; 256];
    let len = sys::call_route(supervisor(), ask.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("the supervisor did not answer {name}'s may-run: {e:?}"))?;
    Ok(match &reply[..len.min(reply.len())] {
        b"ok" => "yes",
        said if said == supervise::AGENT_NET_REFUSED.as_bytes() => "net",
        _ => "no",
    })
}

/// The component of a checked agent package.
fn component(package: &[u8]) -> Option<&[u8]> {
    kaipkg::bundle::files(package)
        .ok()?
        .get(1)
        .map(|(_, bytes)| *bytes)
}

/// The agent and badge a caller names: never a network, which only the
/// checked manifest gives ([`run`]).
fn caller_agent(text: &str) -> Option<supervise::InstalledAgent<'_>> {
    supervise::InstalledAgent::parse(text).filter(|agent| agent.net.is_none())
}

/// Runs checked agent package `package` under the badge, with its manifest's
/// network (P5 task 14): the label it runs as.
fn run(
    agent: &supervise::InstalledAgent<'_>,
    checked: &Checked,
    package: &[u8],
) -> Result<String, String> {
    let component = component(package).ok_or("the package has no component")?;
    let manifest = &checked.manifest;
    let dest = manifest.net.as_ref().map(ToString::to_string);
    let told = supervise::InstalledAgent {
        net: dest.as_deref().map(|dest| supervise::agentnet::AgentNet {
            dest,
            mib: manifest.net_budget.mib_per_day,
        }),
        ..*agent
    };
    // The supervisor first: it takes the badge only for an `agent=pkg` line,
    // and the network only within that line's, so nothing is added under
    // another line's name.
    tell(&told.encode())?;
    let sha = kaipkg::sha256(component);
    match sys::comp_add(agent.name, component, &sha) {
        Ok(()) | Err(kabi::Error::Busy) => {}
        Err(e) => return Err(format!("COMP_ADD {}: {e:?}", agent.name)),
    }
    let label = kabi::live::package_label(&sha);
    let run = supervise::Run {
        name: agent.name,
        version: &label,
        agent: Some(agent.badge),
    };
    tell(&run.encode())?;
    Ok(label)
}

/// Sends `text` to the supervisor: Ok on its `ok`, else its words.
fn tell(text: &str) -> Result<(), String> {
    let mut reply = [0u8; 256];
    let len = sys::call_route(supervisor(), text.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("the supervisor did not answer {text:?}: {e:?}"))?;
    match core::str::from_utf8(&reply[..len.min(reply.len())]).unwrap_or("") {
        "ok" => Ok(()),
        other => Err(format!("the supervisor refused {text:?}: {other}")),
    }
}

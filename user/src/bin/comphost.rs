//! The component host: runs the live component named like this process (its plan
//! line says `program=comphost`) on wasmi, one request at a time, and swaps versions
//! on `ctl swap` from the kernel. The logic is the host-tested `livecore::host`;
//! this program connects it to the COMP_* calls and the service endpoint, and,
//! with a route to `desktop`, the app's `kai:ui` windows to the screen (`ui`).
//! An app left unused naps (P3 task 12b): see [`livecore::napper`].

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use kabi::Error;
use kabi::live::{MAX_ARTIFACT, MAX_CHECKPOINT, Restore};
use livecore::Fault;
use livecore::host::{Env, Exit, Host, Report, Restored};
use livecore::local::restored_of;
use livecore::nap::Nap;
use livecore::napper::{Napped, Napper};
use livecore::settings::Settings;
use sha2::{Digest, Sha256};
use user::{arg, args, println, sys};
use wasmhost::{Limits, LiveInstance};

#[path = "comphost/agent.rs"]
mod agent;
#[path = "comphost/disk.rs"]
mod disk;
#[path = "comphost/edit.rs"]
mod edit;
#[path = "comphost/files.rs"]
mod files;
#[path = "comphost/settings.rs"]
mod kai_settings;
#[path = "comphost/models.rs"]
mod models;
#[path = "comphost/net.rs"]
mod net;
#[path = "comphost/started.rs"]
mod started;
#[path = "comphost/system.rs"]
mod system;
#[path = "comphost/ui.rs"]
mod ui;

user::entry!(main);

/// Each instance's linear memory in a reservation of its own (P3 task 11):
/// committed as it grows, released when the instance goes, so a suspended
/// app's pages go back to the kernel.
static MEM: wasmhost::linear::Pages = wasmhost::linear::Pages {
    reserve: |bytes| {
        let at = sys::mem_reserve(bytes as u64).ok()?;
        core::ptr::NonNull::new(at as *mut u8)
    },
    commit: |at, bytes| sys::mem_commit(at.as_ptr() as u64, bytes as u64).is_ok(),
    release: |at, _| {
        let _ = sys::mem_release(at.as_ptr() as u64);
    },
};

struct SysEnv {
    limits: Limits,
    /// Whether the app's windows reach `desktop`.
    windows: bool,
    /// The app's saved state on disk, with a plan line's `dir=apps`; opened
    /// at the first restore, which names the app.
    disk: Option<disk::Disk>,
    /// What the app may import beyond `kai:app` and `kai:ui`: `settings`,
    /// `shell_line`, `open_file`, `system` and `models` from the plan line's name (the kernel's),
    /// `edit` if the kernel gave this process an `Edit` handle; never from its
    /// package.
    grants: wasmhost::Grants,
    /// The image's own versions fetched, by digest: only they get `grants`.
    image: wasmhost::grants::FromImage,
}

/// The one app whose effects go to the shell as the user's when a person's key
/// or click caused them (the Terminal's `shell_line`): the plan line's name.
const TERMINAL_APP: &str = "terminal-window";
/// The editor's plan line name, which the file door is granted to (`kai:files`).
const EDITOR_APP: &str = "editor";

fn version_log(line: &str) {
    println!("{line}");
}

impl Env for SysEnv {
    type Instance = LiveInstance;

    fn fetch(&mut self, label: &str) -> Result<Vec<u8>, Error> {
        // The length first (a fetch that does not fit is not counted), then the bytes.
        let len = sys::comp_fetch(label, &mut [])?;
        if len > MAX_ARTIFACT {
            return Err(Error::TooBig);
        }
        let mut artifact = vec![0u8; len];
        match sys::comp_fetch(label, &mut artifact)? {
            fetched if fetched == len => {
                self.image.fetched(label, Sha256::digest(&artifact).into());
                Ok(artifact)
            }
            _ => Err(Error::Invalid),
        }
    }

    fn report(&mut self, event: &Report<'_>) -> Result<(), Error> {
        sys::comp_event(&event.to_raw())?;
        // A checkpoint the kernel took is the app's to keep across a reboot.
        if event.kind == kabi::live::kind::CHECKPOINT
            && let Some(disk) = self.disk.as_mut()
        {
            disk.save(event.schema as u32, event.blob);
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<Restored, Error> {
        let mut restore = Restore::empty();
        let mut checkpoint = vec![0u8; MAX_CHECKPOINT];
        let len = sys::comp_restore(&mut restore, &mut checkpoint)?;
        checkpoint.truncate(len.min(MAX_CHECKPOINT));
        let mut restored = restored_of(&restore, &checkpoint);
        if self.disk.is_none() {
            self.disk = disk::Disk::open(&restored.name);
        }
        // After a reboot the kernel has nothing; the disk may.
        let saved = self.disk.as_mut().and_then(|d| d.load(MAX_CHECKPOINT));
        livecore::saved::merge(&mut restored, saved);
        Ok(restored)
    }

    fn load(&mut self, module: &[u8], quiet: bool) -> Result<LiveInstance, Fault> {
        // The sink stays attached; quiet only mutes it, so a standby that becomes
        // the active version again logs as before.
        // The manifest's `lifecycle` picks the contract: 1 hand-bound, 2 kai:live.
        // The grants hold only for the image's own versions: an upload or a
        // package version swapped in under this name runs without them.
        let grants = self
            .image
            .grants_for(&Sha256::digest(module).into(), self.grants);
        if grants != self.grants {
            println!("comphost: this version is not the image's; it runs without its grants");
        }
        let mut instance =
            wasmhost::load_live_granted(module, self.limits, Some(version_log), grants)?;
        livecore::Instance::quiet(&mut instance, quiet);
        // The Settings window is kept from the agent: its rules and grants are
        // typed-only data, and Kai must not park focus on Revoke.
        if let LiveInstance::V2(core) = &mut instance {
            core.allow_agent_private(grants.settings);
        }
        // Its windows are laid out with the fonts they are drawn with.
        if let (LiveInstance::V2(core), true) = (&mut instance, self.windows)
            && let Some(measure) = ui::measure()
        {
            core.set_measure(measure);
        }
        Ok(instance)
    }

    fn now_ms(&self) -> u64 {
        sys::time_ns() / 1_000_000
    }

    fn instance_seed(&mut self) -> u64 {
        let mut bytes = [0u8; 8];
        match sys::entropy(&mut bytes) {
            Ok(8) => u64::from_le_bytes(bytes),
            // No RDSEED or RDRAND: the date in ms, which differs between
            // instances unless the clock was set back or there is none.
            _ => {
                let since_boot_ms = sys::time_ns() / 1_000_000;
                let date_s = sys::clock_now().unwrap_or(0);
                date_s.wrapping_mul(1000).wrapping_add(since_boot_ms % 1000)
            }
        }
    }

    fn log(&mut self, text: &str) {
        println!("{text}");
    }
}

fn main() -> i32 {
    wasmhost::linear::use_pages(&MEM);
    let args = args();
    let settings = match Settings::parse(&args) {
        Ok(settings) => settings,
        Err(why) => {
            println!("bad settings: {why}");
            return 1;
        }
    };
    // An agent package's component runs on its badged routes, with no
    // window, lifecycle or ledger (row P3).
    if agent::wanted(&args) {
        let limits = Limits {
            fuel_call: settings.fuel_call,
            fuel_life: settings.fuel_life,
            memory_bytes: settings.memory_kib as usize * 1024,
        };
        return agent::run(&args, limits);
    }
    let mut windows = ui::Ui::new();
    let mut env = SysEnv {
        windows: windows.is_some(),
        disk: None,
        grants: edit::grants(),
        image: wasmhost::grants::FromImage::default(),
        limits: Limits {
            fuel_call: settings.fuel_call,
            fuel_life: settings.fuel_life,
            memory_bytes: settings.memory_kib as usize * 1024,
        },
    };
    let name = match env.restore() {
        Ok(restored) => restored.name,
        Err(error) => {
            println!("cannot read the ledger: {error:?}");
            return livecore::host::EXIT_REFUSED;
        }
    };
    // The plan line's name is the grant: `desktop` and the shell check it too.
    env.grants.settings = name == kai_settings::SETTINGS_APP;
    env.grants.shell_line = name == TERMINAL_APP;
    env.grants.open_file = name == kabi::live::FILES_APP;
    env.grants.files = name == EDITOR_APP;
    if let (true, Some(ui)) = (env.grants.settings, windows.as_mut()) {
        ui.carry(kai_settings::Channel::Settings);
    }
    // The editor's rules for what it may send; none for an app without the grant.
    let mut edits = env.grants.edit.then(editcore::gate::Gate::new);
    // The editor's files go to `desktop` in pieces; only the plan line `editor`.
    let mut relay = env.grants.files.then(files::Relay::new);
    // The plan line's name is the grant: only the System monitor reads the
    // machine, and only it has the route to llm for `health`.
    env.grants.system = name == system::MONITOR_APP;
    let mut source = env.grants.system.then(system::Source::new);
    // Likewise only the model manager's window reads the model list, and only
    // it has the route to `updated`, which answers it the list alone.
    env.grants.models = name == models::MODELS_APP;
    // Each holds its own route at index 1, so no app may hold both.
    debug_assert!(!(env.grants.system && env.grants.models));
    let mut lister = env.grants.models.then(models::Lister::new);
    // An app whose plan line names a ceiling (`netdest=`) and a route to
    // `fetch` after `desktop`'s may import `kai:net`; the shell asks the
    // person per host. Its route is at index 1 too, so not with those two.
    let mut net = match env.grants.system || env.grants.models {
        true => None,
        false => net::Net::new(&args),
    };
    env.grants.net = net.is_some();
    // Its switches go to the shell as Settings' changes do (#556); no app is
    // both, since each grant is a plan line's name.
    if let (true, Some(ui)) = (env.grants.models, windows.as_mut()) {
        ui.carry(kai_settings::Channel::Models);
    }
    let mut napper = Napper::new(Nap::new(settings.nap_ms, now_ms()));
    napper.nap.keep_running(settings.keep_running);
    let mut host = match Host::start(env, &name, settings) {
        Ok(host) => host,
        Err(exit) => {
            println!("{}", exit.why);
            return exit.code;
        }
    };
    println!(
        "up (restart {}): serving {name}",
        arg(&args, "restart").unwrap_or("0")
    );
    settle(&mut windows, &mut edits, &mut relay, &mut host);
    let mut request = vec![0u8; kabi::MAX_MESSAGE];
    // Whether the nap holds a lease for settings requests in flight.
    let mut settings_leased = false;
    // The last frame that said unsaved: its count, and when it came.
    let mut unsaved_seen: (u64, u64) = (0, 0);
    // Since when a line sent from a window has waited for its answer.
    let mut awaiting_since: Option<u64> = None;
    let mut started = started::Started::default();
    // When the host's own wait ends; 0 is never.
    let mut tick_at = deadline(host.timeout_ms());
    // Whether the nap holds a lease for a read of the machine waiting.
    let mut leased = false;
    // When the windows are next polled whatever the request rate: an app
    // called more often than every POLL_MS still takes its input and results.
    let mut poll_at = now_ms() + ui::POLL_MS;
    loop {
        // The shown instance is told it started, once: a new version or a
        // resumed app is told again (`started.rs`).
        if let Some(performed) = started.tell(&mut host) {
            match windows.as_mut() {
                // Not the person's: no key or click caused it.
                Some(ui) => ui.forward(Some(performed), false),
                None if !performed.is_empty() => {
                    println!("comphost: what the app did as it started has no desktop to go to");
                }
                None => {}
            }
            settle(&mut windows, &mut edits, &mut relay, &mut host);
        }
        // What the settles recorded, the last pass's and the start's just
        // above, reaches the nap before the wait: an app that closed its own
        // focused window from a call, a tick or its start, with nothing to
        // poll, would otherwise wait unnapped forever.
        if let Err(exit) = feed_nap(&mut windows, &mut napper, &mut host, &name) {
            println!("{}", exit.why);
            return exit.code;
        }
        let open = windows.as_ref().is_some_and(ui::Ui::wants_poll);
        let wait = match (open, host.timeout_ms()) {
            (false, ms) => ms,
            (true, 0) => ui::POLL_MS,
            (true, ms) => ms.min(ui::POLL_MS),
        };
        // A read waiting for its sample or list is use: the app does not nap
        // until it has it, and the wait ends when the answer is due. No app is
        // granted both. With all its windows hidden nobody sees a sample or a
        // list, so those reads hold nothing and it naps, its reads waiting in
        // its queue (a hidden Monitor stops sampling); a network request it
        // made still does.
        let reads = source
            .as_ref()
            .and_then(|source| source.wait_ms(&mut host, now_ms()))
            .or_else(|| {
                lister
                    .as_ref()
                    .and_then(|lister| lister.wait_ms(&mut host, now_ms()))
            });
        let fetch = net
            .as_ref()
            .and_then(|net| net.wait_ms(&mut host, now_ms()));
        let unseen = windows.as_ref().is_some_and(ui::Ui::hidden_only);
        let due = reads.or(fetch);
        let lease = (reads.is_some() && !unseen) || fetch.is_some();
        if lease != leased {
            leased = lease;
            napper.nap.lease(leased);
        }
        let wait = soonest(wait, due);
        let wait = napper.wait(&host, wait, now_ms());
        let mut caller = u64::MAX;
        let idle = match sys::svc_recv(&mut request, wait, &mut caller) {
            Ok(len) => {
                let len = len.min(request.len());
                let heap_before = user::heap_bytes();
                let reply = napper
                    .request(&mut host, caller, &request[..len], now_ms())
                    .and_then(|(reply, napped)| {
                        log_nap(&name, napped);
                        match reply {
                            Some(reply) => Ok(reply),
                            // A show is the host's own: the app's window, or
                            // the app reloaded so it shows one.
                            // An app with no desktop has no window to show:
                            // a show never reloads a headless app.
                            None if is_show(&request[..len]) && windows.is_none() => {
                                Ok(b"err no window".to_vec())
                            }
                            None if is_show(&request[..len]) => {
                                // Hidden by the person: back as it was.
                                let shown = windows.as_mut().is_some_and(ui::Ui::unhide);
                                let open = windows.as_ref().is_some_and(ui::Ui::has_windows);
                                match (shown, open) {
                                    (true, _) => Ok(b"ok shown".to_vec()),
                                    (false, true) => Ok(b"ok shown (its window is open)".to_vec()),
                                    // No window, none held: it closed its own,
                                    // or never opened one; a reload shows it.
                                    (false, false) => host.reshow(),
                                }
                            }
                            None => {
                                // An open row (a file opened or revealed) is a
                                // show too: what it opens is to be seen.
                                if opens_a_window(&request[..len])
                                    && let Some(ui) = windows.as_mut()
                                {
                                    ui.unhide();
                                }
                                host.handle(caller, &request[..len])
                            }
                        }
                    });
                let mut reply = match reply {
                    Ok(reply) => reply,
                    Err(exit) => {
                        println!("{}", exit.why);
                        return exit.code;
                    }
                };
                note_heap(&mut reply, heap_before);
                reply.truncate(kabi::MAX_MESSAGE);
                if let Some(ui) = windows.as_mut() {
                    ui.expect_results(&reply);
                }
                if let Err(error) = sys::svc_reply(&reply) {
                    println!("svc_reply failed: {error:?}");
                }
                tick_at = deadline(host.timeout_ms());
                napper.after(&host, now_ms());
                settle(&mut windows, &mut edits, &mut relay, &mut host);
                // Called again and again: the windows are polled anyway once
                // POLL_MS has passed since they last were.
                now_ms() >= poll_at
            }
            Err(Error::TimedOut) => true,
            Err(error) => {
                println!("svc_recv failed: {error:?}");
                sys::sleep_ms(100);
                false
            }
        };
        if idle {
            poll_at = now_ms() + ui::POLL_MS;
            {
                if let Some(ui) = windows.as_mut().filter(|ui| ui.wants_poll()) {
                    if let Err(exit) = ui.poll(&mut host) {
                        println!("{}", exit.why);
                        return exit.code;
                    }
                    // A close or an agent's action may have woken it.
                    napper.after(&host, now_ms());
                }
                // What the poll saw reaches the nap before its tick.
                if let Err(exit) = feed_nap(&mut windows, &mut napper, &mut host, &name) {
                    println!("{}", exit.why);
                    return exit.code;
                }
                // A change or a file waiting for its answer is use: the app does
                // not nap until it has it.
                // So is a window with changes not kept (the Editor's text, not
                // saved): the checkpoint does not hold it (#878). For at most
                // UNSAVED_LEASE_MS after the last frame that said so, so a
                // window left forgotten does not hold the app awake for ever.
                let frames = windows.as_ref().map_or(0, ui::Ui::unsaved_frames);
                if frames != unsaved_seen.0 {
                    unsaved_seen = (frames, now_ms());
                }
                let unsaved = windows.as_ref().is_some_and(ui::Ui::unsaved)
                    && now_ms().saturating_sub(unsaved_seen.1) < UNSAVED_LEASE_MS;
                // So is a line sent from a window that waits for its answer,
                // for at most a minute: an answer lost never holds it awake.
                let awaits = windows.as_ref().is_some_and(ui::Ui::awaits_answer);
                awaiting_since = match (awaits, awaiting_since) {
                    (false, _) => None,
                    (true, None) => Some(now_ms()),
                    (true, since) => since,
                };
                let awaiting = awaiting_since
                    .is_some_and(|since| now_ms().saturating_sub(since) < AWAIT_LEASE_MS);
                let busy = windows.as_ref().is_some_and(ui::Ui::changes_busy)
                    || unsaved
                    || awaiting
                    || relay.as_ref().is_some_and(files::Relay::busy);
                if busy != settings_leased {
                    napper.nap.lease(busy);
                    settings_leased = busy;
                }
                settle(&mut windows, &mut edits, &mut relay, &mut host);
                match napper.tick(&mut host, now_ms()) {
                    Ok(napped) => log_nap(&name, napped),
                    Err(exit) => {
                        println!("{}", exit.why);
                        return exit.code;
                    }
                }
                if tick_at != 0 && now_ms() >= tick_at {
                    if let Err(exit) = host.tick() {
                        println!("{}", exit.why);
                        return exit.code;
                    }
                    tick_at = deadline(host.timeout_ms());
                    settle(&mut windows, &mut edits, &mut relay, &mut host);
                }
            }
        }
        // A read of the machine that is due is answered, and what the app drew
        // for the sample is shown.
        if let Some(source) = source.as_mut()
            && source.pump(&mut host, now_ms())
        {
            settle(&mut windows, &mut edits, &mut relay, &mut host);
        }
        // Likewise a read of the model list.
        if let Some(lister) = lister.as_mut()
            && lister.pump(&mut host, now_ms())
        {
            settle(&mut windows, &mut edits, &mut relay, &mut host);
        }
        // And an app's network requests, each asked, called and answered in
        // turn.
        if let Some(net) = net.as_mut()
            && net.pump(&mut host, now_ms())
        {
            settle(&mut windows, &mut edits, &mut relay, &mut host);
        }
    }
}

/// Feeds the nap what the windows recorded since it was last read: a key,
/// click or action is use, and a window holding the focus keeps the app
/// awake. Read with no window left too: the last one's close is its focus
/// lost.
fn feed_nap(
    windows: &mut Option<ui::Ui>,
    napper: &mut Napper,
    host: &mut Host<SysEnv>,
    name: &str,
) -> Result<(), Exit> {
    let Some(ui) = windows.as_mut() else {
        return Ok(());
    };
    if ui.take_used() {
        napper.nap.used(now_ms());
    }
    if let Some(focused) = ui.take_focused() {
        log_nap(name, napper.focus(host, focused, now_ms())?);
    }
    // Once the napper had the focus, so a woken app still gets its default
    // focus.
    ui.give_focus(host);
    Ok(())
}

/// The shorter of the host's wait (0 is never) and the time until a read is due
/// (at least 1, since 0 would mean never).
fn soonest(wait: u64, due: Option<u64>) -> u64 {
    match due {
        None => wait,
        Some(ms) if wait == 0 => ms.max(1),
        Some(ms) => wait.min(ms.max(1)),
    }
}

/// Whether `request` is [`kabi::live::SHOW`], a trailing newline allowed.
fn is_show(request: &[u8]) -> bool {
    request.strip_suffix(b"\n").unwrap_or(request) == kabi::live::SHOW.as_bytes()
}

/// Whether `request` calls an app row that opens something to be seen: a
/// file opened (`open`, `open-file`) or revealed (`reveal`), as the Files and
/// Editor rows do.
fn opens_a_window(request: &[u8]) -> bool {
    let Ok(text) = core::str::from_utf8(request) else {
        return false;
    };
    let Some(func) = text
        .strip_prefix("kai-call 1\n")
        .and_then(|rest| rest.lines().find_map(|l| l.strip_prefix("func ")))
    else {
        return false;
    };
    matches!(
        func.rsplit_once('#').map(|(_, name)| name),
        Some("open" | "open-file" | "reveal")
    )
}

/// The longest unsaved changes keep the app from napping after the last
/// frame that said so.
const UNSAVED_LEASE_MS: u64 = 30 * 60 * 1000;

/// The longest a line's awaited answer keeps the app from napping.
const AWAIT_LEASE_MS: u64 = 60_000;

/// What the instances did that leaves comphost: the editor's messages go to the
/// edit service and its files to `desktop`, then the windows' frames.
fn settle(
    windows: &mut Option<ui::Ui>,
    edits: &mut Option<editcore::gate::Gate>,
    relay: &mut Option<files::Relay>,
    host: &mut Host<SysEnv>,
) {
    if let Some(gate) = edits.as_mut() {
        edit::pump(host, gate);
    }
    if let Some(relay) = relay.as_mut() {
        relay.pump(host);
    }
    if let Some(ui) = windows.as_mut() {
        ui.pump(host);
    }
}

/// After a suspend or a resume (P3 task 11), the heap in use before and after
/// joins the reply and the log, so what the instance held is seen to go.
fn note_heap(reply: &mut Vec<u8>, before: u64) {
    let moved = [b"ok suspended ".as_slice(), b"ok resumed ".as_slice()];
    if !moved.iter().any(|ok| reply.starts_with(ok)) {
        return;
    }
    let (before, after) = (before / 1024, user::heap_bytes() / 1024);
    let note = alloc::format!("; heap {before} KiB -> {after} KiB");
    reply.extend_from_slice(note.as_bytes());
    println!("{}", core::str::from_utf8(reply).unwrap_or(""));
}

fn now_ms() -> u64 {
    sys::time_ns() / 1_000_000
}

/// When a wait of `ms` started now ends; 0 for none.
fn deadline(ms: u64) -> u64 {
    if ms == 0 { 0 } else { now_ms() + ms }
}

/// The nap's log lines.
fn log_nap(name: &str, napped: Option<Napped>) {
    match napped {
        Some(Napped::Napped) => {
            // What the heap kept for reuse goes back too: the app draws nothing now.
            user::heap_trim();
            println!("comphost: {name} napped, unused");
        }
        Some(Napped::Woke(reply)) => println!(
            "comphost: woke from its nap: {}",
            alloc::string::String::from_utf8_lossy(&reply)
        ),
        None => {}
    }
}

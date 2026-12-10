//! HD Audio (ADR 0007's audio row, v0.3) through the host-tested `hda` crate,
//! on the kernel's `devkit` host until `audiod` takes it (after S07-1). Each
//! controller is reset at boot and its first codec's output path opened, which
//! is silent; the tone plays only under `test=hda` or `hda=tone`, since on a
//! real PC it would sound from the speakers at every boot. A controller with
//! MSI interrupts at each buffer's end (ADR 0007 section 4: the handler only
//! acknowledges and counts); one without is polled.
//!
//! Jack detection (plan 6 M-4): each codec's headphone jacks are found once
//! the output is open ([`hda::Jacks`]). A controller with a jack that
//! switches stays running, silent, and a kernel thread services its jacks
//! every [`JACK_ROUND_MS`]: a plug moves the sound to the headphones and
//! quiets the speakers, an unplug moves it back, each logged once. One with
//! none is stopped, as before, and only a controller whose jacks are
//! serviced passes on unsolicited responses. A round that fails is tried
//! again, its rings started again if a command went unanswered and the
//! codec's vendor and node count read back; after [`hda::JACK_TRIES`] in a
//! row that controller's jacks are left as they are, logged once, its
//! unsolicited responses turned off, and one kept for its jacks alone is
//! stopped and let go ([`hda::JackService`]). The stream, if it plays, goes
//! on. Before power-off and reset, [`shutdown`] stops every controller left
//! running.

use crate::devhost::KernelHost;
use crate::{hpet, log};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use devkit::{Host, Mmio};
use hda::regs::{SD_STS, SD_STS_CLEAR, sd};
use hda::verb::{Device, Kind};
use hda::{Controller, JACK_TRIES, JackService, Jacks, Opened, Round, Route, Tone};
use spin::{Mutex, Once};

/// An HD Audio controller the PCI probe found, BAR0 assigned by firmware.
pub struct Function {
    /// Where it sits on the bus, for log lines.
    pub name: String,
    pub bar: u64,
    pub bar_len: u64,
    /// Its MSI vector, delivered to the boot CPU; `None` to be polled.
    pub vector: Option<u8>,
}

/// BAR0 bytes mapped at most: the global registers, the rings' and every
/// stream descriptor of a controller with up to 30 streams fit in 4 KiB;
/// ICH6's BAR is 16 KiB.
const BAR_MAP_BYTES: u64 = 0x4000;

type KernelController = Controller<KernelHost, Mmio>;

/// How often the jacks are serviced: the debounce confirms a plug on the
/// round after the one that first read it, so within half a second.
pub const JACK_ROUND_MS: u64 = 250;
/// How long [`shutdown`] waits for the running controllers, which a round of
/// jack service holds while it services each in turn. For each, after a
/// command went unanswered, the rings are started again first: their waits,
/// the 10 ms before the first read back for an answer held, then the two
/// read backs (the vendor, then NODE_COUNT), each with the 10 ms after it
/// for a late answer, up to about 350 ms for the worst restart (about 341 ms
/// by the model: an unanswered NODE_COUNT read, then the rings stop). Then come a few dozen commands, each answered
/// within 10 ms or the round ends (its rings' stop waited up to 100 ms).
/// Past the wait, [`shutdown`] says so and stops none.
const SHUTDOWN_WAIT_NS: u64 = 1_000_000_000;

/// A controller left running: the one playing the tone, and each one whose
/// jacks switch.
struct Running {
    name: String,
    controller: KernelController,
    /// The tone it plays, and its buffer's length.
    tone: Option<Tone>,
    /// Its jacks, while they are serviced, and the rounds failed in a row.
    jacks: Option<JackService>,
}

impl Running {
    /// `controller`, left running for its tone or its jacks or both. Its
    /// jack service learns whether a tone plays from `tone` itself, here
    /// alone: giving up stops a controller kept for its jacks alone, and
    /// leaves one playing the tone running.
    fn new(
        name: &str,
        controller: KernelController,
        tone: Option<Tone>,
        jacks: Option<Jacks>,
    ) -> Running {
        let jacks = jacks.map(|jacks| JackService::new(jacks, tone.is_some()));
        Running {
            name: String::from(name),
            controller,
            tone,
            jacks,
        }
    }
}

static RUNNING: Mutex<Vec<Running>> = Mutex::new(Vec::new());
/// Set by [`shutdown`]: the jack service ends at its next round.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// Where the playing stream's status register is, for the interrupt handler
/// to acknowledge a buffer completion: set once, before the stream starts,
/// and read by the handler without a lock.
static STATUS: Once<Status> = Once::new();

/// The register window and the status register's offset in it.
struct Status(Mmio, u64);

// SAFETY: the handler only writes one status byte through `&self` (a
// volatile write to device memory); the window is mapped for good, and
// nothing else writes that register while the stream runs.
unsafe impl Sync for Status {}
/// MSI interrupts taken, for the self-test.
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);

/// Opens each controller's output path and, under `test=hda` or `hda=tone`,
/// plays the tone on the first that opens. A controller that fails is logged,
/// and the kernel runs on without it.
pub fn init(functions: Vec<Function>, cmdline: &str) {
    let tone = cmdline
        .split_whitespace()
        .any(|w| w == "test=hda" || w == "hda=tone");
    for function in functions {
        let wanted = tone && !RUNNING.lock().iter().any(|r| r.tone.is_some());
        match start(&function, wanted) {
            Ok(Some(running)) => RUNNING.lock().push(running),
            Ok(None) => {}
            Err(why) => log!("hda: {}: {why:?}", function.name),
        }
    }
    if RUNNING.lock().iter().any(|r| r.jacks.is_some())
        && let Err(why) = crate::threads::spawn("hda-jacks", service, 0)
    {
        log!("hda: the jack service did not start: {why}");
    }
}

/// The jacks of each running controller, a round every [`JACK_ROUND_MS`],
/// until none is left to service or [`shutdown`] begins.
fn service(_: usize) {
    loop {
        crate::threads::sleep_ms(JACK_ROUND_MS);
        let mut running = RUNNING.lock();
        if STOPPING.load(Ordering::Relaxed) {
            return;
        }
        for r in running.iter_mut() {
            let Some(jacks) = r.jacks.as_mut() else {
                continue;
            };
            match jacks.round(&mut r.controller) {
                Round::Ran(Some(Route::Headphones)) => log!(
                    "hda: {}: headphones plugged in; the sound goes to them",
                    r.name
                ),
                Round::Ran(Some(Route::Speakers)) => log!(
                    "hda: {}: headphones unplugged; the sound goes to the speakers",
                    r.name
                ),
                Round::Ran(None) | Round::Failed(_) => {}
                Round::GaveUp { why, stopped } => {
                    log!(
                        "hda: {}: jack service stopped after {JACK_TRIES} failed rounds in a row: {why:?}",
                        r.name
                    );
                    // Kept for its jacks alone, it was stopped, as one with
                    // none is.
                    if let Some(Err(why)) = stopped {
                        log!("hda: {}: stopping: {why:?}", r.name);
                    }
                    r.jacks = None;
                }
            }
        }
        // One kept for its jacks alone, stopped above, is let go.
        running.retain(|r| r.tone.is_some() || r.jacks.is_some());
        if running.iter().all(|r| r.jacks.is_none()) {
            return;
        }
    }
}

/// Stops every controller left running before the machine is turned off or
/// reset (`efi::power_off_after_calls`, `efi::reset`, `efi::reset_after_calls`,
/// each before it turns interrupts off; not the fault path's
/// `efi::reset_after_fault`): its unsolicited responses, then its stream and
/// its rings, so no buffer read or RIRB entry (a plug between ResetSystem and
/// the firmware's reset of the controller) reaches memory that is no longer
/// the kernel's. The jack service ends at its next round. One line each:
/// "hda: shutdown of <controller>: ...". A second call finds nothing left.
pub fn shutdown() {
    STOPPING.store(true, Ordering::Relaxed);
    // Taken with interrupts on, so a round preempted on this CPU runs on and
    // lets go.
    let until = hpet::nanos() + SHUTDOWN_WAIT_NS;
    let mut running = loop {
        if let Some(held) = RUNNING.try_lock() {
            break held;
        }
        if hpet::nanos() > until {
            log!("hda: shutdown: the controllers are held elsewhere; not stopped");
            return;
        }
        core::hint::spin_loop();
    };
    for mut r in running.drain(..) {
        // Off first, however the stop goes: a controller that ignores RUN
        // would otherwise still write a plug's response after ResetSystem.
        r.controller.disable_unsolicited();
        match r.controller.stop() {
            Ok(()) => log!("hda: shutdown of {}: stopped, no DMA left running", r.name),
            Err(why) => log!("hda: shutdown of {}: {why:?}", r.name),
        }
    }
}

/// Finds the open codec's jacks, logs them, and keeps them if any switch.
fn jacks(name: &str, controller: &mut KernelController, opened: &Opened) -> Option<Jacks> {
    let (jacks, _) = match controller.jacks(opened) {
        Ok(found) => found,
        Err(why) => {
            log!("hda: {name}: jacks: {why:?}");
            controller.disable_unsolicited();
            return None;
        }
    };
    let sensed = jacks.pins().iter().filter(|p| p.sensed).count();
    log!(
        "hda: {name}: jacks: {} pins kept, {sensed} sensed, {} unreachable, {} skipped",
        jacks.pins().len(),
        jacks.unreachable,
        jacks.skipped
    );
    if !jacks.switches() {
        log!("hda: {name}: no headphone jack switches; the output stays where it is");
        // Nothing to service: the codec's unsolicited responses are not
        // passed on.
        controller.disable_unsolicited();
        return None;
    }
    log!(
        "hda: {name}: jacks serviced every {JACK_ROUND_MS} ms; the sound goes to the speakers until headphones are plugged in"
    );
    Some(jacks)
}

fn start(function: &Function, tone: bool) -> Result<Option<Running>, hda::Error> {
    let mut host = KernelHost::new((function.bar, function.bar_len), function.vector);
    let regs = host
        .mmio(0, 0, function.bar_len.min(BAR_MAP_BYTES))
        .map_err(hda::Error::Dma)?;
    let mut controller = Controller::new(host, regs);
    let opened = controller.open()?;
    describe(&function.name, function.vector, &opened);
    if !tone {
        let jacks = jacks(&function.name, &mut controller, &opened);
        log!(
            "hda: {}: the output is open and silent (test=hda or hda=tone plays a tone)",
            function.name
        );
        if let Some(jacks) = jacks {
            // Kept running for its jacks: the rings only, no stream.
            let running = Running::new(&function.name, controller, None, Some(jacks));
            return Ok(Some(running));
        }
        // Stopped, no DMA left pointed at memory; the controller is dropped.
        if let Err(why) = controller.stop() {
            log!("hda: {}: stopping: {why:?}", function.name);
        }
        return Ok(None);
    }
    controller.set_interrupts(function.vector.is_some());
    if function.vector.is_some() {
        let stream = match controller.output_stream() {
            Ok(stream) => stream,
            Err(why) => {
                // Opened, so the rings run: stop them before giving up.
                let _ = controller.stop();
                return Err(why);
            }
        };
        STATUS.call_once(|| Status(regs, sd(stream, SD_STS)));
    }
    let tone = controller.start_tone(&opened)?;
    log!(
        "hda: {}: a 375 Hz tone queued on output stream {}: {} Hz, {}-bit, {} channels, a {}-byte cyclic buffer",
        function.name,
        tone.stream,
        tone.format.rate(),
        tone.format.bits,
        tone.format.channels,
        tone.buffer
    );
    // After the tone is queued, so the tone's path is as it was; the jacks
    // then move it between headphones and speakers like any other.
    let jacks = jacks(&function.name, &mut controller, &opened);
    let running = Running::new(&function.name, controller, Some(tone), jacks);
    Ok(Some(running))
}

/// The controller, the codec and the output path, one line each.
fn describe(name: &str, vector: Option<u8>, opened: &Opened) {
    let interrupts = match vector {
        Some(vector) => format!("interrupts on MSI vector {vector:#x}"),
        None => String::from("polled"),
    };
    let (major, minor) = opened.version;
    log!(
        "hda: {name}: HD Audio {major}.{minor}, codecs {:#06x}, {interrupts}",
        opened.codecs
    );
    let group = opened.group;
    log!(
        "hda: {name}: codec {}, vendor {:08x}, audio function group at node {} (nodes {} to {})",
        opened.codec,
        opened.vendor,
        group.nid,
        group.first,
        u16::from(group.first) + u16::from(group.count).saturating_sub(1)
    );
    let mut path = String::new();
    for (i, hop) in opened.path.hops().iter().enumerate() {
        if i > 0 {
            path.push_str(" -> ");
        }
        let kind = match hop.kind {
            Kind::Pin => "pin",
            Kind::Mixer => "mixer",
            Kind::Selector => "selector",
            Kind::Output => "DAC",
            _ => "widget",
        };
        path.push_str(&format!("{kind} {}", hop.nid));
        if i == 0 {
            let device = match opened.path.device {
                Device::LineOut => "line out",
                Device::Speaker => "speaker",
                Device::HeadphoneOut => "headphones",
                Device::Other(_) => "other",
            };
            path.push_str(&format!(" ({device})"));
        }
    }
    log!("hda: {name}: output path {path}");
}

/// The playing stream's buffer completion: acknowledged and counted. Driver
/// work never runs here (ADR 0007 section 4).
pub fn on_interrupt() -> Option<usize> {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    if let Some(Status(regs, at)) = STATUS.get() {
        // Write 1 to clear: the completion, and any FIFO or descriptor error.
        regs.write8(*at, SD_STS_CLEAR);
    }
    None
}

/// v0.3 self-test: the tone's stream runs, so its position in the buffer
/// moves; with MSI, its buffer completions interrupt too.
pub fn self_test() -> Result<(), &'static str> {
    const TIMEOUT_NS: u64 = 30_000_000_000;
    let start = hpet::nanos();
    let mut seen: Vec<u32> = Vec::new();
    let msi = STATUS.get().is_some();
    let buffer = loop {
        let (position, buffer) = {
            let running = RUNNING.lock();
            let (controller, tone) = running
                .iter()
                .find_map(|r| Some((&r.controller, r.tone.as_ref()?)))
                .ok_or("hda: no tone is playing")?;
            (
                controller.position().ok_or("hda: no stream is running")?,
                tone.buffer,
            )
        };
        if seen.last() != Some(&position) {
            seen.push(position);
        }
        let interrupted = !msi || INTERRUPTS.load(Ordering::Relaxed) >= 2;
        if seen.len() >= 3 && interrupted {
            break buffer;
        }
        if hpet::nanos().wrapping_sub(start) > TIMEOUT_NS {
            return Err(match seen.len() >= 3 {
                true => "hda: the stream moved but no buffer interrupt came within 30 s",
                false => "hda: the stream position did not move within 30 s",
            });
        }
        let pause = hpet::nanos();
        while hpet::nanos().wrapping_sub(pause) < 1_000_000 {
            core::hint::spin_loop();
        }
    };
    log!(
        "hda: the stream position moved: {}, {}, {} of {buffer} bytes",
        seen[0],
        seen[1],
        seen[2]
    );
    if msi {
        log!(
            "hda: {} buffer interrupts on MSI",
            INTERRUPTS.load(Ordering::Relaxed)
        );
    }
    Ok(())
}

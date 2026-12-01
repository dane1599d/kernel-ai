//! The model: the file on the `kai-model` disk, held in memory for the `llm`
//! service.
//!
//! At boot, before the process page budget is set, the kernel copies the disk into
//! 2 MiB runs of physically contiguous, 2 MiB-aligned frames that belong to no
//! process and are never freed, so they count against no quota and survive every
//! restart of `llm`. It checks only the GGUF magic and version; ring 3 parses
//! everything else, as untrusted input. The heap holds one u32 per run (2,560 for a
//! 5 GiB model), and everything past the file in the last run is zeroed, since
//! ring 3 can read the whole run.
//!
//! The kernel also builds, once, the page tables of the model's window (`window`):
//! a PDPT and one directory per GiB mapping each run as one 2 MiB page, read-only
//! and no-execute at every level. MODEL_MAP links that PDPT into the caller's PML4
//! slot at `kabi::layout::MODEL_BASE` with one write; teardown unlinks it before
//! freeing the process's tables, and never frees it, so a restarted llm maps the
//! model at once and takes no frame for it.

#[path = "model/fill.rs"]
pub mod fill;
#[path = "model/progress.rs"]
mod progress;
#[path = "model/window.rs"]
pub mod window;

use crate::block::{self, Device};
use crate::{hpet, log, memory, process};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use kabi::Error;
use kabi::model::{Attached, HeaderError};
use mm::PAGE_SIZE;
use mm::dma::{SECTOR, sectors_for};
use mm::window::{RUN_BYTES, RUN_FRAMES, runs_for};
use spin::Once;

/// The one service, and program, that may map the model.
pub const HOLDER: &str = kabi::model::HOLDER;
/// Pages the llm service gets besides the engine's.
pub const HOLDER_PAGES: u64 = 1024;

/// Pages the llm service gets with a model loaded: its own, its workers' stacks
/// and the engine's KV cache and tokenizer. The model's window is the kernel's.
pub const fn holder_pages() -> u64 {
    HOLDER_PAGES + kabi::thread::POOL_PAGES + kabi::model::ENGINE_PAGES
}

// What the plan line grants llm, its pool at its largest too, must fit what its
// holder may hold.
const _: () =
    assert!(holder_pages() + kabi::model::POOL_MAX_PAGES <= kabi::model::MAX_PAGES_HOLDER);

/// Pages the default plan's other services ask for, with room to spare.
const OTHER_SERVICES_PAGES: u64 = kabi::plan::system::OTHER_SERVICES_PAGES;

/// Frames that must stay free after copying the model. Processes may hold half of
/// what is free, so twice what llm and the other services ask for.
const RESERVE_FRAMES: u64 = 2 * (OTHER_SERVICES_PAGES + holder_pages());

// `kabi::model::guest_mib`, which Models and xtask size machines by, is built
// from the same check: the reserve, the holder's pages and the frames a model
// is copied into must be the kernel's (a catalog model's sizes, and the most).
const _: () = assert!(
    RESERVE_FRAMES == kabi::model::RESERVE_FRAMES
        && HOLDER_PAGES == kabi::model::HOLDER_PAGES
        && holder_pages() == kabi::model::holder_pages()
);
const _: () = {
    let lens = [
        1,
        639_446_688,
        1_107_409_472,
        2_497_281_120,
        kabi::layout::MODEL_MAX,
    ];
    let mut i = 0;
    while i < lens.len() {
        let runs = runs_for(lens[i]);
        assert!(
            runs * RUN_FRAMES + mm::window::table_frames(runs)
                == kabi::model::model_frames(lens[i])
        );
        i += 1;
    }
};

/// The pages llm is granted for its pool of agents' snapshots (ADR 0013 section
/// 2, F4), worked out as its plan line is written: a share of the frames free
/// past [`RESERVE_FRAMES`], up to 512 MiB (`kabi::model::pool_pages`). With no
/// model copied yet (one the model store will fill), none: the frames free now
/// would count the model's own. The grant is a ceiling on what llm commits,
/// not frames taken: llm commits a snapshot's pages as it keeps one and gives
/// them back when it lets it go, wiped first, and every page committed again
/// is mapped zeroed (MEM_COMMIT), so no one is handed a forgotten state.
pub fn pool_pages() -> u64 {
    if get().is_none() {
        return 0;
    }
    let free = crate::memory::with(|m| m.free_frames());
    kabi::model::pool_pages(free, RESERVE_FRAMES)
}

pub struct Model {
    len: u64,
    /// First frame number of each run, in file order; run `k` holds bytes
    /// `k * 2 MiB` onwards.
    runs: Vec<u32>,
}

static MODEL: Once<Model> = Once::new();
/// The loaded model's SHA-256 as the boot names it (`model_sha256=`, which
/// xtask checked the download against); not hashed again here.
static SHA256: Once<[u8; 32]> = Once::new();

/// The loaded model's SHA-256 as the boot names it, for llm's KV files (S10-3).
pub fn sha256() -> Option<&'static [u8; 32]> {
    MODEL.get().and(SHA256.get())
}
/// The window's PDPT, once built: what MODEL_MAP links.
static WINDOW: Once<window::Window> = Once::new();
/// Test only (`bigmap`): a longer window MODEL_MAP links instead.
static TEST_WINDOW: Once<window::Window> = Once::new();
/// Why an attached `kai-model` disk was not kept, for `:model`.
static REJECTED: Once<String> = Once::new();
/// Copies made from the disk, and MODEL_MAP calls that linked the window, so a test
/// can tell a restarted llm remapped the copy rather than having it made again.
static LOADS: AtomicU64 = AtomicU64::new(0);
static MAPS: AtomicU64 = AtomicU64::new(0);

/// The loaded model, if the boot found one.
pub fn get() -> Option<&'static Model> {
    MODEL.get()
}

/// How many times the model was copied from the disk: at most once a boot.
pub fn loads() -> u64 {
    LOADS.load(Ordering::SeqCst)
}

/// Why the boot did not keep the `kai-model` disk it found, if it found one.
pub fn rejected() -> Option<&'static str> {
    REJECTED.get().map(String::as_str)
}

/// How many MODEL_MAP calls linked the window.
pub fn maps() -> u64 {
    MAPS.load(Ordering::SeqCst)
}

impl Model {
    /// Length of the file in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Physical address of each run, in file order.
    pub fn runs(&self) -> impl Iterator<Item = u64> + '_ {
        self.runs.iter().map(|&frame| u64::from(frame) * PAGE_SIZE)
    }

    /// Physical address of each 4 KiB page of every run, in file order.
    pub fn frames(&self) -> impl Iterator<Item = u64> + '_ {
        self.runs()
            .flat_map(|run| (0..RUN_FRAMES).map(move |page| run + page * PAGE_SIZE))
    }

    /// The physical address of run `k`.
    pub fn run(&self, k: u64) -> u64 {
        u64::from(self.runs[k as usize]) * PAGE_SIZE
    }

    /// Runs the model takes.
    pub fn run_count(&self) -> u64 {
        self.runs.len() as u64
    }
}

/// Checks the window's tables still hold exactly what was built.
pub fn check_window() -> Result<(), &'static str> {
    let (Some(model), Some(built)) = (MODEL.get(), WINDOW.get()) else {
        return Err("model: no window to check");
    };
    window::check(built, model.run_count(), |k| model.run(k))
}

/// The boot module that holds the model in place of the `kai-model` disk.
pub const MODULE: &str = "kai.model";

/// Where the model comes from.
enum Source<'a> {
    Disk(&'a mut dyn Device),
    /// A boot module, which Limine read before the kernel started: the icount boots
    /// use it, since a disk's reads complete at host-timed moments and leave the
    /// kernel's state different from boot to boot (`xtask tune observe`).
    Module(&'static [u8]),
}

impl Source<'_> {
    fn name(&self) -> &'static str {
        match self {
            Source::Disk(_) => "the kai-model disk",
            Source::Module(_) => "the boot module kai.model",
        }
    }

    /// The file's length, given what the command line says.
    fn len(&self, attached: Option<u64>) -> Result<u64, String> {
        match self {
            Source::Disk(disk) => {
                let sectors = disk.sectors();
                // QEMU rounds the file up to whole sectors; model_len= says where it
                // ends. On a disk of 4 KiB blocks the file is padded to whole blocks.
                let block = disk.block_sectors();
                match attached {
                    Some(len) if sectors_for(len).next_multiple_of(block) == sectors => Ok(len),
                    Some(len) => Err(format!(
                        "model_len={len} does not fit a disk of {sectors} sectors"
                    )),
                    None => Ok(sectors.checked_mul(SECTOR).ok_or("the disk is too large")?),
                }
            }
            Source::Module(bytes) => match attached {
                Some(len) if len != bytes.len() as u64 => Err(format!(
                    "model_len={len} is not the module's {} bytes",
                    bytes.len()
                )),
                _ => Ok(bytes.len() as u64),
            },
        }
    }

    /// The file's first sector, or less.
    fn head(&mut self) -> Result<Vec<u8>, String> {
        match self {
            Source::Disk(disk) => Ok(disk.read(0, 1)?.to_vec()),
            Source::Module(bytes) => Ok(bytes[..bytes.len().min(SECTOR as usize)].to_vec()),
        }
    }

    /// Hands `f` the file in pieces of at most 512 KiB, each starting on a page.
    fn stream(
        &mut self,
        len: u64,
        mut f: impl FnMut(u64, &[u8]) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        match self {
            Source::Disk(disk) => block::stream(*disk, len, f),
            Source::Module(bytes) => {
                let len = usize::try_from(len).map_err(|_| "the module is too large")?;
                for (n, piece) in bytes[..len].chunks(512 * 1024).enumerate() {
                    f(n as u64 * 512 * 1024, piece)?;
                }
                Ok(())
            }
        }
    }
}

/// The `kai.model` file on the boot drive (in `kai.bundle`), if there is one.
fn boot_module() -> Option<&'static [u8]> {
    crate::bootfiles::find(MODULE)
}

/// Copies the model into memory and builds its window: from the `kai.model` boot
/// module if there is one, or else the `kai-model` disk, if it holds a GGUF file.
/// Anything else is logged and ignored: the system runs without a model.
pub fn load(cmdline: &str) {
    let attached = Attached::from_cmdline(cmdline);
    if let Some(sha) = attached.sha256 {
        SHA256.call_once(|| sha);
    }
    let started = hpet::nanos();
    let found = match boot_module() {
        Some(bytes) => Some((
            Source::Module(bytes).name(),
            copy(Source::Module(bytes), attached.len),
        )),
        None => block::with_model_disk(|disk| {
            let source = Source::Disk(disk);
            (source.name(), copy(source, attached.len))
        }),
    };
    let Some((from, copied)) = found else {
        // No boot module and no disk: the model store's, if kai-data names one
        // (P2 task 10). `fs` fills it once it has mounted.
        if let Some(hint) = fill::hint() {
            match fill::reserve(hint) {
                Ok(()) => log!(
                    "model: {} bytes reserved for the model store's model; fs fills them",
                    hint.len
                ),
                Err(why) => {
                    log!("model: {why}; the model store's model is ignored");
                    reject(why);
                }
            }
        }
        return;
    };
    match copied {
        Ok(model) => {
            let (len, runs) = (model.len, model.runs.len() as u64);
            if publish(model, from, None).is_ok() {
                log!(
                    "model: {len} bytes of GGUF v3 copied from {from} into {runs} runs of 2 MiB in {} ms; window of {} page tables",
                    (hpet::nanos() - started) / 1_000_000,
                    mm::window::table_frames(runs)
                );
            }
        }
        Err(why) => {
            log!("model: {why}; {from} is ignored");
            reject(why);
        }
    }
}

/// Builds `model`'s window and makes it the boot's model, once; frees it if
/// the window cannot be built. `sha256` names it when the command line did not.
fn publish(model: Model, from: &str, sha256: Option<[u8; 32]>) -> Result<(), &'static str> {
    match window::build(model.runs.len() as u64, |k| model.run(k)) {
        Ok(built) => {
            if let Some(sha) = sha256 {
                SHA256.call_once(|| sha);
            }
            WINDOW.call_once(|| built);
            MODEL.call_once(|| model);
            LOADS.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        Err(why) => {
            log!("model: {why}; {from} is ignored");
            free_runs(&model.runs);
            reject(String::from(why));
            Err(why)
        }
    }
}

/// Says what the boot took of the RAM before the model's check, with `free`
/// frames left, against `kabi::model::GUEST_BOOT_MIB`, which `guest_mib`
/// counts on: past it, Models says a model fits that this boot would refuse.
fn said_boot(free: u64) {
    let took = memory::ram_frames().saturating_sub(free) / 256;
    let most = kabi::model::GUEST_BOOT_MIB;
    log!(
        "model: the boot took {took} MiB of RAM before the model's check (guest_mib counts {most})"
    );
    if took > most {
        log!("model: the boot outgrew kabi::model::GUEST_BOOT_MIB: {took} MiB past {most}");
    }
}

/// Notes why the boot's model was not kept, for `:model`.
fn reject(why: String) {
    REJECTED.call_once(|| why);
}

fn free_runs(runs: &[u32]) {
    memory::with(|m| {
        for &frame in runs {
            let _ = m.free_contiguous(u64::from(frame) * PAGE_SIZE, RUN_FRAMES);
        }
    });
}

fn copy(mut source: Source, attached: Option<u64>) -> Result<Model, String> {
    let len = source.len(attached)?;
    if len == 0 || len > kabi::layout::MODEL_MAX {
        return Err(format!("{len} bytes is no size for a model"));
    }
    let first = source.head()?;
    let head = &first[..first.len().min(usize::try_from(len).unwrap_or(usize::MAX))];
    match kabi::model::check_header(head) {
        Ok(()) => {}
        Err(HeaderError::Short) => return Err(String::from("too short for a GGUF header")),
        Err(HeaderError::NoMagic) => return Err(String::from("no GGUF magic")),
        Err(HeaderError::Version(version)) => {
            return Err(format!(
                "GGUF version {version}, not {}",
                kabi::model::VERSION
            ));
        }
    }
    let runs = runs_for(len);
    let needed = runs * RUN_FRAMES + mm::window::table_frames(runs);
    let free = memory::with(|m| m.free_frames());
    said_boot(free);
    if needed.saturating_add(RESERVE_FRAMES) > free {
        return Err(format!(
            "{} MiB do not fit in {} MiB of free memory with {} MiB left for the services",
            needed / 256,
            free / 256,
            RESERVE_FRAMES / 256
        ));
    }
    let count = usize::try_from(runs).map_err(|_| "too many runs")?;
    let mut list: Vec<u32> = Vec::new();
    list.try_reserve_exact(count)
        .map_err(|_| "no kernel heap for the run list")?;
    let hhdm = memory::hhdm();
    // Where the next piece of the file goes: its offset in the file.
    let mut offset: u64 = 0;
    let mut progress = progress::Progress::new(len);
    let copied = source.stream(len, |_, bytes| {
        let started = hpet::nanos();
        // Pieces are a power of two of sectors (`dma::step`), at most 512 KiB, read
        // from file offset 0, so a piece never crosses a 2 MiB run.
        if offset.is_multiple_of(RUN_BYTES) {
            let phys = memory::with(|m| m.allocate_aligned(RUN_FRAMES, RUN_FRAMES))
                .ok_or("no 2 MiB run of free memory")?;
            let Ok(frame) = u32::try_from(phys / PAGE_SIZE) else {
                memory::with(|m| m.free_contiguous(phys, RUN_FRAMES)).ok();
                return Err("a run above 16 TiB");
            };
            list.push(frame);
        }
        let run = u64::from(*list.last().ok_or("no run")?) * PAGE_SIZE;
        let at = offset % RUN_BYTES;
        if at + bytes.len() as u64 > RUN_BYTES {
            return Err("a disk read crossed a 2 MiB run");
        }
        // SAFETY: the run was allocated for the model alone and the direct map covers
        // it; the copy stays inside it.
        unsafe {
            core::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (hhdm + run + at) as *mut u8,
                bytes.len(),
            )
        };
        offset += bytes.len() as u64;
        progress.piece(offset, hpet::nanos() - started);
        Ok(())
    });
    if let Err(why) = copied {
        free_runs(&list);
        return Err(String::from(why));
    }
    if list.len() != count || offset != len {
        free_runs(&list);
        return Err(String::from("the source did not yield the whole file"));
    }
    // Ring 3 can read the whole last run: no stale memory may follow the file.
    let last = u64::from(list[count - 1]) * PAGE_SIZE;
    let tail = len - (runs - 1) * RUN_BYTES;
    // SAFETY: as above; the zeroing stays inside the last run.
    unsafe {
        core::ptr::write_bytes(
            (hhdm + last + tail) as *mut u8,
            0,
            (RUN_BYTES - tail) as usize,
        )
    };
    Ok(Model { len, runs: list })
}

/// Whether the process in `slot` may map the model: the `llm` service running the
/// `llm` program, which only the supervisor's grant rule lets hold `cap::MODEL`, or
/// a process the kernel started itself with that capability (its tests). The
/// dispatcher checked the capability.
fn may_map(slot: usize) -> bool {
    let me = process::identity(slot);
    (me.name.as_str() == HOLDER && me.program.as_str() == HOLDER) || me.spawner == 0
}

/// The MODEL_MAP call: links the model's window into the calling process and
/// returns the model's length. Takes no frame; calling it again changes nothing.
pub fn map(slot: usize) -> Result<u64, Error> {
    if !may_map(slot) {
        return Err(Error::Permission);
    }
    // The model store's model is reserved but not yet filled: try again soon.
    if fill::pending() {
        return Err(Error::Busy);
    }
    let model = MODEL.get().ok_or(Error::NotFound)?;
    let pdpt = TEST_WINDOW
        .get()
        .or(WINDOW.get())
        .ok_or(Error::NotFound)?
        .pdpt;
    process::link_window(slot, kabi::layout::MODEL_BASE, pdpt)?;
    MAPS.fetch_add(1, Ordering::SeqCst);
    Ok(model.len)
}

/// Test only (`bigmap`): builds a window of `runs` runs, run `k` at physical
/// `source(k)`, with the same builder as the model's, and has MODEL_MAP link it
/// from now on. Once a boot.
pub fn use_test_window(runs: u64, source: impl Fn(u64) -> u64) -> Result<(), &'static str> {
    if TEST_WINDOW.get().is_some() {
        return Err("model: the test window is built already");
    }
    let built = window::build(runs, source)?;
    TEST_WINDOW.call_once(|| built);
    Ok(())
}

/// Test only: checks the test window's tables still hold exactly what was built.
pub fn check_test_window(runs: u64, source: impl Fn(u64) -> u64) -> Result<(), &'static str> {
    let built = TEST_WINDOW.get().ok_or("model: no test window")?;
    window::check(built, runs, source)
}

// One call is one request to the disk, so it must fit a disk's staging buffer.
const _: () = assert!(kabi::model::KV_IO_BYTES <= crate::virtio::blk::STAGING_BYTES as u64);
const _: () = assert!(kabi::model::KV_IO_BYTES <= crate::nvme::STAGING_BYTES);

/// **Interim** (S10-3; removed at P2 task 10, when the KV files move to
/// `/system/models/cache/`): MODEL_KV_LOAD (`flush` is `None`) and
/// MODEL_KV_SAVE. Moves `len` bytes between the caller's `buf` and byte `offset`
/// of KV region `region` of the `kai-cache` partition. Only the model's holder
/// may, and `kabi::model::kv_extent` bounds the call: whole sectors, `len` at
/// most `kabi::model::KV_IO_BYTES`, inside the region, a slot region only on a
/// partition that holds every slot region, and the spill region on its own end.
/// The caller's memory is copied outside the disk's lock.
pub fn kv_io(
    slot: usize,
    region: u64,
    offset: u64,
    buf: u64,
    len: u64,
    flush: Option<bool>,
) -> Result<u64, Error> {
    use kabi::model::{KV_SECTOR, kv_extent};
    if !may_map(slot) {
        return Err(Error::Permission);
    }
    // The call's own bounds first, on a partition big enough for any region;
    // the partition's own after, under its lock.
    if kv_extent(region, offset, len, u64::MAX).is_none() {
        return Err(Error::Invalid);
    }
    let mut bytes = alloc::vec![0u8; len as usize];
    if flush.is_some() {
        process::uaccess::copy_from_user(slot, buf, &mut bytes)?;
    }
    let done = block::with_partition(diskmap::KAI_CACHE_TYPE, |part| {
        let partition = part.sectors().saturating_mul(KV_SECTOR);
        let Some(at) = kv_extent(region, offset, len, partition) else {
            return Err(Error::NotFound);
        };
        let first = at / KV_SECTOR;
        let failed = |_| Error::Unavailable;
        match flush {
            None => bytes.copy_from_slice(part.read(first, len / KV_SECTOR).map_err(failed)?),
            Some(_) if part.read_only() => return Err(Error::Permission),
            Some(flush) => {
                part.write(first, &bytes).map_err(failed)?;
                if flush {
                    part.flush().map_err(failed)?;
                }
            }
        }
        Ok(())
    });
    done.ok_or(Error::NotFound)??;
    if flush.is_none() {
        process::uaccess::copy_to_user(slot, buf, &bytes)?;
    }
    Ok(len)
}

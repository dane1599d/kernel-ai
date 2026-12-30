//! The model disk, as the kernel, ring 3 and xtask all see it: its serial, what
//! xtask tells the kernel about the file behind it, the kernel's whole check of
//! that file, the page tables its mapping takes, and the hash each side computes
//! over its bytes, so a test can tell the guest read exactly the file the host
//! attached.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The virtio-blk serial (device ID) of the disk holding the model file.
pub const SERIAL: &str = "kai-model";
/// The magic every GGUF file starts with.
pub const MAGIC: [u8; 4] = *b"GGUF";

/// Serials that give a disk another role, so it is never taken for the model
/// by its content (K, 2026-10-30): the update disk, the import disk, whose GGUF
/// file is only to be imported, and the data disk.
pub const ROLE_SERIALS: [&str; 3] = [
    crate::update::DISK_SERIAL,
    crate::update::IMPORT_SERIAL,
    crate::fs::DATA_SERIAL,
];

/// Whether the disk with `serial`, whose first sector is `first`, may be the
/// model when no disk has [`SERIAL`]: one that starts with GGUF's magic and has
/// no other role. VirtualBox gives NVMe disks a serial of its own, so there the
/// content is what tells the model disk apart.
pub fn may_be_model(serial: &str, first: &[u8]) -> bool {
    first.starts_with(&MAGIC) && !ROLE_SERIALS.contains(&serial)
}
/// The one GGUF version ring 3's reader takes.
pub const VERSION: u32 = 3;

/// Why the start of a disk is not a model the kernel will hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// Fewer than the 8 bytes of magic and version.
    Short,
    NoMagic,
    Version(u32),
}

/// The start of an `llmreplay` file (M10a): recorded answers the llm service
/// replays, keyed by prompt hash, instead of a model (see `llmproto::tune`).
pub const REPLAY_MAGIC: &[u8] = b"KAIREPLAY1\n";

/// The kernel's whole check of a model file: the GGUF magic and version at the
/// start of `head`, or the replay magic. Everything after them is ring 3's to
/// parse, as untrusted input.
pub fn check_header(head: &[u8]) -> Result<(), HeaderError> {
    if head.starts_with(REPLAY_MAGIC) {
        return Ok(());
    }
    let (Some(magic), Some(version)) = (head.get(..4), head.get(4..8)) else {
        return Err(HeaderError::Short);
    };
    if magic != MAGIC {
        return Err(HeaderError::NoMagic);
    }
    let version = u32::from_le_bytes([version[0], version[1], version[2], version[3]]);
    if version != VERSION {
        return Err(HeaderError::Version(version));
    }
    Ok(())
}

/// Page-table frames of the model's window for `len` bytes (L6): one directory of
/// 2 MiB pages per GiB and the PDPT above them. The kernel builds them once and
/// they count against no process.
pub const fn table_pages(len: u64) -> u64 {
    if len == 0 {
        return 0;
    }
    len.div_ceil(1 << 30) + 1
}

/// Positions of context in each of the llm service's [`KV_SLOTS`] KV slots. The
/// act slot holds the pack and its MODE turn (at most 1,024 tokens), conversation
/// memory (at most 512), the State line (64), a request (160) and a call (256);
/// the script slot holds today's script prompt (1,071 with its template, S10-0),
/// a request and a script answer, and serves `tune`, `ask`, `explain` and
/// `query` (whose prompts budget for 2,048; a `query` evicts the script prompt,
/// so the next script request prefills it again). Two slots, so neither prompt evicts the other
/// (S02-2: one shared slot cost 53-67 s of prefill a request in the guest).
pub const CONTEXT_CAP: usize = 2048;
/// The llm service's KV slots: the act prefix's and the script prompt's.
pub const KV_SLOTS: usize = 2;

/// The length of a model's SHA-256 in hex, as the Models window names the model
/// to switch to (`kai:models` `use-model`, #556) and the shell takes it.
pub const SHA256_HEX: usize = 64;
/// The word a switch from the Models window starts with, before the SHA-256:
/// `use <sha256>`, as the host queues it and the shell reads it.
pub const SWITCH: &str = "use ";

/// Whether `text` is a SHA-256 as the window sends it: exactly
/// [`SHA256_HEX`] lowercase hex digits. The host checks it when the app calls,
/// and the shell again when the switch reaches it.
pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == SHA256_HEX && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
/// Bytes the engine's f16 KV caches may take (L6): [`KV_SLOTS`] slots of
/// [`CONTEXT_CAP`] positions of Qwen3-4B (36 layers of 1,024 keys and 1,024
/// values, 144 KiB a position), 576 MiB; the 0.6B and 1.7B (28 such layers) take
/// 448 MiB. A model that needs more per position gets fewer positions.
pub const KV_BYTES: u64 = 576 << 20;
/// Bytes for everything else the engine sizes from the file: the tokenizer while
/// it is built, the logits, the RoPE table, one prefill block's scratch vectors
/// and the attention heads' scratch. The engine refuses a file whose header says
/// it would need more; Qwen3-4B's is estimated at about 25 MiB.
pub const ENGINE_OTHER_BYTES: u64 = 32 << 20;
/// Pages the llm plan line adds for the engine when a model is loaded.
pub const ENGINE_PAGES: u64 = (KV_BYTES + ENGINE_OTHER_BYTES) / 4096;

/// Pages the llm service gets besides the engine's (the kernel's plan line).
pub const HOLDER_PAGES: u64 = 1024;

/// Pages the llm service gets with a model loaded: its own, its workers' stacks
/// and the engine's KV cache and tokenizer. The model's window is the kernel's.
pub const fn holder_pages() -> u64 {
    HOLDER_PAGES + crate::thread::POOL_PAGES + ENGINE_PAGES
}

/// Frames the kernel keeps free after copying a model, or it refuses the model
/// (`kernel/src/model.rs`, which asserts its own equals this): processes may
/// hold half of what is free, so twice what llm and the other services ask for.
pub const RESERVE_FRAMES: u64 = 2 * (crate::plan::system::OTHER_SERVICES_PAGES + holder_pages());

/// Frames the kernel copies a model file of `len` bytes into: whole 2 MiB runs,
/// and the window's tables, a page directory per 512 runs and the PDPT
/// (`mm::window::table_frames`, which the kernel asserts this matches).
pub const fn model_frames(len: u64) -> u64 {
    let runs = len.div_ceil(2 << 20);
    match runs {
        0 => 0,
        runs => runs * 512 + runs.div_ceil(512) + 1,
    }
}

/// Guest memory with no model, in MiB: [`GUEST_BOOT_MIB`] and a step.
pub const GUEST_BASE_MIB: u64 = GUEST_BOOT_MIB + GUEST_STEP_MIB;
/// A model's share of guest memory is rounded up to a multiple of this, in MiB.
pub const GUEST_STEP_MIB: u64 = 64;
/// The most RAM the boot may take before the kernel copies a model: its
/// image, its boot modules, the loader's tables and its heap. Measured at 325
/// MiB on 2026-12-01 with 29 boot programs (S13-1 run 46661869904: 3830 MiB free
/// of 4155 MiB of RAM at the model's check), so 123 MiB to grow. Every boot with
/// a model says what it took (`model: the boot took N MiB`), and `local-ask`
/// fails once that is more than this.
pub const GUEST_BOOT_MIB: u64 = 448;

/// The guest memory, in MiB, a model file of `len` bytes needs: what the
/// kernel's own check asks to be free (the model's frames and
/// [`RESERVE_FRAMES`]), rounded up to a step, and [`GUEST_BASE_MIB`] for the
/// boot. xtask sizes its VMs by it, and the OS's Models says by it which models
/// this machine can run (P5 task 9), reading the machine's RAM rounded up to a
/// step (`modelchan::fetch::guest_mib_of`): the base's step beyond
/// [`GUEST_BOOT_MIB`] is that rounding, so a machine Models says fits keeps the
/// model. The pool for agents' snapshots is not counted: llm gets one only from
/// what is free past the reserve, and none is fine.
pub const fn guest_mib(len: u64) -> u64 {
    const FRAMES_PER_MIB: u64 = 256;
    let need = (model_frames(len) + RESERVE_FRAMES).div_ceil(FRAMES_PER_MIB);
    GUEST_BASE_MIB + need.next_multiple_of(GUEST_STEP_MIB)
}

/// **Interim** (S10-3; removed at P2 task 10): llm's KV slots saved in the
/// `kai-cache` partition, one fixed region each, as `kai-kv 1` files
/// (`infer::segments`), through MODEL_KV_LOAD and MODEL_KV_SAVE.
pub const KV_REGIONS: u64 = KV_SLOTS as u64;
/// Bytes of one region: room for a full slot's file.
pub const KV_REGION_BYTES: u64 = 320 << 20;
/// The most one MODEL_KV_LOAD or MODEL_KV_SAVE moves, and what llm moves with each:
/// 512 KiB, a disk's whole staging buffer, so one call is one request to the disk. It
/// was 64 KiB; a call costs about 100-130 us before it moves a byte, and S13-1 measured
/// a 139 MiB file's restore and spill round trip 28-30% faster with the bigger call.
pub const KV_IO_BYTES: u64 = 512 << 10;
/// What offsets and lengths come in.
pub const KV_SECTOR: u64 = 512;
/// The spill region (ADR 0013 section 2, agents OS plan F4): preempted agents'
/// `kai-kv 1` files, after the [`KV_REGIONS`] slot regions, to the partition's
/// end. A partition with no room past the slots has none, and its slot regions
/// work as before.
pub const KV_SPILL_REGION: u64 = KV_REGIONS;

/// The spill region's bytes on a `kai-cache` partition of `partition` bytes:
/// whole sectors past the slot regions, 0 when there are none.
pub const fn kv_spill_bytes(partition: u64) -> u64 {
    let rest = partition.saturating_sub(KV_REGIONS * KV_REGION_BYTES);
    rest - rest % KV_SECTOR
}

/// Where `len` bytes at byte `offset` of KV region `region` start on a
/// `kai-cache` partition of `partition` bytes, if a MODEL_KV_LOAD or
/// MODEL_KV_SAVE may move them: whole sectors, at most [`KV_IO_BYTES`], and
/// inside the region. A slot region needs a partition that holds every slot
/// region; the spill region is checked against its own end alone, so a
/// partition too small for it keeps its slots.
pub const fn kv_extent(region: u64, offset: u64, len: u64, partition: u64) -> Option<u64> {
    if len == 0
        || len > KV_IO_BYTES
        || !offset.is_multiple_of(KV_SECTOR)
        || !len.is_multiple_of(KV_SECTOR)
    {
        return None;
    }
    let (base, size) = if region < KV_REGIONS {
        if partition < KV_REGIONS * KV_REGION_BYTES {
            return None;
        }
        (region * KV_REGION_BYTES, KV_REGION_BYTES)
    } else if region == KV_SPILL_REGION {
        (KV_REGIONS * KV_REGION_BYTES, kv_spill_bytes(partition))
    } else {
        return None;
    };
    match offset.checked_add(len) {
        Some(end) if end <= size => Some(base + offset),
        _ => None,
    }
}

/// The one service, and program, that may map the model.
pub const HOLDER: &str = "llm";
/// Most pages the model's holder may be granted: 1,280 MiB, for the engine's
/// two KV slots (608 MiB), a pool of workers, and up to [`POOL_MAX_PAGES`] for
/// agents' answers kept in RAM (ADR 0013 section 2, F4). Every other process
/// keeps the kernel's per-process cap (512 MiB, ADR 0001 D4).
pub const MAX_PAGES_HOLDER: u64 = 192 * 1024 + POOL_MAX_PAGES;

/// The most pages llm's pool of agents' snapshots may be granted: 512 MiB (ADR
/// 0013 question 4, its default).
pub const POOL_MAX_PAGES: u64 = 128 * 1024;
/// The pool takes this share of the frames free past the model's reserve: the
/// rest stays for the admission budget's other processes (apps, a build
/// service's `notes` and `edit`).
pub const POOL_SLACK_SHARE: u64 = 4;

/// The pages llm is granted for its pool when `free` frames are free after the
/// model is copied, of which `reserve` are the model's reserve for the
/// services: a share of what is past the reserve, at most [`POOL_MAX_PAGES`], in
/// whole MiB. None past the reserve is none: the pool is opportunistic, and a
/// machine that runs a model runs it with a pool of 0, as before.
pub const fn pool_pages(free: u64, reserve: u64) -> u64 {
    let share = free.saturating_sub(reserve) / POOL_SLACK_SHARE;
    let pages = if share < POOL_MAX_PAGES {
        share
    } else {
        POOL_MAX_PAGES
    };
    pages / 256 * 256
}

/// The most pages a process named `name` running `program` may be granted:
/// [`MAX_PAGES_HOLDER`] for the holder, `per_process` for anything else.
pub fn max_pages(name: &str, program: &str, per_process: u64) -> u64 {
    match name == HOLDER && program == HOLDER {
        true => MAX_PAGES_HOLDER,
        false => per_process,
    }
}

/// What xtask tells the kernel about the file behind the model disk, on the kernel
/// command line: `model_len=BYTES`, the file's exact length (the disk rounds it up
/// to whole sectors), for test boots `model_fnv=HEX`, its [`Fnv1a`] hash, and for
/// a catalog model `model_sha256=HEX`, the SHA-256 xtask checked it against when
/// it downloaded it. The kernel does not hash the file again; llm keys its KV
/// files by the SHA-256 (S10-3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attached {
    pub len: Option<u64>,
    pub fnv: Option<u64>,
    pub sha256: Option<[u8; 32]>,
}

/// 64 hex digits as 32 bytes.
pub fn sha256_from_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// 32 bytes as 64 lowercase hex digits.
pub fn sha256_hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

impl Attached {
    /// Reads both from a kernel command line; a malformed value counts as absent.
    pub fn from_cmdline(cmdline: &str) -> Self {
        let mut attached = Self::default();
        for word in cmdline.split_whitespace() {
            if let Some(value) = word.strip_prefix("model_len=") {
                attached.len = value.parse().ok().filter(|&len| len > 0);
            } else if let Some(value) = word.strip_prefix("model_fnv=") {
                attached.fnv = u64::from_str_radix(value, 16).ok();
            } else if let Some(value) = word.strip_prefix("model_sha256=") {
                attached.sha256 = sha256_from_hex(value);
            }
        }
        attached
    }

    /// The command-line words for the fields that are set.
    pub fn to_cmdline(&self) -> String {
        let len = self.len.map(|len| format!("model_len={len}"));
        let fnv = self.fnv.map(|fnv| format!("model_fnv={fnv:016x}"));
        let sha = self
            .sha256
            .map(|sha| format!("model_sha256={}", sha256_hex(&sha)));
        let words: Vec<String> = [len, fnv, sha].into_iter().flatten().collect();
        words.join(" ")
    }
}

/// FNV-1a, 64 bits, over bytes fed in any number of pieces. A check that the
/// bytes arrived unchanged, not a defence against a crafted file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fnv1a(u64);

impl Fnv1a {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    pub const fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(Self::PRIME);
        }
    }

    pub const fn finish(self) -> u64 {
        self.0
    }
}

impl Default for Fnv1a {
    fn default() -> Self {
        Self::new()
    }
}

/// The hash of `bytes` in one go.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = Fnv1a::new();
    hash.update(bytes);
    hash.finish()
}

/// `text` with each run of ASCII digits read as one `N`: a reply's shape, for
/// a read whose numbers are live, so the host's stand-in and the guest differ
/// only in them (`local-script`'s second request, a scheduler-counter read).
pub fn shape(text: &str) -> alloc::string::String {
    let mut out = alloc::string::String::with_capacity(text.len());
    let mut digits = false;
    for ch in text.chars() {
        match (ch.is_ascii_digit(), digits) {
            (true, true) => {}
            (true, false) => out.push('N'),
            (false, _) => out.push(ch),
        }
        digits = ch.is_ascii_digit();
    }
    out
}

/// The most background agents `test=latency` keeps decoding (S13-1): the two
/// built-in agents of the `background` class, `goals` and `maint`.
pub const LATENCY_MAX_AGENTS: usize = 2;

/// How many agents `test=latency` keeps decoding while the person types (S13-1's
/// foreground half): `latency.agents=N` on the command line, at most
/// [`LATENCY_MAX_AGENTS`]; none without it, or with a value that is not a number,
/// which is S02-2's baseline as on main.
pub fn latency_agents(cmdline: &str) -> usize {
    cmdline
        .split_whitespace()
        .find_map(|word| word.strip_prefix("latency.agents=")?.parse::<usize>().ok())
        .map_or(0, |n| n.min(LATENCY_MAX_AGENTS))
}

/// The most tokens each of `test=latency`'s agents asks for (S13-1's rig):
/// `latency.agent_max=N` on the command line, a whole number above 0, passed
/// as the ask's `max=` so its answers finish within a typed run and are
/// counted; none without it (each ask then has the agents' own cap).
pub fn latency_agent_max(cmdline: &str) -> Option<u32> {
    cmdline
        .split_whitespace()
        .find_map(|word| word.strip_prefix("latency.agent_max=")?.parse::<u32>().ok())
        .filter(|&n| n > 0)
}

/// The test words a boot's command line hands `llm`, as `llm.<name>=<n>`:
/// `cold_ms` (`desk-warming`: llm says it is not warm for that long),
/// `agent_quantum_ms` (`agent-preempt`: each token of an agent's answer waits that
/// long), `agent_pool_mib` (`agent-spill`: the RAM pool for agents' answers
/// that give way, 0 to send them to the spill region) and `hold_log` (`latency`:
/// 1 logs each call that follows the person's answer with its gap, for S13-1's
/// hold).
pub const LLM_TEST_WORDS: [&str; 4] = ["cold_ms", "agent_quantum_ms", "agent_pool_mib", "hold_log"];

/// What `llm` is given of `cmdline`'s [`LLM_TEST_WORDS`], each name and its
/// milliseconds: none unless `test_boot`, so a person's boot command line can
/// neither hold the panel back nor slow an agent. A word whose value is not a
/// number is left out.
pub fn llm_test_words(cmdline: &str, test_boot: bool) -> Vec<(&'static str, u64)> {
    if !test_boot {
        return Vec::new();
    }
    LLM_TEST_WORDS
        .into_iter()
        .filter_map(|name| {
            cmdline.split_whitespace().find_map(|word| {
                let ms = word
                    .strip_prefix("llm.")?
                    .strip_prefix(name)?
                    .strip_prefix('=')?;
                Some((name, ms.parse().ok()?))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn llm_test_words_are_a_test_boots_alone() {
        let line = "test=agent-spill llm.agent_quantum_ms=1000 llm.cold_ms=20000 llm.agent_pool_mib=0 llm.hold_log=1";
        assert_eq!(
            super::llm_test_words(line, true),
            [
                ("cold_ms", 20_000),
                ("agent_quantum_ms", 1_000),
                ("agent_pool_mib", 0),
                ("hold_log", 1)
            ]
        );
        // A person's boot: the same words do nothing.
        let plain =
            "llm.agent_quantum_ms=1000 llm.cold_ms=20000 llm.agent_pool_mib=0 llm.hold_log=1";
        assert!(super::llm_test_words(plain, false).is_empty());
        for odd in [
            "llm.agent_quantum_ms=",
            "llm.agent_quantum_ms=1s",
            "llm.agent_quantum_msx=5",
            "agent_quantum_ms=5",
            "llm.agent_quantum_ms 5",
        ] {
            assert!(super::llm_test_words(odd, true).is_empty(), "{odd:?}");
        }
    }

    #[test]
    fn a_switch_names_its_model_by_a_whole_lowercase_sha256() {
        let sha = "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597";
        assert!(super::is_sha256_hex(sha));
        let upper = sha.to_ascii_uppercase();
        let long = alloc::format!("{sha}0");
        let spaced = alloc::format!(" {}", &sha[1..]);
        for bad in ["", &sha[..63], &long, &upper, &spaced, "qwen3-4b-2507"] {
            assert!(!super::is_sha256_hex(bad), "{bad:?}");
        }
        assert_eq!(super::SWITCH.len() + super::SHA256_HEX, 68);
    }

    #[test]
    fn a_disk_with_a_role_is_never_the_model() {
        let gguf = b"GGUF\x03\0\0\0rest of the file";
        assert!(super::may_be_model("VBOX NVMe 1234", gguf));
        for serial in ["kai-import", "kai-update", "kai-data"] {
            assert!(!super::may_be_model(serial, gguf), "{serial}");
        }
        assert!(!super::may_be_model("other", b"KAIREPLAY1\n"));
        assert!(!super::may_be_model("other", b""));
        let (update, is_update) = (b"KAIBNDL1 and the rest", crate::update::may_be_update);
        assert!(is_update("VBOX NVMe 1234", update) && !is_update("VBOX NVMe 1234", gguf));
        let roles = ["kai-import", "kai-model", "kai-data"];
        assert!(!roles.iter().any(|role| is_update(role, update)));
        // The import and update disks are slots no slot number shares.
        use crate::update::{A, B, DISK, IMPORT, NONE, R};
        let numbers = [R, A, B, DISK, IMPORT, NONE];
        for (i, n) in numbers.iter().enumerate() {
            assert!(numbers[i + 1..].iter().all(|m| m != n));
        }
    }

    #[test]
    fn a_shape_reads_each_number_as_n() {
        let host = super::shape("ok #{ejections: 13, migrations: 61, switches: 9876}");
        let guest = super::shape("ok #{ejections: 0, migrations: 2, switches: 4629}");
        assert_eq!(host, "ok #{ejections: N, migrations: N, switches: N}");
        assert_eq!(host, guest);
        assert_eq!(super::shape("ok interactive"), "ok interactive");
        assert_ne!(super::shape("ok 1"), super::shape("ok x"));
    }

    /// F4's spill region: past the slot regions, checked on its own end, so a
    /// partition too small for it keeps its slot regions as they were.
    #[test]
    fn the_spill_region_is_past_the_slots_and_bounded_on_its_own() {
        use super::{KV_IO_BYTES, KV_REGION_BYTES, KV_SPILL_REGION, kv_extent, kv_spill_bytes};
        const MIB: u64 = 1 << 20;
        let slots = 2 * KV_REGION_BYTES;
        let io = KV_IO_BYTES;
        // Exactly the slot regions: both slots work, the spill region has no room.
        assert_eq!(kv_spill_bytes(slots), 0);
        assert_eq!(kv_extent(0, 0, io, slots), Some(0));
        let last = KV_REGION_BYTES - io;
        assert_eq!(kv_extent(1, last, io, slots), Some(KV_REGION_BYTES + last));
        assert_eq!(kv_extent(KV_SPILL_REGION, 0, io, slots), None);
        // Smaller than the slots: nothing, as before.
        assert_eq!(kv_extent(0, 0, io, slots - 512), None);
        // The default 1 GiB disk: 384 MiB of spill after the slots.
        let gib = 1024 * MIB;
        assert_eq!(kv_spill_bytes(gib), 384 * MIB);
        assert_eq!(kv_extent(KV_SPILL_REGION, 0, io, gib), Some(slots));
        assert_eq!(
            kv_extent(KV_SPILL_REGION, 384 * MIB - io, io, gib),
            Some(gib - io)
        );
        assert_eq!(kv_extent(KV_SPILL_REGION, 384 * MIB, 512, gib), None);
        // A partition that ends partway into a sector rounds its spill down.
        assert_eq!(kv_spill_bytes(slots + 1000), 512);
        // No region past the spill one; no part-sector, empty or oversized call.
        assert_eq!(kv_extent(KV_SPILL_REGION + 1, 0, 512, gib), None);
        assert_eq!(kv_extent(0, 1, 512, gib), None);
        assert_eq!(kv_extent(0, 0, 0, gib), None);
        assert_eq!(kv_extent(0, 0, io + 512, gib), None);
        assert_eq!(kv_extent(0, u64::MAX - 511, 512, gib), None);
    }

    #[test]
    fn a_full_slots_kv_file_fits_its_region() {
        // `infer::segments`: a 128-byte header, a u32 per position, then f16 keys
        // and values of every layer: Qwen3-4B, 36 layers of 1,024.
        let positions = super::CONTEXT_CAP as u64;
        let file = 128 + 4 * positions + 2 * 2 * 36 * 1024 * positions;
        assert!(file <= super::KV_REGION_BYTES, "{file}");
        assert_eq!(super::KV_REGION_BYTES % super::KV_SECTOR, 0);
        assert_eq!(super::KV_IO_BYTES % super::KV_SECTOR, 0);
        assert_eq!(super::KV_REGION_BYTES % super::KV_IO_BYTES, 0);
    }

    /// F4: the pool is a share of what is free past the reserve, in whole MiB,
    /// never over 512 MiB, and 0 with nothing past the reserve.
    #[test]
    fn the_pool_is_a_share_of_the_room_past_the_reserve() {
        use super::{POOL_MAX_PAGES, POOL_SLACK_SHARE, pool_pages};
        let reserve = 380_000;
        assert_eq!(pool_pages(0, reserve), 0);
        assert_eq!(pool_pages(reserve, reserve), 0);
        assert_eq!(pool_pages(reserve + 255 * POOL_SLACK_SHARE, reserve), 0);
        assert_eq!(pool_pages(reserve + 1_000 * POOL_SLACK_SHARE, reserve), 768);
        assert_eq!(pool_pages(reserve + (1 << 40), reserve), POOL_MAX_PAGES);
        assert_eq!(POOL_MAX_PAGES * 4096, 512 << 20);
    }

    /// The admission budget is half of what is free, and the reserve keeps the
    /// default services and llm's engine under it: the budget's slack is half
    /// of what is past the reserve. The pool takes at most half of that slack,
    /// so an app the person opens gets at least as much as the pool (it fails
    /// with a share of 2, which takes the whole slack).
    #[test]
    fn the_pool_leaves_at_least_half_the_slack_for_other_processes() {
        use super::pool_pages;
        let reserve = 380_000;
        for past in (0..2_000_000u64).step_by(9_973) {
            let free = reserve + past;
            let slack = past / 2;
            let pool = pool_pages(free, reserve);
            assert!(
                pool <= slack / 2,
                "free {free}: pool {pool} of slack {slack}"
            );
        }
    }

    #[test]
    fn latency_agents_come_from_one_word_and_are_at_most_two() {
        use super::latency_agents;
        assert_eq!(latency_agents("test=latency"), 0);
        assert_eq!(latency_agents("test=latency latency.agents=2"), 2);
        assert_eq!(latency_agents("latency.agents=1 test=latency"), 1);
        assert_eq!(latency_agents("test=latency latency.agents=9"), 2);
        for odd in [
            "latency.agents=",
            "latency.agents=two",
            "latency.agent=2",
            "agents=2",
        ] {
            assert_eq!(latency_agents(odd), 0, "{odd}");
        }
    }

    #[test]
    fn latency_agent_max_is_one_whole_number_above_zero() {
        use super::latency_agent_max;
        assert_eq!(latency_agent_max("test=latency latency.agents=2"), None);
        assert_eq!(
            latency_agent_max("test=latency latency.agents=2 latency.agent_max=32"),
            Some(32)
        );
        for odd in [
            "latency.agent_max=",
            "latency.agent_max=0",
            "latency.agent_max=-1",
            "latency.agent_max=lots",
            "latency.agents_max=32",
        ] {
            assert_eq!(latency_agent_max(odd), None, "{odd}");
        }
    }

    #[test]
    fn only_the_holder_gets_the_holders_page_cap() {
        let per_process = 128 * 1024;
        assert_eq!(
            super::max_pages("llm", "llm", per_process),
            192 * 1024 + super::POOL_MAX_PAGES
        );
        for (name, program) in [("shell", "shell"), ("llm", "shell"), ("work", "llm")] {
            assert_eq!(super::max_pages(name, program, per_process), per_process);
        }
    }

    use super::*;

    /// The catalog's models, before `index` was in the system plan and now
    /// (its 80 MiB line, twice, in the reserve): what the kernel's check asks
    /// to be free, plus the boot, is never more than `guest_mib` less the step
    /// Models rounds a machine's RAM up by.
    #[test]
    fn guest_mib_holds_what_the_kernels_check_needs_and_the_boot() {
        const MIB: u64 = 1 << 20;
        for (len, old, now) in [
            (639_446_688, 2624, 2816),
            (1_107_409_472, 3072, 3264),
            (2_497_281_120, 4416, 4544),
        ] {
            assert_eq!(guest_mib(len), now, "{len}");
            assert!(now > old);
            // The worst machine Models says fits: a step less a MiB under it.
            let ram_mib = now - GUEST_STEP_MIB + 1;
            let free_mib = ram_mib - GUEST_BOOT_MIB;
            let needed = (model_frames(len) + RESERVE_FRAMES).div_ceil(256);
            assert!(
                free_mib >= needed,
                "{len}: {free_mib} MiB free, {needed} needed"
            );
        }
        // Run 46661869904's own numbers: 2382 MiB, and 1481 MiB of reserve as
        // it said, now 160 MiB more for `index`.
        assert_eq!(model_frames(2_497_281_120) * 4096 / MIB, 2382);
        assert_eq!(RESERVE_FRAMES / 256, 1481 + 160);
        assert_eq!(model_frames(0), 0);
        assert_eq!(model_frames(1), 512 + 2);
        assert_eq!(guest_mib(0), GUEST_BASE_MIB + 1664);
    }

    #[test]
    fn fnv1a_matches_the_published_vectors() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn attached_facts_round_trip_through_the_command_line() {
        let both = Attached {
            len: Some(3_146_505),
            fnv: Some(0x00ab_cdef_0123_4567),
            sha256: None,
        };
        let words = both.to_cmdline();
        assert_eq!(words, "model_len=3146505 model_fnv=00abcdef01234567");
        assert_eq!(
            Attached::from_cmdline(&format!("test=blk {words} llm=10.0.2.2:80")),
            both
        );
        let len_only = Attached {
            len: Some(5),
            fnv: None,
            sha256: None,
        };
        assert_eq!(Attached::from_cmdline(&len_only.to_cmdline()), len_only);
        let catalog = Attached {
            len: Some(5),
            fnv: None,
            sha256: Some([0xa5; 32]),
        };
        let words = catalog.to_cmdline();
        assert_eq!(
            words,
            alloc::format!("model_len=5 model_sha256={}", "a5".repeat(32))
        );
        assert_eq!(Attached::from_cmdline(&words), catalog);
        assert_eq!(Attached::from_cmdline("model_sha256=abc").sha256, None);
        assert_eq!(Attached::default().to_cmdline(), "");
    }

    #[test]
    fn malformed_or_missing_facts_are_absent() {
        assert_eq!(Attached::from_cmdline("test"), Attached::default());
        let bad = Attached::from_cmdline("model_len=0 model_fnv=xyz model_lenx=4");
        assert_eq!(bad, Attached::default());
        assert_eq!(Attached::from_cmdline("model_len=-1").len, None);
    }

    #[test]
    fn only_gguf_v3_passes_the_kernel_check() {
        assert_eq!(check_header(b"GGUF\x03\0\0\0rest"), Ok(()));
        assert_eq!(check_header(b"GGUF\x03\0\0\0"), Ok(()));
        assert_eq!(
            check_header(b"GGUF\x02\0\0\0"),
            Err(HeaderError::Version(2))
        );
        assert_eq!(
            check_header(b"GGUF\0\0\0\x03"),
            Err(HeaderError::Version(0x0300_0000))
        );
        assert_eq!(check_header(b"Kernel AI blk"), Err(HeaderError::NoMagic));
        assert_eq!(check_header(b"GGUF\x03"), Err(HeaderError::Short));
        assert_eq!(check_header(b""), Err(HeaderError::Short));
        assert_eq!(check_header(b"KAIREPLAY1\nabc"), Ok(()));
        assert_eq!(check_header(b"KAIREPLAY2\n"), Err(HeaderError::NoMagic));
    }

    #[test]
    fn table_pages_count_every_level() {
        assert_eq!(table_pages(0), 0);
        assert_eq!(table_pages(1), 2);
        assert_eq!(table_pages(1 << 30), 2);
        assert_eq!(table_pages((1 << 30) + 1), 3);
        // Qwen3-0.6B Q8_0: 305 runs of 2 MiB under one directory.
        assert_eq!(table_pages(639_446_688), 2);
        // A 5 GiB model, and the largest: a full slot of 512 directories.
        assert_eq!(table_pages(5 << 30), 6);
        assert_eq!(table_pages(crate::layout::MODEL_MAX), 512 + 1);
    }

    #[test]
    fn the_kv_budget_holds_the_4b_at_the_context_cap() {
        // Qwen3-4B: 36 layers of 1,024 f16 keys and values (L6).
        let (layers, kv_dim, f16_bytes) = (36u64, 1024u64, 2u64);
        assert_eq!(
            layers * kv_dim * 2 * f16_bytes * (CONTEXT_CAP * KV_SLOTS) as u64,
            KV_BYTES
        );
        assert_eq!(ENGINE_PAGES * 4096, KV_BYTES + ENGINE_OTHER_BYTES);
    }

    #[test]
    fn pieces_hash_like_the_whole() {
        let bytes: [u8; 1000] = core::array::from_fn(|i| (i * 7 + 3) as u8);
        let mut pieces = Fnv1a::new();
        for piece in bytes.chunks(333) {
            pieces.update(piece);
        }
        assert_eq!(pieces.finish(), fnv1a(&bytes));
    }
}

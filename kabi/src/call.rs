//! System-call numbers.
//!
//! Each lane has its own block of numbers, so two PRs adding calls never touch
//! the same lines: a lane gives its next call the next free number in its own
//! block and adds it in its own section below, after a blank line from the
//! section before. [`MAX`] is the end of the reserved blocks, so a new call never
//! changes it; an unused number in a block answers NotFound.
//!
//! | Numbers | Lane | Holds |
//! |---|---|---|
//! | 0-63 | P0 and P1, numbered as they landed | |
//! | 64-65 | model lane (S10-3) | MODEL_KV_LOAD, MODEL_KV_SAVE (interim) |
//! | 66-70 | S-io (P2) | PART_INFO, PART_READ, PART_WRITE, PART_FLUSH; ENDPOINT_MINT |
//! | 71-72 | K | PROC_STOP_ONCE, RULE_CHECK |
//! | 73-79 | G-core (P3) | DISPLAY_CLAIM, DISPLAY_FLUSH, DISPLAY_CURSOR, DISPLAY_CURSOR_MOVE, INPUT_READ, TERM_READ, INPUT_TO_CONSOLE |
//! | 80-89 | K, spare | MODEL_FILL 80 and 81 held (S-io, P2 task 10); ONCE_CHECK_FOR 82; ENTROPY 83; RESOLVE_ON 84 and NETDEST_NARROW 85 (P5 task 1); POWER_REBOOT 86; SHELL_INTERRUPT 87; P2 task 12's grants |
//! | 90-99 | S-engine (P2) | |
//! | 100-109 | P, packages (P2) | BOOT_READ, COMP_ADD, PKG_FETCH, PKG_TIME |
//! | 110-119 | A-core | CLOCK_NOW |
//! | 120-129 | model lane | |
//! | 130-139 | D, drivers (ADR 0007) | RING_ATTACH, RING_NOTIFY, NOTIFY_WAIT, INPUT_PUSH; POWER_OFF 134 (K, ADR 0007 §8) |
//! | 140-149 | C, components | EDIT_CALL (lane E), CARD_READY |
//! | 150-159 | V, virtual machines (P6) | |
//! | 160-169 | M, memory | MEM_RESERVE, MEM_COMMIT, MEM_RELEASE, PROC_QUOTA_SET, PROC_CLASS_SET, PROC_ALIVE 166, PROC_NAME 167 |
//! | 170-179 | U, updates (P4) | SLOT_INFO, SLOT_READ, SLOT_WRITE, SLOT_FLUSH, BOOTREC_GET, BOOTREC_SET, TRUST_ROOT, TRUST_TIME |
//! | 180-189 | G-core (P3), second block | ASK_READ, ASK_ANSWER, EVENT_POST, EVENT_READ, APP_CTL, APP_CALL |
//! | 190-191 | S-io (P2), second block | PART_PEER_ALIVE, PART_PEER_NAME |
//! | 192-199 | N, network (P5) | NET_CONNECT, NET_SEND, NET_RECV, NET_POLL, NET_CLOSE (task 2) |
//! | 200-209 | K, second block | SHM_INFO; ENDPOINT_BADGE 201, PART_PEER_CAPS 202, PART_SELF 203 (S-io) |

/// `exit(code: i32) -> !`
pub const EXIT: u64 = 0;
/// `write(ptr, len, flags) -> len`: text to the console, prefixed with the program
/// name. With [`WRITE_LOG_ONLY`] in `flags` it goes to the log (serial and the
/// terminal's `:log`) and not the screen.
pub const WRITE: u64 = 1;
/// [`WRITE`]'s flag for text that belongs in the log rather than on the screen: an
/// audit trail, a progress note nobody asked to see.
pub const WRITE_LOG_ONLY: u64 = 1 << 0;
/// `sleep_ms(ms)`
pub const SLEEP: u64 = 2;
/// `yield()`
pub const YIELD: u64 = 3;
/// `brk(grow_bytes) -> heap end`: grows the heap by whole pages; 0 just reports.
pub const BRK: u64 = 4;
/// `time_ns() -> nanoseconds since boot`
pub const TIME: u64 = 5;
/// `args(buf, cap) -> len`: the argument string the program was started with.
pub const ARGS: u64 = 6;
/// `spawn(&SpawnRequest, agent, net_ptr, net_len) -> pid` (needs [`super::cap::SUPERVISE`]). `agent` (1.7): a packaged agent's badge on an `agent=pkg` line, else 0.
/// `net_ptr`, `net_len` (1.8): its network, `<dest> <mib>` (`supervise::agentnet`), which the kernel checks again on its plan copy; length 0 is none, as before 1.8.
pub const SPAWN: u64 = 7;
/// `wait_child(&mut ExitRecord, timeout_ms) -> 1 if a record was written, 0 on
/// timeout, 2 if a request waits for the caller's own service` (the supervisor
/// serves `supervisor` between exits; it takes the request with `svc_recv`)
pub const WAIT_CHILD: u64 = 8;
/// `kill(pid)`
pub const KILL: u64 = 9;
/// `state_save(ptr, len)`: replaces the kernel-held supervisor state.
pub const STATE_SAVE: u64 = 10;
/// `state_load(buf, cap) -> len`
pub const STATE_LOAD: u64 = 11;
/// `plan(buf, cap) -> len`: the services to run, one `name args...` per line.
pub const PLAN: u64 = 12;
/// `svc_recv(buf, cap, timeout_ms, &mut caller_pid) -> len`: the next request for
/// this service, and who sent it (0 = the kernel) (needs [`super::cap::SERVE`]).
pub const SVC_RECV: u64 = 13;
/// `svc_reply(ptr, len)`: answers the request taken by the last `svc_recv`.
pub const SVC_REPLY: u64 = 14;
/// `http(&HttpRequest) -> response len`: sends the request bytes to the LLM
/// server and returns what it sends back before closing the connection
/// (needs the `NetDest` [`crate::handle::netdest::LLM`] with CONNECT, which
/// only a plan line's `netdest=llm` gives: a handle to another destination, or
/// [`super::cap::NET`] alone, does not reach the LLM).
pub const HTTP: u64 = 15;
/// `list(buf, cap) -> len`: running services, one `pid name` per line, so a
/// restarted supervisor can find the services it already started.
pub const LIST: u64 = 16;
/// Retired: calling a service by name. The number stays taken and answers
/// NotFound; [`CALL_H`] calls through a route handle instead (ADR 0001 D3).
pub const CALL: u64 = 17;
/// `metrics(&mut Metrics, size) -> 0`: scheduler, memory and process numbers,
/// the first `size` bytes of [`crate::Metrics`], at most all of it. A `size`
/// of 0 is ABI 1.3's, [`crate::METRICS_1_3_BYTES`], so a program built before
/// `ram_frames` is never written past its buffer.
pub const METRICS: u64 = 18;
/// `policy(id, preset)`: installs scheduling policy [`super::policy`] `id` on every
/// CPU, ending any trial (needs [`super::cap::POLICY`]); `preset` matters only for
/// `classes`. Busy within 100 ms of the last switch.
pub const POLICY: u64 = 19;
/// `interrupted(clear) -> 1 or 0`: whether the person pressed Stop (see
/// [`SHELL_INTERRUPT`]) during the request this process serves. It stays 1 for
/// the rest of that request: taking the next request clears it. It is also 1
/// for a server whose request's caller was stopped: `llm` ends its answer
/// early then, as nobody will use it.
/// With `clear` 1 it also clears the caller's own flag, and answers what it was:
/// the shell starts each unit of work that comes another way than a request
/// (a panel line, `take_effects`) with it, so one Stop never outlives its unit.
/// Invalid for another `clear`.
pub const INTERRUPTED: u64 = 20;
/// `comp_fetch(label_ptr, label_len, buf, cap) -> len`: copies version `label` of
/// the caller's component into `buf` when it fits; the length either way.
/// Needs [`cap::COMPONENT`].
pub const COMP_FETCH: u64 = 21;
/// `comp_event(&live::Event) -> 0`: reports a ledger event; the kernel checks
/// it against the ledger rules and refuses what they do not allow.
pub const COMP_EVENT: u64 = 22;
/// `comp_restore(&mut live::Restore, buf, cap) -> len`: the ledger, and the
/// active version's checkpoint copied into `buf` when it fits.
pub const COMP_RESTORE: u64 = 23;
/// `comp_put(&live::Put) -> 0`: uploads a version of component `name` into the
/// store, under the label the store assigns next (`e1`, `e2`, ...), with the
/// label it was built from and the git commit holding its source. The kernel
/// checks the artifact against the upload rules (see [`crate::live::MAX_UPLOAD`]).
/// Needs [`super::cap::PUBLISH`].
pub const COMP_PUT: u64 = 24;
/// `comp_control(&live::Control) -> reply len`: sends `ctl <request>` to a live
/// component as the kernel (caller 0), waiting at most 60 s. Only `status`,
/// `source [file]` and `try <version>` are relayed (see
/// [`crate::live::relayable`]); anything else is Invalid, and a name that is
/// not a live component's host is NotFound. Needs [`super::cap::PUBLISH`].
pub const COMP_CONTROL: u64 = 25;
/// `comp_read(&live::Read) -> len`: a component's [`crate::live::Info`], or the bytes
/// of one of its versions copied into the buffer when they fit (the length
/// either way). A read is not a fetch: it gives no right to report events.
/// Needs [`super::cap::PUBLISH`].
pub const COMP_READ: u64 = 26;
/// `build(&HttpRequest) -> response len`: as [`HTTP`], to the build service named
/// by `build=` on the kernel command line, and only `POST /sync`; anything else
/// is Invalid (builds go through [`BUILD_START`]). Needs [`super::cap::PUBLISH`].
pub const BUILD: u64 = 27;
/// `model_map() -> len`: maps the model the kernel loaded from the `kai-model`
/// disk at [`super::layout::MODEL_BASE`], read-only and not executable, by
/// linking the kernel's window of 2 MiB pages, which takes nothing from the
/// page quota; returns its length in bytes, and calling it again maps nothing
/// new. NotFound when no model is loaded, Invalid if the window cannot be
/// linked, Busy while the model store's model is reserved and not yet filled
/// ([`MODEL_FILL`]; `llm` asks again). Needs [`super::cap::MODEL`].
pub const MODEL_MAP: u64 = 28;
/// `thread_spawn(entry, arg, cpu, stack_pages) -> index`: starts a worker of this
/// process at `entry` with `arg` in RDI, pinned to CPU `cpu` (below the CPUs
/// online), on a stack of `stack_pages` pages (see [`super::thread`]). Only the
/// main thread of a holder of [`super::cap::THREADS`] may. Busy when it already
/// runs [`super::thread::MAX_WORKERS`] workers (for a moment also after one
/// exits) or the kernel's threads run out; NoMemory past the page quota.
pub const THREAD_SPAWN: u64 = 29;
/// `thread_exit() -> !`: ends the calling worker. Invalid from the main thread,
/// which ends the whole process with [`EXIT`].
pub const THREAD_EXIT: u64 = 30;
/// `futex_wait(addr, expected, timeout_ms) -> 0 or 1`: sleeps while the aligned
/// 32-bit word at `addr` in this process holds `expected`, until a
/// [`FUTEX_WAKE`] for it (0), `timeout_ms` (0, or more than an hour, means
/// none; TimedOut) or a kill (Dead); 1 at once when the word holds something else.
pub const FUTEX_WAIT: u64 = 31;
/// `futex_wake(addr, count) -> woken`: wakes up to `count` threads of this
/// process waiting on the word at `addr`.
pub const FUTEX_WAKE: u64 = 32;
/// `sched_stats(&mut sched::SchedStats, window_ms) -> records`: watches the
/// scheduler for `window_ms` (1 to 10,000) and returns every thread's numbers over
/// that window; 0 returns at once with only the installed policy and the trial's
/// status. Needs [`super::cap::POLICY`]. See [`super::sched`].
pub const SCHED_STATS: u64 = 33;
/// `sched_trial(&sched::TrialRequest) -> trial id`: starts a kernel-owned trial of
/// a policy against the installed one. Busy while a trial runs; Invalid for a spec,
/// label, target or plan outside the bounds. Needs [`super::cap::POLICY`].
pub const SCHED_TRIAL: u64 = 34;
/// `build_start(&HttpRequest) -> 0`: sends a `POST /build` (only) to [`BUILD`]'s service
/// on a kernel thread, for at most 300 s. Busy until its reply is collected. Needs PUBLISH.
pub const BUILD_START: u64 = 35;
/// `build_poll(buf, cap) -> len`: copies the reply, ending the job, only if it fits (cap 0
/// looks). Busy while it runs, NotFound with none; an exchange error comes once. PUBLISH.
pub const BUILD_POLL: u64 = 36;
/// `resolve(host_ptr, host_len, out_ptr, out_cap) -> addresses`: the IPv4
/// addresses of `host`, a host name or a dotted address, from the kernel's DNS
/// resolver and its TTL cache. Up to `out_cap` of them are written to `out_ptr`,
/// four bytes each in network order, and the number the answer had (at most
/// [`super::net::MAX_ADDRESSES`]) is returned. Invalid for a malformed name or one
/// longer than [`super::net::MAX_HOST`], NotFound for a host with no IPv4 address,
/// Unavailable with no DNS server, TimedOut after
/// [`super::net::RESOLVE_TIMEOUT_MS`], Interrupted on Ctrl-C. Retired with
/// [`super::cap::RESOLVE`] (P5 task 1): Permission always; [`RESOLVE_ON`] takes
/// its place.
pub const RESOLVE: u64 = 37;
/// `abi_info(&mut handle::AbiInfo) -> 0`: the ABI version, the highest call
/// number and the handle table's size (ADR 0001 D10). Needs nothing.
pub const ABI_INFO: u64 = 38;
/// `startup(out: &mut [handle::HandleInfo], cap) -> count`: the handles the
/// process got at spawn from its capability bits, up to `cap` of them written to
/// `out`; still open ones only. Needs nothing.
pub const STARTUP: u64 = 39;
/// `handle_info(handle, &mut handle::HandleInfo) -> 0`: a handle's kind, rights
/// and flags. BadHandle for one that is not open.
pub const HANDLE_INFO: u64 = 40;
/// `handle_dup(handle, rights) -> handle`: a second handle to the same object
/// with `rights`, which must be a subset of the source's (Invalid otherwise).
/// Needs DUPLICATE on the source.
pub const HANDLE_DUP: u64 = 41;
/// `handle_replace(handle, rights) -> handle`: swaps a handle for one with fewer
/// `rights` (a subset; Invalid otherwise); the old one is closed either way,
/// and a refused one is closed as [`HANDLE_CLOSE`] closes it (a `Stream`'s
/// stream with it).
pub const HANDLE_REPLACE: u64 = 42;
/// `handle_close(handle) -> 0`: closes a handle for good. The right it carried is
/// gone: a call that needs it fails with Permission from then on.
pub const HANDLE_CLOSE: u64 = 43;
/// `call_h(route, &handle::CallH) -> reply len`: sends a request through a
/// `Service` route with CALL and waits for the reply, moving up to
/// [`super::handle::MAX_TRANSFER`] handles each way (each needs TRANSFER, and
/// the receiver's capability bits must allow its kind; Permission otherwise,
/// and nothing moves). The handles the reply carries are written to
/// `handles_out`, the rest of it zero.
pub const CALL_H: u64 = 44;
/// `recv_h(buf, cap, timeout_ms, &mut handle::RecvInfo) -> request len`: as
/// [`SVC_RECV`], also reporting the caller's pid (0 for the kernel), the route's
/// badge and rights, and the handles the request carried, now in this process.
pub const RECV_H: u64 = 45;
/// `reply_h(ptr, len, handles_ptr, handles_len) -> len`: as [`SVC_REPLY`],
/// moving up to [`super::handle::MAX_TRANSFER`] handles to the caller.
pub const REPLY_H: u64 = 46;
/// `grant_new(parent, life, label_ptr, label_len) -> handle`: a new node of the
/// grant tree under the node the `Grant` handle `parent` names, which needs MINT;
/// `life` is 0 (request), 1 (session) or 2 (persistent), the label at most 24
/// bytes. Returns a `Grant` handle to the new node with MINT, REVOKE, INSPECT,
/// DUPLICATE and TRANSFER, which itself dies with the node (ADR 0001 D5).
pub const GRANT_NEW: u64 = 47;
/// `grant_revoke(grant) -> nodes`: revokes the node the `Grant` handle names
/// (needs REVOKE) and every node below it. Every handle given under them answers
/// Revoked from then on, and calls in flight through them fail with Revoked.
/// So does every handle made from one: a duplicate, a [`NETDEST_NARROW`]
/// narrowing, and a `Stream` connected on a `NetDest` (which is aborted at
/// once).
pub const GRANT_REVOKE: u64 = 48;
/// `grant_dup(handle, rights, grant) -> handle`: as [`HANDLE_DUP`], with the new
/// handle given under the node the `Grant` handle `grant` names (needs MINT), so
/// revoking that node revokes it. A handle itself given under a node goes only
/// under that node or one below it, so revoking its node still revokes the
/// copy: Permission for any other (bug hunt 2's H2-18).
pub const GRANT_DUP: u64 = 49;
/// `once_check(badge, digest_ptr) -> 0`: whether the 32-byte digest at
/// `digest_ptr` is the one the trusted path holds for the `ONCE` badge `badge`
/// (ADR 0001 D6). A match uses it up. Invalid for another digest, NotFound for
/// no digest under the badge, Revoked once its request ended.
pub const ONCE_CHECK: u64 = 50;
/// `dev_list(buf, cap) -> len`: the bound devices, one
/// [`crate::device::DeviceRecord`] of 64 bytes each, as many whole records as
/// fit in `cap` bytes; returns the bytes written. ADR 0007 section 3: no
/// handle needed yet, as for METRICS (ADR 0001's INSPECT check comes to both).
pub const DEV_LIST: u64 = 51;
/// `proc_stop(name_ptr, name_len) -> count`: stops every live process named
/// exactly `name` (ExitReason Killed) and returns how many went. Needs
/// [`super::cap::SUPERVISE`]; the shell stops through [`PROC_STOP_ONCE`]. Permission for the protected names
/// (`shell`, `supervisor`, `llm`) and the caller's own; Invalid for a service the
/// supervisor runs (stop those through the supervisor's `stop <name>`); NotFound
/// when no process has the name.
pub const PROC_STOP: u64 = 52;
/// `shm_create(pages) -> handle`: new zeroed shared pages, counted against the
/// caller's page quota, and an `Shm` handle with MAP, READ, WRITE, DUPLICATE,
/// TRANSFER and INSPECT (ADR 0001 D4). TooBig past [`crate::layout::SHM_SLOT`];
/// Busy when every object is taken.
pub const SHM_CREATE: u64 = 53;
/// `shm_map(handle, write) -> address`: maps the object at its place in
/// [`crate::layout::SHM_BASE`], read-only (MAP and READ) or read-write (MAP, READ
/// and WRITE, `write` = 1), never executable. Busy if this process maps it already.
/// A third argument above 0 is the fewest pages the caller will touch: Invalid
/// for an object with fewer, so a server mapping a client's `Shm` never faults
/// past a short one (`shm_map_least`).
/// Once the grant node its handle came through is revoked, every page reads as
/// zero and writes reach no one. The page tables the mapping adds count against
/// the caller's page quota: NoMemory when they would pass it.
pub const SHM_MAP: u64 = 54;
/// `shm_unmap(address) -> 0`: removes the mapping that starts at `address`, and
/// the page tables it leaves empty. The pages are freed when no mapping and no
/// handle is left.
pub const SHM_UNMAP: u64 = 55;
/// `job_spawn(job, &JobSpawn) -> pid`: starts the program the Job names
/// (`scriptrun`) as the caller's child, with no capability bits and only the
/// handles it moves in (each with TRANSFER, of a kind the caller may hold). Needs
/// CREATE on the Job. Busy while one runs.
pub const JOB_SPAWN: u64 = 56;
/// `job_wait(job, &mut ExitRecord, timeout_ms) -> 1 if a record was written, 0 on
/// timeout`: the next exit of one of the caller's job children. Needs WAIT.
pub const JOB_WAIT: u64 = 57;
/// `job_pool(job, n) -> count`: keeps up to `n` (at most 4) idle `scriptrun`
/// children for the caller, with no handles (ADR 0001's pooled `scriptrun`).
/// Needs CREATE on the Job.
pub const JOB_POOL: u64 = 58;
/// `job_claim(job, &JobSpawn) -> pid`: gives an idle pooled child the request's
/// arguments and handles (as JOB_SPAWN moves them) and wakes it; starts one when
/// none is idle. Needs CREATE. Its result comes back through JOB_WAIT.
pub const JOB_CLAIM: u64 = 59;
/// `job_take(buf, cap) -> len`, in a pooled child: waits for a claim and copies
/// its arguments; the claim's handles are in STARTUP. TimedOut with no claim for
/// a while; Permission outside a job child.
pub const JOB_TAKE: u64 = 60;
/// `job_done(code) -> 0`, in a pooled child: reports `code` to the parent's
/// JOB_WAIT (reason Exited, detail `code`), closes every handle it holds and goes
/// back to idle. Invalid with no claim taken.
pub const JOB_DONE: u64 = 61;
/// `job_kill(job, pid) -> 0`: ends the caller's job child `pid` (a time limit,
/// Ctrl-C); a pooled child dies too and never goes back to idle. JOB_WAIT then
/// reports it Killed. NotFound for a pid that is not the caller's job child.
pub const JOB_KILL: u64 = 62;
/// `thread_pin(cpu) -> 0`: pins the calling thread (a process's main thread or a
/// worker) to `cpu` and moves it there; load balancing leaves it alone until
/// `cpu` = `u64::MAX` unpins it. Invalid for a CPU at or past the online count.
/// Needs [`super::cap::THREADS`]. (llm keeps its main thread beside its workers'
/// CPUs.)
pub const THREAD_PIN: u64 = 63;
// ---- Model lane, 64-65 (and 120-129) ----

/// **Interim** (S10-3; removed at P2 task 10, when the KV files move to
/// `/system/models/cache/`). `model_kv_load(region, offset, buf, len) -> len`:
/// reads `len` bytes at byte `offset` of KV region `region` of the `kai-cache`
/// partition (see [`crate::model::KV_REGIONS`] and
/// [`crate::model::KV_SPILL_REGION`]) into `buf`, bounded by
/// [`crate::model::kv_extent`]. The model's holder only (`cap::MODEL`);
/// NotFound without a `kai-cache` partition the region fits in.
pub const MODEL_KV_LOAD: u64 = 64;
/// **Interim**, as [`MODEL_KV_LOAD`]: `model_kv_save(region, offset, buf, len,
/// flush) -> len` writes `len` bytes of `buf` there; `flush` is 0, or 1 to make
/// every write so far durable after it, and anything else is Invalid.
/// Permission when the disk cannot be written.
pub const MODEL_KV_SAVE: u64 = 65;

// ---- S-io, 66-70 ----

/// `part_info(handle, &mut part::PartInfo) -> 0`: the partition a `Partition`
/// handle names: its length in sectors, the most one call moves, and whether it
/// takes writes. Needs INSPECT. NotFound when the disk has no such partition.
pub const PART_INFO: u64 = 66;
/// `part_read(handle, sector, buf, len) -> len`: reads `len` bytes from sector
/// `sector` of the partition into `buf`. `len` is whole sectors, 1 to
/// [`super::part::MAX_IO`] bytes; a range that is not wholly inside the
/// partition is Invalid, and nothing outside it can be named. Needs READ.
/// Unavailable when the disk fails the read.
pub const PART_READ: u64 = 67;
/// `part_write(handle, sector, buf, len) -> len`: as [`PART_READ`], writing `len`
/// bytes of `buf`. Durable only after [`PART_FLUSH`]. Needs WRITE; Permission on
/// a disk that cannot make writes durable.
pub const PART_WRITE: u64 = 68;
/// `part_flush(handle) -> 0`: makes every write before it durable. Needs WRITE.
pub const PART_FLUSH: u64 = 69;
/// `endpoint_mint(endpoint, kind, rights, badge) -> handle`: a new handle of a
/// server-backed kind (`Dir` or `File`) on the caller's own endpoint, which
/// needs MINT. Its rights are `rights` within that kind's ([`super::fs`]); a
/// call on it reaches this endpoint with `badge` and those rights in
/// [`super::handle::RecvInfo`]. The server hands it on with REPLY_H.
pub const ENDPOINT_MINT: u64 = 70;

// ---- Lane K, 71-72 and 80-89 ----

/// `proc_stop_once(name_ptr, name_len, once_badge, entry_id) -> count`:
/// [`PROC_STOP`] for the shell, only with the user's yes (ADR 0001 D6). Needs a
/// Job handle with STOP ([`super::cap::STOP`]), and the caller must hold the
/// `ONCE` handle with badge `once_badge`, or, with `once_badge` 0, a handle to a
/// standing rule that covers the call ([`RULE_CHECK`]; Permission if none does). The kernel rebuilds the call shown on
/// menu `entry_id`, `process_stop("<name>")`, and checks it as [`ONCE_CHECK`]
/// does, which uses the `ONCE` up; only then does it stop, by PROC_STOP's rules.
/// Invalid for another call, NotFound for a badge the caller does not hold or the
/// kernel does not know, Revoked once its request ended.
pub const PROC_STOP_ONCE: u64 = 71;
/// `rule_check(pid, call_ptr, call_len) -> 0`: whether the process `pid` holds a
/// live handle to a standing rule (an "Always allow") that covers the call, in
/// canonical text (`service_stop("indexer")`), for a server that runs calls for
/// it (ADR 0002 D2a). Needs [`super::cap::SUPERVISE`]. Permission when no rule
/// covers it; NotFound for no such process.
pub const RULE_CHECK: u64 = 72;
/// `model_fill(partition, extents, count, offset) -> filled` (P2 task 10, ADR
/// 0004 §8; from lane K's block 80-89): copies the model store's model into the
/// runs the kernel reserved at boot from `kai-modelhint 1`. `extents` points to
/// `count` (first block, blocks) pairs of u64, at most 64, naming 4 KiB blocks of
/// the partition in file order, starting at byte `offset` of the file, which
/// must be where the last call stopped. Returns the bytes filled so far; at the
/// model's length the kernel checks its GGUF header and FNV-1a64 and makes it
/// the model, or refuses it (Invalid). `count` 0 gives up: `fs` found the hinted
/// file missing or short, the runs are freed and MODEL_MAP answers NotFound.
/// Needs a `Partition` handle with READ. NotFound when no model is waiting.
pub const MODEL_FILL: u64 = 80;
/// `once_check_for(pid, badge, digest_ptr) -> 0`: [`ONCE_CHECK`] for a server
/// that runs a call for process `pid`: the `ONCE` must also be one `pid`
/// holds, so a process that only saw the badge cannot spend it. Needs
/// [`super::cap::SUPERVISE`]. NotFound when `pid` does not hold it; pid 0, the
/// kernel's own request, holds no table and is not checked for one. Numbered at
/// merge (lane K's spare block).
pub const ONCE_CHECK_FOR: u64 = 82;
/// `entropy(buf, len) -> len`: fills `buf` with `len` random bytes, at most
/// [`ENTROPY_MAX`], from the kernel's ChaCha20 generator, seeded at boot from the
/// CPU's RDSEED (or RDRAND) and reseeded from it every minute or MiB. Needs no
/// capability, like getrandom: for keys (S-engine's device key) and TLS (P5).
/// TooBig, with nothing written, over [`ENTROPY_MAX`];
/// [`super::Error::NoEntropy`] on a CPU with neither instruction, so a caller
/// never gets weak bytes and refuses to make a key.
pub const ENTROPY: u64 = 83;
/// The most bytes one [`ENTROPY`] call returns.
pub const ENTROPY_MAX: usize = 256;
/// `resolve_on(dest, host_ptr, host_len, out_ptr, out_cap) -> addresses`:
/// [`RESOLVE`]'s answer, on the `NetDest` handle `dest`, which needs the
/// RESOLVE right and names a per-app record (ADR 0001 D2, P5 task 1). Only a
/// name under one of the record's host suffixes is looked up (Permission
/// otherwise, and for a dotted address, which needs no lookup), so a name the
/// app was not given never leaves in a query. The record keeps the addresses
/// for its connects until their TTL runs out. Addresses a
/// name may not lead to (this machine, the link, a private network) are left
/// out of the answer; Private when nothing else is left (Network stays a
/// lookup that failed). Revoked once the grant node `dest` was given under
/// is, a lookup under way included: nothing is then kept or given. Numbered
/// at merge, K's block.
pub const RESOLVE_ON: u64 = 84;
/// `netdest_narrow(dest, spec_ptr, spec_len, rights) -> handle`: a new
/// `NetDest` handle, with `rights` (each held by `dest`), to a new record that
/// allows no more than `dest`'s: the `netdest` crate's text form at
/// `spec_ptr`. `dest` needs DUPLICATE. Permission if the new one would allow
/// any address, port, protocol or host `dest`'s does not; Invalid for bad
/// text or rights. A handle only shrinks. The new handle is under the grant
/// node `dest` was given under, if any, so a [`GRANT_REVOKE`] that reaches
/// `dest` reaches it too. Numbered at merge, K's block.
pub const NETDEST_NARROW: u64 = 85;
/// `power_reboot() -> !`: restarts the machine through the firmware's
/// ResetSystem, as an update's restart does. Needs [`super::cap::POWER`]
/// (Permission without it), which only the shell may hold. Busy until this
/// boot's lever has written its boot record, and while `fs` holds a call: ask
/// again. It does not return; whatever the caller wants kept must already be
/// committed (`fs` makes each change durable before it answers). Numbered at
/// merge, K's block (backlog item 13).
pub const POWER_REBOOT: u64 = 86;
/// `power_off() -> !`: turns the machine off through the firmware's
/// ResetSystem (a shutdown), on the same rules as [`POWER_REBOOT`]: needs
/// [`super::cap::POWER`] (Permission without it), Busy until this boot's
/// lever has written its boot record and while `fs` holds a call. Where the
/// firmware cannot turn it off (no runtime services, or ResetSystem returns),
/// the console shows that it is safe to switch off and the machine halts. It
/// does not return. ACPI's \_S5 (uACPI, S07-3) comes later, ahead of this
/// fallback. Numbered at merge, D's block (ADR 0007 §8).
pub const POWER_OFF: u64 = 134;
/// `shell_interrupt() -> pid`: the person's Stop or Esc for the line the shell
/// runs. The kernel marks the process named `shell` interrupted and wakes it. For
/// the rest of the line, a call it makes ends Interrupted while no server has
/// taken it (one a server took is waited for: its change and its undo record
/// come back), and [`INTERRUPTED`] answers 1. The flag never outlives the
/// line: the shell taking its next request clears it.
/// Needs [`super::cap::INPUT`], the person's keys, which only `desktop` holds;
/// NotFound when no shell runs. Numbered at merge, K's block (86 is
/// POWER_REBOOT, #879).
pub const SHELL_INTERRUPT: u64 = 87;
/// `call_submit(route, request_ptr, request_len, timeout_ms) -> 0`: sends a
/// request through the `Service` route `route` as [`CALL_H`] does, but does not
/// wait: one call per process may be in flight, and [`CALL_POLL`] collects it.
/// No handles move either way. Busy while one is in flight. When it ends (its
/// reply, its deadline, or the person's Stop) a wait in [`SVC_RECV`] or
/// [`RECV_H`] with no request queued returns Woken. For the shell, which serves
/// app reads while `llm` answers (no THREADS). Numbered at merge, K's block.
pub const CALL_SUBMIT: u64 = 88;
/// `call_poll(reply_ptr, reply_cap, wait_ms) -> len`: the call [`CALL_SUBMIT`]
/// sent, waiting up to `wait_ms` (0: not at all) for it to end: its reply, its
/// deadline, a revoked route, or the person's Stop while no server has taken
/// it (a taken call is waited for). Busy while it is still in flight. Once it
/// ended, the reply's length (copied up to `reply_cap`), or [`CALL_H`]'s errors
/// (TimedOut, Dead, Unavailable, Interrupted, Revoked), and the call is gone.
/// A call whose deadline passes before any server takes it is never taken.
/// NotFound with none. Numbered at merge, K's block.
pub const CALL_POLL: u64 = 89;

// ---- G-core, 73-79 ----

/// `display_claim(&mut DisplayInfo) -> handle`: stops the console painting and
/// hands over the screen's back buffer as a kernel-owned `Shm` (MAP, READ,
/// WRITE; not DUPLICATE or TRANSFER), 4 KiB pages of XRGB8888 rows,
/// [`crate::display::DisplayInfo`] saying their shape. Needs a `Display` handle.
/// Busy while the screen is the console's after Ctrl+Alt+F12, until the second
/// press; NotFound without a display. The kernel revokes the `Shm` when its
/// holder exits or Ctrl+Alt+F12 is pressed (ADR 0005 §2).
pub const DISPLAY_CLAIM: u64 = 73;
/// `display_flush(rects, n) -> 0`: puts up to [`crate::display::MAX_FLUSH`]
/// rectangles ([`crate::display::FlushRect`]) of the claimed back buffer on
/// screen: a transfer and flush each on virtio-gpu, nothing on GOP. Needs the
/// claim.
pub const DISPLAY_FLUSH: u64 = 74;
/// `display_cursor(image, hot_x, hot_y) -> 0`: the 64x64 `0xAARRGGBB` hardware
/// cursor at `image` (16 KiB), its hot spot. NotFound without virtio-gpu (GOP
/// has none: `desktop` draws its own). Needs the claim.
pub const DISPLAY_CURSOR: u64 = 75;
/// `display_cursor_move(x, y) -> 0`: moves the hardware cursor's hot spot.
/// Needs the claim.
pub const DISPLAY_CURSOR_MOVE: u64 = 76;
/// `input_read(buf, cap, timeout_ms) -> n`: up to `cap` 16-byte
/// [`crate::input::InputEvent`]s from the kernel's one input queue, waiting up
/// to `timeout_ms` for the first. Needs an `Input` handle. While the console
/// holds the screen the queue gets nothing but a
/// [`crate::input::Kind::Screen`] event when it changes hands.
pub const INPUT_READ: u64 = 77;
/// `term_read(buf, cap, since) -> len`: the kernel console's rows changed after
/// sequence `since` (0 for all), with their kinds, the cursor and the rows
/// scrolled, in `termcore::mirror`'s format, for the terminal window (P3 task
/// 8). Read-only. Needs a `Term` handle, which the kernel gives only to the
/// service `term` running the program `term`. TooBig, with nothing written,
/// when `cap` is under what the rows take; `termcore::mirror::MAX_BYTES` always
/// fits.
pub const TERM_READ: u64 = 78;
/// `input_to_console(on, pid) -> 0`: with `on` 1, keys go to the kernel
/// console's terminal instead of the input queue until the lease ends (no
/// timer ends it; calling again changes nothing), while the caller keeps
/// showing on the screen and
/// `pid`, the client whose window has the focus, is the terminal window: a
/// process holding [`super::cap::TERM`]. Permission, ending any lease, for any
/// other `pid`. `on` 0 ends it. Alt
/// and Alt+Tab still reach the queue. The kernel ends the lease itself on any
/// pointer button, Alt+Tab, Ctrl+Alt+F12, a claim, the holder's exit, and an
/// ask, which it answers on the console. Needs an `Input` handle and the claim.
pub const INPUT_TO_CONSOLE: u64 = 79;

// ---- S-engine, 90-99 ----

// ---- P, 100-109 ----

/// `boot_read(path_ptr, path_len, buf, cap) -> len`: copies the boot bundle's
/// file `path` into `buf` when it fits; its length either way. Only for a process
/// whose plan line's `bootfiles=` names the folder `path` lies beneath, run as that
/// line's own program (P4 task 1: `pkg` reads the image's signed repository).
pub const BOOT_READ: u64 = 100;
/// `comp_add(&live::Add) -> 0`: adds a version of a component from an
/// installed package, labelled `p-` and the first 12 hex digits of its SHA-256,
/// which the kernel computes and checks against the full digest given. It only
/// adds: a label already there is Busy, a full store NoMemory and an artifact
/// over [`crate::live::MAX_ARTIFACT`] TooBig. Only for the holder of `/system/pkg`
/// (its plan line's `dir=pkg`, run as that line's own program).
pub const COMP_ADD: u64 = 101;
/// `pkg_fetch(&HttpRequest) -> response len`: sends the request to the fixed
/// `pkgrepo=` mirror (ADR 0011 §8) and copies its response out, as [`HTTP`] does
/// for `llm=`. The request must be exactly one `crate::pkgrepo::request` builds,
/// a GET of at most 192 KiB of one repository file (Invalid otherwise); NotFound
/// when the command line names no mirror. Only for the holder of `/system/pkg`.
pub const PKG_FETCH: u64 = 102;
/// `pkg_time() -> seconds`: the date, seconds since 1970 UTC (Limine's date at
/// boot plus the time since), for `kaituf`'s expiry checks in `pkg`; NotFound
/// when the firmware gave none. Only for the holder of `/system/pkg`.
pub const PKG_TIME: u64 = 103;

// ---- A-core, 110-119 ----

// ---- D, 130-139 ----

// ---- C, 140-149 ----

/// `edit_call(msg, msg_len, reply, reply_cap) -> len`: sends the edit
/// service one request, as the kernel's own edit mode does, through the
/// kernel's session journal (so a restarted service gets the session back), and
/// copies its answer to `reply`. Only `comphost` holds the `Edit` handle, and
/// it sends only for an app whose package holds the `edit` grant (needs
/// [`super::cap::EDIT`], as COMP_FETCH needs COMPONENT). `msg` is an
/// `open ...` or a `cmd ...` (`editcore::ipc`) of at most
/// [`super::MAX_MESSAGE`] bytes: a sync or a replay is the kernel's alone, and
/// `cmd try`, which can take a minute, is refused, all as Invalid. The answer
/// keeps the line a build moved the cursor with (`#at path:line`) and is cut to
/// [`super::MAX_MESSAGE`]; `reply_cap` below that is Invalid. NotFound when
/// the edit service is not running. Numbered at merge, the first of C's block.
pub const EDIT_CALL: u64 = 140;
/// `card_ready() -> 0`: the shell has a card waiting for the trusted path
/// (the install card of an app Kai built in the background). The kernel's
/// terminal, when it waits at an empty prompt, `desktop`'s card can take an
/// ask and none is up, sends the shell `termcore::menu::TAKE_CARD` for it,
/// and asks the menu the reply holds as it asks any other. Only the process
/// serving `shell` may call it (Permission otherwise); calling it again before
/// the card is taken changes nothing.
pub const CARD_READY: u64 = 141;

// ---- V, 150-159 ----

// ---- M, 160-169 ----

/// `mem_reserve(bytes) -> addr`: `bytes` (whole pages) of fresh address space,
/// with nothing mapped; it can be far larger than what will be committed (room
/// for guard regions). At most 64 reservations at once. Invalid for zero bytes,
/// NoMemory when the region or the table is full.
pub const MEM_RESERVE: u64 = 160;
/// `mem_commit(addr, bytes) -> 0`: maps zeroed read-write pages over
/// `[addr, addr + bytes)` of a reservation; pages committed already stay as they
/// are. Commits grow from the reservation's start: one past its committed end
/// is Invalid, as is one past its end. Counted against the page quota: past it,
/// NoMemory, with what fitted committed.
pub const MEM_COMMIT: u64 = 161;
/// `mem_release(addr) -> pages`: unmaps the reservation starting at `addr` and
/// gives every committed page back to the system; how many. NotFound for any
/// other address.
pub const MEM_RELEASE: u64 = 162;
/// `proc_quota_set(pid, pages) -> old`: process `pid`'s page quota, which its
/// heap, `Shm` objects and MEM_COMMIT charge against, becomes `pages`; the old
/// one. Pages held past a lower quota stay, and the next allocation fails; the
/// admission rule counts them until they are given back.
/// Invalid under 64 pages; Permission to lower the shell's, the supervisor's,
/// the model service's or `desktop`'s. Needs SUPERVISE (P3 task 12). A third
/// argument of [`QUOTA_LOWER_ONLY`] makes `pages` a ceiling (#517): a quota at
/// or under it is left as it is; any other non-zero one is Invalid.
pub const PROC_QUOTA_SET: u64 = 163;
/// PROC_QUOTA_SET's flag: lower the quota to `pages`, never raise it.
pub const QUOTA_LOWER_ONLY: u64 = 1 << 0;
/// `proc_class_set(pid, class) -> 0`: process `pid` runs `normal` (0) or
/// `background` (1) on the `classes` policy from now on, every thread; SCHED_STATS
/// shows it. Permission to make the shell, the supervisor, the model service or
/// `desktop` background; Busy while a tuning trial runs. Needs SUPERVISE.
pub const PROC_CLASS_SET: u64 = 164;
/// `proc_alive(pid) -> 0|1`: whether a live process has `pid` (1) or none
/// does any more (0); pid 0, the kernel, always runs, as for
/// [`PART_PEER_ALIVE`]. For a holder of many clients' pids (`desktop`'s
/// windows) to learn which have ended without a table of every process:
/// needs [`super::cap::DISPLAY`] or [`super::cap::SUPERVISE`] (which LIST
/// already needs), Permission otherwise, so no app watches when the person's
/// processes start and end (ADR 0001). Numbered at merge, M's block; 165 is
/// SHM_SIZE's (#1141).
pub const PROC_ALIVE: u64 = 166;
/// `proc_name(pid, ptr, cap) -> len`: the name live process `pid` runs
/// under, from the process table, for `desktop`, which knows every caller
/// by it however many processes run: METRICS lists only the first
/// [`super::MAX_METRIC_PROCESSES`] (H3-8). Needs [`super::cap::DISPLAY`] or
/// [`super::cap::SUPERVISE`], as [`PROC_ALIVE`], whose answer a name gives
/// too; Permission otherwise. NotFound when `pid` is not running (pid 0,
/// the kernel, has no name); TooBig when `cap` is under the name's length,
/// at most [`super::MAX_NAME`]. Numbered at merge, M's block.
pub const PROC_NAME: u64 = 167;
/// S14-2 (spike, never merged): `mem_exec(addr, bytes) -> pages`: the committed
/// pages of `[addr, addr + bytes)` in a reservation become read-execute (no longer
/// writable). Invalid outside the reservation area or unaligned.
pub const MEM_EXEC: u64 = 168;
// `mem_exec(addr, bytes, exec)`: with `exec` 0 the pages become read-write again.

// ---- U, 170-179 ----

/// `slot_info(handle, slot, &mut update::SlotInfo) -> 0`: slot `slot`'s
/// partition ([`super::update::R`], `A` or `B`) on the boot disk, the slot this
/// boot runs in, and whether SLOT_WRITE would take it now. Needs an `Update`
/// handle with INSPECT. NotFound when the disk has no such partition.
pub const SLOT_INFO: u64 = 170;
/// `slot_read(handle, slot, sector, buf, len) -> len`: reads `len` bytes from
/// sector `sector` of the slot. `len` is whole sectors, 1 to
/// [`super::update::MAX_IO`] bytes, wholly inside the slot; Invalid otherwise.
/// Needs READ.
pub const SLOT_READ: u64 = 171;
/// `slot_write(handle, slot, sector, buf, len) -> len`: as [`SLOT_READ`],
/// writing. Permission for the slot this boot runs in, and for R unless that
/// slot is committed (ADR 0008 §10). Durable only after [`SLOT_FLUSH`]. Needs
/// WRITE.
pub const SLOT_WRITE: u64 = 172;
/// `slot_flush(handle, slot) -> 0`: makes every write to the slot's disk before
/// it durable. Needs WRITE.
pub const SLOT_FLUSH: u64 = 173;
/// `bootrec_get(handle, buf) -> 64`: `KaiBootState` as the firmware holds it,
/// 64 bytes into `buf`. NotFound when there is none, Unavailable without
/// runtime services. Needs READ. Like BOOTREC_SET and SLOT_WRITE, Busy until
/// this boot's own boot lever has written the record (`kernel/src/slots.rs`).
pub const BOOTREC_GET: u64 = 174;
/// `bootrec_set(handle, buf, one_shot, restart) -> 0`: writes the 64-byte
/// record at `buf` (its CRC must hold), and Limine's one-shot for `one_shot`
/// (a slot, or [`super::update::NONE`] to delete it); a one-shot naming a slot
/// the record says may not boot is Invalid, as is a trial staging over the
/// committed slot. A record that drops a commit or a floor the firmware holds
/// (one read before probation committed the running slot) is Busy: read
/// again, or `bootslot::rebase`, and set again (`bootslot::may_set`). With
/// `restart` 1 the machine then resets into it. Needs WRITE.
pub const BOOTREC_SET: u64 = 175;
/// `trust_root(handle, buf, cap) -> len`: the TUF root this slot was built
/// with (ADR 0008 §2, `kai.root.json` in its bundle), the device's trust
/// anchor until `/system/trust` caches newer ones. NotFound without one;
/// Invalid if longer than `cap`. Needs READ.
pub const TRUST_ROOT: u64 = 176;
/// `trust_time(handle) -> seconds since 1970 UTC`: Limine's date at boot plus
/// the time since boot, the clock TUF's expiry checks use (ADR 0008 §7).
/// NotFound when the firmware gave no date. Needs READ.
pub const TRUST_TIME: u64 = 177;

// ---- G-core, second block, 180-189 ----

/// `ask_read(handle, buf, cap) -> len`: the ask waiting for `desktop`'s card, as
/// its log entry id, its call in canonical text (`termcore::once::call_text`)
/// and its question, one per line; 0 when none waits. Reading marks the trusted
/// layer alive: the kernel posts asks to the card only while `desktop` reads,
/// and asks on the console otherwise (ADR 0005 §7). TooBig, with nothing
/// written, when `cap` is too small. Needs an `Ask` handle, which the kernel
/// gives only to the service `desktop` running the program `desktop`.
pub const ASK_READ: u64 = 180;
/// `ask_answer(handle, id, yes, digest_ptr) -> 0`: answers ask `id` from the
/// card, Run (`yes` 1) or Don't (0). `digest_ptr` points at the 32-byte
/// `termcore::once::digest_call` of the call the card showed; NotFound, and
/// no answer, unless that is the posted ask's. The kernel then mints the
/// `ONCE` as for the console's menu. Needs an `Ask` handle.
pub const ASK_ANSWER: u64 = 181;
/// `event_post(line_ptr, line_len) -> 0`: puts one event for standing
/// instructions in the kernel's box (P3 task 11), one line as
/// [`super::event::Event::parse`] reads it: a window event or idle. Invalid for
/// any other line, and for `time`, which the kernel adds itself. Only the
/// display holder posts: it needs [`super::cap::DISPLAY`], which the kernel
/// gives only to `desktop`. The box keeps [`super::event::BOX`] events; past
/// that the oldest goes, and is counted.
pub const EVENT_POST: u64 = 182;
/// `event_read(buf, cap) -> len`: takes the box's events, one line each,
/// oldest first, then a `time <minute>` (UTC) for each minute of the day begun
/// since the last read; first `dropped <n>` when events were lost since the
/// last read. 0 when none wait. Only the process serving `shell` may read.
/// TooBig, with nothing taken, when `cap` is under
/// [`super::event::READ_BYTES`].
pub const EVENT_READ: u64 = 183;
/// `app_ctl(name_ptr, name_len, verb, buf, cap) -> len`: the kernel sends
/// `ctl suspend` (`verb` 0), `ctl resume` (1), `ctl keep-running on` (2) or
/// `ctl keep-running off` (3) to the app service `name`, as its own request,
/// and writes the reply into `buf`. For the supervisor, which runs
/// `app_suspend` and `app_resume` for a standing instruction after RULE_CHECK
/// (P3 task 11), and the shell's keep-running switch (P3 task 12b): needs
/// [`super::cap::SUPERVISE`]. Invalid for another verb; NotFound with no such
/// service; TimedOut when the app did not take it within 5 s, and at once
/// when the app's process ends with it still queued; Dead when it took it
/// and did not answer, or died with it (it may have taken effect).
pub const APP_CTL: u64 = 184;
/// `app_call(name_ptr, name_len, req_ptr, req_len, buf, cap | wait_ms << 32) -> len`: the
/// kernel sends `req`, a `kai-call 1`, a `kai-undo 1` or `kai-actions 1`, of at most
/// [`super::ipc::MAX_MESSAGE`] bytes, to the app service `name` (a process
/// holding [`super::cap::COMPONENT`]), and writes its reply into `buf`. For
/// the supervisor, which forwards the agent core's calls to apps' actions (P4,
/// a v0.1 bridge until per-app routes): needs [`super::cap::SUPERVISE`].
/// NotFound at once when no such app serves, so the supervisor can start it;
/// Invalid for any other request; TimedOut when no app took the call within
/// `wait_ms` (0, or more than 5,000, is 5,000): it never ran, and may be sent
/// again. Dead when the app took it and did not answer in that time, or died
/// with it: it may have run, so it is not sent again.
pub const APP_CALL: u64 = 185;

// ---- S-io, second block, 190-191 ----

/// `part_peer_alive(partition, pid) -> 0`: whether process `pid` still runs,
/// for `fs`, so that an action whose owner died is aborted rather than holding
/// every later change at Busy. Needs a `Partition` handle (any rights), so only
/// `fs` can ask. NotFound once `pid` has exited; pid 0, the kernel, always runs.
pub const PART_PEER_ALIVE: u64 = 190;
/// `part_peer_name(partition, pid, ptr, cap) -> len`: the name of live process
/// `pid`, read from the process table, for `fs`, which opens a caller's own
/// folder of `/system/apps` by it and nothing else. Needs a `Partition` handle
/// (any rights), so only `fs` can ask. NotFound when `pid` is not running (pid
/// 0, the kernel, has no name); TooBig when `cap` is under the name's length,
/// at most [`super::MAX_NAME`].
pub const PART_PEER_NAME: u64 = 191;

// ---- N, network (P5), 192-199 ----

/// `net_connect(dest, addr, port, flags) -> stream`: a TCP stream to
/// `addr`:`port` (the IPv4 address as a big-endian `u32`), on the `NetDest`
/// handle `dest`, which needs CONNECT and must allow it: in its literal
/// ranges, or an address it resolved within the answer's TTL, on its ports
/// (never a loopback, link-local or broadcast answer). Returns at once with a
/// `Stream` handle; [`NET_POLL`] says when it is connected or failed.
/// `flags`: [`super::net::STREAM_BULK`]. Permission where the destination
/// does not allow it, or while the day's bytes are spent (which can be brief:
/// a receive in flight holds its `cap` of them until it reads, so ask again
/// before treating the day as done); Busy past [`super::net::STREAMS_PER_PROCESS`],
/// [`super::net::STREAMS_MAX`], or 4 bulk streams in all or 2 of one
/// process's; Unavailable with no address yet. Closing the handle closes the
/// stream. The stream is under the grant node `dest` was given under, if any:
/// a [`GRANT_REVOKE`] of it aborts the stream at once, and its handle answers
/// Revoked from then on, as `dest` does. Numbered at merge (P5 task 2).
pub const NET_CONNECT: u64 = 192;
/// `net_send(stream, ptr, len) -> sent`: queues up to `len` bytes, at most
/// [`super::net::STREAM_MAX_CALL`] (TooBig over it); 0 while the send buffer
/// is full. Busy before it connected, Dead once it can no longer send,
/// Revoked once its grant was; Permission, sending nothing, when the bytes
/// would pass the day's bytes of the agent `NetDest` it was connected on. Permission can also be short-lived while another receive (or send) on the same meter holds its `cap` in the day's last bytes: ask again before treating it as spent for the day.
pub const NET_SEND: u64 = 193;
/// `net_recv(stream, ptr, cap) -> received`: up to `cap` bytes, at most
/// [`super::net::STREAM_MAX_CALL`]; 0 once the peer closed and everything was
/// read; Busy while nothing has come; Revoked once its grant was; Permission,
/// with nothing read, once the day's bytes of the agent `NetDest` it was
/// connected on are spent, as a send and a connect on it are refused then
/// (a stream that ended with everything read still gives 0). Permission can also be short-lived while another receive on the same meter holds its `cap` in the day's last bytes: ask again before treating it as spent for the day.
pub const NET_RECV: u64 = 194;
/// `net_poll(stream, want, timeout_ms) -> state`: waits up to `timeout_ms`
/// (at most 60 s) until the stream is any of `want` (the `STREAM_*` bits of
/// [`super::net`]) or has failed; its state then. Interrupted on Ctrl-C or a
/// kill; Revoked once its grant was, a wait under way included.
pub const NET_POLL: u64 = 195;
/// `net_close(stream) -> 0`: closes the stream and its handle; what was sent
/// still goes out. A revoked stream's handle closes too. A process that ends
/// has its streams aborted.
pub const NET_CLOSE: u64 = 196;
/// `net_time() -> seconds since 1970 UTC`: the date a TLS client checks
/// certificates against, Limine's date at boot plus the time since, as
/// [`PKG_TIME`] and [`TRUST_TIME`] give it. NotFound when the firmware gave
/// none. Needs `cap::NET` (P5 task 12: `fetch` and the other `kainet`
/// clients).
pub const NET_TIME: u64 = 197;

/// `clock_now() -> seconds since 1970 UTC`: Limine's date at boot plus the
/// time since, as [`NET_TIME`] gives it, for any process: the time of day is
/// no secret, and the shell answers "what time is it" with it. NotFound when
/// the firmware gave no date. Nothing reads the RTC again after boot, so a
/// VM that was paused or saved and resumed answers a time that is behind.
pub const CLOCK_NOW: u64 = 110;

/// `shm_info(handle) -> pages`: how many pages the `Shm` the handle names
/// holds, so a holder can check its size before it trusts a mapping (cc's
/// request `Shm`, which a short one would fault it in; audit G #7's
/// receivers). Any handle to it will do, whatever its rights: the size of an
/// object a holder can already name tells it nothing more. BadHandle for a
/// handle that is not an open `Shm`.
pub const SHM_INFO: u64 = 200;
/// `endpoint_badge(handle, out) -> 0`: the badge and rights of a `Dir` or
/// `File` handle on the caller's own endpoint, as [`ENDPOINT_MINT`] made it,
/// written to `out` as two u64, the badge and then the rights: how `fs` reads
/// the destination `Dir` a client moved to it with a Rename. Permission for a
/// handle on another process's endpoint, or of another kind, so no one else
/// learns a badge (ADR 0001); BadHandle for a handle that is not there, or a
/// raw value past u32; Revoked for one whose grant was revoked.
pub const ENDPOINT_BADGE: u64 = 201;
/// `part_peer_caps(partition, pid) -> caps`: live process `pid`'s capability
/// bits ([`super::cap`]), as the supervisor's SPAWN request gave them (only
/// the bits the kernel pins to a line, such as [`super::cap::POLICY`], are
/// kernel facts), read from the process table, for `fs`, which gives the person's own requests (the shell's, with
/// [`super::cap::POLICY`]) their share of the space reserve by them, never by
/// a name. Needs a `Partition` handle (any rights), so only `fs` can ask, as
/// [`PART_PEER_NAME`]. NotFound when `pid` is not running; pid 0, the kernel,
/// has none.
pub const PART_PEER_CAPS: u64 = 202;
/// `part_self(partition) -> pid`: the caller's own pid, for `fs`: pids only
/// count up, so a caller with a lower one ran before this `fs` started, and
/// may still think an action the last `fs` dropped is open (bug hunt 3,
/// H3-11). Needs a `Partition` handle (any rights), as [`PART_PEER_NAME`].
pub const PART_SELF: u64 = 203;

/// The end of the reserved blocks (see the table above): the highest number a
/// call may have. A call that is not there yet answers NotFound.
pub const MAX: u64 = 209;

#[cfg(test)]
mod tests {
    /// Every call constant in this file, by name and number, read from its own
    /// source so a new call needs no edit here.
    fn calls() -> alloc::vec::Vec<(&'static str, u64)> {
        include_str!("call.rs")
            .lines()
            .filter_map(|line| line.strip_prefix("pub const "))
            .filter_map(|rest| {
                let (name, value) = rest.split_once(": u64 = ")?;
                let value = value.strip_suffix(';')?;
                // Flags such as WRITE_LOG_ONLY are not call numbers.
                if value.contains("<<") || name == "MAX" {
                    return None;
                }
                Some((name, value.parse().ok()?))
            })
            .collect()
    }

    #[test]
    fn every_call_has_its_own_number_within_max() {
        let calls = calls();
        assert!(calls.len() > 60, "{} calls read", calls.len());
        for (i, (name, n)) in calls.iter().enumerate() {
            assert!(*n <= super::MAX, "{name} = {n} is past MAX");
            for (other, m) in &calls[i + 1..] {
                assert_ne!(n, m, "{name} and {other} share {n}");
            }
        }
    }
}

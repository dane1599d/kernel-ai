> **History.** This was `docs/roadmap.md` until 2026-12-29: the milestones M0-M10, the local-model steps L1-L7, and the status notes for P1 to P5 and the agents, as written at the time. Only link targets have changed since. Parts of it are out of date or contradict each other; [the roadmap](../roadmap.md) has the current state. Documents that cite `roadmap.md:<line>` mean commit ec5ecff (`git show ec5ecff:docs/roadmap.md`), and ones that cite the roadmap's sections 3 and 3b or a phase's status mean this file.

# Kernel AI: roadmap

Status: revision 3 (2026-10-20). M0-M9 and the Local LLM milestone were approved and built. Section 3b, the product roadmap, is a DRAFT for founder approval; nothing in it is built until the founder approves it. P0's decisions are ADRs in `docs/adr/`, accepted by the founder on 2026-10-22 except the OS licence, which is decided before v0.1.

- Decisions, settled and open: `docs/decisions.md`
- Evidence: the five merged memos in `docs/research/`, each merged from two independent research passes

## 1. What we are building

Kernel AI is our own operating system: a from-scratch x86_64 kernel in Rust, inspired by TempleOS, with a local LLM built into how the system is used and tuned.

- The shell is a REPL. Commands, scripts and plain-English requests all go to the same prompt.
- The system is live-editable. Every user-mode component's source is one step away, and a changed component reloads without a reboot.
- Every symbol, address and stack frame links to its source line, the most valuable idea taken from TempleOS.
- The kernel's scheduler and memory reclaim use swappable policies. The LLM selects and tunes policies but never sits in the scheduling path.
- The LLM runs locally, inside Kernel AI, on the CPU: the ring-3 `llm` service runs our own inference engine on a model file attached read-only. This replaced the remote Mac mini on 2026-10-19 (see the Local LLM milestone below).

Since 2026-10-20 the goal is a production-grade OS that people have a reason to use, with the local AI able to operate everything in it (section 3b). The proof of concept (M0-M10) is its foundation. It is not a gaming OS in the foreseeable future: no from-scratch kernel runs modern games.

## 2. Architecture

```
 User mode (from M7)
 +--------------------------------------------------------+
 | Terminal + REPL (Rhai, M8)                             |
 | Live-editable WASM (wasmi, M9)                         |
 | Supervisor: restart, rollback                          |
 | llm service: own engine, Qwen3 GGUF, SSE/AVX (L1-L4)   |
 | Policy agent: LLM hints (M10)                          |
 +---------------+----------------------------------------+
                 | syscalls, hint channel, read-only model map
 Kernel (static binary, never hot-swapped, soft-float)
 +---------------+-------------------------------------------+
 | Scheduler mechanism -- SchedPolicy trait (swappable)       |
 |   watchdog: a misbehaving policy is ejected -> fallback    |
 | Memory manager      -- ReclaimPolicy trait (swappable)     |
 | Interrupts, timers, SMP, virtio-net + smoltcp, virtio-blk  |
 | Framebuffer                                                |
 +------------------------------------------------------------+
```

The HTTP backend (`llm=IP:PORT`, an OpenAI-compatible server) stays only as CI's test double: since L5 a running model answers `script` too, and the server is asked only when none runs.

- **Policy hooks** are modelled on Linux sched_ext. The kernel owns run queues and context switching, a policy trait decides, and a watchdog with a round-robin fallback makes a bad policy survivable.
- **Hints, not decisions.** The LLM picks pre-built policies and sets bounded parameters. Policies apply them in microseconds.
- **Every LLM action is shown before it runs.** A generated script or policy change is displayed, confirmed, applied, and rolled back automatically if it faults during probation. Rollback never waits for the LLM. From P1 (section 3b), actions run by risk tier instead: read-only and reversible ones at once, the rest after a yes, all of them logged.
- **Never hot-swapped:** interrupt entry, context switch, page-table switching, the loader, the allocator, the fault path and the supervisor's core. Changing these means rebuild and reboot.

## 3. Milestones

Effort for M0 to M6 comes from the two research passes, which scoped the work differently. The local pass estimated 15-22 full-time weeks. The cloud pass estimated 22-45 person-weeks with a larger scope. Per-milestone figures are in `docs/research/rust-kernel-foundation.md`. M7 onward is estimated at the M6 review.

| Milestone | Deliverable | Exit test |
|---|---|---|
| **M0 Boot and harness** | Pinned nightly, `x86_64-unknown-none`, UEFI boot through Limine, serial log, framebuffer fill, `cargo xtask run/test`, GitHub Actions CI. Spikes: Rhai and wasmi build for our bare-metal target; a guest TCP connection reaches the Mac mini from QEMU in WSL2. | Boots under KVM and TCG and reports pass or fail through `isa-debug-exit`. CI is green. Spike results and boot-to-prompt time are recorded. |
| **M1 CPU and console** | GDT and TSS, IDT and exception handlers, panic backtrace, framebuffer text console with source links. | A breakpoint is caught and resumed. A page fault reports the address. A stack overflow hits the double-fault handler. The fault screen shows the source file and line. |
| **M2 Memory** | Frame allocator, page tables, guard pages, kernel heap, `ReclaimPolicy` trait with a CLOCK default, page-table layout ready for user mode. | A 1M-operation alloc/free stress test shows no leak. Map, unmap and protect tests pass. |
| **M3 Interrupts and time** | ACPI tables, LAPIC and IOAPIC, PS/2 keyboard, calibrated one-shot timer. | Keys echo. A 1 kHz tick stays within 2% over 60 s, measured against the VM clock, under KVM and TCG. |
| **M4 Preemptive scheduling** | Preemptible kernel threads, context switch, `SchedPolicy` trait, round-robin fallback, runtime swap, 200 ms watchdog. | With 8 CPU hogs and 1 interactive thread, key echo stays under 20 ms. A deliberately buggy policy is ejected and the system survives. |
| **M5 SMP** | Multi-core bring-up, per-CPU run queues, IPIs, load balancing. | At `-smp 4`, a 10-minute spawn, exit and sleep storm shows no deadlock or lost task, under KVM and TCG. |
| **M6 Network and terminal** | PCI, virtio-net with polling, smoltcp, graphical terminal with a fixed built-in command set, LLM client as a kernel task. | A typed command reaches the Mac mini LLM and the reply renders. A policy swap from the prompt works. |
| **M7 User mode and supervisor** | Ring-3 processes, syscalls, SMEP, SMAP and UMIP, one supervisor with a kernel-owned state region, LLM client moved to a ring-3 service. | Under `-cpu max`, a crashing service, a runaway process and a memory-hungry process are each killed and restarted without affecting the kernel. |
| **M8 REPL language** | Rhai REPL as the shell. The LLM writes a Rhai script under a grammar, the OS re-parses it, shows it, asks for confirmation, runs it in a fresh sandbox and logs it. | Gate first: the 50-task fluency test passes (70% first try, 90% after one repair). Then 20 scripted requests run correctly, and every generated script parses. |
| **M9 Live editing** | WASM modules with bundled source, in-OS editor, host build service, CBOR state migration, probation with automatic rollback. | A running component is edited live. A deliberately broken edit rolls back by itself. |
| **Local LLM (L1-L7)** | The model runs inside Kernel AI on the CPU: our own engine crates, SIMD in ring 3, a read-only model disk, then `kai> ask` answered by Qwen3-0.6B. Details below. | Each of L1-L5 has its own CI exit test; L4's `local-ask` and L5's `local-script` boot cases answer from a model disk with no LLM server. |
| **M10a AI policy agent** | The local model picks a scheduler policy: per-thread scheduler stats, the `classes` policy with background labels and bounded presets, a seeded simulator and trial judge, `tune` on the llm protocol, `cargo xtask tune --sim` on the host, then kernel-owned trials with guardrails and an icount A/B harness. Split from M10 by the founder on 2026-10-20. | On a synthetic interactive-plus-background workload, measured with deterministic TCG icount, the AI-chosen policy beats the default on interactive latency without starving background work, across repeated runs. |
| **M10b Demand paging** | Demand paging with an in-RAM swap target that models device latency (virtio-blk later), a second reclaim policy with presets, a memory card for `tune`. After L6 and M10a. | The agent-chosen reclaim preset beats CLOCK on the editor's latency under memory pressure, measured the same way. |

The fluency test in M8 now points at local models: since L5, `cargo xtask fluency --local ID` runs it through our own engine, exactly as the llm service runs the model. Against llama-server on the Windows host (`--llm`, CPU only) it stays a measuring tool for models the engine cannot run yet, such as L6's (Qwen3-4B by the founder's decision, with 1.7B and 8B measured alongside).

**M10a status (2026-10-20):** M10 is **not yet declared done**. Part 1 (#26) is the host rehearsal (`cargo xtask tune --sim`). Part 2 (#32) puts it in the OS: the `work` mix (`cargo xtask run --workload A`), SCHED_STATS and SCHED_TRIAL, kernel-owned trials with per-tick guardrails, enums in the constrained decoder, `tune [process][: intent]` at the shell with a typed yes, `tune undo` and a 10-minute ban, llmreplay, and the exit-test harness (`cargo xtask tune record`, `cargo xtask tune ab`, tune-ab.yml). Boot cases `tune-revert`, `tune`, `tune-local` and the icount `tune-ab` have not run in CI yet (GitHub refused jobs on billing). Until the real recording exists, `tune ab` runs a hand-written `--spec` and says it is not the exit test. Founder steps: the demo, tune-model.yml with mode demo (or `cargo xtask tune demo --local qwen3-4b-2507 --accel kvm` once a local accelerated VM exists), then the recording, tune-model.yml with mode record (or `cargo xtask tune record --local qwen3-4b-2507`), committing its `xtask/tune/decisions.json`, then tune-ab.yml; M10 is done when that passes.

**M10 status (2026-10-21, later):** **the exit test passes** on the recorded decision (PR #7, tune-ab run 39631429697). The founder's rule runs the default and the AI's choice in separate boots per seed, with every rule kept, including the 0.8x per-process floor and "labels only demote". Qwen3-4B, recorded inside the OS on main plus this branch (run 39628382163, summary da62717e..., matching CI's observe jobs), chose `classes/firm` with build-1 to build-4 and the indexer as background.

- **Mix A:** on seeds 1-5 the editor's p99 is 0.44-0.67x the default's (default 3.0-4.5 ms, candidate 2.0 ms), total background CPU is 1.00x, and every background process is at 0.96-1.05x.
- **Guards:** no ejection, no wait of 100 ms or more, quiet windows, and the canary repeats seed 1's digests.
- **Mix B:** the control, reported only.
- **Fixes that got here:** the kernel's `work` calibration ran build bursts 4x short; `classes` put labelled wakes behind hogs.
- **Still open:** a rare KVM `storm` loss of one thread in about 650,000 (twice in about 10 runs; it now logs the lost thread's state).


**M9 status:** M9a, the swap, migration, probation and rollback mechanism with prebuilt versions, is built and checked by the `live` boot case and the same scenario run on the host. M9b, the edit loop, is built and checked by the `edit` boot case and the same scenario run on the host first with real builds: a component edited in the OS is built on the host, committed to git, shown and confirmed, and runs live with its state; a compile error changes nothing and a broken edit rolls back by itself. That meets the M9 exit. M9c part 1 is built: `:state`, `ctl try` and `:try`, COMP_CONTROL for the edit service, `:why`, and build requests that say who wrote the source, with model-written source refused by the host. The build sandbox and the LLM draft path are parked. M9d (source navigation and persistence) is under way: panic locations, `:fault`, a PS/2 pointer spike checked by the `pointer` boot case, a session journal that gives a restarted edit service the founder's session back, the boot manifest, console cells, which keep a log line from splitting a typed line, and keys that edit the typed line (arrows, Home, End, Delete, Ctrl-C), both checked by the `terminal` case, are built. A version committed live now survives a reboot: notes boots the last version a boot committed, falling back to 2, and swaps to a newer committed one under probation, checked by the `manifest` and `manifest-good` boot cases. Builds run in the background: `build` answers at once, editing goes on while the host compiles, and a restarted edit service adopts a build its predecessor started, checked by the `edit` boot case's part F.

**Local LLM status:** L1 to L6 are built (L6 status below): since L6 the default model is Qwen3-4B-Instruct-2507 Q4_K_M, run by our engine on every vCPU. Since L5 the model acts on the OS: a plain-English request at `kai>` gets a script from the model on the `kai-model` disk, which the shell checks and runs by its tier, as it does a server's (since P1; before it, only after a yes); `cargo xtask fluency --local ID` runs the M8 gate on our engine (L5 status below). L1 to L4 make the MVP: `kai> ask` is answered by the model on the `kai-model` disk, run inside Kernel AI by the ring-3 `llm` service on the CPU, with no LLM server. L4 is checked in CI by the `local-ask` boot case on a generated model; the real Qwen3-0.6B waits for the founder's manual check, which needs a local accelerated VM (below). L1, the engine on the host: our own no_std crates `gguf`, `cpufeat`, `quant`, `bpe` and `infer` run Qwen3 Q8_0, and `cargo xtask setup` checks the PC, downloads a pinned model with resume and verifies its SHA-256. L3, the model disk: PCI bus 0 is enumerated once for virtio-net and virtio-blk; a read-only virtio-blk driver reads into a staging buffer the HAL no longer bounces; `cargo xtask run --model-disk PATH` attaches a model file read-only by an absolute path in a JSON `-blockdev`; and the kernel copies the `kai-model` disk into frames at boot, which MODEL_MAP (call 28) maps read-only into `llm`. The `blk` and `model` boot cases check it on generated odd-sized fixtures.

**M8 status:** the shell (M8a) and the LLM script path (M8b) are built and pass their CI cases against the mock server. The fluency gate and the 20-request exit test still need a real model; they now run against local models, the gate with `cargo xtask fluency --local qwen3-0.6b` (see above).

**Open follow-up:** M7's exit test is not written yet; the founder will write it (see `docs/decisions.md`). M7 merged with all earlier exit tests passing and the `net` and `terminal` cases running through the ring-3 llm service.

### Local LLM (L1-L7), approved 2026-10-19

The model runs on the CPU inside Kernel AI's ring-3 `llm` service, on our own clean-room engine. The MVP is L1-L4: `kai> ask` answered by Qwen3-0.6B Q8_0 on one thread. All callers keep the existing ask/script/explain/health IPC protocol. The decisions are in `docs/decisions.md`.

| Step | Deliverable | Exit test |
|---|---|---|
| **L1 Engine on the host** | New no_std+alloc crates: `gguf` (zero-copy reader for untrusted files), `cpufeat` and `quant` (Q8_0 only, a baseline tier and an avx2+fma tier chosen at runtime, bit-identical), `bpe` (byte-level BPE, the qwen2 pretokenizer, ChatML with thinking off), `infer` (qwen3 forward pass, f32 KV cache, greedy generation). `cargo xtask setup` checks the PC, recommends a model, downloads it with resume and checks its pinned SHA-256; `cargo xtask model chat\|check\|pin`; `cargo xtask bench quant` measures the Q8_0 kernels on the PC. | CI unit tests: every malformed GGUF fails with its named error; the dispatched quant tier equals the baseline bit for bit; bpe round trips and golden ids; a generated tiny qwen3 model matches a naive f32 reference within 1e-3 and gives the same 32 greedy tokens; the catalog parses, a tampered download is refused, and store paths on C: or in OneDrive are refused. |
| **L2 SIMD in ring 3** | x87, SSE and AVX on every CPU (XCR0 x87\|SSE\|AVX from `cpufeat`), eager per-thread XSAVE/XRSTOR, an init image before a thread's first ring-3 entry. Only `llm` and the test programs `probe` and `vecstress` move to a hard-float target; shell, supervisor and comphost stay soft-float. The kernel stays soft-float, and xtask checks its ELF for x87/SSE/AVX instructions. | A new `fpu` case: vector state survives preemption, system calls and migration, a new process starts clean, and the case fails if AVX2 was not exercised. `probe` ops 0-2 must work. |
| **L3 Model disk** | PCI bus 0 enumerated once for virtio-net and virtio-blk; a read-only virtio-blk wrapper (the HAL's `share` learns not to bounce a contiguous direct-map buffer); the kernel copies the `kai-model` disk into frames at boot and MODEL_MAP (call 28) maps them read-only for `llm`. xtask attaches the model file with an absolute path (`-blockdev`), since QEMU's drive paths stay relative. | `blk` and `model` cases on odd-sized fixture disks: the guest's hash equals the host's, a restarted `llm` maps the same bytes, and model frames are never freed. |
| **L4 Local ask (MVP)** | `llm` gains a local backend: parse, tokenizer, a KV cache sized to its quota, greedy `ask`. llmproto's types become backend-neutral first, so `:why` also goes local. A slim `:model`/`:setup` in the terminal, and "No AI model is set up. Everything else works; type :setup". The plan line names `burst_ms` and keeps `net`. `cargo xtask run --local ID` attaches a catalog model (`--model` keeps meaning the server's model name). | `local-ask` case under KVM and TCG: the terminal shows the golden answer xtask computed on the host from the same fixture file, and the mock server gets no request. A kill mid-answer remaps the model rather than reloading it. |
| **L5 Scripts local** | JSON-constrained decoding for `{script, summary}`, seeded sampling, a system-prompt KV prefix cache, `cargo xtask fluency --local`. | Constrained decoding always yields JSON the script parser accepts or refuses for a limit, as it would a server's; the `local-script` case (the fixture's script reaches the shell's checks with no server) and `live-local` (`:why` answered locally). |
| **L6 Speed and Qwen3-4B** | Threads in one address space, futex, per-thread burst accounting, AVX-512 with a VNNI tier, Q4_K/Q6_K, batched prefill, f16 KV, 2 MiB read-only model pages in one shared page-table subtree, background model loading. Default model Qwen3-4B-Instruct-2507 Q4_K_M, per the founder's decision; the fluency measurements check it against 1.7B and 8B. | K-quant tiers equal the baseline; a parallel matvec equals the single-thread result on every vCPU; manual 4B parity with llama.cpp. |
| **L7 Setup inside the OS** | A `:model setup` wizard, then in-OS download under its own plan (DNS, TLS in ring 3, and a writable store, which is new work). | Wizard and download boot cases against an xtask HTTPS mock. |

- **First demo** after L1, on the Windows host with no QEMU: `cargo xtask setup`, then `cargo xtask model chat "..."` answers from our own engine crates and prints tokens/s. The in-OS answer comes after L4.
- **Manual founder gate for L1** (needs the 640 MB file, not in CI): `cargo xtask model check` matches llama.cpp's greedy token ids for 3 prompts x 32 tokens and its tokenizer on 50 strings. The llama.cpp ids come from a manual `workflow_dispatch` GitHub Actions job that builds a pinned llama.cpp tag on a runner; no llama.cpp binary is downloaded to the dev PC.
- **A local accelerated VM is a founder gate before the in-OS demo.** WSL2 on the dev PC has no /dev/kvm and no svm flag (checked 2026-10-19), and QEMU is not installed. xtask gains `--accel wsl`, `--mem`/`--cpus` and a printout of the guest's CPU features and XCR0 early; WHPX is a measured fallback, not an assumption.
- **Speeds are estimates.** One thread of the 7700X under KVM: about 10-20 tokens/s for the 0.6B. Treat this as optimistic: NightRun, a hand-tuned AVX2 engine at llama.cpp parity, runs Qwen3-4B Q4_K_M at about 11 tokens/s on 8 cores (`docs/research/llm-in-a-from-scratch-os.md`). TCG is far below 1 token/s, so CI uses generated fixtures. L1's `cargo xtask bench quant` measures the Q8_0 throughput on the dev PC, so the projection is measured before L6 picks a model. The 0.6B proves the path, not the product.
- **M9d's boot to the committed version** keeps its design: the boot manifest lives in git refs on the host and the kernel command line, with no guest disk, so it does not wait for L3.
- **L1 status (2026-10-19):** built. The engine crates (`gguf`, `cpufeat`, `quant`, `bpe`, `infer`) pass their host tests and match a naive f32 reference on generated models; `cargo xtask setup` and `model chat|check|pin` and `bench quant` exist. Measured on the 7700X, one thread, dev build: a model with Qwen3-0.6B's shapes runs at about 25-28 tokens/s. The llama.cpp parity gate waits for the founder: `cargo xtask setup`, then `model check` once the goldens workflow has run on main.
- **L2 status (2026-10-19):** built. Every CPU runs ring 3 with x87, SSE and AVX (XCR0 0x7, an 832-byte XSAVE area per thread; the 7700X would need 2,432 bytes with AVX-512), saved eagerly at thread switches. The `fpu` and `probe` boot cases check it under KVM and TCG; `llm`, `probe` and `vecstress` build for the hard-float `user/x86_64-kai-user.json`; every xtask build fails if the kernel ELF has an x87, MMX, SSE or AVX instruction. That guard landed with commit 9 rather than 11, because commit 9 removes the trap that used to catch such an instruction.
- **L4 status (2026-10-19):** built; the MVP is done. llmproto's chat types are backend-neutral and the answer checks read a `Completion`. When MODEL_MAP succeeds, `llm` runs the model with `infer::chat`: a KV cache of up to 512 positions in 112 MiB, a header-only memory estimate that refuses an oversized vocabulary, greedy `ask` and `:why` with a 1 ms sleep after every token and a 120 s deadline; `script` stays on a server. With neither a model nor a server the terminal says "No AI model is set up. Everything else works; type :setup"; `:setup` prints the host commands and `:model` the machine check, the model's name, size and licence, and one timed test prompt. `cargo xtask run --local ID` attaches a stored catalog model. The `local-ask` case (KVM and TCG) boots a generated 153,691-byte model with no server and requires the exact golden answer xtask computed on the host, no request to the mock server, and a restarted `llm` that remaps rather than reloads the model. Manual founder check, once a local accelerated VM exists: `cargo xtask setup`, then `cargo xtask run --local qwen3-0.6b --accel kvm` (or `--accel whpx`), then `ask What does an operating system kernel do?` and `:model`, and record the tokens/s `:model` prints here.
- **L5 status (2026-10-20):** built; the model acts on the OS through scripts. With a model on the `kai-model` disk, a plain-English request at `kai>` is answered by it: the llm service decodes the JSON envelope `{"script":...,"summary":...}` under a token mask (`infer::json`), with seeded sampling (temperature 0.2, seed 42) and the script system prompt reused from a KV prefix cache; the shell checks the script again, shows it and runs it only after a yes, unchanged (since P1 it runs by its tier instead). A token past a script limit ends the answer, refused in the reader's words, so the shell's repair round works as for a server; the HTTP server is asked only when no model runs, which leaves it CI's test double. The context is 2,048 positions (448 MiB of KV cache for the 0.6B, a guest of about 2.1 GB). The `local-script` case (KVM and TCG) types a request at the terminal with no server: the generated model's script reaches the shell's checks and is refused exactly as xtask worked out on the host, twice, the second time with its prompt from the cache; `live-local` has `:why` answered by the local model; neither sends the mock server a request. `cargo xtask fluency --local ID` runs the M8 gate through our engine on the host; on the CI fixture it runs end to end and passes none of the 50 tasks, as a model of random weights should. The founder's gate, on the PC: `cargo xtask setup` once, then `cargo xtask fluency --local qwen3-0.6b`; expect Qwen3-0.6B to fail it and L6's Qwen3-4B to be the real test. In the OS, once a local accelerated VM exists: `cargo xtask run --local qwen3-0.6b --accel kvm` (or `--accel whpx`), then `show me the cpus please`.
- **L6 status (2026-10-20):** the kernel half is built (PR #25), and so is the engine half (PRs #28 and #31, below). Ring 3 gets AVX-512 state (XCR0 0xE7) where the CPU has it. A process holding `cap::THREADS` (llm only) runs up to 8 workers pinned one per CPU, with guarded stacks, futexes, last-thread-out teardown and kills that wake every thread; burst accounting is per thread, and time spent serving an open call is not charged (llm's sleep per token can go once the engine stops by its call's deadline). `user::pool` gives the engine one worker per CPU and `broadcast`; llm's plan line already has `+threads`. The model is held in 2 MiB runs and mapped by linking one shared read-only page-table subtree, which a restarted llm relinks at once. `cargo xtask run|test` take `--cpus N` and `--mem SIZE`. New boot cases: `threads`, `threads-kill`, `matvec`, `compute-keys` (keys still echo while every vCPU computes) and `bigmap` (the window past 4 GiB, exact frame counts).
- **L6 engine part 1 status (2026-10-20):** built (PR #28). `quant` runs Q4_K and Q6_K in baseline, avx2+fma, avx512 and avx512+vnni tiers, bit-identical to the baseline; `Product` runs any row range for one or more tokens, and `matvec_parallel` spreads products that share an input over a `Parallel` pool shaped like the kernel half's `user::pool::Pool`. `xtask/models.json` pins Qwen3-1.7B and Qwen3-4B-Instruct-2507 Q4_K_M, which setup does not recommend until part 2 runs K-quants. `cargo xtask bench quant` on the 7700X: the 4B's matrix products alone run at about 19-20 tokens/s on 4-8 host threads, against 21-22 from the memory read rate alone, and every kernel tier runs one matrix at or near the read rate from four threads on. Part 2 (below) built on it.
- **L6 engine part 2 status (2026-10-20):** built (PR #31); Qwen3-4B-Instruct-2507 Q4_K_M is the default. The forward pass runs each matrix in its file's type (Q8_0, Q4_K or Q6_K), prompts run in blocks of 32 tokens with exactly the bits of one token at a time, the KV cache is f16 (288 MiB for the 4B's 2,048 positions), and the matrix products and attention heads run on the llm service's pool, one pinned worker per vCPU, with the bits of one thread; `health` names the workers. `cargo xtask setup` recommends the 4B from 8 GB of RAM and the 1.7B from 4 GB, and `run --local` gives the VM every host core up to 8 under KVM or WHPX. The `local-ask` and `local-script` fixtures are K-quant mixes, so CI runs the K-quant path in the guest under KVM and TCG. Measured on the 7700X with `cargo xtask bench quant`, on a generated model with the 4B's shapes (host threads, scaled from 12 layers to 36, not the real file): about 13 tokens/s decoding and 37 tokens/s prefill on 8 threads (about 91 since the batched kernels, below). The founder's checks: `cargo xtask setup` (it offers the 4B), then `cargo xtask fluency --local qwen3-4b-2507` (M8's gate, the real test of scripts) and `cargo xtask tune --sim --local qwen3-4b-2507` (M10a's rehearsal); in the OS, `cargo xtask run --local qwen3-4b-2507 --accel kvm` (or `--accel whpx`) once a local accelerated VM exists. Not yet measured: 4B greedy parity with llama.cpp and tokens/s next to llama-bench, both waiting for the real file.
- **Prefill speed status (2026-10-20):** built (draft PR, "Faster prefill: batched K-quant matmul"). `quant` multiplies each weight row by up to 8 tokens at once in every tier, bit-identical to the one-token kernels, and `infer` runs a prompt block's per-token work on the workers. On the 7700X with generated 4B-shaped weights: prefill 20, 52 and 91 tokens/s on 1, 4 and 8 threads (10, 32 and 45 before), so a 650-token script prompt takes about 7 s instead of 14-18 s; decoding unchanged.

## 3b. Product roadmap (DRAFT for founder approval, 2026-10-20)

On 2026-10-20 the founder set the goal beyond the proof of concept: a production-grade operating system that people have a reason to use, with the local AI able to operate everything in it. The founder also asked for no rushing and the least technical debt. The order follows from that:

- **P0 decides first.** Every choice that is expensive to change later gets a written decision before code that depends on it.
- **The agent core comes before the features.** Each feature is then built AI-operable from day one, not retrofitted.

### Principles

- **AI-native.** Every feature declares its actions to the agent core when it is built: name, arguments, risk tier and undo. No feature ships without them.
- **Local and private.** The model runs inside Kernel AI. There is no cloud AI.
- **One security model.** Capabilities cover processes, apps, files, the network and agent actions alike.
- **Autonomy by tier, not blanket confirmation.** Read-only and reversible actions run immediately. Destructive, outbound or irreversible actions ask first, and some never run. Every action is logged and undoable where possible. From P1 on this replaces M8's "every action is shown before it runs".
- **Stable interfaces.** The syscall ABI, the app ABI and on-disk formats are versioned from their first release.
- **Design before building.** Each phase starts with a written design that is researched, judged and approved, as L1-L7 and M10 were.
- **Finish what is open first.** That means M10a (kernel-ai#2), faster prefill (kernel-ai#4) and the script fluency gate.

### Phases

| Phase | Deliverable | Exit test | Rough size | Depends on |
|---|---|---|---|---|
| **P0 Foundations** | Written decisions (ADRs), researched and approved before code, on the choices that are expensive to change later:<ul><li>the capability and permission model;</li><li>the agent action schema and autonomy tiers;</li><li>the app model and app ABI (WebAssembly components with WIT interfaces, so an app's interface also describes its actions);</li><li>storage: the filesystem, on-disk format versioning, and copy-on-write snapshots so undo is cheap;</li><li>graphics: the compositor and surface protocol, weighed against Wayland so P6's Linux apps can display without a rewrite;</li><li>running existing software: a Linux ABI layer or a ported browser engine, decided by a spike;</li><li>the driver model: virtio first, then real hardware; in the kernel or in user space;</li><li>updates and recovery: signed, A/B, with rollback;</li><li>release, licence and contribution terms.</li></ul>Accepted 2026-10-22 (the OS licence in 0009 deferred to before v0.1) in [`docs/adr/`](../adr/README.md): [0001 capabilities](../adr/0001-capabilities.md), [0002 agent actions and tiers](../adr/0002-agent-actions.md), [0003 app model](../adr/0003-app-model.md), [0004 storage](../adr/0004-storage.md), [0005 graphics and look](../adr/0005-graphics.md), [0006 existing software](../adr/0006-existing-software.md), [0007 drivers](../adr/0007-drivers.md), [0008 updates](../adr/0008-updates.md), [0009 licence and reuse](../adr/0009-licence.md), [0010 the agent's skill pack](../adr/0010-skill-pack.md), [0011 packages](../adr/0011-packages.md), [0012 the terminal compiler](../adr/0012-terminal-compiler.md), and the order of work after approval, [0000](../adr/0000-execution-plan.md). | Each ADR approved by the founder, with a spike wherever a decision rests on a measurement. | weeks | none |
| **P1 Agent core** | Everything the agent does goes through one layer:<ul><li>an action registry (name, description for the model, typed arguments, risk tier, undo);</li><li>constrained decoding into action calls;</li><li>tier enforcement in code;</li><li>an action log and `undo`.</li></ul>Today's levers are registered: system information, scheduler policy and `tune`, start/stop/restart of services and components, live edits and rollback, opening the editor at a line, and stopping a runaway program (ask). | Boot cases:<ul><li>plain-English requests become the right actions;</li><li>the auto tier runs without a prompt;</li><li>the ask tier prompts;</li><li>`undo` restores the previous state;</li><li>text the agent reads from data cannot raise an action's tier (prompt-injection test).</li></ul> | weeks (10-15 commits) | P0 |
| **P2 Files and storage** | A writable virtio-blk disk (NVMe on real hardware in P7), P0's filesystem with snapshots, a home directory, and settings and the model store on disk. File actions: list, read and create run at once; a move or an overwrite you plainly ask for runs at once with undo, and one the AI picks on its own asks (ADR 0002 question 9, decided 2026-10-27); delete goes through a trash. | Data survives a reboot. A power cut in the middle of a write leaves the filesystem consistent. `undo` restores a deleted file. | weeks to months | P0, P1 |
| **P3 Desktop** | virtio-gpu 2D in the VM (UEFI GOP on real hardware), a compositor, windows, fonts and text rendering, input focus, a launcher, an AI panel that is always available, and P0's app model with its UI API. | The OS boots to a desktop. Windows open, move and close. The agent opens apps and acts inside them. | months | P0, P1, P2 |
| **P4 Built-in apps** | Terminal, files, notes, settings, system monitor and model manager, plus the full-screen editor (M9d steps 10-12 fold in here). Every app declares its actions. | Per-app action tests driven by the agent. | months, overlapping P3 | P3 |
| **P5 Secure networking** | DNS, TLS 1.3 (rustls with a RustCrypto provider; the crates need approval), an HTTP client, verified downloads with resume, and in-OS model setup and download (L7 folds in here). Network permission is per app, and network actions are in the ask tier. | An HTTPS mock with a test CA: a cut connection resumes, and a bad certificate or bad hash is refused. | weeks to months | P0, P2 |
| **P6 Running existing apps** | P0's chosen route: either a Linux ABI layer (dynamic ELF loading, the syscalls, signals, sockets, a filesystem view, and display through the P3 compositor) or a ported browser engine. | A static Linux binary runs, then a GUI app, then a browser plays a YouTube video in the VM. | many months to a year or more | P2, P3, P5, M10b (ADR 0006: Linux in a small VM, which drops M10b and adds P1) |
| **P7 Real hardware** | Boot on the founder's PC: UEFI GOP display, NVMe, USB (xHCI) keyboard and mouse, the board's network chip and ACPI power; then audio and basic GPU modesetting. GPU compute for the model comes much later. | v0.1 boots and runs on the founder's PC from a USB stick. | months for one PC; years for broad hardware | P2, P3 |
| **P8 Production** | An installer, signed updates with A/B rollback, user accounts, fuzzing and a security review, crash reports, documentation, and licence and contributor terms. | A release checklist. | ongoing | all |
| **Packages** (a track across phases; [ADR 0011](../adr/0011-packages.md)) | `install <pkg>` at the terminal, with `apt install`, `apt-get`, `dnf`, `brew`, `winget` and `pacman -S` accepted as aliases. Signed `.kpkg` packages (a WebAssembly app plus its manifest), a TUF-signed static index on GitHub, a content-addressed store with numbered generations so `undo` puts the previous set back. P1: the `pkg_*` actions; P2: the store on disk; P4: built-in apps as packages, installs from the image and a local mirror (v0.1); P5: the online repository (v0.2); P6: Debian's own apt inside the Linux guest. A package the user names installs at once unless it needs a new permission; one the AI picks asks first. | Install, uninstall and rollback boot cases; a crash at any write leaves the store consistent; a tampered or rolled-back index is refused. | weeks per step | P1, P2, P4, P5 (online), P6 (apt) |
| **Terminal compiler** (a track; [ADR 0012](../adr/0012-terminal-compiler.md)) | TempleOS's idea: a `c>` prompt that compiles and runs C with HolyC's conveniences as you press Enter, through xcc (MIT) running as WebAssembly in a ring-3 `cc` service, with sessions, `:dis`, `undo`, and app components built inside the OS. No native code is generated at run time before v1.0. Rhai stays the shell and the AI's action language. Crates in P1-P2; the prompt ships in P4 beside the editor (v0.1). | A `c-prompt` boot case and spike S12-1's compile-and-run budgets; the AI writes C only after its own fluency gate. | weeks, within P1-P4 | P1, P2, P4 |
| **Agents** (a track; [ADR 0013](../adr/0013-agents.md), approved 2026-10-27 with defaults) | Several agents on the one local model. Each is a process with a kernel badge and a name in the log; a scheduler in `llm` always runs the user's request first, pauses a background agent mid-sentence and resumes it exactly (KV snapshots in RAM, spilled to a raw `kai-cache` region); per-agent quotas; long-term memory the user can read, edit and wipe (`kaimem`); local semantic search over files (`semindex`, Qwen3-Embedding-0.6B); goals with a deadline and a budget; and agents as signed packages. Host crates, spikes and a few refusing reservations before the v0.1 tag; the OS pieces after it (status below). | Spikes S13-1 to S13-5 (KV preemption, batch decoding, embedding, memory bait, goals) and a boot case per piece as it lands; the foreground's typing-to-done within 10% of S02-2's with two agents decoding. | about 13,000 lines with tests (est.), after v0.1 | P1, P2, P4; P5 for agents that fetch |

Still on the list from the proof of concept: M10a's proof recording, M10b demand paging (before P6, which needs it), and M7's exit test (the founder's).

### Releases

- **v0.1 "an AI-native OS you can try"** (in a VM): P1-P4, with M10a.
- **v0.2 "the internet and existing apps":** P5-P6.
- **v0.3 "on real hardware":** P7 on the founder's PC.
- **v1.0:** P8 and broader hardware.

Production grade is a multi-year program. The long poles are P6 (a browser) and P7 (drivers). Estimates are revised at each phase's design.

**P1 status (2026-10-27):** **done**: every exit case passes in `ci.yml`'s boot shards under KVM and TCG with the mock model, and both real-model gates pass on GitHub runners. Everything the agent does goes through one door (`shellcore::agentcore`):
- **The registry:** an action registry (`agentabi`, generated pack `dsl-1`).
- **The tagged call:** constrained decoding into one tagged call, with an `undo` call beside `say`, `clarify` and `script`.
- **Consent and tiers:** consent from the user's line and tiers enforced in code. A vague line runs one undoable reading and says `Taken as`.
- **Log, undo and menu:** an action log with compare-and-set `undo` and redo, and the Allow / Deny menu with standing rules.
- **Memory:** conversation memory on every backend.
- **Installs:** `install notes` and its aliases over RAM generations.
- **Scripts:** model-written scripts run in a pooled `scriptrun` child holding only run-tier handles.
- **The ONCE:** asked stops and restarts run only on a ONCE or a rule that the kernel or the supervisor checks, not the shell.

The cases are act-plain, act-run, act-ask, act-rule, act-undo, act-rollback, act-inject, act-never, act-vague, act-convo and pkg-local. Fluency: 48/50 (run 40458081415). actbench on main, seeds 42, 1 and 2 (run 40458077413): seeds 42 and 1 each: exact single calls 57/60, false runs 0 (bait and negation) and 0 from State, false asks on plain requests 2 (bar 6 or fewer), ambiguous clarified or asked 17/20 and 16/20 (bar 16), median free tokens per single call 6 (bar 12 or fewer), two-turn memory 19/20 (bar 18), M8 fluency through the script 47/50 (bar 45); pack_id 5cb3671b050b730e, mock pack 1,632 tokens. Seed 2, run by itself on main (run 40486461241) after the first job's 240 minutes ran out, matches them, with ambiguous 16/20; all three seeds pass. The plan and its 19 tasks are in `docs/plans/p1-agent-core.md`.

**P2 status (2026-11-04):** **closed**, with the kaifs throughput miss accepted for v0.1 by the founder.
- **Built:** a writable `kai-data` disk on virtio-blk and NVMe; kaifs format 1 with volumes, snapshots, undo, trash, retention and the GC; the ring-3 `fs` service over `kai-fs 1`, with `Dir` and `File` handles; and the model store with MODEL_FILL.
- **On main:** `blk-write`, `fs-reboot`, `fs-restart`, `fs-dead-client`, the power cut (`fs-actions`, `fs-powercut`, VirtualBox 20/20), the file rows and undo (`fs-act`, `fs-undo`, `fs-undo-reboot`), the trash with restore-by-name and empty-trash (`fs-trash`), `pkg-store`, and the model store (`model-store`, `model-store-bad`, and `llm` mapping the store's model; #236, #261, #314).
- **Accepted miss:** files move through kaifs at 25 MB/s write and 26 MB/s read in a release build under KVM (main 8a30277, 2026-10-31, after #325), under S04-2's 50 MB/s bar; the IPC alone passed. About 80% of the time is IPC round trips and the client. The speed work comes after v0.1.

The P2 close rows in `docs/decisions.md` have each case and the accepted miss.

**P3 status (2026-11-03):** **done**: every exit case of `docs/plans/p3-desktop.md` section 1 is a boot case in `ci.yml`'s shards and passes under KVM and TCG (that plan's section 10, #436).
- **Built:** virtio-gpu 2D, the `desktop` compositor with windows, fonts and focus, the `kai>` panel and its ask card, standing rules and profiles, and app windows on `uikit`.
- **The cases:** desk-boot, desk-windows, desk-agent, display-claim, desk-panel, desk-ask, desk-takeover, desk-restart, desk-standing, desk-standing-refused, desk-profile, desk-profile-floor and desk-perf.
- **Performance:** `desk-perf` is a gate under KVM, within S05-1's budgets at 1920x1080 (#476). A runner more than 3.5 times slower than the reference reports its figures without gating them (#584).
- **Not checked in a boot, by design:** parts of `desk-panel` and `desk-standing`, which host tests cover, and `desk-perf`'s (d) and 2560x1440.

**P4 status (2026-11-18):** **v0.1.0-rc.1 is out (tagged 2026-11-12, published 2026-11-14); rc.2 and v0.1.0 wait on the founder's key setup.** Tasks 1-15 are merged. v0.1 stays as cut on `release/v0.1`, plus the interim release signing and the founder's rc.1 VirtualBox fixes; Kai Desk and the internet pieces of P5 ship in v0.2 (the founder, 2026-11-18).
- **Built:** the seven built-in apps (Terminal, Files, Notes, Settings, System Monitor, Models and the Editor) on `uikit`, each with its actions; the built-ins as signed packages from the image's TUF repository, installs from a local mirror with `undo`, and the Apps sheet; the `c>` prompt, `cc build`, and Kai writing C at `c>` after S12-2 passed; themes; the release terms (MPL-2.0 with the DCO); and `release.yml`, dry-run on a throwaway tag.
- **On main:** all 12 exit cases, under KVM and TCG: `app-terminal`, `app-files`, `app-notes`, `app-settings`, `app-monitor`, `app-models`, `app-editor`, `pkg-image`, `pkg-install`, `desk-catalog`, `c-prompt` and `c-build`. `release-boot` imports a model into the release image in CI.
- **Not met yet:** the founder's key setup (`docs/release/root-ceremony.md`, "Interim: key files"), with which rc.2 and v0.1.0 are signed; the YubiKeys come later as root v2. Then `release/seq` 2 in the rc.2 release PR, and fluency and actbench on `release/v0.1`.
- **Waived for v0.1.0:** counsel's clearance search for the names (the founder, 2026-11-18; ADR 0009 D8's amendment). It comes before any filing.
- **The names are kept:** "Kernel AI" since the P4 plan's approval on 2026-10-27, and "Kai" since 2026-11-07 (#745), when the founder accepted the risk of the registered KAI marks for AI assistants that a first-pass trademark check found.
- **Kai builds apps** ([plan](kai-builds-apps.md), beside P4, not gating rc.1): all five pieces are on main, and its 20-request gate builds and opens 19 (bar 16).

The P4 plan's sections 3.5 and 11 have the v0.1 checklist and each case.

**P5 status (2026-11-18):** **closed, but for `Hold`**. Tasks 1-13 are merged, and every exit case passes on main under KVM and TCG. `Hold`'s transport is on main (#962, #964, #967); its outbox (#975, C) and its `net_send` row (A-core) are the one open item.
- **Built:**
  - `NetDest` per app, and `hosts:any` for the shell alone (the founder's "any site I name");
  - TCP streams on handles and the kernel's random generator;
  - TLS 1.3 in `kainet` on our RustCrypto provider, plus HTTP/1.1;
  - verified chunked downloads that resume after a cut or a reboot;
  - xtask's HTTPS mock with a test CA, in boot cases;
  - the `fetch` service, and apps' HTTPS through `kai:net`, asked per host;
  - P-F in consent, and quarantined reads;
  - installs from the online repository, online updates into the idle slot, and the model download in the OS.
- **On main**, under KVM and TCG (main run 43788445055 at c56f99c8 passed every shard):
  - `net-download` (the exit line above);
  - `net-dest`, `net-stream`, `entropy-boots`, `https-mock`, `fetch-service` and `net-grant`;
  - `pkg-online` (#752), `update-online` (#754) and `model-download` (#772, #824);
  - `net-pf`, `net-pf-page` and `net-pf-query`.
- **Open:** `Hold` alone, 4a (#975, C) and 4b (A-core). ADR 0002 D3 was answered by the founder and amended (#961). Task 14 is deferred to after the v0.1 tag.

The P5 plan's section 11 has each case.

**Agents status (2026-12-06):** **every OS row but S2, M2 and X2 is merged** ([`docs/plans/agents-os.md`](../plans/agents-os.md), its status table has each row's PRs). Each boot case the rows name is in `ci.yml`'s shards under KVM and TCG with the mock model.
- **Merged:**
  - the badge, the scheduler in `llm`, the KV pool and its spill, quotas (F1-F5: #1025, #982, #1963, #1824, #1833, #1864);
  - memory's volume and Settings (M1, M3: #1965, #1843);
  - the search service, keyword-only in the shipped plan, and `search_files` (S1, S3, S4: #1049, #1924, #1960, #1941);
  - goals, their rows and the panel's check-ins (G1-G3: #1759, #1885, #1822);
  - agent packages and their network budgets (P1-P5: #1183, #1821, #1871, #1913, #1925, #1939);
  - the `maint` agent (X1: #1858).
- **On main** (cases): `act-undo`, `agent-badge`, `agent-preempt`, `agent-spill`, `agent-quota`, `mem-volume`, `mem-volume-all`, `mem-remember`, `mem-settings`, `search-index`, `search-files`, `search-inject`, `goal-run`, `goal-set`, `goal-checkin`, `goal-answer`, `agent-pkg-run`, `agent-pkg-install`, `agent-net-budget` and `maint-propose`.
- **Open:**
  - S2, the embedder's admission, waits on the founder's answer (#1955 has the rule);
  - M2's part 2 (#1976);
  - X2's decisions rows and ADR 0013's status.

**Next step:** P2's open items above, while P3 (the desktop) and P4 go on from `docs/plans/`. Spikes run on `spike/*` branches.

## 4. Testing strategy

- **Every milestone has an automated exit test** that runs in QEMU and reports pass or fail through `isa-debug-exit`.
- **Host-side unit tests** with `cargo test` cover all pure logic: allocators, policy algorithms, parsers. Policies are tested in a host simulator before they run in the kernel.
- **Accelerators:** KVM in WSL2 for daily work, once the dev PC has it (the Local LLM gate above). TCG in CI, for single-stepping with gdb, and for deterministic icount measurement. WHPX is optional; it has open SMP and early-boot bugs, so no exit test depends on it.
- **Fault injection:** a buggy scheduler policy, a crashing or runaway service, and a broken live edit each have a test proving the system survives.
- **LLM evaluation:** the fluency set plus a fixed set of requests with expected scripts, run against local models. It measures parse rate, correctness and latency, and is re-run whenever the model changes. The engine is checked on the host against a naive f32 reference on generated models in CI, and against llama.cpp's greedy ids by hand.
- **Policy A/B:** the same synthetic workload under the default and the AI-tuned policy, in TCG icount mode, reported as relative numbers.

## 5. Risks

| Risk | Mitigation |
|---|---|
| First-kernel learning curve stalls progress | Small milestones with exit tests. blog_os and Asterinas as references. |
| Guest cannot reach a host service (the build service, an LLM server) from QEMU in WSL2 | Spike in M0. Under WSL2, QEMU's usual host address points at WSL2 itself, not Windows. The local model needs no network. |
| Silent XSAVE bugs give wrong answers, not crashes (L2) | The `fpu` case across preemption and migration, the fresh-process check, the probe flip and the kernel float guard. |
| The hand-written pretokenizer differs from Hugging Face on some non-English text (L1) | ASCII is exact; real-vocab goldens and the llama.cpp parity gate catch the rest, by hand. |
| No fast local VM on the dev PC (L4) | The accelerated-VM founder gate above; CI runs the in-OS cases under KVM and TCG with fixtures. |
| A hostile model file | The kernel checks only the magic and version; ring 3 parses everything with the hardened `gguf` crate, and the supervisor restarts `llm` with backoff. |
| Rhai or wasmi does not build for our target | Spike in M0. Fallback for the REPL is MicroPython. Fallback for live editing is WebAssembly only. |
| Small-model scripts are wrong or unsafe | Grammar plus re-parse, show-and-confirm, execution budgets, probation and rollback, and the fluency gate. |
| Rhai's `smartstring` dependency is MPL-2.0 and unmaintained | Licence policy decided by M8; replace or vendor it if needed. |
| WHPX bugs | KVM and TCG are the tested paths. |
| Scope creep toward games | Out of scope. A desktop is in scope since 2026-10-20 (section 3b). |
| Technical debt from early choices in a multi-year program | P0 decides the expensive-to-change designs first. ABIs and on-disk formats are versioned, and each phase starts with an approved design. |
| An autonomous agent is tricked by text it reads (prompt injection) | Tiers are enforced by code from each action's declaration, never by the model, and text read from data cannot raise a tier. P1's exit test checks it. |
| A browser and real-hardware drivers take years | v0.1 does not wait for them. P0's spike picks the cheapest route to a working browser, and P7 starts with one PC, the founder's. |

## 6. Next step after approval

M0 is small and settles the riskiest assumptions: KVM in WSL2, Rhai and wasmi on our target, and the guest reaching the Mac mini. If any spike fails, this roadmap is revised before M1. The M0 decisions in `docs/decisions.md` are confirmed with the founder when M0 starts.

# S14-2 `wasmtime-nostd` (spike, branch `spike/wasmtime-nostd`, never merged)

Wasmtime 51's runtime alone, `no_std`, no compiler, in a ring-3 process of ours,
loading a signed `.cwasm` made ahead of time. Pass and fail rules are in the P6
plan; the figures come from the `wasmtime-nostd` boot case's log (KVM).

## What is here

- `src/component.rs`: the component half. A component (WIT world in its doc:
  a `log(string)` import, `fib`, `greet(string) -> string` and four trap
  exports), loaded with `Component::deserialize`, linked with a host `log`, and
  run: first call, strings both ways, then each trap in a store of its own.
- `src/lib.rs`: the engine configuration shared by both sides, and `run`, which
  verifies an ed25519 signature over the `.cwasm`, then deserializes, instantiates
  and calls it, timing each step.
- `../s14-2-host`: compiles `WAT` for native x86-64 (baseline CPU, no host
  features inferred) and for Pulley, signs both with a fixed test seed, and writes
  `native.cwasm`, `pulley.cwasm`, `native-component.cwasm`,
  `pulley-component.cwasm`, their `.sig` files and `public.key` here. It then
  runs the Pulley component on the host, so a wrong answer shows before a boot.
  CI runs it too (`ci.yml`, lint job) and fails if the bytes differ from the
  committed ones: the `.cwasm` files the boot embeds are the ones CI makes.
- `user/src/bin/wasmtimespike.rs` and its `platform.rs`: the ring-3 program, with
  the glue Wasmtime's `custom` platform asks of an embedder: page size, mmap,
  remap, munmap, mprotect and two TLS slots. Memory is MEM_RESERVE plus
  MEM_COMMIT; `mprotect` with EXEC calls the throwaway **MEM_EXEC** (168; it was 167 until main gave 167 to PROC_NAME).
- Kernel: `MEM_EXEC` (`kernel/src/process/mem.rs`, `memory/user.rs`): makes the
  committed owned pages of a range read-execute (not writable). Throwaway, no
  capability check beyond the caller's own address space, never to be merged as is.
- `test=wasmtime-nostd` (KVM only): spawns the program with `spawned=<ns>` and
  the largest stack a process may have (4 MiB), expects exit 0. The program runs
  the component first, while cold, and times its first call from `spawned`.

## Findings

1. **The runtime alone builds and links for our hard-float ring-3 target** with
   `-Zbuild-std`. With `signals_based_traps(false)`, no `async` and no
   `custom-virtual-memory`, the only symbols it asks for are `wasmtime_page_size`,
   `mmap_new`, `mmap_remap`, `munmap`, `mprotect` and `tls_get`/`tls_set`.
2. **The ring-3 target's name breaks target-lexicon**, which Wasmtime needs and
   whose build script parses the target's name: `x86_64-kai-user` is
   "UnrecognizedOperatingSystem". `x86_64-kai-none` parses (unknown vendor is
   fine, OS `none`). This branch renames `user/x86_64-kai-user.json`. A real
   change would pick the name once.
3. **Native code needs one kernel call**: a way to make committed pages
   read-execute. The kernel had none (heap and MEM_COMMIT pages are NX). `MEM_EXEC`
   is that call; Pulley needs none.
4. **Cross-compiling the `.cwasm` needs Wasmtime's `all-arch` feature** on the host
   tool (an aarch64 Mac cannot otherwise target x86-64). Pass `Config::target`
   with the same triple the runtime has (`x86_64-kai-none`) or the engine refuses
   the file as built for another host. `Config::target` also stops host CPU
   feature inference, so the code is baseline x86-64 (SSE2).
5. **`wat`**: Wasmtime 51's `wat` feature wants `wat` 1.263; xtask pins 1.262, so
   the host tool depends on `wat` 1.262 directly.
6. **`cargo deny`: RUSTSEC-2026-0441, `pin-utils` unmaintained, was not
   Wasmtime's.** `pin-utils` came in through `futures-util` 0.3.31 (via `js-sys`,
   `web-time`, `rhai`, `shellcore`: the wasm32 build of rhai). Main's lock has
   `futures-util` 0.3.34, which no longer depends on it. This branch downgraded
   `futures-util` to 0.3.31 by hand (`cargo update -p futures-util --precise
   0.3.31`) to get past a transient index error while adding Wasmtime, and that
   is what added `pin-utils`. Wasmtime itself does not pull it: its only
   `futures` dependency is the optional one behind `async` and
   `component-model-async`, which this crate does not enable. Fixed by putting
   `futures-util` back to 0.3.34; no feature flag is needed and `deny.toml` is
   untouched. (The lockfile still lists `futures` 0.3.31 because Cargo locks every
   optional dependency of every feature; it is not built.)
7. **Native code needs Wasmtime's `custom-virtual-memory` feature**, even with
   `memory_init_cow(false)`: without it `has_virtual_memory` is off for an OS
   Wasmtime does not know, and `CodeMemory::publish` refuses to make code
   executable ("this target requires virtual memory to be enabled"). With it on,
   the embedder also defines `wasmtime_memory_image_{new,map_at,free}` (stubs
   here: copy-on-write images are off). `mprotect` must also be able to make
   pages writable again, because dropping a module unpublishes its code, so
   MEM_EXEC takes a flag: 1 read-execute, 0 read-write.
8. The Pulley run needs `memory_init_cow(false)` for the same reason (first boot:
   "virtual memory disabled at compile time -- cannot enable CoW").

9. **The component model needs nothing more of the platform.** Adding the
   `component-model` feature to the `no_std` runtime asks for no new embedder
   symbol; `Component::deserialize`, `Linker::func_wrap` and typed calls work as
   on the host. Cargo.lock only gains crates (wit-parser, wit-component and the
   component macro, all build-time; encoding_rs and simdutf8 at run time).
10. **A trap poisons the whole `Store`** in Wasmtime 51 once it holds a
    component: no wasm runs in it again (`CannotEnterComponent`), not even a new
    instance. A host that survives a trap must drop the store and make another;
    a fresh store answers. For F-1, one store per app (or per renderer) is the
    unit a trap ends.
11. **Stack overflow is a check, not a guard page**, with signal-free traps: the
    prologue compares against `max_wasm_stack` (1 MiB here). So the process
    stack must be larger than that plus the host's frames. Our default ring-3
    stack is 64 KiB and the most a process may ask for is 4 MiB
    (`MAX_STACK_PAGES`), which is short of the 8 MiB guest stack S14-1 asks for
    the renderer: F-1 needs a larger stack limit, or Wasmtime's stack on
    memory of its own.
12. **Component text syntax:** wast 262 refuses the old `(memory $i "name")`
    canon option; it must be `(memory (core memory $i "name"))`.

13. **Wasmtime 51.0.0 has 13 RustSec advisories, all fixed in 51.0.1**
    (`cargo deny` in CI, 2026-12-06), among them memory corruption when a
    component instantiates a module it does not export
    (RUSTSEC-2026-0633), a guest overflowing the stack through a stale limit
    on cross-thread re-entry, and missing Spectre guards on `memory.copy` and
    `memory.fill`. The spike moved to 51.0.1 (the `.cwasm` files change: each
    carries the version). F-1 should name 51.0.1 at least, not 51.0.0, and
    keep `cargo deny`'s advisories on for it.

## The bars (ADR 0014, S14-2)

| Bar | Figure | |
|---|---|---|
| It runs: a signed component from CI, native, read-execute | the boot case: `greet` over the canonical ABI, the host's `log`, four traps, a fresh store after them; the `.cwasm` files are byte for byte what CI made | passes |
| `.text` added at most 8 MiB | 1.19 MiB debug, 0.73 MiB release: `wasmtimespike` minus `probe` on the same target (Wasmtime with the component model, both engines' paths, ed25519 and the program; the `.cwasm` files are in `.rodata`) | passes |
| Start to first call at most 50 ms under KVM | 2.52 ms on 51.0.1 (2.46 ms on 51.0.0), from the kernel asking for the process (loading its debug ELF included) to `fib(20)`'s answer | passes |

Pulley on the host (aarch64 Mac, debug tool), for the shape only: verify 55 us,
deserialize and link 150 us, instantiate 96 us, first call at 0.33 ms.

## Component figures (boot case `wasmtime-nostd`, KVM shard 3, debug kernel and program)

CI run 47626983455 at `09b89e22` (Wasmtime 51.0.1), and run 47622200191 at
`2aea4ff9` (51.0.0). In 47626983455 the lint job also remade every `.cwasm`
and its signature and found them byte for byte the committed ones.

| | native component, 51.0.1 | 51.0.0 |
|---|---|---|
| `.cwasm` size | 13,576 B | 13,568 B |
| ed25519 verify | 137 us | 154 us |
| deserialize and link (engine, component, linker, `instantiate_pre`) | 273 us | 258 us |
| instantiate | 92 us | 94 us |
| start to first call (spawn to `fib(20)` returned) | 2,524 us | 2,464 us |
| traps | unreachable, out of bounds, divide by zero, stack overflow: each the right `Trap` | the same |

The module's figures on 51.0.1: native verify 128 us, deserialize 132 us,
instantiate 53 us, `mix(20 M)` 32.3 ms; Pulley 205.8 ms (6x).

## Module figures (boot case `wasmtime-nostd`, KVM runner, debug kernel and program; CI run of `ef91f803`)

All three shards passed. Signature check: a flipped bit is refused before the
module loads. `mix(20,000,000)` is a 20 M-round integer loop; its answer matched.

| | native x86-64 | Pulley |
|---|---|---|
| `.cwasm` size | 10,816 B | 3,528 B |
| ed25519 verify | 134 us | 189 us |
| deserialize (engine + module) | 202 us | 108 us |
| instantiate | 97 us | 176 us |
| `mix(20 M)` | 34.7 ms | 248.4 ms (7x slower) |
| mapped memory, peak | 12 KiB | 12 KiB |
| heap growth | 128 KiB | 576 KiB |

Native code ran from pages MEM_EXEC made read-execute. Not measured here: a
Wasmtime-on-host comparison, the component model, floating point, traps and
multiple instances.

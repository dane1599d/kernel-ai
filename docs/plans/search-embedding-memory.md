# Search's embedder and the memory admission rule

Status: a proposal for the founder to decide. No code, and no ADR text is changed here. Figures are from the repo's constants at `7ff6e54e` and from #1949's measured peaks; anything estimated says so. Since then #1960 put `index` in the shipped plan with `pages=20480` (80 MiB), so what this says about the keyword line is done; the embedder's admission is still open.

## The problem

`search` (the `index` agent's program) maps the embedder, Qwen3-Embedding-0.6B Q8_0 (639,150,592 bytes, 156,043 pages), with `sys::mem_reserve` and `mem_commit` (`user/src/bin/search/model.rs`, `Region`). Those pages are charged to `index`'s own page quota, `pages=8192` (32 MiB, `kabi::plan::INDEX`). Admission therefore refuses the map, whatever the machine's size, so the opt-in embedder download (#1935) can never be used. The keyword-only line has a smaller problem of its own: see "What the keyword line needs" below.

The rules that decide this are not in ADR 0004, which is storage. They are ADR 0001 D4 (a 512 MiB page quota per process) and the kernel's `process/profile.rs`. They come to three rules:

1. **Admission budget.** At boot the kernel sets the budget to `free / 2`, measured after it has copied the model into its own 2 MiB runs (`kernel/src/main.rs`, `set_page_budget`). Every live process counts as the larger of its quota and what it holds, and the sum may not pass the budget. The count is of quotas, not of use, so a quota that is never used still costs budget.
2. **A raise** (PROC_QUOTA_SET, which needs SUPERVISE) is refused with `NoMemory` when it would pass the budget. A lowering below what a process holds is allowed, and the pages it holds stay. `QUOTA_LOWER_ONLY` makes a profile's `mem` a ceiling only. The floored services (`shell`, `supervisor`, `llm`, `desktop`) may never be lowered below what they have.
3. **A per-process cap.** `MAX_PAGES_PER_PROCESS` is 128 Ki pages (512 MiB) for everyone but the model's holder, `llm`, whose cap is `MAX_PAGES_HOLDER` (320 Ki pages, 1,280 MiB; `kabi::model::max_pages`).

The model itself is outside the budget: the kernel copies it before the budget is set, in runs that belong to no process and are never freed.

## What the keyword line needs, whatever is chosen

#1949 measured keyword-only `search` (release, a counting allocator, worst case of all-unique words): an index at its limit is about 20 MiB resident, opening it peaks at about 33 MiB, and the worst walk peaks at about 53 MiB in all. The line is `pages=8192`, 32 MiB, so the worst walk does not fit its own quota, before counting the program's image and stack. It needs about 64 MiB (16,384 pages) to be safe, and that is a plan-line edit, not a decision. `kabi::plan::INDEX` is also not in `system::lines()` today: only boot tests start it (`search_tests`, `search_files_tests`), and `OTHER_SERVICES_PAGES` does not count it. Whoever wires it into the default plan counts its 64 MiB there: `OTHER_SERVICES_PAGES` rises by 16,384 pages, and the kernel's reserve, twice that, by 128 MiB, which comes out of the free the budget is half of.

## What the embedder costs while it embeds

| Part | Size | Source |
|---|---|---|
| The file, mapped in `Region` | 610 MiB (156,043 pages) | `xtask/models.json` size |
| KV cache, `CONTEXT = 1024` positions | 112 MiB | 28 layers, 112 KiB a position (`kabi::model`, the 0.6B's figure), f16 |
| The rest of the engine (tokenizer, logits, RoPE, scratch) | at most 32 MiB | `ENGINE_OTHER_BYTES`, the engine's own bound; the 0.6B's is smaller, not measured |
| The keyword line's own peak, as above | 64 MiB | #1949 |
| **`index`'s quota while it embeds** | **about 818 MiB (about 209,000 pages)** | est.; the embedder adds about 754 MiB to the keyword line |

The 164 Ki pages named in the brief is the file and today's 8,192; the KV cache and the engine's rest come on top.

## The 6 GB machine

The founder's VM: 6,144 MiB. The boot takes 325 MiB (measured, S13-1 run 46661869904; the bound is `GUEST_BOOT_MIB` 448, so both are shown). The 4B model at Q4_K_M is 2,497,281,120 bytes, which the kernel copies as 1,191 runs: 2,382 MiB.

| | boot 325 MiB | boot 448 MiB |
|---|---|---|
| Free after the model | 3,437 MiB | 3,314 MiB |
| Budget (free / 2) | 1,718 MiB | 1,657 MiB |
| Reserve the kernel keeps (`RESERVE_FRAMES`) | 1,481 MiB | 1,481 MiB |
| `llm`'s quota: 4 MiB + workers + engine (two KV slots at 576 MiB, F4's 32 MiB rest) | 612 MiB | 612 MiB |
| `llm`'s pool for agents' snapshots (a quarter of the free past the reserve, at most 512 MiB) | 488 MiB | 458 MiB |
| The boot plan's other services (`OTHER_SERVICES_PAGES`, a ceiling) | 128 MiB | 128 MiB |
| `index`, keyword-only, at 64 MiB | 64 MiB | 64 MiB |
| **Headroom left for what starts on demand** (`cc` 43 MiB, each app 32 MiB, `fetch` and `send` 16 MiB each, the editor, the models window) | **426 MiB** | **394 MiB** |

At 8 GB the same table gives 1,426 and 1,364 MiB of headroom, and the pool is at its 512 MiB cap.

The budget, not RAM, is what binds. Counting what each part would really hold, at 6 GB the machine has a lot of RAM left with the embedder mapped: 325 + 2,382 + 612 + 128 + 818 is 4,265 MiB, and the pool and the apps are on top. The budget refuses long before that, by design: it keeps the kernel's own half of memory unpromised.

### Does each option fit?

The embedder's extra is 754 MiB over the keyword line.

| Option | Margin at 6 GB, boot 325 / 448 | Fits? |
|---|---|---|
| **(a)** raise `index`'s quota while it embeds, pool left at its default | 426 - 754 = **-328 / -360 MiB** | No. The raise is refused with `NoMemory`. |
| **(a) + giving the pool back** while it embeds (pool 488 / 458 MiB to 0) | **+160 / +98 MiB** left for apps | Yes, barely: the pool must be given up whole, and `cc` plus three apps use the rest. |
| **(b)** the kernel copies the embedder at boot beside the model, outside any quota (610 MiB gone for good; `index` keeps 64 + 144 MiB for the KV cache and the rest) | free 2,827 / 2,704, budget 1,413 / 1,352, pool 336 / 305: headroom **+129 / +98 MiB** | Yes, the same thin margin, but all the time, the embedder used or not. |
| **(b3)** the embedder in `llm`'s quota instead | the same bytes under the same budget as (a), and `llm`'s cap has about 137 MiB left at a full pool | No gain: only a window outside the budget moves memory out of it. |

At 8 GB every option fits with 600 MiB or more to spare ((a) +672 / +610 MiB). The decision is about 6 GB (the 4B's `guest_mib` is 4,416 MiB, so smaller machines than that do not run it at all).

## The options

### (a) Raise `index`'s quota only while it embeds

ADR 0013 question 2 already says the embedder is mapped while indexing or searching and given back after 5 idle minutes; this makes the quota follow the same lifetime.

- **Kernel.** `kabi::model::max_pages` gets a second exception: the line named `index` running `search` may be granted about 224 Ki pages (875 MiB), since 512 MiB is under the 818 MiB it needs. Nothing else: PROC_QUOTA_SET already raises, checks the budget and lowers. To give the pool back, `llm` must be allowed to lower its own quota (it is floored today) or `supervise` must be allowed to lower it, to what `llm` still holds.
- **supervise.** `index` needs a route to the supervisor and a request, `embedder-room`, and its release. `supervise` recognises the caller by its badge, takes the size from a constant and not from the request, and calls PROC_QUOTA_SET. It lowers the quota again on release (`QUOTA_LOWER_ONLY`) and when `index` exits (a dead process's quota is gone anyway). It also does the pool step.
- **search.** Ask before `Region::reserve`. On refusal, stay keyword-only for the walk, and say so in `status` ("the embedder is waiting for room"), as `status` already says the index is full. After `Region` drops (the existing unmap), release.
- **Risks.**
  - While `index` holds 818 MiB, a person opening an app can be refused for background work. That breaks the rule that the user is never behind an agent. The fix is to make the embedder yield: when a start is refused for room, `supervise` asks `index` to drop the embedder, and the embedder is only taken when the headroom after it stays at least 128 MiB (so on 6 GB with a pool of 0, almost always).
  - The pool's snapshots are spilled to disk when it is given back, so agents resume slower while the index embeds (F4's spill region exists for this).
  - A new request in the supervisor's surface, and an exception in the kernel's cap for one program name, both of which must be tested against a forged name (`only_for` is the model).

### (b) Map the embedder outside `index`'s quota, as the model's

The kernel copies it at boot like the chat model, in runs outside any quota, and `MODEL_MAP` links a second window.

- **Kernel.** A second model holder and window (today there is one `MODEL`, one `WINDOW`, one `HOLDER`), a second disk or a second file on the model disk, and the copy at every boot, 610 MiB more, before the budget is set. `kabi::model::guest_mib` and the Models window's "which models fit" gain the embedder's share. Because the runs are physically contiguous and taken at boot, they cannot be taken later: after boot, 4 KiB pages have fragmented memory.
- **supervise.** The index line adds 144 MiB for the KV cache and the engine's rest; nothing else.
- **search.** Maps the window and not `Region`; ring 3 still hashes it, as for the chat model, since the kernel checks only the magic.
- **Risks.** The embedder is opt-in (#1935), but a boot copies it for everyone who downloaded it, and a download would only take effect at the next boot (my reading of the boot path, not run). It is never freed, which is not what question 2 says (unmapped after 5 idle minutes), and it takes 610 MiB of a 6 GB machine's 3,437 MiB free for good, which is why its pool falls from 488 to 336 MiB. The kernel grows by a second model path, in ring 0, the part of the system with the least room for mistakes.

### (c) Others found in the admission rules

1. **Give back the pool first** (used above with (a)). It is the only slack the budget has, since `llm`'s pool is "opportunistic" by its own comment and a machine can run it at 0.
2. **A smaller KV cache.** `CONTEXT` 512 saves 56 MiB. Chunks are about 400 tokens with 40 shared (`semindex`), plus the query instruction, so 512 may be enough; but the chunker counts with `Estimate` (about four bytes a token) until the real tokenizer is used, so this needs a measured bound before it is relied on.
3. **A smaller embedder.** all-MiniLM-L6-v2 (22.7M parameters, about 91 MiB in f32, est.) fits in any option's headroom, but it needs a BERT forward pass in `infer` (about 600 lines, est.) and the founder dropped it on 2026-11-06 for Qwen3-Embedding's quality. A Q4_K embedder (about 400 MB, est.) would save about 200 MiB, but S13-3's cosine of 0.999375 was measured at Q8_0 and has not been run at Q4.
4. **A larger budget fraction** (free / 2 to free * 0.6). It fits every case but takes memory from the kernel's own half that has not been measured, and nothing here shows it is spare. Not recommended.

## Recommendation

**(a), with the pool given back while the embedder is mapped, and `index` yielding when anything else asks for room.** Reasons: it keeps ADR 0013's lifetime (mapped while used, given back after 5 idle minutes), it adds no second model path to the kernel, and it costs nothing when the embedder is not in use. (b) fits the same, thin margin at 6 GB but spends it all the time.

What the founder would have to agree to:

1. **On a 6 GB machine, the embedder and the agents' warm pool do not coexist.** While the index embeds, the pool is 0, and agents resume from disk. On 8 GB and up, they do.
2. **Embedding may wait for room.** If apps are open and the headroom would drop under 128 MiB, `search` stays keyword-only for that walk and says so, and the index catches up when room returns. Indexing already runs only when the model is idle and slowly (the founder accepted this on 2026-11-06).
3. **Background work yields to the user.** A refused app start makes the embedder unmap at once; the cost is a restart of its 610 MiB load (a read and a hash, as at each map today) the next time it embeds.
4. **`index`'s keyword line is 64 MiB, not 32**, and the default plan counts it (the reserve rises by 128 MiB, as above, which lowers the pool a little at 6 GB).
5. **The Models window says what an embedder needs**: it is offered on 6 GB and up, as the chat models are by `guest_mib`, and not below.

If the founder would not give up the pool at 6 GB, the choice is (b), with its 610 MiB held for good, or the smaller embedder in (c) 3, which needs the BERT pass.

## What is not known

- The 0.6B's real activation peak in ring 3 (the table uses the engine's bound for it; S13-3 measured speed, not memory).
- The boot plan's real use beside its 128 MiB ceiling, and how often an app and `cc` run together on 6 GB.
- Whether the guest copies the 610 MiB file into the region as fast as it maps it today (a boot case with the real file would say).
- Nothing here was run: no boot, no model.

## Next steps, if (a) is chosen

Each is a PR of its own, in this order: the keyword line's quota and the default plan (small, needed whatever is chosen); the kernel's cap exception and the supervisor's request with a forged-name test; the pool give-back; `search` asking, yielding and saying so in `status`; a boot case that embeds on a 6 GB guest with an app open and one refused.

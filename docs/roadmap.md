# Kernel AI: roadmap

Revision 5, 2026-12-30. This page is the plan and the one place that says what state each part is in. The dated status notes it used to hold, the milestones M0-M10 and the local-model steps are in [history/roadmap-status-2026.md](history/roadmap-status-2026.md). Documents that cite this file's section 3b, a phase's status or a line number mean that one. Design records are in [adr/](adr/README.md), and the log of decisions is [decisions.md](decisions.md) with [decisions/rows/](decisions/rows/README.md).

## 1. What we are building

Kernel AI is our own operating system: an x86_64 kernel and everything above it, written from scratch in Rust, inspired by TempleOS, with a local language model built into how the system is used and tuned. Since 2026-10-20 the goal is a production-grade OS that people have a reason to use, in which the local AI can operate everything. That is a multi-year program. Games are out of scope.

- **AI-native.** Every feature declares its actions when it is built: name, arguments, risk tier and undo. No feature ships without them.
- **Local and private.** The model runs inside Kernel AI, on the CPU. There is no cloud AI.
- **One security model.** Capabilities cover processes, apps, files, the network and the AI's actions alike.
- **Autonomy by tier.** Reads, and changes the user asked for that can be undone, run at once. Changes with no undo, sends, anything the AI added itself, and a few others such as installing an app it wrote ask first. Some never run. Code decides, never the model ([ADR 0002](adr/0002-agent-actions.md)).
- **Hints, not decisions.** The model picks among built-in scheduler policies and bounded settings. It is never in the scheduling path, and a watchdog replaces a policy that misbehaves.
- **Stable interfaces.** The system-call ABI, the app ABI and on-disk formats are versioned from their first release.
- **Design before building.** Each phase starts with a written design that the founder approves.

## 2. Architecture

```
 User mode
 +-------------------------------------------------------------+
 | desktop: compositor, Start, Kai's pane | apps: WebAssembly   |
 | shell: Rhai, the AI's actions, consent, action log and undo |
 | llm: our engine, Qwen3   | fs: kaifs   | index: search      |
 | pkg: packages            | updated     | fetch, send: HTTPS |
 | cc: the C compiler, as WebAssembly                          |
 | supervisor: starts, restarts and limits every service       |
 +-------------------------------------------------------------+
                system calls on handles, read-only model map
 Kernel (static, soft-float, never hot-swapped)
 +-------------------------------------------------------------+
 | scheduler with swappable policies and a watchdog            |
 | memory, SMP, timers, IPC, TCP/IP (smoltcp)                  |
 | virtio (net, disk, display), NVMe, xHCI USB, HD Audio       |
 +-------------------------------------------------------------+
```

Changing the kernel or the supervisor's core means a rebuild and a reboot. A live-edited component reloads without one, and rolls back if it faults. An HTTP server can stand in for the model (`llm=IP:PORT`); it is there for tests.

## 3. Status

"Done" means the code is on `main`, its boot cases pass, and a person using the OS can reach it. "Merged" alone is not done.

| Part | What it is | State | What is missing |
|---|---|---|---|
| **M0-M9, local model** | Kernel, user mode, shell, live editing, our engine | Done | M7's exit test was never written |
| **M10a** | The model tunes the scheduler (`tune`) | Passed on 2026-11-11 ([row](decisions/rows/2026-11-10-m10-mix-a-keeps.md)) | The weekly re-check has never passed on `main`; it needs a new recording. A normal boot does not start the test's programs, so `run --workload` has no effect |
| **M10b** | Demand paging | Not started | P6 no longer needs it ([ADR 0006](adr/0006-existing-software.md)) |
| **P0** | Design records | Done 2026-10-22 ([ADRs](adr/README.md)) | |
| **P1** | Agent core: actions, tiers, consent, log, undo | Done 2026-10-27 ([plan](history/p1-agent-core.md)) | |
| **P2** | Files and storage | Done 2026-11-04 ([plan](history/p2-files-storage.md)) | 25 MB/s against a 50 MB/s target, accepted for v0.1 |
| **P3** | Desktop | Done 2026-11-03 ([plan](plans/p3-desktop.md)); the taskbar, Start and Kai's pane came later | Clipboard; a choice of keyboard layout |
| **P4** | Built-in apps and the first release | The apps are done ([plan](plans/p4-apps.md)). The first full release is v0.2.0, on the [Releases page](https://github.com/dane1599d/kernel-ai/releases) once it is published | |
| **P5** | Secure networking | Partly; its plan closed 2026-11-18 ([plan](plans/p5-networking.md)). Kai reads a web page, and `models download` fetches a model from Hugging Face | Nothing in the OS starts an online install or an online update, and there is no public update site. No built-in app reaches a site; the per-site question for apps is tested only with a test app |
| **Packages** | `install`, signed packages | Partly ([ADR 0011](adr/0011-packages.md)) | `install` and `remove` work only for an app Kai built, and there is nowhere to install others from. Only the built-in apps, and apps Kai builds, are real packages |
| **Kai builds apps** | Kai writes a C app on request, and it opens once you allow its install | Done ([plan](history/kai-builds-apps.md)) | Four at a time. Such an app has no network and no files, and after a restart it opens without what was typed in it |
| **`c>` compiler** | C at the prompt | Done on the console ([ADR 0012](adr/0012-terminal-compiler.md)) | It does not run in the Terminal window |
| **Agents** | Memory, search, goals, agent packages | Partly ([plan](plans/agents-os.md)) | The agent that runs goals is not started, so the shell says goals do not work. No line of the shipped plan runs an agent package. Search is by keyword until the founder [decides on its model](plans/search-embedding-memory.md) |
| **P6** | Existing apps and a browser | Not started in the OS | A plan and ADR 0014 are proposed in [#1268](https://github.com/dane1599d/kernel-ai/pull/1268), not approved |
| **P7** | Real hardware, one PC first | Not started | NVMe, USB and audio drivers run in VMs only. No driver for a real network card, no installer |
| **P8** | Production: installer, accounts, security review, crash reports | Not started | A person can already update from an attached disk by typing `update`, and a release that fails gives way to the old one; no update file is published yet. Fuzzing runs weekly |

## 4. Releases

- **v0.1.0-rc.1** came out on 2026-11-14. There will be no v0.1.0: on 2026-12-30 the founder chose one release from `main` in its place, "Yes, today's version" ([row](decisions/rows/2026-12-30-one-release-from-main.md)). The branch `release/v0.1` stays as it is.
- **v0.2.0**, the first full release, in a VM: made from `main`, with P1-P5 as far as section 3 says, and M10a. It is on the [Releases page](https://github.com/dane1599d/kernel-ai/releases) once it is published. [The checklist](plans/p4-apps.md#35-the-v01-checklist) says what has to hold before its tag.
- **P6**, existing apps and a browser, is not in v0.2.0. Its plan is not approved, so no release is set for it.
- **v0.3, "on real hardware"**: P7 on the founder's PC.
- **v1.0**: P8 and more hardware.

## 5. Testing

- The exit tests of M0-M9 and of P1-P5 run in QEMU in CI, under KVM and TCG, with two exceptions: M7's was never written, and M8's gate (the fluency run) needs the real model and is started by hand. M10a's exit test, `tune ab`, runs in its own weekly workflow, under TCG with `icount` only, and fails today.
- Pure logic lives in crates with host tests. Scheduler policies run in a simulator first.
- A crashing service, a runaway process, a bad policy, a broken live edit and a power cut each have a test that the system survives.
- The real model is measured by hand-started jobs: 50 script requests (fluency), the action benchmark (actbench) and 20 app requests. CI's boot cases use a mock or a generated model.

## 6. Risks

| Risk | Mitigation |
|---|---|
| Text the AI reads tricks it (prompt injection) | Tiers come from each action's declaration, in code. Text read from data cannot raise one. |
| The model is wrong | Grammar, a second parse, execution limits, consent, undo, and the gates above. |
| Features that are merged but not reachable | The status table above counts only what a person can reach. |
| A hostile model file | The kernel checks only the header. The `llm` service parses the rest in user mode and is restarted if it fails. |
| Early choices turn into debt | The costly ones were decided first (P0). Interfaces and formats are versioned. |
| A browser and real drivers take years | Releases do not wait for them. P7 starts with one PC. |

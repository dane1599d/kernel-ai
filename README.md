# Kernel AI

Kernel AI is an x86_64 operating system written from scratch in Rust, with a language model built in that runs on the CPU and uses no cloud service. It is early work that runs in a virtual machine: something to try and read, not a system to rely on.

## Status

This is `main` on 29 December 2026.

| Area | Works today | Not yet |
|---|---|---|
| **Desktop** | Boots to a desktop with windows, a Start menu, a taskbar and a side pane for Kai, the assistant. | No clipboard. US keyboard layout only. |
| **Apps** | Terminal, Files, Notes, Settings, System Monitor, Models and an Editor. | No browser, mail, office or media apps. Files previews a text file but cannot open it in the Editor. |
| **Kai** | Answers questions, runs OS actions, operates the apps, and remembers facts you ask it to. It can write a small app, which opens once you allow its install, four at a time. It got 46 of 50 requests right in our script test on 8 December 2026. | It cannot keep a goal, and says so when you ask. What you type into an app it wrote is gone after a restart. It sees only the first 4 KB of a web page, as raw HTML. |
| **Files** | Our own filesystem, with a trash, snapshots, `undo` and search by keyword. Files survive a reboot, and a power cut in tests. | No search by meaning. |
| **Packages** | In an image you build, the built-in apps are signed packages. | `install` says it does not work yet, and `remove` takes out only an app Kai built. Nothing in the OS starts an online install. |
| **Updates** | Two system slots, with rollback if a new one fails. Tested with a test disk and a mock server. | An update comes as a file you attach as a disk ([below](#updating)); there is no public update server. No update file is published yet. |
| **Network** | DNS and HTTPS on a virtio network card. Kai can fetch a page from a site you name. | No built-in app reaches a site; the question an app must ask first has only been tried with a test app. Downloading a model inside the OS needs files from a repository that is still private. |
| **Hardware** | QEMU and VirtualBox. | Real PCs are not supported. There is no installer and no driver for a real network card, and no app can play sound. |
| **Release** | [v0.1.0-rc.1](https://github.com/dane1599d/kernel-ai/releases) (November 2026) boots to an older desktop. | It cannot import a model or update itself. The next release waits on signing keys that have not been made. |

### What Kai may do without asking

Kai answers a request in words, or with an OS action, an app's own action or a short script. Code, not the model, then decides what happens:

- **Runs at once:** anything that only reads, and most changes you plainly asked for that can be undone. If your request names no action, one undoable change may run, and the reply starts "Taken as".
- **Asks first:** a change with no undo, anything that sends your data out or reaches a site you did not name, and any change Kai added by itself. A few changes always ask even though they can be undone, such as installing an app Kai wrote, setting a goal or closing a window.
- **Refused:** a few actions that are off limits.

Every action is logged, and `undo` reverses the last one that can be undone.

## Try it

### From source

- **PC:** Windows or Linux on x86_64. Without AVX2, FMA and F16C the model is several times slower.
- **Memory:** 8 GB or more for Qwen3-4B, whose VM needs about 4.5 GiB. From 4 GB, `setup` offers Qwen3-1.7B, whose VM needs about 3.2 GiB. Both are pinned in [`xtask/models.json`](xtask/models.json).
- **Disk:** 10 GB free. The model takes 2.5 GB of it.
- **Software:** [rustup](https://rustup.rs), which installs the nightly pinned in `rust-toolchain.toml`; `curl` and `tar`; and VirtualBox 7 or QEMU with OVMF.

```bash
cargo xtask doctor   # checks the PC, changes nothing, and says how to fix what is missing
cargo xtask setup    # recommends a model for your RAM, asks, downloads it and checks its SHA-256
```

**VirtualBox** is the simplest way on Windows:

```bash
cargo xtask vbox            # builds the OS and creates or updates the VM "Kernel AI"
cargo xtask vbox --start    # boots it in a window
```

The VM has three disks: the OS, rebuilt by each `cargo xtask vbox`; the model, read in place; and your files, which are kept. Power the VM off before you build again. It lives in `D:\kai-vbox`, or in the folder `KAI_VBOX_DIR` names, on the same drive as the model. On a Ryzen 7 7700X the model loaded in 5-10 s and answered at 11-12 tokens/s (October 2026).

**QEMU** needs KVM, or WHPX on Windows, to be fast enough for the model:

```bash
cargo xtask run --accel kvm --local qwen3-4b-2507   # Linux
cargo xtask run --accel wsl --local qwen3-4b-2507   # Windows, with QEMU inside WSL2
```

Without `--local` it boots with no model attached; everything except the AI works.

### Updating

Only a machine started from a release image, v0.2.0 or later, can update this way; what `cargo xtask vbox` and `cargo xtask run` start is updated by building again. With the machine off, attach the release's update file as one more disk; disks are only seen at start. In QEMU: `-drive if=none,id=update,format=raw,readonly=on,file=update.img -device virtio-blk-pci,drive=update,serial=kai-update`. In VirtualBox: `VBoxManage convertfromraw update.img update.vdi`, then attach `update.vdi` to the NVMe port right after the last disk, raising the port count if there is none. Start, type `update` and answer Allow: the system copies the release, which can take minutes, restarts into it, and goes back to the old one if it fails. After an update, leave the computer on for 40 minutes once: after three shorter starts it goes back to the old release too, and settings and app changes made since are undone. USB sticks do not work yet. Do not put a new image in place of the old image file: your files are inside it.

### From the rc.1 image

This needs QEMU but no build. rc.1 is older than `main` and cannot fetch anything from the internet. Get `kernel-ai-v0.1.0-rc.1-x86_64.img.zst` from the [Releases page](https://github.com/dane1599d/kernel-ai/releases) and unpack it with `zstd -d`. Download the model file its notes name, and check its SHA-256 yourself, because this way of attaching it skips the signature check. On Linux:

```bash
qemu-system-x86_64 -machine q35 -accel kvm -cpu max -smp 4 -m 6G \
  -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
  -drive if=pflash,format=raw,file=OVMF_VARS.fd \
  -drive if=none,id=boot,format=raw,file=kernel-ai-v0.1.0-rc.1-x86_64.img \
  -device virtio-blk-pci,drive=boot,serial=kai-boot,bootindex=0 \
  -drive if=none,id=model,format=raw,readonly=on,file=Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  -device virtio-blk-pci,drive=model,serial=kai-model
```

Use your own copy of `OVMF_VARS.fd`; the firmware writes to it. The first start installs the system and restarts once by itself. The release notes say to import the model instead, but rc.1 cannot: it has no signed list of models to check a file against. Attaching the model as a `kai-model` disk is read from rc.1's code and has not been tried. CI booted that build, with a test key added, but not with such a disk.

If rc.1 stays in recovery after a few short sittings, power it off and start it again with a fresh copy of `OVMF_VARS.fd`: that clears the record of those starts, and your files stay on the disk image (read from rc.1's code, not tried).

### Things to type

Press Super for Start or Ctrl+Space for Kai's pane, or open Terminal for the `kai>` prompt. Ctrl+Alt+F12 switches to a full-screen console, with the same prompt, and back. Lines that start with `:` are kernel commands (`:help` lists them) and work only on the console. So does what asks a question the desktop cannot show: `tune`, and a script Kai wrote that needs your yes.

| Type at `kai>` | What happens |
|---|---|
| `help` | Lists the shell's commands. |
| `show me the cpus please` | Kai turns it into an action that only reads, and runs it. |
| `ask What does an operating system kernel do?` | The model answers in words. |
| `ps`, `mem`, `threads`, `policy` | Shows services, memory, scheduler counts or the scheduling policy. |
| `let x = 6; fn sq(n) { n * n }; sq(x)` | Runs as [Rhai](https://rhai.rs), the shell's script language. |
| `undo` | Reverses the last action that can be undone. |
| `:model` | Console only. Shows the model and times a test prompt. |
| `:c` | Console only. A `c>` prompt that compiles and runs C as you press Enter. `:rhai` goes back. |

- **Tune the scheduler:** on the console, type `tune` and a name from `ps`, such as `tune shell`. The shell watches for 3 seconds, and the model keeps the policy or proposes another. If you type yes, the kernel measures a trial and keeps the change only if it is clearly faster and starves nothing; otherwise it puts the old policy back. In a test on 11 November 2026, with an editor running beside a heavy build, the editor's p99 latency fell to 0.50-0.67x of the default's over five seeds. The test is `cargo xtask tune ab`, which needs QEMU but no KVM and no model. Its weekly run on `main` has never passed. Today it stops and asks for a new recording, because the figures the model was shown have changed since its answer was recorded; `cargo xtask tune record --local qwen3-4b-2507 --mix C` makes one. You cannot repeat the test at the prompt, because a normal boot does not start its programs.
- **Edit a running component:** start with `cargo xtask run --edit`. On the console, `:edit notes` opens the source of a small service, `help` then lists the editor's commands, `build` builds your change on the host, and `:apply` asks and swaps it in without a reboot. The service keeps its state, and rolls back if the new version breaks.

## How it is built

The kernel boots through Limine on UEFI. Services, the shell, the apps and the model run in user mode, under a supervisor that restarts them when they crash.

| Path | What it is |
|---|---|
| `kernel/`, `sched/`, `mm/` | The kernel, its scheduling policies and its memory logic. |
| `user/`, `supervise/` | The user-mode programs and their supervisor. |
| `gguf/`, `bpe/`, `quant/`, `infer/` | The inference engine: model files, tokenizer, SIMD kernels, Qwen3. |
| `shellcore/`, `agentabi/`, `llmproto/` | The shell, the list of actions Kai can use, and the protocol to the model. |
| `deskcore/`, `uikit/`, `apps/` | The desktop, its widgets and the built-in apps. |
| `kaifs/`, `kainet/`, `kaipkg/`, `kaituf/` | The filesystem, HTTPS, packages, and signed metadata. |
| `wasmhost/`, `livecore/`, `components/` | WebAssembly apps and live-editable components. |
| `xtask/` | The host tool that builds, runs and tests everything. |

## Tests

Most logic is in `no_std` crates with host tests. CI ([.github/workflows](.github/workflows)) runs them on every pull request that changes code. On `main`, and on each batch of merges that can change the image, it also boots the OS in QEMU for every boot case, under KVM and TCG. Boot cases use a mock model or a small generated one. Runs with the real model are started by hand.

```bash
cargo xtask test --accel kvm   # every boot case (Linux or WSL2)
cargo xtask model chat "What does an operating system kernel do?"   # the engine on the host, no VM
```

The [roadmap](docs/roadmap.md) has the plan, [docs/adr](docs/adr/README.md) the design records, and [docs/decisions.md](docs/decisions.md) the log of decisions.

## Licence

Kernel AI is under the [Mozilla Public License 2.0](LICENSE) (ADR [0009](docs/adr/0009-licence.md)). `kabi/`, `compsdk/` and the interfaces under `wit/` are `MIT OR Apache-2.0`, so programs written for Kernel AI can compile them in under any licence, and the AI's worked examples (`llmproto/src/examples.rs`) are `0BSD`. What the AI writes for you is yours. Contributions are welcome under the same terms, signed off with the DCO: see [CONTRIBUTING.md](CONTRIBUTING.md), and [SECURITY.md](SECURITY.md) for reporting a vulnerability. Third-party code keeps its own licence, listed in [NOTICES.txt](NOTICES.txt). The models are not bundled and keep theirs (Qwen3: Apache-2.0).

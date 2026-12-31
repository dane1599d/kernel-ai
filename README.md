# Kernel AI

Kernel AI is an x86_64 operating system written from scratch in Rust, with a language model built in. The model runs on the computer's own processor and uses no cloud service. The system runs in a virtual machine and is early work: something to try and read, not to rely on.

## What it can do today

- **Desktop.** Windows, a Start menu, a taskbar, and a side pane for Kai, the assistant. The apps are Terminal, Files, Notes, Settings, System Monitor, Models and a text Editor. Select a text file in Files and press Open, and the Editor shows it (no spaces in its name or its folders' names).
- **Kai answers and acts.** Type a request in plain words, and Kai answers or runs an action: find, move or trash a file, change a setting, start or stop a service, use one of the apps. In this project's test of 50 requests that need a short script, the default model got 47 right. Kai also remembers facts you ask it to; Settings lists them and can forget them.
- **Kai writes small apps** in C. An app opens once you allow its install. You can have four at once; `remove <name>` takes one out. They have no network and no files, and what you type in one is gone after a restart.
- **Kai reads a web page** from a site you name, as text, and answers from about the first 4 KB of it. A page over 64 KB is refused.
- **Your files stay** on the machine's disk, with a trash, `undo` and search by keyword.
- **Updates** come as a file you attach as a disk; then you type `update`. A new release is on trial at first, and the old one comes back if it fails. No update file is published yet.

Code decides what Kai may do, not the model. Anything that only reads runs at once, and so do most changes you plainly asked for that can be undone. Kai asks first before a change with no undo, anything that sends your data out or reaches a site you did not name, any change it added by itself, and a few others, such as installing an app it wrote. One exception: if your request names no action, such as "make it snappier", Kai may, without asking, make one change that can be undone; the reply then starts with "Taken as". A few actions are always refused. Every action is logged, and `undo` reverses the last one that can be undone.

## Try it

You need an x86_64 PC with 8 GB of memory and 20 GB of free disk, and either Linux with KVM (steps 1 to 3) or [VirtualBox 7](#virtualbox). A Mac has to emulate the processor, and nobody has tried that. Expect the desktop and the apps there, but probably no answers from Kai: it gives up on a request after about two minutes.

### 1. Get the tools and the files

In a new folder, install the tools and copy the UEFI firmware. On Debian or Ubuntu (other systems keep the firmware elsewhere):

```bash
sudo apt install qemu-system-x86 ovmf zstd curl
cp /usr/share/OVMF/OVMF_CODE_4M.fd code.fd
cp /usr/share/OVMF/OVMF_VARS_4M.fd vars.fd
```

On a Mac:

```bash
brew install qemu zstd
cp "$(brew --prefix qemu)/share/qemu/edk2-x86_64-code.fd" code.fd
cp "$(brew --prefix qemu)/share/qemu/edk2-i386-vars.fd" vars.fd && chmod u+w vars.fd
```

From the [Releases page](https://github.com/dane1599d/kernel-ai/releases) take `kernel-ai-v0.2.0-x86_64.img.zst` and `SHA256SUMS` into the same folder. If v0.2.0 is not there, it is not published yet; you can still [build it from source](#build-and-test-it-from-source). Check and unpack the image, and fetch the model (2.5 GB), which the image does not hold. Unpacked, the image is 12 GB, most of it empty. Your files will be inside it, so never put a newer image in its place.

```bash
shasum -a 256 --ignore-missing -c SHA256SUMS
zstd -d kernel-ai-v0.2.0-x86_64.img.zst
curl -LO https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/Qwen3-4B-Instruct-2507-Q4_K_M.gguf
```

### 2. Start it in QEMU

On a Mac, write `-accel tcg` in place of `-accel kvm`. If Linux says you may not open `/dev/kvm`, run `sudo usermod -aG kvm $USER` and log in again.

```bash
qemu-system-x86_64 -machine q35 -accel kvm -cpu max -smp 4 -m 6G \
  -drive if=pflash,format=raw,readonly=on,file=code.fd \
  -drive if=pflash,format=raw,file=vars.fd \
  -drive if=none,id=boot,format=raw,file=kernel-ai-v0.2.0-x86_64.img \
  -device virtio-blk-pci,drive=boot,serial=kai-boot,bootindex=0 \
  -drive if=none,id=import,format=raw,readonly=on,file=Qwen3-4B-Instruct-2507-Q4_K_M.gguf \
  -device virtio-blk-pci,drive=import,serial=kai-import \
  -netdev user,id=net0 -device virtio-net-pci,netdev=net0 -device i6300esb
```

The first start installs the system and restarts once by itself. QEMU takes your mouse when you click in its window; Ctrl+Alt+G gives it back (Control+Option+G on a Mac). To turn the machine off, use Power Down in QEMU's Machine menu; none of our tests covers that.

### 3. Give it the model

Open Terminal from Start and type these, one at a time. A question shows as a card: answer Run within two minutes, or nothing runs. Our tests type these on the full-screen console, not in Terminal; if no card appears, press Ctrl+Alt+F12, type the line there and answer `y`.

1. `models import` copies the model in and checks it against the list signed with the release. `models` shows when it is stored. (`models download qwen3-4b-2507` fetches it from inside the system instead; then you need neither the file nor its two lines in the command.)
2. `models use qwen3-4b-2507` picks it for the next start.
3. `restart`. The model is on trial until it has loaded, so wait until Kai has answered once before you turn the machine off, or it goes back to no model. After that, the two model lines (`id=import` and `serial=kai-import`) can go from the command.

### VirtualBox

**When this was written, nobody had started the release image in VirtualBox, or tried the steps for Windows.** The commands below use the source build's settings, which have run there. Get the image and `SHA256SUMS` as in step 1, but not the model.

On Windows, open PowerShell in the folder that holds the two files. Type the first line below in every new PowerShell window, so that it finds `VBoxManage`. The second prints the image's checksum: compare it with the one in `SHA256SUMS`.

```powershell
$env:Path += ";C:\Program Files\Oracle\VirtualBox"
certutil -hashfile kernel-ai-v0.2.0-x86_64.img.zst SHA256
```

Then unpack the image into the same folder with [7-Zip](https://www.7-zip.org), version 24.01 or later. The rest is the same on Windows and Linux:

```bash
VBoxManage convertfromraw kernel-ai-v0.2.0-x86_64.img kernel-ai.vdi --format VDI
VBoxManage createvm --name kernel-ai-v0.2.0 --ostype Other_64 --register
VBoxManage modifyvm kernel-ai-v0.2.0 --firmware efi --chipset ich9 --hpet on --ioapic on --x2apic off --cpus 4 --memory 6144 --vram 64 --graphicscontroller vmsvga --mouse usbtablet --keyboard usb --usbxhci on --nic1 nat --nictype1 virtio --paravirtprovider minimal --rtcuseutc on
VBoxManage setextradata kernel-ai-v0.2.0 VBoxInternal2/EfiGraphicsResolution 1920x1080
VBoxManage storagectl kernel-ai-v0.2.0 --name NVMe --add pcie --controller NVMe --portcount 1 --bootable on
VBoxManage storageattach kernel-ai-v0.2.0 --storagectl NVMe --port 0 --device 0 --type hdd --medium kernel-ai.vdi
VBoxManage startvm kernel-ai-v0.2.0
```

Then follow step 3, but type `models download qwen3-4b-2507` in place of `models import`, which cannot find its disk here. In our tests, in QEMU on a fast connection, the 2.5 GB took about five to seven minutes. To turn the machine off, close its window and choose "Send the shutdown signal" (not tested).

Leave `--paravirtprovider` at `minimal`: only then does the system use its faster clock. In a test in November 2026 the clock of a machine with these settings jumped ahead by at least two minutes, and the cause was not found. If the date is wrong, restart.

### Things to type

The Kai button, Ctrl+Esc or the Windows key (Command on a Mac) opens Start. Ctrl+Space opens Kai's pane. Ctrl+Alt+F12 switches to the full-screen console and back; a Mac laptop also needs fn. If your own desktop takes that key, open the monitor from QEMU's View menu and type `sendkey ctrl-alt-f12`; in VirtualBox, try Soft Keyboard under Input, Keyboard. Some questions can only be answered on the console: a script Kai wrote that needs your yes, an undo that asks first and, on a small screen, a message Kai would send.

- `show me the cpus please` becomes an action that only reads, and runs. `ask What does an operating system kernel do?` gets an answer in words.
- `help` lists the shell's commands, such as `ps` for services and `mem` for memory. On the console only, `:c` opens a C prompt that runs each line as you press Enter (`:rhai` leaves it), and `:help` lists more.

### Update later

This is for a machine started from a release image; one you built is updated by building again. When a release has an update file, turn the machine off and attach the file as one more disk. In QEMU add `-drive if=none,id=update,format=raw,readonly=on,file=update.img -device virtio-blk-pci,drive=update,serial=kai-update`. In VirtualBox:

```bash
VBoxManage convertfromraw update.img update.vdi --format VDI
VBoxManage storagectl kernel-ai-v0.2.0 --name NVMe --portcount 2
VBoxManage storageattach kernel-ai-v0.2.0 --storagectl NVMe --port 1 --device 0 --type hdd --medium update.vdi
```

Start, type `update` and answer Run on the card that names the release; if no card appears, use the full-screen console, as in [step 3](#3-give-it-the-model). The system copies it and restarts into it. That can take minutes, and the desktop shows nothing meanwhile (the console does), so do not turn it off. Then leave the computer on for 40 minutes once. Until then the new release is on trial: if it fails, or after three shorter starts, the old one comes back and the settings and apps you changed since are undone. Your files stay.

### What does not work, or was never tested

- **Real PCs** do not work: there is no installer and no driver for a real network card. USB sticks do not work either. Also missing: web browser, mail, office apps, sound, clipboard, keyboard layouts other than US, a login, disk encryption, search by meaning.
- **`install`** works only for an app Kai just wrote; there is no app store. Lasting goals for Kai do not work.
- **Tests** start this image in QEMU with KVM on Linux, import a smaller model (Qwen3-0.6B), ask it a question and restart. Once a week a second test downloads that model from Hugging Face instead. The default model was downloaded this way too, in runs started by hand on GitHub's runners, and answered; otherwise it is scored outside the virtual machine. An update from a disk is tested in QEMU on a small test disk, not on this image. Web pages come from a test server. Not tried when this was written: importing the default model from a disk, a Mac, the image or an update in VirtualBox, a real power cut during an update.

### Build and test it from source

You need Windows or Linux on x86_64, 10 GB of free disk, [rustup](https://rustup.rs), `curl`, `tar`, and VirtualBox 7 or QEMU with OVMF. Without AVX2, FMA and F16C the model is several times slower.

```bash
cargo xtask doctor          # checks the PC, changes nothing, and says how to fix what is missing
cargo xtask setup           # picks a model for your memory, asks, downloads and checks it
cargo xtask vbox            # builds the system and a VirtualBox machine
cargo xtask run --accel kvm --local qwen3-4b-2507   # QEMU on Linux; --accel wsl for WSL2 on Windows
cargo xtask test --accel kvm                        # every boot test (Linux or WSL2)
```

Without `--local`, `cargo xtask run` starts with no model, and everything except the AI works. `cargo xtask vbox --start` starts the VirtualBox machine; power it off before you build again. It lives in `D:\kai-vbox`, or in the folder `KAI_VBOX_DIR` names, on the same drive as the model. `cargo test -p shellcore` runs one crate's tests on the host. Start with `kernel/`, `shellcore/` (the shell and Kai's actions), `infer/` (the model engine), `deskcore/` (the desktop) and `apps/`. The [roadmap](docs/roadmap.md) says what state each part is in, and [docs/adr](docs/adr/README.md) why it is built so.

## Status

v0.2.0 is the first release that can import a model and take later updates. It replaces v0.1.0-rc.1, which could do neither. Keep nothing in it that you cannot lose.

## Licence

Kernel AI is under the [Mozilla Public License 2.0](LICENSE) (ADR [0009](docs/adr/0009-licence.md)). `kabi/`, `compsdk/` and the interfaces under `wit/` are `MIT OR Apache-2.0`, so programs written for Kernel AI can compile them in under any licence, and the AI's worked examples (`llmproto/src/examples.rs`) are `0BSD`. What the AI writes for you is yours. Contributions are welcome under the same terms, signed off with the DCO: see [CONTRIBUTING.md](CONTRIBUTING.md), and [SECURITY.md](SECURITY.md) for reporting a vulnerability. Third-party code keeps its own licence, listed in [NOTICES.txt](NOTICES.txt). The models are not bundled and keep theirs (Qwen3: Apache-2.0).

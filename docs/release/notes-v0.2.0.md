# Kernel AI v0.2.0

An x86_64 operating system written from scratch in Rust, with a language model that runs on your own processor. It runs in a virtual machine and is early work. It replaces v0.1.0-rc.1.

## New since v0.1.0-rc.1

- **The model can be brought in.** Attach its file as a disk and type `models import`, or type `models download qwen3-4b-2507` and the system fetches it from Hugging Face. Either way it is checked against the list signed with this release.
- **Updates.** If a later release comes with an update file, attach it as a disk and type `update`. None is published yet. If the new release fails to start, the old one comes back. Leave the computer on for 40 minutes once after an update, or the old release comes back after three short starts and the settings and apps changed since are undone.
- **Desktop.** A Start menu and a taskbar. Select a text file in Files and press Open, and the Editor shows it (no spaces in its name or its folders' names). Most questions Kai asks can now be answered on the desktop, not only on the full-screen console. `restart` works from inside.
- **Kai** remembers facts you ask it to, reads the text of a web page from a site you name, and searches your files by keyword. In this project's test of 50 requests that need a short script, the default model got 47 right.
- **Apps Kai writes now open**, after you allow the install, with four installed at a time. `remove` takes one out and `undo` brings it back.
- **Network.** HTTPS works, with the server's certificate checked.
- **Starting.** A fresh install no longer ends in recovery after a few short sittings. If recovery does stay up, it says so, and says whether `restart` can start your system again.
- **VirtualBox.** The image now picks the faster clock there by itself, if the machine's paravirtualization interface is Minimal, as the README sets it. When these notes were written, that had not been tried there.
- **Honest answers.** `install` for anything but an app Kai wrote, and lasting goals, do not work yet, and now say so.

## Get it

1. Download `kernel-ai-v0.2.0-x86_64.img.zst` and `SHA256SUMS`, and check one against the other. The download is about 30 MB, and 12 GB unpacked, most of it empty.
2. Follow "Try it" in the [README](https://github.com/dane1599d/kernel-ai/blob/v0.2.0/README.md). It has the commands for QEMU and for VirtualBox.
3. The image holds no model. In QEMU, download the file named at the end of these notes and import it with the typed `models import`: the Models window cannot do it. In VirtualBox, `models import` cannot find its disk, so type `models download qwen3-4b-2507` there.

There is no update from v0.1.0-rc.1. Files saved in its image stay in that image.

## Known limits

- Virtual machines only: this project has not tried it on a real computer. There is no installer, no driver for a real network card, and no USB sticks.
- Tested in QEMU with KVM on Linux, with the small model Qwen3-0.6B, imported from a disk; a weekly test downloads it from Hugging Face instead. The default model, Qwen3-4B, was downloaded this way too, in runs started by hand on GitHub's runners, and answered. Importing it from a disk has not been tested.
- When these notes were written, nobody had started this image in VirtualBox, or tried it on a Mac, where Kai will probably be too slow to answer.
- In a test in November 2026 the clock of a VirtualBox machine jumped ahead by at least two minutes, and the cause was not found. If the date is wrong, restart.
- What you type in an app Kai wrote is gone after a restart.
- There is no online update.
- No web browser, mail, office apps, sound or clipboard. US keyboard layout only. No login and no disk encryption.

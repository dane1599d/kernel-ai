//! D and the display: input, disks, the boot image and the screen.

use super::{KAI, ROOM_WARNING, TestCase, case};
use crate::disk::Fixture;

/// One detent of the wheel toward the person (scroll down), through QMP: the
/// press and the release of QEMU's `wheel-down` button.
const WHEEL_PRESS: &str = r#"@{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"down":true,"button":"wheel-down"}}]}}"#;
const WHEEL_RELEASE: &str = r#"@{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"down":false,"button":"wheel-down"}}]}}"#;

/// Moves the mouse right 38 and down 40 and clicks; then holds Ctrl for 1.5 s and
/// clicks again inside the hold. Mouse events skip the key queue that delays the
/// Ctrl release, so the second click lands while Ctrl is down. A wheel detent
/// comes first.
const POINTER: &[&str] = &[
    WHEEL_PRESS,
    WHEEL_RELEASE,
    "!mouse_move 38 40",
    "!mouse_button 1",
    "!mouse_button 0",
    "!sendkey ctrl 1500",
    "!mouse_button 1",
    "!mouse_button 0",
];

/// "kai" and Enter on the USB keyboard, then, through QMP, the USB tablet moves
/// to the middle of its X range and a quarter down, and the left button clicks.
const USB_TABLET: &[&str] = &[
    "k",
    "a",
    "i",
    "ret",
    r#"@{"execute":"input-send-event","arguments":{"events":[{"type":"abs","data":{"axis":"x","value":16384}},{"type":"abs","data":{"axis":"y","value":8192}}]}}"#,
    r#"@{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"down":true,"button":"left"}}]}}"#,
    r#"@{"execute":"input-send-event","arguments":{"events":[{"type":"btn","data":{"down":false,"button":"left"}}]}}"#,
];

/// "kai" and Enter on the USB keyboard, then a wheel detent, and the USB mouse
/// moves right 38 and down 40 and clicks.
const USB_MOUSE: &[&str] = &[
    "k",
    "a",
    "i",
    "ret",
    WHEEL_PRESS,
    WHEEL_RELEASE,
    "!mouse_move 38 40",
    "!mouse_button 1",
    "!mouse_button 0",
];

/// `test=usb-hotplug`: a USB mouse is plugged in while "hot" is typed on the
/// USB keyboard, then moved and unplugged, and "one" typed; then the keyboard
/// is unplugged, another plugged in on its port, and "two" typed on that.
/// QEMU sends keys to the keyboard plugged in last, so the one typed on
/// while a device is plugged in is the first, and the device a mouse.
const USB_HOTPLUG: &[&str] = &[
    r#"@{"execute":"device_add","arguments":{"driver":"usb-mouse","id":"mouse","bus":"xhci.0","port":"2"}}"#,
    "h",
    "o",
    "t",
    "ret",
    "~3000",
    "!mouse_move 10 20",
    r#"@{"execute":"device_del","arguments":{"id":"mouse"}}"#,
    "~3000",
    "o",
    "n",
    "e",
    "ret",
    r#"@{"execute":"device_del","arguments":{"id":"kbd1"}}"#,
    "~3000",
    r#"@{"execute":"device_add","arguments":{"driver":"usb-kbd","id":"kbd2","bus":"xhci.0","port":"1"}}"#,
    "~3000",
    "t",
    "w",
    "o",
    "ret",
];

/// `test=usb-hotplug` as [`USB_HOTPLUG`], every device behind the hub on
/// QEMU's USB port 1: the mouse on its port 2, the keyboards on its port 1.
const USB_HUB_HOTPLUG: &[&str] = &[
    r#"@{"execute":"device_add","arguments":{"driver":"usb-mouse","id":"mouse","bus":"xhci.0","port":"1.2"}}"#,
    "h",
    "o",
    "t",
    "ret",
    "~3000",
    "!mouse_move 10 20",
    r#"@{"execute":"device_del","arguments":{"id":"mouse"}}"#,
    "~3000",
    "o",
    "n",
    "e",
    "ret",
    r#"@{"execute":"device_del","arguments":{"id":"kbd1"}}"#,
    "~3000",
    r#"@{"execute":"device_add","arguments":{"driver":"usb-kbd","id":"kbd2","bus":"xhci.0","port":"1.1"}}"#,
    "~3000",
    "t",
    "w",
    "o",
    "ret",
];

/// `test=usb-hotplug` as [`USB_HUB_HOTPLUG`], with a hub plugged into the
/// first hub's port 3 and a mouse into the hub's port 2, two tiers down. Both
/// are set up while "hot" is typed; the mouse is moved, then the inner hub is
/// unplugged with the mouse still behind it. The keyboards go as before.
const USB_HUB_NESTED_HOTPLUG: &[&str] = &[
    r#"@{"execute":"device_add","arguments":{"driver":"usb-hub","id":"hub2","bus":"xhci.0","port":"1.3"}}"#,
    r#"@{"execute":"device_add","arguments":{"driver":"usb-mouse","id":"mouse","bus":"xhci.0","port":"1.3.2"}}"#,
    "~2000",
    "h",
    "o",
    "t",
    "ret",
    "~3000",
    "!mouse_move 10 20",
    r#"@{"execute":"device_del","arguments":{"id":"hub2"}}"#,
    "~3000",
    "o",
    "n",
    "e",
    "ret",
    r#"@{"execute":"device_del","arguments":{"id":"kbd1"}}"#,
    "~3000",
    r#"@{"execute":"device_add","arguments":{"driver":"usb-kbd","id":"kbd2","bus":"xhci.0","port":"1.1"}}"#,
    "~3000",
    "t",
    "w",
    "o",
    "ret",
];

pub(super) const CASES: &[TestCase] = &[
    TestCase {
        keys: &[KAI],
        ..case("keyboard", "test=keyboard")
    },
    TestCase {
        keys: &[POINTER],
        expect: &[
            "mouse on IRQ12 (config ",
            "; a wheel, 4-byte packets)",
            "pointer: wheel 1",
            "pointer: at 38 40 cell 2 5",
            "pointer: click 1 ctrl",
        ],
        ..case("pointer", "test=pointer pointerlog")
    },
    // ADR 0007: the PCI walk follows bridges, and devmatch binds what it finds.
    TestCase {
        bridge: true,
        dns: true,
        server: false,
        expect: &[
            "pci: virtio-net at 01:00.0 (id 1af4:",
            "net-static: 3 of 3 pings to the gateway answered",
        ],
        ..case("pci-bridge", "test=net-static ip=static")
    },
    // ADR 0007 section 8: reboot through the FADT's reset register (q35 has
    // port 0xCF9), and through the 8042 when told to skip it.
    TestCase {
        resets: true,
        expect: &["power: rebooting through the FADT reset register (write 0xf to I/O port 0xcf9)"],
        ..case("reboot", "test=reboot")
    },
    TestCase {
        resets: true,
        expect: &["power: rebooting through the 8042 reset line"],
        ..case("reboot-8042", "test=reboot reboot=8042")
    },
    // Bug hunt 3 H3-2: a memory-space reset register is written without the memory lock.
    TestCase {
        expect: &["power: a memory reset register was written with the memory lock held"],
        ..case("reboot-memory", "test=reboot-memory")
    },
    // ADR 0008 "fault": a panic or a failed check resets the machine instead of
    // halting (`panic=reset` asks for that in test mode).
    TestCase {
        resets: true,
        expect: &[
            "fault: panic-reset: a panic, on purpose; resetting the machine",
            "power: rebooting through the FADT reset register",
        ],
        ..case("panic-reset", "test=panic-reset panic=reset")
    },
    TestCase {
        resets: true,
        expect: &[
            "fault: panic-reset: a failed check, on purpose; resetting the machine",
            "power: rebooting through the FADT reset register",
        ],
        ..case("fail-reset", "test=panic-reset what=fail panic=reset")
    },
    // Bug hunt 4 H4-10: the reset allocates nothing, so a fault inside the
    // allocator, its lock held on this CPU, still resets the machine.
    TestCase {
        resets: true,
        expect: &[
            "fault: panic-reset: a panic with the heap locked, on purpose; resetting the machine",
            "power: rebooting through the FADT reset register (write 0xf to I/O port 0xcf9)",
        ],
        ..case(
            "heap-held-reset",
            "test=panic-reset what=heap-held panic=reset",
        )
    },
    // ADR 0008: UEFI runtime services, mapped and switched to virtual addresses.
    TestCase {
        expect: &[
            "efi: runtime services at",
            "efi: SetVariable, GetVariable and a delete round-tripped a variable",
        ],
        ..case("efi", "test=efi")
    },
    TestCase {
        resets: true,
        expect: &["efi: resetting through ResetSystem"],
        ..case("efi-reset", "test=efi-reset")
    },
    // Backlog item 13: POWER_REBOOT from ring 3, refused without `cap::POWER`,
    // a restart through ResetSystem with it.
    TestCase {
        resets: true,
        expect: &[
            "[hnopower] power: POWER_REBOOT was refused without a Power handle",
            "power: POWER_REBOOT without the power capability was refused",
            "[hpower] power: asking for a restart",
            "power: hpower (pid ",
            ") asked for a restart",
            "efi: resetting through ResetSystem",
        ],
        ..case("power-reboot", "test=power-reboot")
    },
    // ADR 0007 section 8: POWER_OFF from ring 3, refused without `cap::POWER`,
    // the machine off through ResetSystem with it. Under -no-shutdown the
    // guest's shutdown pauses QEMU and the monitor must report `shutdown`:
    // a reset or a triple fault fails it.
    TestCase {
        powers_off: true,
        expect: &[
            "[hnopoweroff] power: POWER_OFF was refused without a Power handle",
            "power: POWER_OFF without the power capability was refused",
            "[hpoweroff] power: asking to turn off",
            "power: hpoweroff (pid ",
            ") asked for the computer off",
            "efi: turning off through ResetSystem",
        ],
        ..case("power-off", "test=power-off")
    },
    // The path without ResetSystem (`poweroff=fallback`, a test word): every
    // other CPU stops, the console takes the screen back (the test parks it
    // first, as `desktop` does) and says it is safe to switch off.
    TestCase {
        stops: true,
        expect: &[
            "[hpoweroff] power: asking to turn off",
            ") asked for the computer off",
            "power: every other CPU stopped (",
            "power: the console has the screen back from the desktop",
            "power: it is now safe to switch off the computer",
        ],
        forbid: FALLBACK_FORBID,
        ..case("power-off-fallback", "test=power-off poweroff=fallback")
    },
    // ADR 0007 section 3: a record per bound device, read by DEV_LIST from ring 3.
    TestCase {
        usb: &["usb-kbd"],
        expect: &[
            "devices: DEV_LIST from ring 3 lists them too",
            // The card's receive queue raises its own vector (P5 plan 3.2).
            "virtio-net in the kernel, running, MSI-X, ",
            "class 0c0330 xhci in the kernel, running, MSI-X, ",
        ],
        ..case("devices", "test=devices")
    },
    // P7: a keyboard and a tablet on xHCI. QEMU sends keys to the USB keyboard
    // and absolute moves to the tablet; the kernel checks the keys came over USB,
    // through the controller's MSI-X interrupt.
    TestCase {
        usb: &["usb-kbd", "usb-tablet"],
        keys: &[USB_TABLET],
        expect: &[
            ": keyboard 0627:0001, ",
            ": tablet 0627:0001, ",
            "usb: USB tablet at 16384 8192 of 32767 32767, buttons 0",
            "usb: USB tablet at 16384 8192 of 32767 32767, buttons 1",
            "usb: received \"kai\" over USB",
            // ADR 0007: the controller interrupts on MSI-X; nothing polls it.
            // Not a fixed vector: the network card may take the first.
            "slots, interrupts on MSI-X vector 0x",
            " MSI-X interrupts, 0 stray vectors",
        ],
        ..case("usb-tablet", "test=usb")
    },
    // G56: a board with no 8042, as many AM5 boards are. QEMU's FADT says so,
    // the kernel skips the 8042, and the USB keyboard still types.
    TestCase {
        usb: &["usb-kbd", "usb-tablet"],
        keys: &[USB_TABLET],
        no_8042: true,
        expect: &[
            "i8042: the FADT says this machine has no 8042; skipped",
            ": keyboard 0627:0001, ",
            "usb: received \"kai\" over USB",
        ],
        ..case("no-8042", "test=usb")
    },
    // v0.3: HD Audio on QEMU's intel-hda (ICH6) with its hda-duplex codec,
    // recorded to target/hda.wav. The kernel opens the codec's output path,
    // queues the tone, and passes once the stream's position in its buffer has
    // moved and its buffer completions have interrupted on MSI. The node
    // numbers are QEMU's to give, so only their shape is checked.
    TestCase {
        hda: true,
        expect: &[
            "pci: hda at ",
            "(id 8086:2668), BAR0 ",
            ": HD Audio 1.0, codecs 0x0001, interrupts on MSI vector 0x",
            ": codec 0, vendor 1af4",
            ": output path pin ",
            ") -> DAC ",
            ": a 375 Hz tone queued on output stream ",
            ": 48000 Hz, 16-bit, 2 channels, a 8192-byte cyclic buffer",
            "hda: the stream position moved: ",
            " buffer interrupts on MSI",
        ],
        ..case("hda", "test=hda")
    },
    // Plan 6 M-4: a controller left running, here the tone's, is stopped
    // before ResetSystem (`hda::shutdown`, from `efi::reset`), so no stream
    // or RIRB DMA outlives the kernel.
    TestCase {
        hda: true,
        resets: true,
        expect: &[
            ": a 375 Hz tone queued on output stream ",
            ": stopped, no DMA left running",
            "efi: resetting through ResetSystem",
        ],
        ..case("hda-shutdown", "test=efi-reset hda=tone")
    },
    // P7: a keyboard and a relative mouse (boot protocol) on xHCI.
    TestCase {
        usb: &["usb-kbd", "usb-mouse"],
        keys: &[USB_MOUSE],
        expect: &[
            ": mouse 0627:0001, ",
            "usb: USB mouse moved 0 0, buttons 0, wheel 1",
            "usb: USB mouse moved 38 40, buttons 0",
            "usb: USB mouse moved 0 0, buttons 1",
            "usb: received \"kai\" over USB",
        ],
        ..case("usb-mouse", "test=usb")
    },
    // P7 row 5: a keyboard and a tablet behind a hub (QEMU's usb-hub, full
    // speed, eight ports) on QEMU's USB port 1. The hub is set up with hub
    // class requests, each device gets a slot routed through the hub's ports,
    // and QEMU's keys still reach the console over the keyboard. QEMU's USB
    // port 1 is the xHCI's root port 5: qemu-xhci numbers its four USB 3 ports
    // first, then its USB 2 ports, where a full-speed hub goes.
    TestCase {
        usb: &["usb-hub,port=1", "usb-kbd,port=1.1", "usb-tablet,port=1.2"],
        keys: &[USB_TABLET],
        expect: &[
            "usb: port 5: hub 0409:55aa of 8 ports, full speed",
            "usb: port 5.1: keyboard 0627:0001, full speed",
            "usb: port 5.2: tablet 0627:0001, full speed",
            "usb: USB tablet at 16384 8192 of 32767 32767, buttons 1",
            "usb: received \"kai\" over USB",
        ],
        ..case("usb-hub", "test=usb")
    },
    // P7 row 5: hubs two tiers deep. An inner hub on the first hub's port 3
    // holds a keyboard on its port 2, and a tablet sits on the first hub's
    // port 1. Each device's slot is routed through both hubs' ports, and the
    // route string is 3.2 below the root port.
    TestCase {
        usb: &[
            "usb-hub,port=1",
            "usb-hub,port=1.3",
            "usb-kbd,port=1.3.2",
            "usb-tablet,port=1.1",
        ],
        keys: &[USB_TABLET],
        expect: &[
            "usb: port 5: hub",
            "usb: port 5.3: hub",
            "usb: port 5.3.2: keyboard",
            "usb: port 5.1: tablet",
            "usb: USB tablet at 16384 8192 of 32767 32767, buttons 1",
            "usb: received \"kai\" over USB",
        ],
        ..case("usb-hub-nested", "test=usb")
    },
    // P7 row 5: hot-plug. The usb-ports thread sets up a mouse plugged in
    // while the keyboard types, detaches it and the keyboard when they are
    // unplugged, and sets up a keyboard plugged in on the first one's port.
    // Every key typed comes whole, over USB. QEMU's USB ports 1 and 2 are the
    // xHCI's root ports 5 and 6: qemu-xhci numbers its USB 3 ports first.
    // No 8042: QEMU then has no PS/2 keyboard to send a key to instead, so a
    // key the USB path does not count fails the case rather than hiding.
    TestCase {
        usb: &["usb-kbd,id=kbd1,port=1"],
        keys: &[USB_HOTPLUG],
        no_8042: true,
        expect: &[
            "usb: hot-plug thread started",
            "usb: port 6: mouse 0627:0001, ",
            "usb: port 6: detached",
            "usb: port 5: detached",
            "usb: hot-plug: \"hot\" typed whole over USB",
            "usb: hot-plug: \"one\" typed whole over USB",
            "usb: hot-plug: \"two\" typed whole over USB",
            "detached, and no key lost",
        ],
        ..case("usb-hotplug", "test=usb-hotplug")
    },
    // P7 row 5: the same behind a hub (QEMU's usb-hub on its USB port 1, the
    // xHCI's root port 5). The hub's status-change endpoint reports each
    // plug and unplug on its ports; the usb-ports thread resets the hub's
    // port with hub class requests and sets up what is on it.
    TestCase {
        usb: &["usb-hub,port=1", "usb-kbd,id=kbd1,port=1.1"],
        keys: &[USB_HUB_HOTPLUG],
        no_8042: true,
        expect: &[
            "usb: port 5.2: detached",
            "usb: port 5.1: detached",
            "usb: hot-plug: \"hot\" typed whole over USB",
            "usb: hot-plug: \"one\" typed whole over USB",
            "usb: hot-plug: \"two\" typed whole over USB",
            "detached, and no key lost",
        ],
        ..case("usb-hub-hotplug", "test=usb-hotplug")
    },
    // P7 row 5: hot-plug two tiers deep: an inner hub and a mouse behind it
    // plugged in while "hot" is typed, then the inner hub unplugged with the
    // mouse on it, which takes the mouse along: each is detached by its place.
    TestCase {
        usb: &["usb-hub,port=1", "usb-kbd,id=kbd1,port=1.1"],
        keys: &[USB_HUB_NESTED_HOTPLUG],
        no_8042: true,
        expect: &[
            "usb: port 5.3: hub",
            "usb: port 5.3.2: mouse",
            "usb: port 5.3: detached",
            "usb: port 5.3.2: detached",
            "usb: port 5.1: detached",
            "usb: hot-plug: \"hot\" typed whole over USB",
            "usb: hot-plug: \"one\" typed whole over USB",
            "usb: hot-plug: \"two\" typed whole over USB",
            "detached, and no key lost",
        ],
        ..case("usb-hub-nested-hotplug", "test=usb-hotplug")
    },
    TestCase {
        disk: Some(Fixture::Raw),
        expect: &[
            "blk: kai-model reads back byte for byte",
            "model: no GGUF magic; the kai-model disk is ignored",
        ],
        ..case("blk", "test=blk")
    },
    TestCase {
        disk: Some(Fixture::Gguf),
        expect: &[
            "model: llm (pid",
            "model: restarted llm (pid",
            "model: every process gone; USER_FRAMES 0, model frames still allocated",
        ],
        ..case("model", "test=model")
    },
    // The same disk checks over NVMe, the driver VirtualBox and real PCs need.
    TestCase {
        disk: Some(Fixture::Raw),
        nvme: true,
        expect: &[
            "blk: read 3146505 bytes of 6146 sectors over nvme",
            "blk: kai-model reads back byte for byte",
            "model: no GGUF magic; the kai-model disk is ignored",
        ],
        ..case("nvme", "test=blk")
    },
    TestCase {
        disk: Some(Fixture::Gguf),
        nvme: true,
        expect: &["nvme: namespace 1, ", "model: llm (pid"],
        ..case("nvme-model", "test=model")
    },
    // The boot disk VirtualBox gets: Limine and the kernel on a FAT32 ESP in a GPT
    // image, written by xtask, booted the way firmware boots a real disk.
    TestCase {
        image: true,
        expect: &["boot-ok"],
        ..case("image", "test")
    },
    // P3: the test pattern on virtio-gpu, in the mode the kernel picks, and the
    // hardware cursor set and moved; then in the mode `display=` asks for; then on
    // GOP, the fallback without the device.
    TestCase {
        gpu: true,
        keys: &[crate::screen::KEYS],
        expect: &[
            "display: virtio-gpu offers ",
            // QEMU's EDID gives a size (its default mode's at 100 dpi), which
            // the kernel logs and does not pass on: DisplayInfo says 0 mm.
            "display: the EDID says ",
            "display: virtio-gpu size in mm is unknown (0 x 0)",
            "display: cursor moved to 300 200",
        ],
        screen: Some(crate::screen::Expect {
            size: None,
            cursor: true,
            golden: None,
        }),
        ..case("display", "test=display")
    },
    TestCase {
        gpu: true,
        keys: &[crate::screen::KEYS],
        expect: &["; 1024x768 (display=)", "display: virtio-gpu 1024x768"],
        screen: Some(crate::screen::Expect {
            size: Some((1024, 768)),
            cursor: true,
            golden: None,
        }),
        ..case("display-mode", "test=display display=1024x768")
    },
    TestCase {
        keys: &[crate::screen::KEYS],
        expect: &["display: gop "],
        screen: Some(crate::screen::Expect {
            size: None,
            cursor: false,
            golden: None,
        }),
        ..case("display-gop", "test=display")
    },
];

/// `power-off-fallback`'s forbid: the base list and the ResetSystem path it
/// must not take.
const FALLBACK_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    ROOM_WARNING,
    "efi: turning off through ResetSystem",
];

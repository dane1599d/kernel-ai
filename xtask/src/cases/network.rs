//! N, the network: DHCP, DNS, ping and the static fallback.

use super::{TestCase, case};

pub(super) const CASES: &[TestCase] = &[
    // P5: DHCP from slirp, ping to its gateway, the resolver against the mock DNS
    // server, RESOLVE from ring 3, and renewal of a lease capped at 4 s.
    TestCase {
        dns: true,
        server: false,
        expect: &[
            "net: DHCP lease 10.0.2.15/24 via 10.0.2.2 from 10.0.2.2, DNS 10.0.2.3, lease 4s",
            "net-setup: 3 of 3 pings to the gateway answered",
            "net-setup: kai.test resolved to 10.0.2.99 (TTL 300 s), then from the cache",
            "net-setup: slow.kai.test, answered once 2.5 s late, still resolved to 10.0.2.96",
            "net-setup: silent.kai.test timed out after 1500 ms as asked",
            "[netcheck] resolved kai.test to 10.0.2.99",
            "[netcheck-nocap] resolve kai.test refused: not under this handle's hosts",
            "net-setup: the 4 s lease was renewed: still leased after 10 s, none lost",
            "network: 10.0.2.15/24 via 10.0.2.2, from the DHCP server at 10.0.2.2",
            "lease: 4s, granted ",
            "resolve: alias.kai.test is 10.0.2.99 (cached, ",
            "ping: reply from 10.0.2.2, seq 0, ",
            "ping: 10.0.2.2: 1 sent, 1 received, 0% lost",
        ],
        ..case("net-setup", "test=net-setup dhcp_max_lease_s=4")
    },
    // P5: DHCP sent where nobody serves it; the fallback comes after 1.5 s.
    TestCase {
        server: false,
        expect: &[
            "net: no DHCP answer in 1500 ms; using 10.0.2.15/24 via 10.0.2.2 while asking on",
            "net-fallback: 3 of 3 pings to the gateway answered",
            "network: 10.0.2.15/24 via 10.0.2.2, the fallback",
        ],
        ..case(
            "net-fallback",
            "test=net-fallback dhcp_port=6767 dhcp_wait_ms=1500",
        )
    },
    TestCase {
        dns: true,
        server: false,
        expect: &[
            "static 10.0.2.15/24 via 10.0.2.2",
            "net-static: 3 of 3 pings to the gateway answered",
        ],
        ..case("net-static", "test=net-static ip=static")
    },
    IOMMU_ON,
    // The same with a virtio-blk data disk and a virtio-rng, also confined:
    // under iommu=on every virtio device is confined or not driven, so the
    // GPT read and the entropy are translated DMA too.
    TestCase {
        name: "iommu-on (blk and rng)",
        cmdline: IOMMU_ON_PLAIN,
        data: Some(super::apps::DATA),
        rng: true,
        expect: &[
            "iommu: 00:02.0 kept for the virtio domain",
            "iommu: 00:03.0 confined to the virtio domain",
            "iommu: 00:04.0 confined to the virtio domain",
            "iommu: 00:05.0 confined to the virtio domain",
            "block: kai-data is blk disk ",
            "entropy: virtio-rng mixed in",
            "net-static: 3 of 3 pings to the gateway answered",
            "net-static: the IOMMU logged no event under iommu=on",
            "net-static: no IOMMU domain call had interrupts off",
        ],
        ..IOMMU_ON
    },
    // The same with a virtio-gpu, confined too, and the kernel console on
    // it: every log line flushes through the GPU with interrupts off, which
    // must reach neither the domain's lock nor the frame allocator (round
    // 153); net-static counts any call that did. The GPU's `-vga none`
    // frees 00:01.0, so the IOMMU takes it, the card 00:02.0 and the GPU
    // 00:03.0.
    TestCase {
        name: "iommu-on (gpu console)",
        cmdline: IOMMU_ON_PLAIN,
        gpu: true,
        expect: &[
            "iommu: 00:01.0 kept for the virtio domain",
            "iommu: 00:02.0 confined to the virtio domain",
            "iommu: 00:03.0 confined to the virtio domain",
            "display: virtio-gpu offers ",
            "net-static: 3 of 3 pings to the gateway answered",
            "net-static: the IOMMU logged no event under iommu=on",
            "net-static: no IOMMU domain call had interrupts off",
        ],
        ..IOMMU_ON
    },
    // iommu=on with no IOMMU at all (no -device amd-iommu, so no IVRS) fails
    // closed: no unit is kept, the card is refused, never mastering, and the
    // boot carries on without it.
    TestCase {
        server: false,
        sata: true,
        expect: &[
            "iommu: iommu=on, but no unit kept: virtio devices are NOT DRIVEN",
            "NOT DRIVEN under iommu=on: iommu=on, but no IOMMU unit was kept",
            " refused: its bus mastering off, read back",
            "boot-ok",
        ],
        ..case("iommu-on (no unit kept)", "test iommu=on")
    },
    // P5 task 1: a NetDest handle resolves only names under its hosts, a
    // connect counts only for what it resolved or names, and it only shrinks.
    TestCase {
        dns: true,
        server: false,
        expect: &[
            "[netdest-a] resolved alias.kai.test to 10.0.2.99",
            "net-dest: alias.kai.test resolved on the handle, and only its address and the literal range may be connected to, on port 8000",
            "[netdest-b] resolve leak.attacker.example refused: not under this handle's hosts",
            "net-dest: a name under none of its hosts was refused, and no query left",
            "[netdest-c] resolved alias.kai.test to 10.0.2.99",
            "[netdest-d] resolve kai.test refused: not under this handle's hosts",
            "[netdest-e] narrowing to proto:tcp,ports:any,hosts:kai.test refused: it would allow more",
            "net-dest: a narrower handle allowed only its own host, and a wider one was refused",
            "[netdest-f] resolve kai.test refused: not under this handle's hosts",
            "net-dest: the retired RESOLVE refused even a holder of a NetDest",
            "[netdest-g] http without the LLM's own handle refused, with NET and 1 other NetDest held",
            "net-dest: HTTP to the LLM needs the LLM's own handle, which NET alone does not give: a NET holder with another NetDest was refused",
            "[netdest-l] llm=held: the startup NetDest handles were as the ceiling allows",
            "[netdest-l] llm=none: the startup NetDest handles were as the ceiling allows",
            "net-dest: netdest=llm gave the LLM's handle, CONNECT only, within NET, and nothing without it",
            "[netdest-h] hosts:any narrowed to one exact host, not to a suffix or hosts:any again",
            "net-dest: hosts:any stays where it was made: no narrowing makes another and it never moves, while its one-host narrowing does",
            // #1150's review: only NetDest moves move the sweep's counter on.
            "net-dest: a move with no NetDest leaves moves() as it was; one with a NetDest moves it on as it starts and ends",
            "net-dest: one process holds at most 16 narrowed records; another's narrowing still works",
            "net-dest: a narrowing short of the plan lines' reserve swept the dead records first",
            // Audit K #1: record ids carry a generation; handles in transit count.
            "; their ids name nothing after, and one whose handle was moving stayed",
            // Audit K #17: the mock DNS's cmdline carries online=test.
            "[netdest-p] resolve lan.kai.test refused: it leads only to private addresses",
            "[netdest-q] resolved mixed.kai.test to 10.0.2.97 (1 address(es))",
            "net-dest: private answers are refused; QEMU's test subnet is reached only with online=test",
            "net-dest: an address resolved with TTL 0 can be connected to at once, on the record's port",
        ],
        ..case("net-dest", "test=net-dest")
    },
    // P5 task 2: TCP streams on the NetDest to xtask's echo server: echo,
    // the 8 KiB and 16-stream limits, a port off the handle, and a kill.
    TestCase {
        echo: true,
        server: false,
        expect: &[
            "[netstream-a] a stream echoed 8192 and 20 bytes, refused 8193 in one send, and closed",
            "[netstream-a] a bulk stream echoed 8192 and 20 bytes, refused 8193 in one send, and closed",
            "is not on the handle: refused",
            "[netstream-a] 16 streams open; the 17th was Busy",
            "[netstream-a] after closing them, by NET_CLOSE or by the handle, 16 more opened",
            "[netstream-a] a third bulk stream of one process was Busy",
            "net-stream: streams echoed through the handle, kept to its port and to 16, and closed",
            // Bug hunt #13: a closed stream holds its slot only until its
            // close is done, or its deadline.
            "net-stream: no closed stream outlasted its close deadline",
            // QEMU's virtio-net has MSI-X: frames wake the net thread (P5 plan 3.2).
            "net-stream: the card raised ",
            // G67: kicked only when the card asked to hear of the buffers.
            "net-stream: the card was kicked for receive buffers under once in 8 frames",
            // Not "[netstream-b] holding 3 streams": the kernel kills b once
            // its own count shows 3 open, which can be before b's line reaches
            // the console (run 41942359956). That count is the proof b held them.
            "net-stream: a process killed with 3 streams open left none",
            // Bug hunt 2's H2-18: a revoke stops the streams and the narrowing
            // of a NetDest given under the grant; H2-17: a refused replace
            // closes its stream.
            "[netstream-c] after the revoke, a waiting poll, the streams, the NetDest and its narrowing each answered Revoked, and the streams closed",
            "net-stream: a revoke aborted the 3 streams on a granted NetDest and its narrowing at once; each use after answered Revoked",
            "[netstream-d] 17 streams were each refused a HANDLE_REPLACE, wider or with an undefined bit, which closed them: none was Busy",
            "net-stream: a refused HANDLE_REPLACE closed the stream with its handle: 17 in a row never met the limit of 16",
            // Bug hunt 5's H5-18: an agent's NetDest past its day's bytes is
            // refused a receive, not only a send and a connect.
            "[netstream-e] past its day's bytes, a receive, a send and a connect were each refused, the echo left unread",
            "net-stream: an agent's NetDest past its day's bytes was refused a receive, a send and a connect, and counted nothing past its budget",
            // #1433's review: past the day's bytes, an ended stream still
            // gives 0, not Permission.
            "[netstream-f] past its day's bytes, a receive on an ended stream gave 0 and a send was refused",
            "net-stream: past its day's bytes, a receive on an ended stream gave 0, not Permission",
            // H5-19: a connect skips a port a live stream holds.
            "net-stream: with the port counter come round to a live stream's port ",
        ],
        ..case("net-stream", "test=net-stream")
    },
    // The same streams with no MSI-X on the card (`vectors=0`): the kernel
    // keeps it polled at the old gaps, and everything still flows.
    TestCase {
        echo: true,
        server: false,
        net_polled: true,
        expect: &[
            "net: card up, MAC ",
            ", polled; ",
            "net-stream: streams echoed through the handle, kept to its port and to 16, and closed",
            "net-stream: no closed stream outlasted its close deadline",
            "net-stream: the card was polled, with no receive interrupts",
            "net-stream: the card was kicked for receive buffers under once in 8 frames",
            "net-stream: a process killed with 3 streams open left none",
            "net-stream: a revoke aborted the 3 streams on a granted NetDest and its narrowing at once; each use after answered Revoked",
            "net-stream: a refused HANDLE_REPLACE closed the stream with its handle: 17 in a row never met the limit of 16",
            "net-stream: an agent's NetDest past its day's bytes was refused a receive, a send and a connect, and counted nothing past its budget",
            "net-stream: past its day's bytes, a receive on an ended stream gave 0, not Permission",
            "net-stream: with the port counter come round to a live stream's port ",
        ],
        ..case("net-stream-polled", "test=net-stream")
    },
];

// ADR 0007 section 5, after spike S07-2: with iommu=on the card is
// confined to the virtio domain, ACCESS_PLATFORM negotiated, so its
// static address, pings and DNS are all translated DMA through a table
// that holds only what the kernel handed a virtio device, and the IOMMU
// logs no fault. QEMU's amd-iommu needs dma-remap=on to translate at all
// (the S07-2 decisions row).
//
// The domain is identity-mapped, so all of that passes as well with the
// card never confined. `iommu-canary` then points the card's next receive
// descriptor at a page the domain does not map: its write must fault from
// 00:03.0 (VGA is 00:01.0, the IOMMU 00:02.0), matched on the device alone
// as QEMU logs the address as 0, and leave the page intact; the card is
// dropped with its bus mastering off, and nothing more is logged.
const IOMMU_ON: TestCase = TestCase {
    dns: true,
    server: false,
    sata: true,
    iommu: true,
    iommu_platform: true,
    expect: &[
        "iommu: 00:02.0 at 0xfed80000: a completion wait came back in ",
        "iommu: 00:02.0 kept for the virtio domain",
        "iommu: 00:03.0 confined to the virtio domain",
        "static 10.0.2.15/24 via 10.0.2.2",
        "net-static: 3 of 3 pings to the gateway answered",
        "net-static: kai.test resolved to 10.0.2.99 through dns=",
        "net-static: the IOMMU logged no event under iommu=on",
        "net-static: no IOMMU domain call had interrupts off",
        "iommu-canary: 00:03.0's receive descriptor ",
        "iommu-canary: IO_PAGE_FAULT from 00:03.0 at the canary (",
        "iommu-canary: the canary page is intact",
        "virtio: 00:03.0 dropped: reset, and its bus mastering off, read back",
        "iommu-canary: with the card dropped, the IOMMU logged no event more",
    ],
    forbid: &[
        "pkg: FAIL",
        "cannot ask yet",
        "dropped a result",
        "did not reach the app",
        "supervision: supervisor died",
        super::ROOM_WARNING,
        "NOT DRIVEN under iommu=on",
        "did not complete",
        "do not map in the IOMMU",
        "does not map in the IOMMU",
        "did not unmap",
        "no unit kept",
        "no room to note DMA frames",
        "are kept:",
        "stays mapped:",
        "bus mastering reads back on",
    ],
    ..case(
        "iommu-on",
        "test=net-static ip=static iommu=on iommu-canary",
    )
};

/// The other iommu-on cases' command line: no canary, so their card stays.
const IOMMU_ON_PLAIN: &str = "test=net-static ip=static iommu=on";

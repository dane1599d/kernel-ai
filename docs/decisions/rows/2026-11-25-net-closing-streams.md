needed-by: P5 task 2, fixed 2026-12-30 (bug hunt #13; 32 slots, or 64 with a smaller buffer, is the founder's choice, still open)
decision: A closed TCP stream counts against every stream limit until its close is done, a connect waits for it, and it is reset `kabi::net::STREAM_CLOSE_MS` (5 s) after its close if it is not done by then; `STREAMS_MAX` goes from 64 to 32, so every slot full takes under half the kernel heap
---
**The fault.** NET_CLOSE moved a stream to a closing list that no limit counted, up to 32 of them. A closed stream keeps its socket and its buffers until its close is done, so a process could open its 16, close them and open 16 more: 64 open slots (23 MiB) and 32 closing bulk streams (34 MiB) are past the 32 MiB heap. A peer that kept its own end open kept a stream closing for ever: smoltcp's timeout counts from the peer's last segment.

**The fix.** The limits (16 a process, `STREAMS_MAX` in all, 4 bulk in all and 2 a process) count open and closing streams together (`netcore::streams`). A closed stream not done after 5 s is reset. A build fails if every slot full could take more than half the heap.

**A connect waits rather than answers Busy.** Busy means the open streams are at a limit, as before. When only closing ones are in the way, NET_CONNECT waits for them, at most 6 s. Answering Busy there broke the online update: its kept connections give way to a third host's by closing and connecting again at once (`kainet::http::Keep`).

**Open: 32 or 64.** 32 slots keep the 256 KiB receive buffer, 13 MiB at worst. 64 slots need it halved to 128 KiB, 15.5 MiB at worst, and halve the most one plain stream can receive (about 13 MB/s at a 20 ms round trip, or 6.5). Bulk streams keep 1 MiB either way. It is two constants, `STREAMS_MAX` and `RX_BUFFER`.

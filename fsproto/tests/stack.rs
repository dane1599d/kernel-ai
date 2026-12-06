//! `Reply`'s decoder in a debug build reserved 0x10510 bytes of stack (the
//! derive put every variant's locals in one frame), and its encoder about 18
//! KiB; a spawned kernel thread has 64 KiB: one that decoded an `fs` reply
//! double faulted. Both are now written variant by variant (`reply_decode`,
//! `reply_encode`), a few KiB at the most. A thread of 32 KiB decodes and
//! encodes every kind of reply, so a coder whose frame grows again crashes
//! these tests. The bound is half a kernel thread's stack: a host's frames run
//! larger than the kernel's (16 KiB overflowed on this test's own thread
//! set-up), so it holds the order of size, not the byte.

use fsproto::*;

const STACK: usize = 32 * 1024;

mod common;

use common::every_reply;

#[test]
fn a_reply_decodes_on_a_32_kib_stack() {
    let replies = every_reply();
    let wire: Vec<Vec<u8>> = replies.iter().map(encode_reply).collect();
    let back = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            wire.iter()
                .map(|bytes| decode_reply(bytes))
                .collect::<Vec<_>>()
        })
        .unwrap()
        .join()
        .unwrap();
    for (reply, back) in replies.into_iter().zip(back) {
        assert_eq!(back, Ok(reply));
    }
}

#[test]
fn a_reply_encodes_on_a_32_kib_stack() {
    let replies = every_reply();
    let want: Vec<Vec<u8>> = replies.iter().map(encode_reply).collect();
    let wire = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || replies.iter().map(encode_reply).collect::<Vec<_>>())
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(wire, want);
}

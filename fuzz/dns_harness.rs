//! The `dns_reply` fuzz target's body (P8 row 1; P5 plan section 6, a fuzz
//! target for every parser of server bytes): `netcore::dns::parse_reply` runs
//! in ring 0 on bytes any server on the link can send. `fuzz_targets/dns_reply.rs`
//! calls [`dns_reply`] with libFuzzer's input, and `netcore/tests/hostile.rs`
//! includes this file and runs it over its samples' mutations. It must return
//! for any input, and never answer with more than `MAX_ADDRESSES` addresses.

#![allow(dead_code)]

use core::net::Ipv4Addr;
use netcore::dns::{MAX_ADDRESSES, ReplyError, parse_reply};

/// The id and host of the query the samples answer.
pub const ID: u16 = 0x4B41;
pub const HOST: &str = "www.kai.test";

/// The input as a reply, to the query the resolver sent (the id and host the
/// samples answer) and, so the id is no gate, to one with the id the reply
/// carries.
pub fn dns_reply(data: &[u8]) {
    check(ID, HOST, data);
    if let Some(id) = data.get(..2) {
        check(u16::from_be_bytes([id[0], id[1]]), HOST, data);
    }
}

fn check(id: u16, host: &str, data: &[u8]) {
    match parse_reply(id, host, data) {
        Ok(answer) => {
            assert!(
                answer.addresses.len() <= MAX_ADDRESSES,
                "too many addresses"
            );
            assert!(!answer.addresses.is_empty(), "an answer with no address");
            let _: &[Ipv4Addr] = &answer.addresses;
        }
        Err(ReplyError::Server(code)) => assert!(code <= 0x0F, "an rcode of {code}"),
        Err(_) => {}
    }
}

//! The Huffman code of RFC 7541 appendix B. Decoding walks a binary tree built
//! at compile time from the code table, one step per bit.

use alloc::vec::Vec;

use crate::Error;
use crate::hcodes::CODES;

const LEAF: u16 = 0x8000;

/// Internal nodes of a complete binary tree with 257 leaves: 256. Entry
/// `[node][bit]` is the next node, or `LEAF | symbol`. Node 0 is the root; no
/// node points to it, so a zero is an unfilled child.
const TREE: [[u16; 2]; 256] = build();

const fn build() -> [[u16; 2]; 256] {
    let mut tree = [[0u16; 2]; 256];
    let mut next = 1usize;
    let mut sym = 0;
    while sym < 257 {
        let (code, len) = CODES[sym];
        let mut node = 0usize;
        let mut i = 0;
        while i < len {
            let bit = ((code >> (len - 1 - i)) & 1) as usize;
            if i + 1 == len {
                tree[node][bit] = LEAF | sym as u16;
            } else {
                if tree[node][bit] == 0 {
                    tree[node][bit] = next as u16;
                    next += 1;
                }
                node = tree[node][bit] as usize;
            }
            i += 1;
        }
        sym += 1;
    }
    // A complete code has exactly 256 internal nodes; the zero sentinel in
    // `TREE` (an unfilled child) relies on it.
    assert!(next == 256);
    tree
}

/// The number of octets `input` takes Huffman coded.
pub fn encoded_len(input: &[u8]) -> usize {
    let bits: usize = input.iter().map(|&b| CODES[b as usize].1 as usize).sum();
    bits.div_ceil(8)
}

/// Huffman code `input`, padded with the leading bits of EOS, onto `out`.
pub fn encode(input: &[u8], out: &mut Vec<u8>) {
    let (mut acc, mut n) = (0u64, 0u32);
    for &b in input {
        let (code, len) = CODES[b as usize];
        acc = (acc << len) | code as u64;
        n += len as u32;
        while n >= 8 {
            out.push((acc >> (n - 8)) as u8);
            n -= 8;
        }
        acc &= (1 << n) - 1;
    }
    if n > 0 {
        out.push(((acc << (8 - n)) | ((1 << (8 - n)) - 1)) as u8);
    }
}

/// Decode `input` into `out` (cleared first), refusing more than `cap` octets.
/// `work` gains one per bit walked. The failures are the RFC's: EOS inside the
/// string, padding over 7 bits, padding that is not all 1s.
pub fn decode(input: &[u8], out: &mut Vec<u8>, cap: usize, work: &mut u64) -> Result<(), Error> {
    out.clear();
    let (mut node, mut pad, mut ones) = (0usize, 0u32, true);
    for &b in input {
        for i in (0..8).rev() {
            let bit = (b >> i) & 1;
            *work += 1;
            let next = TREE[node][bit as usize];
            if next & LEAF != 0 {
                let sym = next & !LEAF;
                if sym == 256 {
                    return Err(Error::HuffmanEos);
                }
                if out.len() >= cap {
                    return Err(Error::StringTooLong);
                }
                out.push(sym as u8);
                (node, pad, ones) = (0, 0, true);
            } else {
                node = next as usize;
                pad += 1;
                ones &= bit == 1;
            }
        }
    }
    if pad > 7 {
        return Err(Error::HuffmanPaddingTooLong);
    }
    if !ones {
        return Err(Error::HuffmanPaddingNotOnes);
    }
    Ok(())
}

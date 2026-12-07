//! The `bpe_build` fuzz target's body (P8 row 1): a tokenizer built from a GGUF
//! file's vocabulary (`bpe::Tokenizer::from_gguf` over `gguf::Header`), which
//! the llm service does with a model file it is given. `fuzz_targets/bpe_build.rs`
//! calls [`bpe_build`] with libFuzzer's input, and `bpe/tests/hostile.rs` includes
//! this file and runs it over a sample vocabulary's mutations. It must return
//! for any input; a tokenizer that builds encodes any text and decodes any id,
//! and what it encodes decodes to the text.

#![allow(dead_code)]

use bpe::Tokenizer;
use bpe::chat::Chat;

/// Text with the specials' names, byte-alphabet characters, controls and
/// multi-byte characters mixed in, chosen by the input's own bytes.
const PARTS: [&str; 14] = [
    "hello",
    " world",
    "<think>",
    "</think>",
    "<|im_end|>",
    "<|im_start|>",
    "\n\n",
    "  ",
    "'s",
    "\u{120}",
    "\u{4e2d}\u{6587}",
    "\u{1f600}",
    "12",
    "",
];

pub fn bpe_build(data: &[u8]) {
    let Ok(header) = gguf::Header::parse(data) else {
        return;
    };
    let Ok(tok) = Tokenizer::from_gguf(&header) else {
        return;
    };
    let len = tok.len() as u32;
    let mut out = Vec::new();
    // Ids around the ends of the vocabulary, and ones the file picks.
    for id in [
        0,
        1,
        len.wrapping_sub(1),
        len,
        len + 1,
        u32::MAX - 1,
        u32::MAX,
    ] {
        let _ = tok.kind(id);
        let _ = tok.token_bytes(id);
        tok.decode(&[id], &mut out);
    }
    let ids: Vec<u32> = data
        .chunks(3)
        .take(64)
        .map(|c| c.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) % (len + 8))
        .collect();
    tok.decode(&ids, &mut out);
    for text in texts(data) {
        let mut ids = Vec::new();
        tok.encode(&text, &mut ids);
        let mut back = Vec::new();
        tok.decode(&ids, &mut back);
        assert_eq!(back, text.as_bytes(), "{text:?}");
    }
    if let Ok(chat) = Chat::new(&tok) {
        let ids = chat.prompt(&tok, Some("be brief"), "hello <think> world");
        assert!(ids.iter().all(|&id| id < len));
    }
}

/// Four texts made of [`PARTS`] and of the input's bytes as text.
fn texts(data: &[u8]) -> Vec<String> {
    let mut state = data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut out = vec![String::from_utf8_lossy(&data[..data.len().min(64)]).into_owned()];
    for _ in 0..3 {
        let mut text = String::new();
        for _ in 0..1 + next() % 12 {
            text.push_str(PARTS[(next() % PARTS.len() as u64) as usize]);
        }
        out.push(text);
    }
    out
}

//! The Qwen3 embedder over `infer`, on a generated last-token-pooling model:
//! what it embeds, a `kai-index 1` written with its vectors and read back, and
//! an index of another embedder's vectors refused for a rebuild.

use super::{CORPUS, corpus_index};
use crate::embed::{EmbedError, Embedder, EmbedderId, unit};
use crate::format::{Header, Refused, open};
use crate::qwen::{
    BpeTokens, Checked, DIMS, NAME, QUERY_INSTRUCTION, Qwen3Embedder, SHA_STEP, SHA256, Unusable,
    checked, checked_as,
};
use crate::scope::Scope;
use crate::search::{Query, search};
use crate::{Tokens, chunk, half};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bpe::Tokenizer;
use gguf::Gguf;
use infer::fixture::{self, Spec};
use infer::{Model, Pooling};
use quant::Tier;

const CONTEXT: usize = 512;

/// A model wider than [`DIMS`], so the cut keeps part of each vector.
fn spec() -> Spec {
    Spec {
        n_embd: 384,
        pooling_type: Some(3),
        seed: 13,
        ..Spec::tiny()
    }
}

/// The fixture's file and its tokenizer, which the embedder borrows.
struct Fixture {
    bytes: Vec<u8>,
}

impl Fixture {
    fn new(spec: &Spec) -> Self {
        Self {
            bytes: fixture::build(spec),
        }
    }

    fn file(&self) -> Gguf<'_> {
        Gguf::parse(&self.bytes).unwrap()
    }

    fn tokenizer(&self) -> Tokenizer {
        Tokenizer::from_gguf(self.file().header()).unwrap()
    }

    /// The file's own SHA-256: a generated model's pin.
    fn sha256(&self) -> [u8; 32] {
        use sha2::{Digest as _, Sha256};
        let mut sha = [0u8; 32];
        sha.copy_from_slice(Sha256::digest(&self.bytes).as_slice());
        sha
    }

    /// The file, checked against its own SHA-256.
    fn checked(&self) -> Checked<'_> {
        checked_as(&self.bytes, &self.sha256(), &mut || {}).unwrap()
    }
}

fn embedder<'a>(fx: &Fixture, file: &Gguf<'a>, tok: &'a Tokenizer) -> Qwen3Embedder<'a> {
    let model = Model::new(file, Tier::best(), CONTEXT).unwrap();
    Qwen3Embedder::new(model, tok, &fx.checked(), DIMS).unwrap()
}

fn document(e: &mut Qwen3Embedder<'_>, text: &str) -> Vec<f32> {
    let mut out = vec![0.0; usize::from(DIMS)];
    e.embed_document(text, &mut out).unwrap();
    out
}

#[test]
fn a_vector_is_the_models_last_token_state_cut_to_256() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let text = "Notes from the budget meeting";
    let ours = document(&mut e, text);
    // The engine's own vector for the text and `<|endoftext|>`, by hand.
    let mut model = Model::new(&file, Tier::best(), CONTEXT).unwrap();
    assert_eq!(model.config().pooling, Pooling::Last);
    let mut ids = Vec::new();
    tok.encode(text, &mut ids);
    ids.push(tok.special("<|endoftext|>").unwrap());
    let mut kv = model.kv_cache().unwrap();
    let mut full = vec![0.0; spec().n_embd];
    model.embed(&mut kv, &ids, &mut full).unwrap();
    assert_eq!(ours, full[..usize::from(DIMS)]);
    // From an empty cache each time: the same text gives the same vector.
    assert_eq!(document(&mut e, "something else entirely").len(), 256);
    assert_eq!(document(&mut e, text), ours);
    assert_eq!(
        e.id(),
        EmbedderId {
            name: String::from(NAME),
            sha256: fx.sha256(),
            dims: DIMS,
        }
    );
}

#[test]
fn a_query_is_embedded_after_the_query_instruction() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let mut query = vec![0.0; usize::from(DIMS)];
    e.embed_query("the budget meeting", &mut query).unwrap();
    let instructed = document(
        &mut e,
        &alloc::format!("{QUERY_INSTRUCTION}the budget meeting"),
    );
    assert_eq!(query, instructed);
    assert_ne!(query, document(&mut e, "the budget meeting"));
}

#[test]
fn a_text_past_the_context_or_a_wrong_buffer_gives_no_vector() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let long = "word ".repeat(CONTEXT);
    let mut out = vec![0.0; usize::from(DIMS)];
    assert_eq!(e.embed_document(&long, &mut out), Err(EmbedError::TooLong));
    let mut short = vec![0.0; 16];
    assert_eq!(e.embed_document("hi", &mut short), Err(EmbedError::Model));
    // It still embeds after either.
    assert!(e.embed_document("hi", &mut out).is_ok());
}

#[test]
fn only_a_pooling_model_with_room_for_the_cut_is_an_embedder() {
    let chat = Fixture::new(&Spec {
        pooling_type: None,
        ..spec()
    });
    let (file, tok) = (chat.file(), chat.tokenizer());
    let model = || Model::new(&file, Tier::best(), CONTEXT).unwrap();
    assert!(matches!(
        Qwen3Embedder::new(model(), &tok, &chat.checked(), DIMS),
        Err(Unusable::NotPooled)
    ));
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let model = || Model::new(&file, Tier::best(), CONTEXT).unwrap();
    for dims in [0, 385] {
        assert!(matches!(
            Qwen3Embedder::new(model(), &tok, &fx.checked(), dims),
            Err(Unusable::Dims)
        ));
    }
    assert!(Qwen3Embedder::new(model(), &tok, &fx.checked(), 384).is_ok());
}

#[test]
fn the_chunker_counts_the_models_tokens() {
    let fx = Fixture::new(&spec());
    let tok = fx.tokenizer();
    let tokens = BpeTokens(&tok);
    let mut ids = Vec::new();
    tok.encode("the budget meeting", &mut ids);
    assert_eq!(tokens.count("the budget meeting"), ids.len());
    let text = "plan the quarterly budget ".repeat(200);
    let chunks = chunk::chunk(&text, &tokens);
    assert!(chunks.len() > 1);
    // The chunker counts word by word, by the model's tokens: about 400 a chunk.
    let words = |c: &crate::Chunk| -> usize {
        c.of(&text)
            .split_whitespace()
            .map(|w| tokens.count(w))
            .sum()
    };
    assert!(chunks.iter().all(|c| words(c) <= 400));
    assert!(words(&chunks[0]) > 360, "{}", words(&chunks[0]));
}

/// Each chunk's stored vector is its text's vector at unit length in f16.
#[test]
fn an_index_with_its_vectors_round_trips_through_kai_index_1() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let (index, _) = corpus_index(Some(&mut e));
    assert_eq!(index.header.embedder, Some(e.id()));
    let mut vectors = 0;
    for entry in index.files() {
        let doc = CORPUS.iter().find(|d| d.path == entry.path).unwrap();
        for c in &entry.chunks {
            let words = &doc.text[c.offset as usize..][..c.len as usize];
            let want: Vec<u16> = unit(&document(&mut e, words))
                .unwrap()
                .into_iter()
                .map(half::narrow)
                .collect();
            assert_eq!(c.vector.as_ref(), Some(&want), "{}", entry.path);
            vectors += 1;
        }
    }
    assert!(vectors >= 5, "{vectors} vectors");
    let query = Query {
        text: "milk and eggs",
        ..Query::default()
    };
    let hits = search(&index, &Scope::new(), &query, Some(&mut e)).unwrap();
    assert!(hits.iter().any(|h| h.path.ends_with("groceries.txt")));
}

#[test]
fn an_index_of_another_embedders_vectors_is_rebuilt() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let (_, bytes) = corpus_index(Some(&mut e));
    let ours = e.id();
    assert!(
        open(
            &bytes,
            &Header {
                embedder: Some(ours.clone())
            }
        )
        .is_ok()
    );
    let others = [
        EmbedderId {
            sha256: [0x6f; 32],
            ..ours.clone()
        },
        EmbedderId {
            dims: 128,
            ..ours.clone()
        },
        EmbedderId {
            name: String::from("qwen3-embedding-4b"),
            ..ours.clone()
        },
    ];
    for other in others {
        let want = Header {
            embedder: Some(other),
        };
        assert_eq!(open(&bytes, &want).err(), Some(Refused::Embedder));
    }
    let keyword_only = Header { embedder: None };
    assert_eq!(open(&bytes, &keyword_only).err(), Some(Refused::Embedder));
}

/// The search service's lease (S3a): a document readied by `start` and
/// embedded by `carry_on`, stopped before blocks and carried on, is the
/// vector `embed_document` gives, no block runs without a go, and a query
/// embedded while it waits leaves it as it was.
#[test]
fn a_document_embedded_under_a_lease_stops_between_blocks_and_carries_on() {
    let fx = Fixture::new(&spec());
    let (file, tok) = (fx.file(), fx.tokenizer());
    let mut e = embedder(&fx, &file, &tok);
    let text = "Notes from the budget meeting: the Leeds office moves in spring, \
                the travel budget is cut by a tenth, and the new hires start in May";
    let whole = document(&mut e, text);
    let mut doc = e.document().unwrap();
    let tokens = e.start(&mut doc, text).unwrap();
    assert_eq!(tokens, doc.ids().len());
    assert_eq!(doc.ids(), e.last_ids());
    assert!(tokens > 2 * infer::PREFILL_TOKENS, "{tokens} tokens");
    let mut out = vec![9.0; usize::from(DIMS)];
    // No lease: nothing runs, however often it is asked.
    for _ in 0..3 {
        assert_eq!(e.carry_on(&mut doc, &mut out, &mut || false), Ok(false));
    }
    assert!(out.iter().all(|&v| v == 9.0));
    let mut runs = 0;
    loop {
        let mut once = true;
        let done = e
            .carry_on(&mut doc, &mut out, &mut || core::mem::take(&mut once))
            .unwrap();
        if done {
            break;
        }
        runs += 1;
        assert!(out.iter().all(|&v| v == 9.0));
        // The person searches while the chunk waits for its lease.
        let mut query = vec![0.0; usize::from(DIMS)];
        e.embed_query("the budget meeting", &mut query).unwrap();
    }
    assert_eq!(runs + 1, tokens.div_ceil(infer::PREFILL_TOKENS));
    assert_eq!(out, whole);
    // Too long is said before any block, and nothing is readied.
    let long = "word ".repeat(CONTEXT);
    assert_eq!(e.start(&mut doc, &long), Err(EmbedError::TooLong));
    assert_eq!(
        e.carry_on(&mut doc, &mut out, &mut || true),
        Err(EmbedError::Model)
    );
}

/// The embedder's file is used only once its SHA-256 is its pin, and the
/// embedder names its vectors by the hash computed.
#[test]
fn only_the_pinned_files_bytes_are_handed_on() {
    let fx = Fixture::new(&spec());
    let pin = fx.sha256();
    let mut steps = 0;
    let file = checked_as(&fx.bytes, &pin, &mut || steps += 1).unwrap();
    assert_eq!(file.bytes().as_ptr(), fx.bytes.as_ptr());
    assert_eq!(file.sha256(), pin);
    assert_eq!(steps, fx.bytes.len().div_ceil(SHA_STEP));
    let mut other = pin;
    other[31] ^= 1;
    assert!(matches!(
        checked_as(&fx.bytes, &other, &mut || {}),
        Err(Unusable::Sha256)
    ));
    let mut changed = fx.bytes.clone();
    changed[100] ^= 1;
    assert!(matches!(
        checked_as(&changed, &pin, &mut || {}),
        Err(Unusable::Sha256)
    ));
    // A generated model is not the pinned one.
    assert_ne!(pin, SHA256);
    assert!(matches!(
        checked(&fx.bytes, &mut || {}),
        Err(Unusable::Sha256)
    ));
    let tok = fx.tokenizer();
    let e = embedder(&fx, &fx.file(), &tok);
    assert_eq!(e.id().sha256, pin);
}

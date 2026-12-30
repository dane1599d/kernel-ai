//! The index's embedder (ADR 0013 section 4, spike S13-3): Qwen3-Embedding-0.6B
//! run by `infer`, as S13-3 measured it against llama.cpp. A text's tokens end
//! with `<|endoftext|>` (the file's `add_eos_token`), the last token's hidden
//! state is the vector (`infer::Model::embed`, last-token pooling), a query is
//! embedded after the model's query instruction, and the vector is cut to its
//! first [`DIMS`] values (MRL). The index makes it unit length again and keeps
//! it as f16 ([`crate::half`]).
//!
//! An embedder is made from a [`Checked`] file alone: the model, its
//! tokenizer and the hash that names its vectors all come from the bytes whose
//! SHA-256 was checked, so no vector is ever named by a pin it was not made
//! with. The chunker counts with [`BpeTokens`] over the embedder's tokenizer.

use crate::chunk::Tokens;
use crate::embed::{EmbedError, Embedder, EmbedderId, MAX_DIMS};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bpe::Tokenizer;
use gguf::Gguf;
use infer::{KvCache, Model, Pooling};
use quant::Tier;

/// What [`EmbedderId::name`] says: the catalog id of the pinned model
/// (`xtask/models.json`).
pub const NAME: &str = "qwen3-embedding-0.6b";
/// The dimensions `search` keeps (ADR 0013 section 4).
pub const DIMS: u16 = 256;
/// The query instruction S13-3 measured with (Qwen3-Embedding's
/// `Instruct: {task}\nQuery:{query}`): a document gets none.
pub const QUERY_INSTRUCTION: &str =
    "Instruct: Given a search query, retrieve the notes and files that answer it\nQuery:";
/// The token that ends every embedded text.
const END_OF_TEXT: &str = "<|endoftext|>";

/// The chunker's token count, by the model's own tokenizer.
pub struct BpeTokens<'t>(pub &'t Tokenizer);

impl Tokens for BpeTokens<'_> {
    fn count(&self, text: &str) -> usize {
        let mut ids = Vec::new();
        self.0.encode(text, &mut ids);
        ids.len()
    }
}

/// Why a model cannot be the index's embedder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unusable {
    /// The file does not pool its last token (`qwen3.pooling_type` 3), so it
    /// is not an embedding model.
    NotPooled,
    /// No dimensions, more than the model gives, or more than an index keeps.
    Dims,
    /// The vocabulary has no `<|endoftext|>`.
    NoEndOfText,
    /// The engine could not load the model or make the KV cache.
    Engine(infer::Error),
    /// The checked bytes are not a GGUF file.
    File(gguf::Error),
    /// The file's tokenizer could not be read.
    Tokenizer(bpe::Error),
    /// The file's SHA-256 is not the pinned one: it is never parsed or run
    /// ([`checked`]).
    Sha256,
}

/// The pinned model file's SHA-256 (`xtask/models.json`'s
/// `qwen3-embedding-0.6b`, which an xtask test holds this to).
pub const SHA256: [u8; 32] = [
    0x06, 0x50, 0x7c, 0x7b, 0x42, 0x68, 0x84, 0x69, 0xc4, 0xe7, 0x29, 0x8b, 0x0a, 0x1e, 0x16, 0xde,
    0xff, 0x06, 0xca, 0xf2, 0x91, 0xcf, 0x0a, 0x5b, 0x27, 0x8c, 0x30, 0x82, 0x49, 0xc3, 0xe4, 0x39,
];

/// The pinned file's name in the `models` volume's `/embedder`: its SHA-256 in
/// lower-case hex and `.gguf`, as every store blob is named, so the name binds
/// the file to the pin: `fs` keeps a file under it only if its bytes hash to it
/// (`SealedBegin`, `embedder/<name>`), and `updated` writes no other.
pub fn file_name() -> String {
    let mut name = String::with_capacity(SHA256.len() * 2 + 5);
    for byte in SHA256 {
        name.push_str(&format!("{byte:02x}"));
    }
    name.push_str(".gguf");
    name
}

/// Hashed between `between` calls, so a guest's burst limit never sees one
/// long run over the 639 MB file.
pub const SHA_STEP: usize = 16 << 20;

/// A model file whose SHA-256 was computed and matched its pin: the only way
/// to an embedder ([`Qwen3Embedder::new`]), which records the hash it holds.
/// Only [`checked`] (and, in tests and `fixtures` builds, `checked_as`) make
/// one.
pub struct Checked<'b> {
    bytes: &'b [u8],
    sha256: [u8; 32],
}

impl<'b> Checked<'b> {
    /// The file, to parse and load.
    pub fn bytes(&self) -> &'b [u8] {
        self.bytes
    }

    /// The SHA-256 computed over [`Checked::bytes`].
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }
}

/// `bytes`, once their SHA-256 is [`SHA256`], else [`Unusable::Sha256`]: the
/// search service parses and loads the embedder only from what this gives it
/// (ADR 0013 section 4, S3). `between` runs after each [`SHA_STEP`].
pub fn checked<'b>(bytes: &'b [u8], between: &mut dyn FnMut()) -> Result<Checked<'b>, Unusable> {
    check(bytes, &SHA256, between)
}

/// [`checked`] against another pin: a generated test model's, whose hash is
/// its own. Only the tests and a build with the `fixtures` feature have it, so
/// a shipped search service loads the pinned file alone.
#[cfg(any(test, feature = "fixtures"))]
pub fn checked_as<'b>(
    bytes: &'b [u8],
    pin: &[u8; 32],
    between: &mut dyn FnMut(),
) -> Result<Checked<'b>, Unusable> {
    check(bytes, pin, between)
}

fn check<'b>(
    bytes: &'b [u8],
    pin: &[u8; 32],
    between: &mut dyn FnMut(),
) -> Result<Checked<'b>, Unusable> {
    use sha2::{Digest as _, Sha256};
    let mut hash = Sha256::new();
    for piece in bytes.chunks(SHA_STEP) {
        hash.update(piece);
        between();
    }
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(hash.finalize().as_slice());
    match sha256 == *pin {
        true => Ok(Checked { bytes, sha256 }),
        false => Err(Unusable::Sha256),
    }
}

pub struct Qwen3Embedder<'a> {
    model: Model<'a>,
    kv: KvCache,
    tok: Tokenizer,
    eos: u32,
    id: EmbedderId,
    /// The model's whole vector, before the cut.
    full: Vec<f32>,
    ids: Vec<u32>,
}

impl<'a> Qwen3Embedder<'a> {
    /// The embedder over `file`, the bytes that were checked: its model, run
    /// on `tier` with `context` positions (which bound a text's tokens), and
    /// its tokenizer are made from them alone, and its vectors are named by
    /// their SHA-256, `dims` values each ([`DIMS`] for `search`).
    pub fn new(
        file: &Checked<'a>,
        tier: Tier,
        context: usize,
        dims: u16,
    ) -> Result<Self, Unusable> {
        let sha256 = file.sha256();
        let gguf = Gguf::parse(file.bytes()).map_err(Unusable::File)?;
        let tok = Tokenizer::from_gguf(gguf.header()).map_err(Unusable::Tokenizer)?;
        let model = Model::new(&gguf, tier, context).map_err(Unusable::Engine)?;
        let config = model.config();
        if config.pooling != Pooling::Last {
            return Err(Unusable::NotPooled);
        }
        let width = config.n_embd;
        if dims == 0 || usize::from(dims) > width || usize::from(dims) > MAX_DIMS {
            return Err(Unusable::Dims);
        }
        let eos = tok.special(END_OF_TEXT).ok_or(Unusable::NoEndOfText)?;
        let kv = model.kv_cache().map_err(Unusable::Engine)?;
        Ok(Self {
            model,
            kv,
            tok,
            eos,
            id: EmbedderId {
                name: String::from(NAME),
                sha256,
                dims,
            },
            full: vec![0.0; width],
            ids: Vec::new(),
        })
    }

    /// The first `out.len()` values of `text`'s vector: `text`'s tokens and
    /// `<|endoftext|>`, run from an empty cache.
    fn run(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        if out.len() != usize::from(self.id.dims) {
            return Err(EmbedError::Model);
        }
        self.ids.clear();
        self.tok.encode(text, &mut self.ids);
        self.ids.push(self.eos);
        if self.ids.len() > self.kv.capacity() {
            return Err(EmbedError::TooLong);
        }
        self.kv.clear();
        self.model
            .embed(&mut self.kv, &self.ids, &mut self.full)
            .map_err(|_| EmbedError::Model)?;
        out.copy_from_slice(&self.full[..out.len()]);
        Ok(())
    }

    /// A place for a document embedded under the search service's lease
    /// (S3a), with its own tokens and cache: a query embedded while it waits
    /// for its lease leaves it as it was. Made once and used for each chunk.
    pub fn document(&self) -> Result<Document, EmbedError> {
        Ok(Document {
            ids: Vec::new(),
            kv: self.model.kv_cache().map_err(|_| EmbedError::Model)?,
        })
    }

    /// Readies `text` in `doc` to be embedded by [`Qwen3Embedder::carry_on`],
    /// from an empty cache: the tokens it takes, `<|endoftext|>` included, which
    /// the search service asks llm's lease for.
    pub fn start(&self, doc: &mut Document, text: &str) -> Result<usize, EmbedError> {
        doc.ids.clear();
        doc.kv.clear();
        self.tok.encode(text, &mut doc.ids);
        doc.ids.push(self.eos);
        if doc.ids.len() > doc.kv.capacity() {
            doc.ids.clear();
            return Err(EmbedError::TooLong);
        }
        Ok(doc.ids.len())
    }

    /// Embeds the text [`Qwen3Embedder::start`] readied in `doc`, from where
    /// an earlier call stopped, asking `go` before each block of
    /// [`infer::PREFILL_TOKENS`] (the first too): `Ok(true)` with the first
    /// `out.len()` values of its vector in `out`, `Ok(false)` when `go` said no
    /// before a block, `out` untouched. Called again, it carries on, and the
    /// vector is the one [`Embedder::embed_document`] gives. The search
    /// service's `go` is llm's lease: no lease, no block.
    pub fn carry_on(
        &mut self,
        doc: &mut Document,
        out: &mut [f32],
        go: &mut dyn FnMut() -> bool,
    ) -> Result<bool, EmbedError> {
        if out.len() != usize::from(self.id.dims) || doc.ids.is_empty() {
            return Err(EmbedError::Model);
        }
        let ran = doc.kv.len();
        let done = self
            .model
            .embed_until(&mut doc.kv, &doc.ids[ran..], &mut self.full, go)
            .map_err(|_| EmbedError::Model)?;
        if done {
            out.copy_from_slice(&self.full[..out.len()]);
        }
        Ok(done)
    }
}

/// A document embedded a block at a time ([`Qwen3Embedder::document`]).
pub struct Document {
    ids: Vec<u32>,
    kv: KvCache,
}

impl Document {
    /// The tokens of the text last readied in it, `<|endoftext|>` included.
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }
}

impl<'a> Qwen3Embedder<'a> {
    /// The engine, for the caller's thread pool (`Model::set_parallel`).
    pub fn model_mut(&mut self) -> &mut Model<'a> {
        &mut self.model
    }

    /// The model's tokenizer, which the chunker counts with ([`BpeTokens`]).
    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tok
    }

    /// The token ids of the text it last embedded, `<|endoftext|>` included:
    /// what the golden compares with llama.cpp's (S2).
    pub fn last_ids(&self) -> &[u32] {
        &self.ids
    }
}

impl Embedder for Qwen3Embedder<'_> {
    fn id(&self) -> EmbedderId {
        self.id.clone()
    }

    fn embed_document(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.run(text, out)
    }

    /// The instruction and the query are tokenized as one text, as llama.cpp
    /// was given them in S13-3: `Query:` and the query's first word may share
    /// a token.
    fn embed_query(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.run(&format!("{QUERY_INSTRUCTION}{text}"), out)
    }
}

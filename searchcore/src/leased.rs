//! The embedder under llm's lease (S3a's `agent-lease`; ADR 0013 §4): the
//! `index` agent embeds in its own process, which holds no network route, and
//! llm's scheduler decides when it may use the CPU.
//!
//! For each text, [`Leased`] asks for a lease of the text's tokens and waits
//! until it is handed out ([`Lease::take`]). It then checks before every block
//! of [`PREFILL_TOKENS`], the first too, with the tokens run since the last
//! check, and runs the block only on `go`; after the last block a final check
//! carries that block's tokens, and the lease is given back ([`Lease::stop`]).
//! A lease taken back at that final check leaves the text's vector standing
//! (every block of it ran on a `go`) and holds the embedder back for the next.
//!
//! It fails closed: a lease refused, not answered or taken back stops the text
//! before its next block, gives the lease back, and holds the embedder back
//! ([`Embedder::held_back`]): every later text is refused at once, with nothing
//! run, until [`Embedder::resume`]. The walk then keeps nothing it made since,
//! so a chunk never goes in without the vector it was due. A query is embedded
//! under a lease too.

use alloc::format;
use infer::PREFILL_TOKENS;
use semindex::qwen::{Document, QUERY_INSTRUCTION, Qwen3Embedder};
use semindex::{EmbedError, Embedder, EmbedderId};

/// llm's lease, as the `index` agent asks for it over its badged route.
pub trait Lease {
    /// Asks for a lease of `tokens` and waits until it is handed out: whether it
    /// was. A refusal, no answer, an `ended` or a wait past the holder's limit
    /// is `false`.
    fn take(&mut self, tokens: u32) -> bool;
    /// `agent-lease`: whether the next block may run (`go`), carrying the
    /// `tokens` run since the last check. Anything else, or no answer, is
    /// `false`.
    fn check(&mut self, tokens: u32) -> bool;
    /// Gives the lease back (`agent-stop`). Called once per [`Lease::take`]
    /// that was handed out.
    fn stop(&mut self);
}

/// [`Qwen3Embedder`], each text embedded under a lease.
pub struct Leased<'a, L> {
    inner: Qwen3Embedder<'a>,
    doc: Document,
    lease: L,
    held_back: bool,
}

impl<'a, L: Lease> Leased<'a, L> {
    pub fn new(inner: Qwen3Embedder<'a>, lease: L) -> Result<Self, EmbedError> {
        let doc = inner.document()?;
        Ok(Self {
            inner,
            doc,
            lease,
            held_back: false,
        })
    }

    pub fn lease(&self) -> &L {
        &self.lease
    }

    /// `text`'s vector, run under a lease of its tokens.
    fn leased(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        if self.held_back {
            return Err(EmbedError::HeldBack);
        }
        let tokens = self.inner.start(&mut self.doc, text)?;
        let total = u32::try_from(tokens).map_err(|_| EmbedError::TooLong)?;
        if !self.lease.take(total) {
            self.held_back = true;
            return Err(EmbedError::HeldBack);
        }
        let (mut ran, mut first) = (0, true);
        let lease = &mut self.lease;
        let mut go = || {
            // The block that ran since the last check, none before the first.
            let block = match first {
                true => 0,
                false => PREFILL_TOKENS.min(tokens - ran),
            };
            first = false;
            ran += block;
            lease.check(block as u32)
        };
        let done = self.inner.carry_on(&mut self.doc, out, &mut go);
        let last = tokens - ran;
        let done = match done {
            // The last block's tokens are charged; the vector came from blocks
            // that each ran on a `go`.
            Ok(true) => {
                if !self.lease.check(last as u32) {
                    self.held_back = true;
                }
                Ok(())
            }
            Ok(false) => {
                self.held_back = true;
                Err(EmbedError::HeldBack)
            }
            Err(why) => Err(why),
        };
        self.lease.stop();
        done
    }
}

impl<L: Lease> Embedder for Leased<'_, L> {
    fn id(&self) -> EmbedderId {
        self.inner.id()
    }

    fn embed_document(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.leased(text, out)
    }

    fn embed_query(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.leased(&format!("{QUERY_INSTRUCTION}{text}"), out)
    }

    fn held_back(&self) -> bool {
        self.held_back
    }

    fn resume(&mut self) {
        self.held_back = false;
    }
}

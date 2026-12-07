//! [`Leased`] on a generated last-token-pooling model: each text runs under a
//! lease of its tokens, checked before every block; without one nothing runs.

use crate::leased::{Lease, Leased};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use infer::PREFILL_TOKENS;
use infer::fixture::{self, Spec};
use quant::Tier;
use semindex::qwen::{DIMS, Qwen3Embedder, checked_as};
use semindex::{EmbedError, Embedder};

/// A text of several blocks.
const TEXT: &str = "the quarterly plan for the trip to the coast covers trains, \
     hotels, the museum on the second day, a walk along the cliffs and the \
     budget for meals, with notes on what to pack and who to call";

/// What the fake llm was asked, and what it says.
#[derive(Default)]
struct Llm {
    asked: Vec<String>,
    /// Refuse the lease.
    refuse: bool,
    /// Say `go` to this many checks, then `wait`.
    goes: Option<usize>,
}

impl Lease for Llm {
    fn take(&mut self, tokens: u32) -> bool {
        self.asked.push(alloc::format!("take {tokens}"));
        !self.refuse
    }

    fn check(&mut self, tokens: u32) -> bool {
        self.asked.push(alloc::format!("check {tokens}"));
        match &mut self.goes {
            Some(0) => false,
            Some(n) => {
                *n -= 1;
                true
            }
            None => true,
        }
    }

    fn stop(&mut self) {
        self.asked.push(String::from("stop"));
    }
}

/// The generated model's file, kept for the test's life.
fn model() -> &'static [u8] {
    let spec = Spec {
        n_embd: 384,
        pooling_type: Some(3),
        seed: 13,
        ..Spec::tiny()
    };
    Box::leak(fixture::build(&spec).into_boxed_slice())
}

/// The embedder over the model, checked against its own SHA-256.
fn plain() -> Qwen3Embedder<'static> {
    let bytes = model();
    use sha2::{Digest as _, Sha256};
    let mut pin = [0u8; 32];
    pin.copy_from_slice(Sha256::digest(bytes).as_slice());
    let checked = checked_as(bytes, &pin, &mut || {}).unwrap();
    Qwen3Embedder::new(&checked, Tier::best(), 512, DIMS).unwrap()
}

fn leased(llm: Llm) -> Leased<'static, Llm> {
    Leased::new(plain(), llm).unwrap()
}

fn out() -> Vec<f32> {
    vec![0.0; usize::from(DIMS)]
}

/// Each block runs on a `go`, the first check carries nothing and the last
/// the final block, the checks carry the text's tokens in all, and the vector
/// is the one embedded with no lease.
#[test]
fn a_text_runs_block_by_block_under_its_lease_and_gives_the_same_vector() {
    let mut e = leased(Llm::default());
    let mut got = out();
    e.embed_document(TEXT, &mut got).unwrap();
    let mut want = out();
    plain().embed_document(TEXT, &mut want).unwrap();
    assert_eq!(got, want);
    let asked = &e.lease().asked;
    let tokens: u32 = asked[0].strip_prefix("take ").unwrap().parse().unwrap();
    assert!(tokens as usize > 2 * PREFILL_TOKENS, "{tokens}");
    assert_eq!(asked[1], "check 0");
    assert_eq!(asked.last().map(String::as_str), Some("stop"));
    let checks: Vec<u32> = asked[1..asked.len() - 1]
        .iter()
        .map(|c| c.strip_prefix("check ").unwrap().parse().unwrap())
        .collect();
    let blocks = (tokens as usize).div_ceil(PREFILL_TOKENS);
    assert_eq!(checks.len(), blocks + 1);
    assert_eq!(checks.iter().sum::<u32>(), tokens);
    assert!(
        checks[1..blocks]
            .iter()
            .all(|&c| c as usize == PREFILL_TOKENS)
    );
    // A query is leased too.
    e.embed_query("trip", &mut got).unwrap();
    assert!(
        e.lease()
            .asked
            .iter()
            .filter(|a| a.starts_with("take "))
            .count()
            == 2
    );
}

/// No lease, no block: a refused lease runs nothing, holds the embedder back
/// for every later text with nothing asked, and `resume` lets it try again.
#[test]
fn a_refused_lease_runs_nothing_and_holds_the_embedder_back() {
    let mut e = leased(Llm {
        refuse: true,
        ..Llm::default()
    });
    let mut got = out();
    assert_eq!(e.embed_document(TEXT, &mut got), Err(EmbedError::HeldBack));
    assert!(got.iter().all(|&v| v == 0.0), "nothing ran");
    assert!(e.held_back());
    assert_eq!(e.lease().asked.len(), 1, "{:?}", e.lease().asked);
    assert_eq!(e.embed_query("trip", &mut got), Err(EmbedError::HeldBack));
    assert_eq!(
        e.lease().asked.len(),
        1,
        "a held-back embedder asks nothing"
    );
    e.resume();
    assert!(!e.held_back());
    assert_eq!(e.embed_document(TEXT, &mut got), Err(EmbedError::HeldBack));
    assert_eq!(e.lease().asked.len(), 2);
}

/// A lease taken back partway stops the text before its next block, gives
/// the lease back, and holds the embedder back.
#[test]
fn a_lease_taken_back_stops_the_text_before_its_next_block() {
    let mut e = leased(Llm {
        goes: Some(2),
        ..Llm::default()
    });
    let mut got = out();
    assert_eq!(e.embed_document(TEXT, &mut got), Err(EmbedError::HeldBack));
    assert!(got.iter().all(|&v| v == 0.0));
    assert!(e.held_back());
    let asked = &e.lease().asked;
    assert_eq!(&asked[1..], ["check 0", "check 32", "check 32", "stop"]);
}

/// A lease taken back at the final check: the text's vector stands, since
/// every block ran on a `go`, and the embedder is held back for the next text.
#[test]
fn a_lease_taken_back_at_the_final_check_holds_the_next_text_back() {
    let mut probe = leased(Llm::default());
    let mut got = out();
    probe.embed_document(TEXT, &mut got).unwrap();
    let tokens: usize = probe.lease().asked[0]
        .strip_prefix("take ")
        .unwrap()
        .parse()
        .unwrap();
    let mut e = leased(Llm {
        goes: Some(tokens.div_ceil(PREFILL_TOKENS)),
        ..Llm::default()
    });
    let mut again = out();
    e.embed_document(TEXT, &mut again).unwrap();
    assert_eq!(again, got);
    assert!(e.held_back());
    assert_eq!(e.lease().asked.last().map(String::as_str), Some("stop"));
    assert_eq!(
        e.embed_document(TEXT, &mut again),
        Err(EmbedError::HeldBack)
    );
}

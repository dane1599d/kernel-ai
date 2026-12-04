//! `cargo xtask embed`: the embedding model's golden (agents OS plan row S2,
//! ADR 0013 section 4). `search`'s embedder, `semindex::qwen` over `infer`'s
//! last-token pooling, must give llama.cpp's `--pooling last` vectors for
//! S13-3's 100 strings: a cosine of at least 0.999 on each, and the same token
//! ids. It runs the pinned Qwen3-Embedding-0.6B, a real model, so it runs on
//! GitHub's runner (`embed-golden.yml`, dispatched), never on a PC.
//!
//! - `embed strings --out FILE`: the 100 texts llama.cpp embeds too: the 50
//!   queries as `search` embeds them (after the query instruction) and every
//!   fourth note.
//! - `embed check --file GGUF --llama FILE`: our token ids and whole vectors
//!   (all 1,024 values) for them against llama.cpp's.

pub mod corpus;

use crate::models::hostpool::HostPool;
use crate::models::{Loaded, ModelArgs};
use corpus::Corpus;
use quant::{Parallel, Serial, Tier};
use semindex::embed::Embedder;
use semindex::qwen::{QUERY_INSTRUCTION, Qwen3Embedder};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

/// The bar: every string's cosine with llama.cpp's vector at least this.
const COSINE_BAR: f32 = 0.999;
/// Positions for one string, as S13-3 ran it: every string fits.
const CONTEXT: usize = 512;

pub fn main(args: &[String]) -> Result<(), String> {
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    match args.first().map(String::as_str) {
        Some("strings") => {
            let out = flag("--out").ok_or("usage: cargo xtask embed strings --out FILE")?;
            let text = serde_json::to_string_pretty(&strings(&corpus::build()))
                .map_err(|e| e.to_string())?;
            fs::write(&out, text).map_err(|e| format!("cannot write {}: {e}", out.display()))
        }
        Some("check") => {
            let (Some(file), Some(llama)) = (flag("--file"), flag("--llama")) else {
                return Err("usage: cargo xtask embed check --file GGUF --llama FILE".into());
            };
            check(file, llama)
        }
        _ => Err("usage: cargo xtask embed strings|check ...".into()),
    }
}

/// The texts compared with llama.cpp: each query after `search`'s instruction,
/// then every fourth note.
fn strings(corpus: &Corpus) -> Vec<String> {
    let queries = corpus
        .queries
        .iter()
        .map(|q| format!("{QUERY_INSTRUCTION}{}", q.text));
    let notes = corpus.docs.iter().step_by(4).map(|d| d.text.clone());
    queries.chain(notes).collect()
}

fn pool() -> Box<dyn Parallel> {
    match std::thread::available_parallelism().map_or(1, |n| n.get()) {
        1 => Box::new(Serial),
        n => Box::new(HostPool::new(n)),
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The cosine of two vectors.
fn cosine(a: &[f32], b: &[f32]) -> f32 {
    dot(a, b) / (dot(a, a).sqrt() * dot(b, b).sqrt())
}

/// llama.cpp's list `key` for string `i`, as numbers.
fn theirs(llama: &Value, key: &str, i: usize) -> Result<Vec<f64>, String> {
    llama[key][i]
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .ok_or(format!("no llama.cpp {key} for string {i}"))
}

fn check(file: PathBuf, llama: PathBuf) -> Result<(), String> {
    let text = fs::read_to_string(&llama).map_err(|e| format!("{}: {e}", llama.display()))?;
    let llama: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", llama.display()))?;
    let texts = strings(&corpus::build());
    let loaded = Loaded::open(&ModelArgs {
        file: Some(file),
        ..ModelArgs::default()
    })?;
    let gguf = loaded.gguf()?;
    let pool = pool();
    let mut model = infer::Model::new(&gguf, Tier::best(), CONTEXT).map_err(|e| e.to_string())?;
    model.set_parallel(pool.as_ref());
    let width = model.config().n_embd;
    let tok = bpe::Tokenizer::from_gguf(gguf.header()).map_err(|e| e.to_string())?;
    let dims = u16::try_from(width).map_err(|_| "a vector too wide")?;
    // The pinned file only, as `search` loads it.
    let pinned = semindex::qwen::checked(loaded.bytes(), &mut || {})
        .map_err(|e| format!("the model is not the pinned embedder: {e:?}"))?;
    let mut embedder =
        Qwen3Embedder::new(model, &tok, &pinned, dims).map_err(|e| format!("{e:?}"))?;
    let (mut worst, mut sum, mut token_diffs) = (f32::MAX, 0.0f32, 0);
    let mut scores = Vec::new();
    let mut ours = vec![0.0f32; width];
    for (i, text) in texts.iter().enumerate() {
        // As `search` embeds it: a query through its instruction, a note as it is.
        let embedded = match text.strip_prefix(QUERY_INSTRUCTION) {
            Some(query) => embedder.embed_query(query, &mut ours),
            None => embedder.embed_document(text, &mut ours),
        };
        embedded.map_err(|e| format!("string {i}: {e:?}"))?;
        let their_ids: Vec<u32> = theirs(&llama, "tokens", i)?
            .iter()
            .map(|v| *v as u32)
            .collect();
        if embedder.last_ids() != their_ids {
            token_diffs += 1;
            println!(
                "xtask: string {i}: our ids {:?}, llama.cpp's {their_ids:?}",
                embedder.last_ids()
            );
        }
        let vector: Vec<f32> = theirs(&llama, "embeddings", i)?
            .iter()
            .map(|v| *v as f32)
            .collect();
        if vector.len() != width {
            return Err(format!(
                "string {i}: llama.cpp gave {} values",
                vector.len()
            ));
        }
        let score = cosine(&ours, &vector);
        worst = worst.min(score);
        sum += score;
        scores.push((score, i));
    }
    scores.sort_by(|a, b| a.0.total_cmp(&b.0));
    for &(score, i) in scores.iter().take(3) {
        println!(
            "xtask: lowest: string {i} cosine {score:.6}: {:?}",
            texts[i]
        );
    }
    let n = texts.len();
    let pass = worst >= COSINE_BAR && token_diffs == 0;
    println!(
        "xtask: S2 embedding golden against llama.cpp --pooling last over {n} strings: min {worst:.6}, mean {:.6}; token ids differ on {token_diffs} (bar: min at least {COSINE_BAR}, ids equal): {}",
        sum / n as f32,
        if pass { "PASS" } else { "FAIL" }
    );
    match pass {
        true => Ok(()),
        false => Err("S2: the embeddings do not match llama.cpp's".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 100 strings S13-3 measured: 50 queries after the instruction, then
    /// every fourth of the 200 notes, the same on every run.
    #[test]
    fn the_strings_are_s13_3s_hundred() {
        let corpus = corpus::build();
        let texts = strings(&corpus);
        assert_eq!(texts.len(), 100);
        assert_eq!((corpus.docs.len(), corpus.queries.len()), (200, 50));
        assert!(texts[..50].iter().all(|t| t.starts_with(QUERY_INSTRUCTION)));
        assert!(
            texts[50..]
                .iter()
                .all(|t| !t.starts_with(QUERY_INSTRUCTION))
        );
        assert_eq!(texts, strings(&corpus::build()));
        assert!((cosine(&[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
    }

    /// `search` checks the embedder against the catalog's pin, held in code.
    #[test]
    fn the_code_pins_the_catalogs_embedder() {
        let catalog: Value = serde_json::from_str(include_str!("../../models.json")).unwrap();
        let entry = catalog["embedders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == semindex::qwen::NAME)
            .unwrap();
        let hex: String = semindex::qwen::SHA256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(entry["sha256"].as_str(), Some(hex.as_str()));
    }

    /// `semindex::qwen::checked_as`, which loads a model against a pin of the
    /// caller's choosing, is behind `semindex`'s `fixtures` feature, and no
    /// manifest turns it on but as a dev-dependency: a shipped build loads the
    /// pinned embedder alone. (A `[features]` line naming `semindex/fixtures`
    /// fails here too.)
    #[test]
    fn no_shipped_build_turns_on_semindexs_fixtures() {
        let root = crate::tools::workspace_root();
        let mut manifests = vec![root.join("Cargo.toml")];
        for dir in std::fs::read_dir(&root).unwrap().flatten() {
            let path = dir.path().join("Cargo.toml");
            if path.is_file() {
                manifests.push(path);
            }
        }
        assert!(manifests.len() > 20, "{manifests:?}");
        for manifest in manifests {
            let text = std::fs::read_to_string(&manifest).unwrap();
            let mut section = String::new();
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    section = line.to_string();
                }
                let names = line.contains("semindex") && line.contains("fixtures");
                let dev = section.starts_with("[dev-dependencies")
                    || section.starts_with("[target.") && section.ends_with(".dev-dependencies]");
                assert!(!names || dev, "{}: {line}", manifest.display());
            }
        }
    }
}

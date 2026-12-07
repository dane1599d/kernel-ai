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
    let width = infer::Model::new(&gguf, Tier::best(), CONTEXT)
        .map_err(|e| e.to_string())?
        .config()
        .n_embd;
    let dims = u16::try_from(width).map_err(|_| "a vector too wide")?;
    // The pinned file only, as `search` loads it: the embedder is made from
    // the checked bytes alone.
    let pinned = semindex::qwen::checked(loaded.bytes(), &mut || {})
        .map_err(|e| format!("the model is not the pinned embedder: {e:?}"))?;
    let mut embedder =
        Qwen3Embedder::new(&pinned, Tier::best(), CONTEXT, dims).map_err(|e| format!("{e:?}"))?;
    embedder.model_mut().set_parallel(pool.as_ref());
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
    use serde_json::json;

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

    /// `search` reads the file `updated` downloads the embedder as: the pin's
    /// name in the store's `embedder/` folder, which `fs` names into by
    /// `SealedBegin`.
    #[test]
    fn search_reads_the_name_updated_stores_the_embedder_under() {
        let name = semindex::qwen::file_name();
        assert_eq!(name.len(), 64 + ".gguf".len());
        let catalog = crate::models::catalog::Catalog::load().unwrap();
        let [pin] = catalog.embedders.as_slice() else {
            panic!("one embedder");
        };
        assert_eq!(name, format!("{}.gguf", pin.sha256));
        let sha = kaipkg::unhex(&pin.sha256).unwrap();
        assert_eq!(
            modelchan::fetch::embedder_name(&sha),
            format!("embedder/{name}")
        );
    }

    /// Where a package in `metadata` (`cargo metadata --format-version 1`)
    /// would build `semindex` with `fixtures` outside its dev-dependencies: a
    /// normal or build dependency on it, by any key, that turns the feature on,
    /// or a `[features]` value naming `<key>/fixtures` or `<key>?/fixtures`
    /// where `<key>` is such a dependency.
    fn fixtures_turned_on(metadata: &Value) -> Vec<String> {
        let mut found = Vec::new();
        for package in metadata["packages"].as_array().into_iter().flatten() {
            let name = package["name"].as_str().unwrap_or("?");
            let mut keys = Vec::new();
            for dep in package["dependencies"].as_array().into_iter().flatten() {
                if dep["name"] != "semindex" || dep["kind"] == "dev" {
                    continue;
                }
                let key = dep["rename"].as_str().unwrap_or("semindex");
                keys.push(key.to_string());
                let features = dep["features"].as_array().into_iter().flatten();
                if features.clone().any(|f| f == "fixtures") {
                    found.push(format!("{name}: its dependency {key} turns on fixtures"));
                }
            }
            let features = package["features"].as_object().into_iter().flatten();
            for (feature, values) in features {
                for value in values.as_array().into_iter().flatten() {
                    let value = value.as_str().unwrap_or_default();
                    let Some((key, wanted)) = value.split_once('/') else {
                        continue;
                    };
                    let key = key.trim_end_matches('?');
                    if wanted == "fixtures" && keys.iter().any(|k| k == key) {
                        found.push(format!("{name}: feature {feature} turns on {value}"));
                    }
                }
            }
        }
        found
    }

    /// The `cargo metadata` of the workspace and of every manifest outside it
    /// (the spikes' and fuzz's own workspaces), packages only. Build output,
    /// git's and the worktrees under `.claude` are not walked.
    fn every_manifests_metadata() -> Vec<Value> {
        let root = crate::tools::workspace_root();
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| String::from("cargo"));
        let metadata = |manifest: &std::path::Path| -> Value {
            let out = std::process::Command::new(&cargo)
                .args([
                    "metadata",
                    "--format-version",
                    "1",
                    "--no-deps",
                    "--offline",
                ])
                .arg("--manifest-path")
                .arg(manifest)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}: {}",
                manifest.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).unwrap()
        };
        let workspace = metadata(&root.join("Cargo.toml"));
        let members: Vec<std::path::PathBuf> = workspace["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["manifest_path"].as_str().map(std::path::PathBuf::from))
            .collect();
        let mut all = vec![workspace];
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                let skip = ["target", ".git", ".claude", "node_modules"];
                if path.is_dir() && !skip.iter().any(|s| path.ends_with(s)) {
                    dirs.push(path);
                } else if path.ends_with("Cargo.toml") && dir != root && !members.contains(&path) {
                    all.push(metadata(&path));
                }
            }
        }
        all
    }

    /// `semindex::qwen::checked_as`, which loads a model against a pin of the
    /// caller's choosing, is behind `semindex`'s `fixtures` feature, and no
    /// manifest in the tree turns it on but as a dev-dependency, by any key or
    /// form, or through a feature of its own: a shipped build loads the pinned
    /// embedder alone. Read through `cargo metadata`, so a table-form or
    /// renamed dependency, and a manifest anywhere in the tree, count.
    #[test]
    fn no_shipped_build_turns_on_semindexs_fixtures() {
        let all = every_manifests_metadata();
        assert!(all.len() > 1, "the spikes' workspaces are read too");
        for metadata in &all {
            assert_eq!(fixtures_turned_on(metadata), Vec::<String>::new());
        }
    }

    /// The guard's reading: a table-form dependency, a renamed one, a
    /// build-dependency and a `[features]` value each count; a dev-dependency
    /// and another package's `fixtures` do not.
    #[test]
    fn the_fixtures_guard_catches_every_form() {
        let dep = |name: &str, rename: Value, kind: Value, features: &[&str]| json!({"name": name, "rename": rename, "kind": kind, "features": features});
        let package = |deps: Vec<Value>, features: Value| json!({"packages": [{"name": "app", "dependencies": deps, "features": features}]});
        let caught = [
            package(
                vec![dep("semindex", Value::Null, Value::Null, &["fixtures"])],
                json!({}),
            ),
            package(
                vec![dep("semindex", json!("idx"), Value::Null, &["fixtures"])],
                json!({}),
            ),
            package(
                vec![dep("semindex", Value::Null, json!("build"), &["fixtures"])],
                json!({}),
            ),
            package(
                vec![dep("semindex", json!("idx"), Value::Null, &[])],
                json!({"test-models": ["idx/fixtures"]}),
            ),
            package(
                vec![dep("semindex", Value::Null, Value::Null, &[])],
                json!({"default": ["semindex?/fixtures"]}),
            ),
        ];
        for metadata in caught {
            assert_eq!(fixtures_turned_on(&metadata).len(), 1, "{metadata}");
        }
        let passed = [
            package(
                vec![dep("semindex", Value::Null, json!("dev"), &["fixtures"])],
                json!({}),
            ),
            package(
                vec![dep("other", Value::Null, Value::Null, &["fixtures"])],
                json!({"x": ["other/fixtures"]}),
            ),
            package(
                vec![dep("semindex", Value::Null, Value::Null, &[])],
                json!({}),
            ),
        ];
        for metadata in passed {
            assert!(fixtures_turned_on(&metadata).is_empty(), "{metadata}");
        }
    }
}

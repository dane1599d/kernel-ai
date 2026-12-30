//! The `models` role's targets (ADR 0008 §6; P4 task 10): each model of the
//! git-pinned catalog, `xtask/models.json`, as `<id>.gguf` with its length,
//! SHA-256 and `custom.kai` fields `name`, `licence` and `source`, the Hugging
//! Face URL at the pinned revision. The repository holds no weights: the user
//! downloads the GGUF and attaches it, and `kaipkg::models` is what the OS
//! checks it against. Beside each model the role signs its `kai-chunks 1` list,
//! `<sha256>.chunks` (P5 task 6), which a download in the OS checks each chunk
//! against: a fixture's is made from its bytes, a catalog model's is committed
//! in [`super::chunks::DIR`] and held to the pin here.
//!
//! An image's repository also signs [`fixture`] and [`fixture_2`], the files
//! the `model-import` and `app-models` cases store and attach, and
//! [`fixture_dl`], which the `model-download` case downloads from the HTTPS
//! mock's Hugging Face-shaped host: every image xtask builds is signed by a
//! throwaway test root (P4 plan §4, item 3), and the release's role is signed
//! apart from xtask (task 18), so no fixture is ever in it.

use super::chunks;
use crate::disk::Fixture;
use crate::models::catalog::Catalog;
use kainet::chunks::{CHUNK, Chunks};
use serde_json::{Value, json};

/// One target of the role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub length: u64,
    /// 64 lower-case hex digits.
    pub sha256: String,
    pub licence: String,
    pub source: String,
    /// Its `kai-chunks 1` list in 2 MiB chunks, signed beside it; `None` for a
    /// catalog model whose list is not committed yet.
    pub chunks: Option<String>,
    /// `search`'s embedding model, not a chat model: its `custom.kai.kind`
    /// says so, and the OS keeps it in `/embedder`, out of every model list.
    pub embedder: bool,
}

impl Model {
    /// Its TUF target path, `<id>.gguf`.
    pub fn target(&self) -> String {
        format!("{}{}", self.id, kaipkg::models::EXTENSION)
    }

    /// Its `custom.kai` fields.
    pub fn index(&self) -> Value {
        let mut kai = json!({ "name": self.name, "licence": self.licence, "source": self.source });
        if self.embedder {
            kai["kind"] = json!(kaipkg::models::EMBEDDER);
        }
        kai
    }
}

/// Every model of the catalog compiled into xtask, then its embedders, each
/// with its committed chunk list, which must name the pinned length and
/// SHA-256.
pub fn catalog() -> Result<Vec<Model>, String> {
    let catalog = Catalog::load()?;
    let root = crate::workspace_root();
    let pinned = catalog.models.iter().map(|entry| {
        let pin = (entry.size, &entry.sha256);
        (
            entry.id.clone(),
            entry.name.clone(),
            entry.license.clone(),
            entry.url(),
            pin,
            false,
        )
    });
    let embedders = catalog.embedders.iter().map(|pin| {
        let url = crate::models::catalog::resolve_url(&pin.repo, &pin.revision, &pin.file);
        let own = (pin.size, &pin.sha256);
        (
            pin.id.clone(),
            pin.name.clone(),
            pin.license.clone(),
            url,
            own,
            true,
        )
    });
    pinned
        .chain(embedders)
        .map(|(id, name, licence, source, (size, sha256), embedder)| {
            Ok(Model {
                chunks: committed_list(&root, size, sha256)?,
                id,
                name,
                length: size,
                sha256: sha256.clone(),
                licence,
                source,
                embedder,
            })
        })
        .collect()
}

/// The catalog's chunk lists, each at its path in the image's repository.
pub fn image_lists() -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut lists = Vec::new();
    for model in catalog()? {
        let sha = kaipkg::unhex(&model.sha256).ok_or("a pin is not a SHA-256")?;
        if let Some(list) = model.chunks {
            let path = kaipkg::models::image_chunks_path(&sha);
            lists.push((path, list.into_bytes()));
        }
    }
    Ok(lists)
}

/// The committed chunk list for the file of `length` bytes and SHA-256
/// `sha256`, held to both; `None` while none is committed.
fn committed_list(
    root: &std::path::Path,
    length: u64,
    sha256: &str,
) -> Result<Option<String>, String> {
    let path = chunks::committed(root, sha256);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            chunks::check(&text, length, sha256)
                .map_err(|why| format!("{}: {why}", path.display()))?;
            Ok(Some(text))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The id [`fixture`] has.
pub const FIXTURE: &str = "fixture";
/// The id [`fixture_2`] has.
pub const FIXTURE_2: &str = "fixture-2";

/// The `Gguf` fixture disk (`disk::Fixture::Gguf`), for test images only: the
/// GGUF magic and filler, which nothing runs. Its bytes are xtask's own, so it
/// takes a licence the import accepts.
pub fn fixture() -> Model {
    signed(Fixture::Gguf, FIXTURE, "Fixture model (test images only)")
}

/// The `Gguf2` fixture disk, as [`fixture`]: a second model to switch to.
pub fn fixture_2() -> Model {
    signed(
        Fixture::Gguf2,
        FIXTURE_2,
        "Second fixture model (test images only)",
    )
}

fn signed(disk: Fixture, id: &str, name: &str) -> Model {
    let bytes = disk.bytes();
    Model {
        id: id.into(),
        name: name.into(),
        length: bytes.len() as u64,
        sha256: crate::sha256_hex(&bytes),
        licence: "MIT".into(),
        source: format!("generated by cargo xtask: disk::Fixture::{disk:?}"),
        chunks: Some(Chunks::of(&bytes, CHUNK).render()),
        embedder: false,
    }
}

/// The model the release-boot case imports: the catalog's smallest.
pub const RELEASE_TEST: &str = "qwen3-0.6b";

/// What `release-image --test-root`'s repository signs: [`RELEASE_TEST`] alone.
pub fn release_test() -> Result<Vec<Model>, String> {
    let models: Vec<Model> = catalog()?
        .into_iter()
        .filter(|model| model.id == RELEASE_TEST)
        .collect();
    match models.len() {
        1 => Ok(models),
        _ => Err(format!("the catalog has no {RELEASE_TEST}")),
    }
}

/// What an image's repository signs: the catalog, then [`fixture`],
/// [`fixture_2`] and [`fixture_dl`].
pub fn for_image() -> Result<Vec<Model>, String> {
    let mut models = catalog()?;
    models.extend([fixture(), fixture_2(), fixture_dl(), fixture_embedder()]);
    Ok(models)
}

/// The id [`fixture_dl`] has.
pub const FIXTURE_DL: &str = "fixture-dl";
/// Where the HTTPS mock keeps [`fixture_dl`] as Hugging Face keeps a model:
/// a repository, a pinned revision and a file on `models.kai.test`, whose
/// resolve URL redirects to the storage path on `assets.kai.test`.
pub const FIXTURE_DL_REPO: &str = "kernel-ai/fixture-GGUF";
pub const FIXTURE_DL_REVISION: &str = "0123456789abcdef0123456789abcdef01234567";
pub const FIXTURE_DL_FILE: &str = "fixture.gguf";
pub const FIXTURE_DL_STORAGE: &str = "/xet/0123456789abcdef0123456789abcdef01234567/fixture.gguf";
/// [`fixture_dl`]'s length: six 2 MiB chunks and a short seventh.
pub const FIXTURE_DL_LEN: u64 = 6 * CHUNK + 4_321;

/// [`fixture_dl`]'s bytes: the GGUF magic, then a deterministic stream that
/// nothing runs.
pub fn fixture_dl_bytes() -> Vec<u8> {
    stream(FIXTURE_DL_LEN)
}

/// `len` bytes: the GGUF magic, then a deterministic stream.
fn stream(len: u64) -> Vec<u8> {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut bytes: Vec<u8> = (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    bytes[..4].copy_from_slice(b"GGUF");
    bytes
}

/// The id [`fixture_embedder`] has.
pub const FIXTURE_EMBEDDER: &str = "fixture-embedder";
pub const FIXTURE_EMBEDDER_REPO: &str = "kernel-ai/fixture-embedder-GGUF";
pub const FIXTURE_EMBEDDER_FILE: &str = "fixture-embedder.gguf";
pub const FIXTURE_EMBEDDER_STORAGE: &str =
    "/xet/0123456789abcdef0123456789abcdef01234567/fixture-embedder.gguf";
/// [`fixture_embedder`]'s length: two 2 MiB chunks and a short third.
pub const FIXTURE_EMBEDDER_LEN: u64 = 2 * CHUNK + 4_321;

/// [`fixture_embedder`]'s bytes, other than [`fixture_dl_bytes`]'s.
pub fn fixture_embedder_bytes() -> Vec<u8> {
    let mut bytes = stream(FIXTURE_EMBEDDER_LEN);
    bytes[4] ^= 0x5a;
    bytes
}

/// The embedder the `model-download` case downloads, for test images only:
/// signed as `search`'s embedder is (`custom.kai.kind` `embedder`), from the
/// mock's pinned resolve URL, so the role holds it apart from the models.
pub fn fixture_embedder() -> Model {
    let bytes = fixture_embedder_bytes();
    Model {
        id: FIXTURE_EMBEDDER.into(),
        name: "Embedder fixture (test images only)".into(),
        length: bytes.len() as u64,
        sha256: crate::sha256_hex(&bytes),
        licence: "MIT".into(),
        source: format!(
            "https://{}/{FIXTURE_EMBEDDER_REPO}/resolve/{FIXTURE_DL_REVISION}/{FIXTURE_EMBEDDER_FILE}",
            crate::mock_https::MODELS
        ),
        chunks: Some(Chunks::of(&bytes, CHUNK).render()),
        embedder: true,
    }
}

/// The model the `model-download` case downloads (P5 task 9), for test images
/// only: its source is the mock's pinned resolve URL, so `updated` offers it
/// only with the mock's hosts (`fetch=test`).
pub fn fixture_dl() -> Model {
    let bytes = fixture_dl_bytes();
    Model {
        id: FIXTURE_DL.into(),
        name: "Download fixture (test images only)".into(),
        length: bytes.len() as u64,
        sha256: crate::sha256_hex(&bytes),
        licence: "MIT".into(),
        source: format!(
            "https://{}/{FIXTURE_DL_REPO}/resolve/{FIXTURE_DL_REVISION}/{FIXTURE_DL_FILE}",
            crate::mock_https::MODELS
        ),
        chunks: Some(Chunks::of(&bytes, CHUNK).render()),
        embedder: false,
    }
}

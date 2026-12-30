//! The `models` role (ADR 0008 §6; P4 task 10) as the packer signs it and as the
//! OS reads it back with `kaipkg::models`.

use super::mirrors::tampered;
use super::models::{self, Model};
use super::tests::{NOW, edited_json, keys, notes};
use super::tuf::{self, Key, envelope};
use super::{Repository, image_layout};
use serde_json::{Value, json};

/// `kaipkg::models::check` of `repo`, laid out as the image holds it.
fn read(repo: Repository) -> Result<kaipkg::models::Checked, String> {
    kaipkg::models::check(&mut image_layout(repo)?)
}

/// `path`'s `signed` with `edit` applied, signed again by `key`.
fn resigned(repo: &Repository, path: &str, key: &Key, edit: impl Fn(&mut Value)) -> Repository {
    tampered(repo, path, |bytes| {
        let mut value: Value = serde_json::from_slice(bytes).unwrap();
        edit(&mut value["signed"]);
        *bytes = envelope(&value["signed"], key).unwrap();
    })
}

fn as_signed(model: &Model) -> kaipkg::models::Model {
    kaipkg::models::Model {
        id: model.id.clone(),
        name: model.name.clone(),
        length: model.length,
        sha256: kaipkg::unhex(&model.sha256).unwrap(),
        licence: model.licence.clone(),
        source: model.source.clone(),
        embedder: model.embedder,
    }
}

#[test]
fn the_os_reads_every_model_the_role_signs() {
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[notes()], &signed, &keys(1), NOW).unwrap();
    let checked = read(repo).unwrap();
    assert_eq!(checked.refused, []);
    // The embedder is read apart from the chat models, so nothing that lists,
    // offers or switches models reaches it.
    let sorted = |mut models: Vec<kaipkg::models::Model>| {
        models.sort_by(|a, b| a.id.cmp(&b.id));
        models
    };
    let side = |embedder: bool| -> Vec<_> {
        let of = signed.iter().filter(|m| m.embedder == embedder);
        sorted(of.map(as_signed).collect())
    };
    assert_eq!(sorted(checked.models), side(false));
    assert_eq!(sorted(checked.embedders), side(true));
}

#[test]
fn the_embedder_is_signed_as_one_with_the_catalogs_pin() {
    let catalog = crate::models::catalog::Catalog::load().unwrap();
    let [pin] = catalog.embedders.as_slice() else {
        panic!("one embedder");
    };
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[notes()], &signed, &keys(1), NOW).unwrap();
    let checked = read(repo).unwrap();
    // The catalog's, and the case's fixture, which is signed the same way.
    let ids: Vec<&str> = checked.embedders.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    let got = checked.embedders.iter().find(|m| m.id == pin.id).unwrap();
    assert_eq!(got.id, pin.id);
    assert_eq!(got.licence, pin.license);
    assert_eq!(
        (got.length, kaipkg::hex(&got.sha256)),
        (pin.size, pin.sha256.clone())
    );
    assert!(got.source.contains(&pin.revision) && got.source.ends_with(&pin.file));
    assert!(checked.models.iter().all(|m| m.id != pin.id));
}

#[test]
fn each_model_has_its_chunk_list_signed_beside_it() {
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[notes()], &signed, &keys(1), NOW).unwrap();
    let file = |path: &str| repo.files.iter().find(|(p, _)| p == path).map(|(_, b)| b);
    let role: Value = serde_json::from_slice(file("metadata/1.models.json").unwrap()).unwrap();
    let mut lists = 0;
    for model in &signed {
        let Some(list) = &model.chunks else {
            continue;
        };
        let name = format!("{}.chunks", model.sha256);
        let target = &role["signed"]["targets"][&name];
        let sha = crate::sha256_hex(list.as_bytes());
        assert_eq!(target["length"], list.len(), "{}", model.id);
        assert_eq!(target["hashes"]["sha256"], sha, "{}", model.id);
        assert_eq!(
            file(&format!("targets/{sha}.{name}")),
            Some(&list.clone().into_bytes())
        );
        super::chunks::check(list, model.length, &model.sha256).unwrap();
        lists += 1;
    }
    // At least the two fixtures, whose lists are made from their bytes.
    assert!(lists >= 2, "{lists} lists");
    // The OS still offers every model and refuses none.
    let checked = read(repo).unwrap();
    assert_eq!(checked.refused, []);
    assert_eq!(checked.models.len() + checked.embedders.len(), signed.len());
}

/// The image carries every list its role signs, under a name the bundle takes
/// (`image_layout` refuses a longer one), so a download needs no repository
/// but the model's own.
#[test]
fn the_image_carries_every_chunk_list_its_role_signs() {
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[], &signed, &keys(1), NOW).unwrap();
    let mut files = image_layout(repo).unwrap();
    let checked = kaipkg::models::check(&mut files).unwrap();
    assert_eq!(checked.chunks.len(), signed.len());
    for (sha, target) in &checked.chunks {
        let bytes = kaipkg::models::image_chunks(&mut files, sha, target).unwrap();
        let list = kainet::chunks::Chunks::parse(&bytes.unwrap()).unwrap();
        assert_eq!(list.blob, *sha);
    }
}

#[test]
fn every_catalog_model_has_its_committed_chunk_list() {
    for model in models::catalog().unwrap() {
        assert!(
            model.chunks.is_some(),
            "{} has no list in {}: run the model-chunks workflow and commit its lists",
            model.id,
            super::chunks::DIR
        );
    }
}

#[test]
fn the_packages_still_verify_beside_the_models() {
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[notes()], &signed, &keys(1), NOW).unwrap();
    let mut files = image_layout(repo).unwrap();
    let checked = kaipkg::image::check(&mut files, kaipkg::PROVIDED).unwrap();
    let kept: Vec<&str> = checked.packages.iter().map(|(e, _)| &*e.name).collect();
    assert_eq!((kept, checked.refused.len()), (vec!["notes"], 0));
}

#[test]
fn the_catalog_is_signed_as_it_is_pinned() {
    let catalog = models::catalog().unwrap();
    let qwen = catalog.iter().find(|m| m.id == "qwen3-4b-2507").unwrap();
    assert_eq!(qwen.length, 2_497_281_120);
    assert_eq!(
        qwen.sha256,
        "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597"
    );
    assert_eq!(qwen.licence, "Apache-2.0");
    assert!(qwen.source.starts_with(
        "https://huggingface.co/unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/"
    ));
    assert!(
        catalog
            .iter()
            .all(|m| m.id != models::FIXTURE && m.id != models::FIXTURE_2)
    );
    for (fixture, disk) in [
        (models::fixture(), crate::disk::Fixture::Gguf),
        (models::fixture_2(), crate::disk::Fixture::Gguf2),
    ] {
        let bytes = disk.bytes();
        assert_eq!(fixture.length, bytes.len() as u64);
        assert_eq!(fixture.sha256, crate::sha256_hex(&bytes));
        assert!(bytes.starts_with(b"GGUF"));
    }
    // The import finds a disk's target by its length, so the two differ.
    assert_ne!(models::fixture().length, models::fixture_2().length);
    // The boot cases name each by its SHA-256's first 12 digits
    // (`model-import`, `app-models`): a change to the filler fails here first.
    assert!(models::fixture().sha256.starts_with("73174ba39c9a"));
    assert!(models::fixture_2().sha256.starts_with("cc73ee264158"));
    // Every field reads back within the OS's limits.
    let repo = tuf::build_with_models(&[], &models::for_image().unwrap(), &keys(1), NOW);
    assert_eq!(read(repo.unwrap()).unwrap().refused, []);
}

#[test]
fn a_tampered_role_keeps_no_model() {
    let signed = models::for_image().unwrap();
    let repo = tuf::build_with_models(&[], &signed, &keys(1), NOW).unwrap();
    // Each edit leaves the role's own signature, or its delegator's, unmet.
    let cases = [
        edited_json(&repo, "metadata/1.models.json", |v| {
            v["signed"]["targets"]["fixture.gguf"]["hashes"]["sha256"] = "00".repeat(32).into();
        }),
        resigned(&repo, "metadata/1.models.json", &keys(1).packages, |_| {}),
        resigned(
            &repo,
            "metadata/1.models.json",
            &Key::from_seed([9; 32]),
            |_| {},
        ),
        edited_json(&repo, "metadata/1.targets.json", |v| {
            v["signed"]["delegations"]["roles"][1]["paths"] = json!(["*"]);
        }),
    ];
    for (i, repo) in cases.into_iter().enumerate() {
        let err = read(repo)
            .err()
            .unwrap_or_else(|| panic!("case {i} kept models"));
        assert!(!err.is_empty(), "case {i}");
    }
}

#[test]
fn neither_role_signs_for_the_others_paths() {
    let keys = keys(1);
    let repo = tuf::build_with_models(&[notes()], &models::for_image().unwrap(), &keys, NOW);
    let repo = repo.unwrap();
    let package = |v: &mut Value| {
        let entry = v["targets"]["fixture.gguf"].clone();
        v["targets"]["evil-1.0.0.kpkg"] = entry;
    };
    let model = |v: &mut Value| {
        let entry = v["targets"]["notes-1.0.0.kpkg"].clone();
        v["targets"]["evil.gguf"] = entry;
    };
    let repo = resigned(&repo, "metadata/1.models.json", &keys.models, package);
    let repo = resigned(&repo, "metadata/1.packages.json", &keys.packages, model);
    let checked = read(Repository {
        files: repo.files.clone(),
    })
    .unwrap();
    assert!(checked.models.iter().all(|m| m.id != "evil"));
    assert_eq!(checked.refused.len(), 1, "{:?}", checked.refused);
    assert_eq!(checked.refused[0].0, "evil-1.0.0.kpkg");
    let mut files = image_layout(repo).unwrap();
    let packages = kaipkg::image::check(&mut files, kaipkg::PROVIDED).unwrap();
    assert!(packages.packages.iter().all(|(e, _)| e.name == "notes"));
    assert!(packages.refused.iter().any(|(path, _)| path == "evil.gguf"));
}

/// Top-level `targets`, which TUF's search asks first, names a model and its
/// list otherwise: the device reads each from the `models` role it is
/// delegated to, and the top-level entries change nothing.
#[test]
fn a_model_or_chunk_list_that_top_level_targets_names_too_is_read_from_models() {
    let keys = keys(1);
    let repo = tuf::build_with_models(&[], &models::for_image().unwrap(), &keys, NOW).unwrap();
    let fixture = models::fixture();
    let list = format!("{}.chunks", fixture.sha256);
    let sha = kaipkg::unhex(&fixture.sha256).unwrap();
    // `models` signs each model's chunk list beside it, the fixture's too ...
    let lists = models::for_image().unwrap();
    let lists = lists.iter().filter(|m| m.chunks.is_some()).count();
    let checked = read(Repository {
        files: repo.files.clone(),
    })
    .unwrap();
    assert_eq!(checked.refused, []);
    assert_eq!(checked.chunks.len(), lists);
    assert!(checked.chunks.iter().any(|(s, _)| *s == sha));
    // ... and top-level `targets` names the fixture and its list otherwise.
    let honest = checked;
    let repo = resigned(&repo, "metadata/1.targets.json", &keys.targets, |v| {
        v["targets"]["fixture.gguf"] =
            json!({ "length": 1, "hashes": { "sha256": "00".repeat(32) } });
        v["targets"][&list] = json!({ "length": 1, "hashes": { "sha256": "00".repeat(32) } });
    });
    let checked = read(repo).unwrap();
    assert_eq!(checked.refused, []);
    assert_eq!(checked.models, honest.models);
    assert_eq!(checked.chunks, honest.chunks);
}

#[test]
fn a_malformed_target_is_refused_by_path_and_the_rest_kept() {
    let keys = keys(1);
    let repo = tuf::build_with_models(&[], &models::for_image().unwrap(), &keys, NOW).unwrap();
    let repo = resigned(&repo, "metadata/1.models.json", &keys.models, |v| {
        v["targets"]["fixture.gguf"]["custom"]["kai"]["run"] = "this".into();
    });
    let checked = read(repo).unwrap();
    // The fixture is refused, and so its chunk list names no model.
    let list = format!("{}.chunks", models::fixture().sha256);
    let refused: Vec<&str> = checked.refused.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(refused, ["fixture.gguf", list.as_str()]);
    assert_eq!(checked.refused[1].1, "it names no model the role signs");
    // The catalog and the other two fixtures are kept.
    let catalog = models::catalog().unwrap();
    let embedders = catalog.iter().filter(|m| m.embedder).count();
    // The catalog's, and the case's fixture embedder.
    assert_eq!(checked.embedders.len(), embedders + 1);
    assert_eq!(checked.models.len(), catalog.len() - embedders + 2);
}

#[test]
fn a_model_twice_is_refused() {
    let fixture = models::fixture();
    let err = tuf::build_with_models(&[], &[fixture.clone(), fixture], &keys(1), NOW);
    assert!(err.err().unwrap().contains("twice"));
}

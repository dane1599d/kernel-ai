//! `local`'s own rules: its key, what it takes and what it remembers.

use super::*;
use crate::generation::Generation;
use crate::memvol::MemVolume;
use crate::store::Ledger;
use core::cell::Cell;
use kabi::live::{ACTIONS_SECTION, MANIFEST_SECTION, SOURCE_SECTION};
use livecore::artifact::{Manifest, append_custom_section};

const NOW: Time = Time(1_793_000_000);
const PROVIDED: &[(&str, Version)] = &[("kai:app", Version::new(0, 1, 0))];

/// An app `cc build` might write: `name` at `version`, from `source`.
fn artifact(name: &str, version: &str, source: &str) -> Vec<u8> {
    asking(name, version, source, "", "")
}

/// [`artifact`] with `more` after its `kai.actions` world line and `app`
/// after its `kai.app` id line.
fn asking(name: &str, version: &str, source: &str, more: &str, app: &str) -> Vec<u8> {
    let mut module = built(name, version, source, more);
    let app = format!("kai-app 1\nid {name}\nabi 1.0\n{app}");
    append_custom_section(&mut module, APP_SECTION, app.as_bytes());
    module
}

/// The same build on plain `kai:app/component`: no `kai.app`.
fn component(name: &str, version: &str, source: &str) -> Vec<u8> {
    built(name, version, source, "")
}

fn built(name: &str, version: &str, source: &str, more: &str) -> Vec<u8> {
    let mut module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let world = format!("app:{name}/{name}@{version}");
    let manifest = Manifest {
        lifecycle: 2,
        component: name.into(),
        version: version.replace('.', "-"),
        world: world.clone(),
        engine: "wasmi".into(),
        features: "-".into(),
        licence: "MIT".into(),
        build: "0123456789abcdef".into(),
        source: "fedcba9876543210".into(),
    };
    append_custom_section(&mut module, MANIFEST_SECTION, manifest.format().as_bytes());
    let source = livecore::artifact::bundle(&[("hello.c", source.as_bytes())]);
    append_custom_section(&mut module, SOURCE_SECTION, &source);
    let actions = format!("kai-actions 1\nworld {world}\n{more}");
    append_custom_section(&mut module, ACTIONS_SECTION, actions.as_bytes());
    module
}

#[test]
fn the_pin_is_the_device_keys_own_material_not_just_its_id() {
    let mut vol = MemVolume::default();
    let hello = artifact("hello", "0.0.1", "int x;\n");
    publish(&mut vol, &key(1), &hello, &[], PROVIDED, NOW).unwrap();
    // The device key's id, holding another key: kaituf would take it.
    let path = format!("{DIR}/{ROOT}");
    let mut root: Value = serde_json::from_slice(&vol.read(&path).unwrap().unwrap()).unwrap();
    root["signed"]["keys"][key(1).id()] = key(2).public();
    vol.write(&path, &serde_json::to_vec(&root).unwrap())
        .unwrap();
    assert_eq!(
        check(&mut vol, &key(1), PROVIDED).err().as_deref(),
        Some("local's root is not the device key's")
    );
}

#[test]
fn an_upgrade_undone_leaves_the_apps_own_name_its_own() {
    let mut vol = MemVolume::default();
    let key = key(1);
    let old = artifact("hello", "0.0.1", "int x;\n");
    publish(&mut vol, &key, &old, &[], PROVIDED, NOW).unwrap();
    let old = shas(&mut vol, &key, PROVIDED).unwrap();
    let new = artifact("hello", "0.0.2", "int y;\n");
    publish(&mut vol, &key, &new, &[], PROVIDED, NOW).unwrap();
    // The undo put 0.0.1 back: installed, but no longer the build local holds.
    let installed = |name: &str, sha: Sha| Installed {
        name: name.into(),
        version: Version::new(0, 0, 1),
        sha,
        explicit: true,
        grants: Vec::new(),
    };
    let built = shas(&mut vol, &key, PROVIDED).unwrap();
    let back = [installed("hello", old[0]), installed("weather", [9; 32])];
    assert_eq!(foreign(&back, &built), ["weather"]);
    // A repository's package is not local's for having its app's name.
    assert_eq!(foreign(&[installed("hello", [7; 32])], &built), ["hello"]);
    // So 0.0.3 publishes: hello is not another repository's.
    let taken = foreign(&back, &built);
    let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
    let next = artifact("hello", "0.0.3", "int z;\n");
    assert!(publish(&mut vol, &key, &next, &taken, PROVIDED, NOW).is_ok());
}

#[test]
fn a_file_planted_in_local_is_never_signed_again() {
    let mut vol = MemVolume::default();
    let key = key(1);
    let hello = artifact("hello", "0.0.1", "int x;\n");
    publish(&mut vol, &key, &hello, &[], PROVIDED, NOW).unwrap();
    // A build lying in local's targets that its metadata does not list.
    let mut other = MemVolume::default();
    let evil = artifact("evil", "0.0.1", "int evil;\n");
    publish(&mut other, &key, &evil, &[], PROVIDED, NOW).unwrap();
    let planted = format!("{DIR}/targets/evil-0.0.1.kpkg");
    let bytes = other.read(&planted).unwrap().unwrap();
    vol.write(&planted, &bytes).unwrap();
    let next = artifact("next", "0.0.1", "int y;\n");
    publish(&mut vol, &key, &next, &[], PROVIDED, NOW).unwrap();
    let checked = check(&mut vol, &key, PROVIDED).unwrap();
    assert_eq!(kept(&checked), ["hello 0.0.1", "next 0.0.1"]);
    assert_eq!(vol.read(&planted), Ok(None), "the planted file is gone");
}

#[test]
fn a_build_that_asks_for_anything_is_refused() {
    let mut vol = MemVolume::default();
    let routes = asking("hello", "0.0.1", "int x;\n", "", "use kai:net\n");
    let err = publish(&mut vol, &key(1), &routes, &[], PROVIDED, NOW).unwrap_err();
    assert!(err.ends_with("that asks for nothing"), "{err}");
    let twice = asking("hello", "0.0.1", "int x;\n", "", "id hello\n");
    assert!(publish(&mut vol, &key(1), &twice, &[], PROVIDED, NOW).is_err());
    let effects = asking("hello", "0.0.1", "int x;\n", "effects fs_read\n", "");
    let err = publish(&mut vol, &key(1), &effects, &[], PROVIDED, NOW).unwrap_err();
    assert_eq!(
        err,
        "hello declares effects: an app built in the OS declares none"
    );
    assert!(vol.files().is_empty());
}

#[test]
fn local_holds_at_most_max_builds() {
    let mut vol = MemVolume::default();
    for n in 1..=MAX_BUILDS {
        let app = artifact(&format!("app{n}"), "0.0.1", "int x;\n");
        publish(&mut vol, &key(1), &app, &[], PROVIDED, NOW).unwrap();
    }
    let one_more = artifact("app9", "0.0.1", "int x;\n");
    let err = publish(&mut vol, &key(1), &one_more, &[], PROVIDED, NOW).unwrap_err();
    assert!(err.starts_with("local holds at most 8 builds"), "{err}");
    // A rebuild replaces its build, so it still fits.
    let rebuilt = artifact("app1", "0.0.2", "int y;\n");
    assert!(publish(&mut vol, &key(1), &rebuilt, &[], PROVIDED, NOW).is_ok());
    assert_eq!(
        next(&mut vol, Some(&key(1)), PROVIDED, "app1"),
        Ok(Version::new(0, 0, 3))
    );
}

fn key(n: u8) -> Key {
    Key::from_seed([n; 32])
}

fn kept(checked: &Checked) -> Vec<String> {
    let names = checked.packages.iter();
    names
        .map(|(e, _)| format!("{} {}", e.name, e.version))
        .collect()
}

#[test]
fn the_device_key_is_made_once_and_kept() {
    let mut vol = MemVolume::default();
    let made = Cell::new(0);
    let entropy = || {
        made.set(made.get() + 1);
        Ok([7; 32])
    };
    let first = device_key(&mut vol, entropy).unwrap();
    let again = device_key(&mut vol, || Err("asked twice".into())).unwrap();
    assert_eq!((first.id(), made.get()), (again.id(), 1));
    assert_eq!(first.id(), key(7).id());
    let mut short = MemVolume::default();
    short.write(KEY, &[1; 31]).unwrap();
    assert!(device_key(&mut short, || Ok([0; 32])).is_err());
}

#[test]
fn asking_the_next_version_makes_no_key() {
    let mut vol = MemVolume::default();
    assert_eq!(saved_key(&mut vol).map(|k| k.is_some()), Ok(false));
    assert_eq!(
        next(&mut vol, None, PROVIDED, "hello"),
        Ok(Version::new(0, 0, 1))
    );
    assert!(vol.files().is_empty());
    let made = device_key(&mut vol, || Ok([7; 32])).unwrap();
    let saved = saved_key(&mut vol).unwrap().unwrap();
    assert_eq!(saved.id(), made.id());
}

#[test]
fn a_build_is_published_signed_by_the_device_key_and_a_rebuild_replaces_it() {
    let mut vol = MemVolume::default();
    let key = key(1);
    assert_eq!(
        next(&mut vol, Some(&key), PROVIDED, "hello"),
        Ok(Version::new(0, 0, 1))
    );
    let hello = artifact("hello", "0.0.1", "int main(void) { return 0; }\n");
    let published = publish(&mut vol, &key, &hello, &["notes"], PROVIDED, NOW).unwrap();
    assert_eq!(published.version, Version::new(0, 0, 1));
    let checked = check(&mut vol, &key, PROVIDED).unwrap();
    assert_eq!(kept(&checked), ["hello 0.0.1"]);
    assert!(checked.refused.is_empty(), "{:?}", checked.refused);
    assert_eq!(checked.indexes[0].summary, SUMMARY);
    assert_eq!(
        next(&mut vol, Some(&key), PROVIDED, "hello"),
        Ok(Version::new(0, 0, 2))
    );
    // A rebuild must be newer than the build it replaces.
    let same = artifact("hello", "0.0.1", "int main(void) { return 2; }\n");
    assert_eq!(
        publish(&mut vol, &key, &same, &[], PROVIDED, NOW)
            .err()
            .as_deref(),
        Some("hello 0.0.1 is not newer than local's hello 0.0.1")
    );
    let rebuilt = artifact("hello", "0.0.2", "int main(void) { return 1; }\n");
    assert_eq!(
        publish(&mut vol, &key, &rebuilt, &[], PROVIDED, NOW)
            .unwrap()
            .version,
        Version::new(0, 0, 2)
    );
    // A user may name a version, under the same rule.
    let named = artifact("other", "1.2.0", "int x;\n");
    publish(&mut vol, &key, &named, &[], PROVIDED, NOW).unwrap();
    assert_eq!(
        next(&mut vol, Some(&key), PROVIDED, "other"),
        Ok(Version::new(1, 2, 1)),
        "one patch past the named version, which publish takes"
    );
    let checked = check(&mut vol, &key, PROVIDED).unwrap();
    assert_eq!(kept(&checked), ["hello 0.0.2", "other 1.2.0"]);
    let targets = vol.list(&format!("{DIR}/targets")).unwrap();
    assert_eq!(targets, ["hello-0.0.2.kpkg", "other-1.2.0.kpkg"]);
}

#[test]
fn a_plain_component_or_a_label_that_differs_from_the_world_is_refused() {
    let mut vol = MemVolume::default();
    let plain = component("hello", "0.0.3", "int x;\n");
    let err = publish(&mut vol, &key(1), &plain, &[], PROVIDED, NOW).unwrap_err();
    assert!(err.ends_with("only apps install from local"), "{err}");
    let app = artifact("hello", "0.0.3", "int x;\n");
    // The label is the world's version with dashes.
    let label = b"0-0-3";
    let mut bent = app.clone();
    let at = bent.windows(label.len()).position(|w| w == label).unwrap();
    bent[at..at + label.len()].copy_from_slice(b"0-0-4");
    let err = publish(&mut vol, &key(1), &bent, &[], PROVIDED, NOW).unwrap_err();
    assert!(err.contains("not 0-0-3 as its world says"), "{err}");
    assert!(vol.files().is_empty());
}

#[test]
fn a_build_whose_world_is_another_apps_is_refused() {
    let mut vol = MemVolume::default();
    let mut other = artifact("hello", "0.0.1", "int x;\n");
    let world = b"app:hello/hello@0.0.1";
    let at = other.windows(world.len()).position(|w| w == world).unwrap();
    other[at..at + world.len()].copy_from_slice(b"app:notes/notes@0.0.1");
    let err = publish(&mut vol, &key(1), &other, &[], PROVIDED, NOW).unwrap_err();
    assert!(err.ends_with("is not its own app's"), "{err}");
    assert!(vol.files().is_empty());
}

#[test]
fn a_build_cannot_take_another_repositorys_name_or_a_bad_one() {
    let mut vol = MemVolume::default();
    let notes = artifact("notes", "0.0.1", "int main(void) { return 0; }\n");
    let err = publish(&mut vol, &key(1), &notes, &["notes"], PROVIDED, NOW).unwrap_err();
    assert!(
        err.starts_with("notes is another repository's package"),
        "{err}"
    );
    let fs = artifact("fs", "0.0.1", "int x;\n");
    assert!(
        publish(&mut vol, &key(1), &fs, &[], PROVIDED, NOW).is_err(),
        "an OS row group"
    );
    assert!(publish(&mut vol, &key(1), b"not wasm", &[], PROVIDED, NOW).is_err());
    assert!(vol.files().is_empty(), "nothing is written for a refusal");
}

#[test]
fn local_is_pinned_to_the_device_key_and_a_flipped_byte_is_refused_by_name() {
    let mut vol = MemVolume::default();
    let hello = artifact("hello", "0.0.1", "int main(void) { return 0; }\n");
    publish(&mut vol, &key(1), &hello, &[], PROVIDED, NOW).unwrap();
    assert_eq!(
        check(&mut vol, &key(2), PROVIDED).err().as_deref(),
        Some("local's root is not the device key's")
    );
    let target = format!("{DIR}/targets/hello-0.0.1.kpkg");
    let mut bytes = vol.read(&target).unwrap().unwrap();
    let at = bytes.len() - 5;
    bytes[at] ^= 1;
    vol.write(&target, &bytes).unwrap();
    let checked = check(&mut vol, &key(1), PROVIDED).unwrap();
    assert!(checked.packages.is_empty());
    assert_eq!(checked.refused.len(), 1);
    assert!(
        checked.refused[0].1.starts_with("length or hash mismatch"),
        "{:?}",
        checked.refused
    );
}

struct NoLedger;

impl Ledger for NoLedger {
    fn switched(&mut self, _: &mut dyn Volume, _: u64, _: &Generation) -> Result<(), String> {
        Ok(())
    }
    fn collected(&mut self, _: &mut dyn Volume, _: &[u64], _: usize) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_build_installs_from_local_as_a_generation_and_a_rebuild_replaces_it() {
    let mut vol = MemVolume::default();
    let key = key(1);
    let mut ledger = NoLedger;
    let store = Store::default();
    let mut build = |vol: &mut MemVolume, version: &str, source: &str| -> u64 {
        let app = artifact("hello", version, source);
        let published = publish(vol, &key, &app, &[], PROVIDED, NOW).unwrap();
        let checked = check(vol, &key, PROVIDED).unwrap();
        let mut cx = Ctx {
            vol,
            ledger: &mut ledger,
            now: NOW,
            action: 1,
        };
        install(&store, &mut cx, &checked, &published, PROVIDED).unwrap()
    };
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut NoLedger,
        now: NOW,
        action: 1,
    };
    store.setup(&mut cx, Vec::new()).unwrap();
    let installed = |vol: &mut dyn Volume, n| -> Vec<String> {
        let generation = store::generation(vol, n).unwrap();
        let packages = generation.packages.into_iter();
        packages
            .map(|p| format!("{} {}", p.name, p.version))
            .collect()
    };
    assert_eq!(build(&mut vol, "0.0.1", "int x;\n"), 2);
    assert_eq!(installed(&mut vol, 2), ["hello 0.0.1"]);
    assert_eq!(build(&mut vol, "0.0.2", "int y;\n"), 3);
    assert_eq!(installed(&mut vol, 3), ["hello 0.0.2"]);
    // Undo is the generation switch back: the build before, then none.
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut NoLedger,
        now: NOW,
        action: 1,
    };
    assert_eq!(store.rollback(&mut cx, 2), Ok(4));
    assert_eq!(installed(&mut vol, 4), ["hello 0.0.1"]);
    // Local holds its newest build of hello, and knows the one put back.
    let ours = shas(&mut vol, &key, PROVIDED).unwrap();
    let back = store::generation(&mut vol, 4).unwrap().packages;
    assert_eq!((ours.len(), ours.contains(&back[0].sha)), (2, true));
    // The build undone installs again, its very bytes, with nothing signed
    // again; other bytes at its version do not.
    let before = vol.files().clone();
    let undone = artifact("hello", "0.0.2", "int y;\n");
    let later = Time(NOW.0 + 1);
    assert!(publish(&mut vol, &key, &undone, &[], PROVIDED, later).is_ok());
    assert_eq!(*vol.files(), before);
    let other = artifact("hello", "0.0.2", "int z;\n");
    assert!(publish(&mut vol, &key, &other, &[], PROVIDED, later).is_err());
    assert_eq!(build(&mut vol, "0.0.2", "int y;\n"), 5);
    assert_eq!(installed(&mut vol, 5), ["hello 0.0.2"]);
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut NoLedger,
        now: NOW,
        action: 1,
    };
    assert_eq!(store.rollback(&mut cx, 4), Ok(6));
    // With no room left, only builds not installed make some, and of those let
    // go the oldest is forgotten, though not hello 0.0.1, which is installed.
    let hello = back[0].sha;
    for n in 1..=MAX_LET_GO + 2 * MAX_BUILDS {
        let app = artifact(&format!("app{n}"), "0.0.1", "int x;\n");
        publish(&mut vol, &key, &app, &[], PROVIDED, NOW).unwrap();
    }
    let past = past(&mut vol).unwrap();
    assert_eq!((past.len(), past[0]), (MAX_LET_GO, hello));
    // Its 0.0.2 was dropped too, and the next build is still a newer one.
    assert_eq!(
        next(&mut vol, Some(&key), PROVIDED, "hello"),
        Ok(Version::new(0, 0, 2))
    );
}

/// The longest `local` and `switch-back` lines fit [`MAX_REQUEST`].
#[test]
fn the_longest_requests_fit_the_limit() {
    let name = "abcdefghijkl";
    assert!(valid_name(name).is_ok());
    let local = install_request(name, &"f".repeat(64));
    assert_eq!(local.len(), 90);
    assert!(local.len() <= MAX_REQUEST);
    let back = format!("switch-back {} {}", u64::MAX, u64::MAX);
    assert!(back.len() <= MAX_REQUEST);
    assert!(format!("local-next {name}").len() <= MAX_REQUEST);
}

/// H3-12: only an endpoint `pkg` cannot serve ends its serving; any
/// other failed receive is tried again.
#[test]
fn only_no_endpoint_ends_serving() {
    use kabi::Error;
    for stops in [Error::NotFound, Error::Permission] {
        assert!(!serves_on(stops), "{stops:?}");
    }
    let again = [
        Error::NoMemory,
        Error::Busy,
        Error::Woken,
        Error::Dead,
        Error::Fault,
    ];
    for error in again {
        assert!(serves_on(error), "{error:?}");
    }
}

use super::*;

#[test]
fn the_versions_are_distinct_and_their_crates_exist() {
    let root = crate::workspace_root();
    let all: Vec<&Version> = VERSIONS.iter().chain(TEST_ONLY).collect();
    for (index, version) in all.iter().enumerate() {
        assert!(kabi::live::valid_label(version.label), "{}", version.label);
        let same = |v: &Version| {
            (v.recipe.component, v.label) == (version.recipe.component, version.label)
        };
        assert!(!all[..index].iter().any(|v| same(v)));
        assert!(version.recipe.wit.iter().all(|w| root.join(w).is_dir()));
        for dir in version.recipe.dirs {
            assert!(root.join(dir).join("Cargo.toml").exists(), "{dir}");
        }
    }
}

#[test]
fn the_source_bundle_holds_the_crate_and_its_component_dependencies() {
    let root = crate::workspace_root();
    let bundle = bundle_source(&root, &[BAD, NOTES]).unwrap();
    let files = artifact::source_files(&bundle).unwrap();
    let paths: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
    assert!(paths.contains(&"components/notes/src/migrate.rs"));
    assert!(paths.contains(&"components/fixtures/notes-bad/src/lib.rs"));
    assert!(paths.contains(&"components/notes/Cargo.toml"));
    assert!(paths.windows(2).all(|pair| pair[0] < pair[1]));
}

/// The source that ships in an app holds every crate of `apps/` and
/// `components/` it is built from, the shared window code among them.
#[test]
fn a_shipped_versions_source_holds_every_app_crate_it_is_built_from() {
    let root = crate::workspace_root().canonicalize().unwrap();
    for version in VERSIONS {
        let dirs = version.recipe.dirs;
        for dir in dirs {
            let crate_dir = root.join(dir);
            let manifest = fs::read_to_string(crate_dir.join("Cargo.toml")).unwrap();
            let built = manifest.split("[dev-dependencies]").next().unwrap();
            for path in built.split("path = \"").skip(1) {
                let path = crate_dir.join(path.split('"').next().unwrap());
                let path = path.canonicalize().unwrap();
                let dep = path.strip_prefix(&root).unwrap().to_str().unwrap();
                let of_an_app = dep.starts_with("apps/") || dep.starts_with("components/");
                assert!(!of_an_app || dirs.contains(&dep), "{dir} needs {dep}");
            }
        }
    }
}

#[test]
fn the_test_only_versions_are_not_in_the_set_that_ships() {
    for fixture in TEST_ONLY {
        assert!(
            !VERSIONS
                .iter()
                .any(|v| module_path(v) == module_path(fixture)),
            "{}",
            module_path(fixture)
        );
        assert!(kabi::live::valid_label(fixture.label));
        let root = crate::workspace_root();
        assert!(fixture.recipe.wit.iter().all(|w| root.join(w).is_dir()));
        for dir in fixture.recipe.dirs {
            assert!(root.join(dir).join("Cargo.toml").exists(), "{dir}");
        }
    }
}

fn module(path: &str) -> Module {
    Module {
        path: path.into(),
        bytes: Vec::new(),
    }
}

/// The components built for a release are the ones the shipped plan starts, and
/// it builds every program that plan needs.
#[test]
fn a_release_carries_all_the_shipped_plan_starts() {
    let shipped = shipped();
    let components: BTreeSet<String> = VERSIONS.iter().map(module_path).collect();
    let planned = shipped.iter().filter(|path| path.starts_with("comp/"));
    assert_eq!(planned.cloned().collect::<BTreeSet<_>>(), components);
    let root = crate::workspace_root();
    for program in shipped.iter().filter_map(|path| {
        path.strip_prefix("user/")
            .and_then(|path| path.strip_suffix(".elf"))
    }) {
        let source = root.join("user/src/bin").join(program);
        assert!(
            source.with_extension("rs").exists() || source.join("main.rs").exists(),
            "{program} is planned but is no user program"
        );
    }
    // The name the kernel itself starts a script's jobs by.
    let job = include_str!("../../../kernel/src/process/job.rs");
    assert!(job.contains("PROGRAM: &str = \"scriptrun\";"));
}

#[test]
fn an_image_that_ships_refuses_what_its_plan_cannot_start() {
    let shipped: Vec<Module> = shipped().iter().map(|path| module(path)).collect();
    assert_eq!(check_no_test_only(&shipped), Ok(()));
    // What is neither a program nor a component is not the check's business.
    let others = [module("kernel.lines"), module("pkgrepo/root.json")];
    assert_eq!(check_no_test_only(&others), Ok(()));
    let fixtures = TEST_ONLY.iter().map(module_path);
    for path in fixtures.chain(
        [
            // Test programs, and the ones no shipped plan line starts.
            "user/crasher.elf",
            "user/hog.lines",
            "user/term.elf",
            "user/goals.elf",
            "user/maint.elf",
            // The edit service needs a build service, which no release has.
            "user/edit.elf",
            // Another version of a component that ships.
            "comp/files-window/2.wasm",
        ]
        .map(String::from),
    ) {
        let why = check_no_test_only(&[module("user/shell.elf"), module(&path)]);
        assert!(why.unwrap_err().contains(&path), "{path}");
    }
    // A test agent offered in the image's repository does not ship either
    // (P4d); an app's target does.
    let offer = "pkgrepo/targets/agentask-1.0.0.kpkg";
    let why = check_no_test_only(&[module(offer)]);
    assert!(why.unwrap_err().contains(offer));
    let app = module("pkgrepo/targets/notes-1.0.0.kpkg");
    assert_eq!(check_no_test_only(&[app]), Ok(()));
}

/// The images that ship call the check before they are made, and the test
/// images are the only ones built with the fixtures.
#[test]
fn the_shipping_images_run_the_check_and_only_the_test_images_build_fixtures() {
    for (name, source) in [
        ("release_image.rs", include_str!("../release_image.rs")),
        ("vbox/mod.rs", include_str!("../vbox/mod.rs")),
    ] {
        assert!(source.contains("components::check_no_test_only("), "{name}");
        // On the image as made, after the repository's targets join it (r252).
        let made = source.split_once("image_modules(").map(|(_, after)| after);
        assert!(
            made.is_some_and(|after| after.contains("components::check_no_test_only(")),
            "{name}"
        );
        assert!(!source.contains("build_for_tests"), "{name}");
        assert!(source.contains("userbuild::build_shipped("), "{name}");
    }
    // The tasks that boot test cases (build, test, the smoke) and tune build
    // the test images, with the fixtures; none of them packs only what ships.
    for (name, source) in [
        ("main.rs", include_str!("../main.rs")),
        ("tune/boot.rs", include_str!("../tune/boot.rs")),
    ] {
        assert!(source.contains("components::build_for_tests("), "{name}");
        assert!(!source.contains("components::build("), "{name}");
    }
}

/// Notes' window build carries Notes' own action rows, under its world.
#[test]
fn the_window_build_packs_with_notes_actions() {
    let window = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "notes-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("components/notes-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &window.recipe, window.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(parsed.manifest.world, "app:notes-window/notes-window@1.0.0");
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    let add = actions.by_name("notes_add").unwrap();
    assert_eq!(add.export, "app:notes/actions@1.0.0#add");
    // The shell loads them for the `notes-window` service, which fronts
    // Notes' rows (docs/decisions.md, A-core's `<pkg>-window` rule).
    let answer = format!("version 1\n{}", parsed.actions.unwrap());
    let mut rows = shellcore::apps::AppRows::default();
    assert_eq!(rows.load("notes-window", &answer), Ok(actions.rows.len()));
    assert!(rows.find_in("notes-window", "notes_add").is_some());
}

/// The Files build carries its own action rows, under its world.
#[test]
fn the_files_build_packs_with_files_actions() {
    let files = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "files-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/files-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &files.recipe, files.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(parsed.manifest.world, "app:files-window/files-window@1.0.0");
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    for (row, export) in [
        ("files_open", "open"),
        ("files_reveal", "reveal"),
        ("files_select", "select"),
    ] {
        let found = actions.by_name(row).unwrap();
        assert_eq!(
            found.export,
            std::format!("app:files/actions@1.0.0#{export}")
        );
    }
}

/// The Settings build carries its own action row, under its world.
#[test]
fn the_settings_build_packs_with_the_settings_action() {
    let settings = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "settings-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/settings-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &settings.recipe, settings.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(
        parsed.manifest.world,
        "app:settings-window/settings-window@1.0.0"
    );
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    let open = actions.by_name("settings_open").unwrap();
    assert_eq!(open.export, "app:settings/actions@1.0.0#open");
}

/// The Settings fixture packs with a window and its one effect row.
/// The model manager's build packs under its world with no action rows: the
/// model rows are the OS's, and the window reads only.
#[test]
fn the_models_build_packs_with_no_action_rows() {
    let models = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "models-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/models-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &models.recipe, models.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(
        parsed.manifest.world,
        "app:models-window/models-window@1.0.0"
    );
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    assert!(actions.rows.is_empty());
}

#[test]
fn the_settings_fixture_packs_with_its_one_effect_row() {
    let fixture = TEST_ONLY
        .iter()
        .find(|v| v.recipe.component == "fixture-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/grant-fixture/src/lib.rs", b"//")]);
    let bytes = pack(&root, &fixture.recipe, fixture.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(
        parsed.manifest.world,
        "app:fixture-window/fixture-window@1.0.0"
    );
    assert!(parsed.actions.unwrap().contains("fs_list"));
}

/// `wait-reads`' fixture packs with its two effect rows and its one
/// action, under its own world.
#[test]
fn the_wait_fixture_packs_with_its_effects_and_actions() {
    let fixture = TEST_ONLY
        .iter()
        .find(|v| v.recipe.component == "wait-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/wait-fixture/src/lib.rs", b"//")]);
    let bytes = pack(&root, &fixture.recipe, fixture.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(parsed.manifest.world, "app:wait-window/wait-window@1.0.0");
    let text = parsed.actions.unwrap();
    assert!(text.contains("effects fs_list fs_create"), "{text}");
    let actions = livecore::actions::parse(text).unwrap();
    assert_eq!(actions.rows.len(), 1, "{text}");
    // The shell loads them as comphost answers `kai-actions 1`, under the
    // running version, and its effects may call the two rows the world
    // declares.
    let mut rows = shellcore::apps::AppRows::default();
    let answer = format!(
        "version 1
{text}"
    );
    assert_eq!(rows.load("wait-window", &answer), Ok(1));
    assert!(rows.find_in("wait-window", "wait_seen").is_some());
    assert!(rows.may_effect("wait-window", "fs_list"));
    assert!(rows.may_effect("wait-window", "fs_create"));
    assert!(!rows.may_effect("wait-window", "fs_trash"));
}

/// The editor build carries its three action rows, under its world.
#[test]
fn the_editor_build_packs_with_the_editor_actions() {
    let editor = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "editor")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/editor-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &editor.recipe, editor.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(parsed.manifest.world, "app:editor/editor@1.0.0");
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    let open = actions.by_name("editor_open").unwrap();
    assert_eq!(open.export, "app:editor/actions@1.0.0#open");
    assert!(actions.by_name("editor_status").is_some());
    // Opening a file by path is a read the request names: read-only, undoable
    // by nothing, and a path that must come from the request.
    let file = actions.by_name("editor_open_file").unwrap();
    assert_eq!(file.export, "app:editor/actions@1.0.0#open-file");
    assert_eq!(file.facts.read_only, Some(true));
    assert_eq!(file.facts.destructive, Some(false));
    assert_eq!(file.facts.open_world, Some(false));
    assert_eq!(file.args.len(), 1);
    assert_eq!(file.args[0].name, "path");
    assert_eq!(file.args[0].max, Some(255));
    assert!(file.args[0].from_request);
}

/// The Terminal build carries its three rows, under its world.
#[test]
fn the_terminal_build_packs_with_its_three_actions() {
    let terminal = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "terminal-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/terminal-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &terminal.recipe, terminal.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(
        parsed.manifest.world,
        "app:terminal-window/terminal-window@1.0.0"
    );
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    for (name, export) in [
        ("terminal_window_run", "run"),
        ("terminal_window_read", "read"),
        ("terminal_window_clear", "clear"),
    ] {
        let row = actions.by_name(name).unwrap();
        assert_eq!(
            row.export,
            format!("app:terminal-window/actions@1.0.0#{export}")
        );
    }
}

/// The Monitor build carries its own action rows, under its world.
#[test]
fn the_monitor_build_packs_with_the_monitor_actions() {
    let monitor = VERSIONS
        .iter()
        .find(|v| v.recipe.component == "monitor-window")
        .unwrap();
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let root = crate::workspace_root();
    let source = artifact::bundle(&[("apps/monitor-window/src/lib.rs", b"//")]);
    let bytes = pack(&root, &monitor.recipe, monitor.label, module, &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(
        parsed.manifest.world,
        "app:monitor-window/monitor-window@1.0.0"
    );
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    for (row, export) in [("monitor_sort", "sort"), ("monitor_select", "select")] {
        let found = actions.by_name(row).unwrap();
        assert_eq!(
            found.export,
            std::format!("app:monitor/actions@1.0.0#{export}")
        );
    }
}

#[test]
fn a_packed_module_keeps_its_bytes_and_says_what_it_is() {
    let module = Vec::from(&b"\0asm\x01\0\0\0"[..]);
    let source = artifact::bundle(&[("components/notes/src/lib.rs", b"//")]);
    let root = crate::workspace_root();
    let broken = TEST_ONLY.iter().find(|v| v.label == "3-import").unwrap();
    let bytes = pack(&root, &broken.recipe, broken.label, module.clone(), &source).unwrap();
    let parsed = artifact::parse(&bytes).unwrap();
    assert_eq!(parsed.manifest.lifecycle, 2);
    let actions = livecore::actions::parse(parsed.actions.unwrap()).unwrap();
    assert!(actions.by_name("notes_add").is_some());
    assert!(bytes.starts_with(&module));
    assert_eq!(parsed.manifest.version, "3-import");
    assert_eq!(parsed.manifest.features, "bug-import");
    assert_eq!(parsed.manifest.build, sha256_hex(&module));
    assert_eq!(parsed.source, &source[..]);
}

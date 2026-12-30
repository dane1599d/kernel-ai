//! The v0.1 system: what the default boot (no `test=`) plans, and what
//! `desk-default` boots, from this one table so the two cannot drift. In plan
//! order, as each `uses=` target must come before its user:
//!
//! - `llm` (the kernel's own line, with its host and model);
//! - with a `kai-data` partition, `fs`, then `pkg`, which seeds the image's
//!   signed repository and serves the catalogue, then `index`, the search
//!   service (ADR 0013 §4), which indexes the home folder;
//! - `cc`, started on demand;
//! - `desktop`, with a route to `pkg` when it runs (the Apps sheet);
//! - the apps, each `start=demand` (the founder's decision of 2026-10-28):
//!   started when first opened, from the panel, the Apps sheet or `ui_open`;
//!   with `kai-data`, the editor too, which opens and saves the person's files;
//! - `updated`, the model channel, started at boot, so a model trial the last
//!   boot left is judged then ([`super::with_updated`]; P4 task 10);
//! - the shell, with its routes to `updated`, `desktop` and, with `kai-data`,
//!   `pkg`, where the editor's builds of a C component install, and `index`,
//!   which `search_files` asks;
//! - with `kai-data`, the line apps built here run on ([`LOCAL_APPS`]);
//! - with `kai-data`, the model manager's window, on demand, after `updated`,
//!   its second route (P4 task 10).
//!
//! With a build service (`build=`), the kernel adds the boot manifest's headless
//! `notes` and the edit service after these; a boot without one runs neither.

use super::{CC, FS, INDEX};
use alloc::string::String;
use alloc::vec::Vec;

/// The supervisor's own page quota, which counts against the admission budget
/// like a service's.
pub const SUPERVISOR_PAGES: u64 = 2048;

/// Pages the system plan's services other than `llm` commit at boot, the
/// supervisor's included, with room to spare: with `kai-data`, the supervisor,
/// `fs`, `pkg`, `index`, `desktop`, `updated` and the shell. The kernel keeps
/// twice this free after copying a model (`kernel/src/model.rs`), as processes
/// may hold half of what is free; supervise's tests check the plan fits under
/// it. A boot with a build service adds `notes` and `edit` beyond it, as a
/// developer's.
/// 208 MiB: the 128 MiB it was before `index` was planned and `index`'s whole
/// line ([`super::INDEX`], 80 MiB), so the room beside the others is what it
/// was.
pub const OTHER_SERVICES_PAGES: u64 = 32 * 1024 + 20 * 1024;

/// `desktop` with the ask card, and its route to `pkg` for the Apps sheet.
pub const DESKTOP_PKG: &str =
    "desktop caps=display+input+serve+ask+call uses=pkg pages=8192 stack_pages=512 burst_ms=10000";
/// `desktop` when there is no `pkg` (no `kai-data`): the sheet lists nothing.
pub const DESKTOP: &str =
    "desktop caps=display+input+serve+ask pages=8192 stack_pages=512 burst_ms=10000";
/// `pkg` with `/system/pkg` and the image's repository. With no `step=` it
/// seeds the repository as generation 1 if the store has none, then serves.
/// Its stack is `pkg-image`'s: fsproto's minicbor decoder recurses.
pub const PKG: &str =
    "pkg dir=pkg bootfiles=pkgrepo caps=call+serve uses=supervisor pages=2048 stack_pages=128";
/// The shell on a desktop with `fs`: [`super::SHELL_FILES`]'s caps and
/// [`super::SHELL_DESK`]'s routes, the one line [`super::SHELL_DESK_FILES`].
pub const SHELL_DESK_FILES: &str = super::SHELL_DESK_FILES;
/// The shell with `fs` and `pkg`, which run together: [`SHELL_DESK_FILES`] and a
/// route to `pkg`, the one line [`super::SHELL_DESK_BUILD`].
pub const SHELL_DESK_BUILD: &str = super::SHELL_DESK_BUILD;

/// What every app's line shares: the shared host, its window on `desktop`, and
/// any caps beyond an app's own.
macro_rules! app {
    ($name:literal, $uses:literal) => {
        app!($name, $uses, "")
    };
    ($name:literal, $uses:literal, $caps:literal) => {
        app!($name, $uses, $caps, "")
    };
    ($name:literal, $uses:literal, $caps:literal, $more:literal) => {
        app!($name, $uses, $caps, $more, "")
    };
    ($name:literal, $uses:literal, $caps:literal, $more:literal, $last:literal) => {
        concat!(
            $name,
            " program=comphost caps=serve+component+call",
            $caps,
            " uses=",
            $uses,
            $more,
            " pages=8192 stack_pages=512 burst_ms=20000 version=1",
            $last,
            " start=demand"
        )
    };
}

/// The image's apps (P4), each its component's name. The System monitor is
/// the one granted `kai:system`, and its second route is `llm`, for `health`
/// alone (`comphost/system.rs`).
pub const APPS: [&str; 5] = [
    app!("notes-window", "desktop"),
    app!("files-window", "desktop"),
    app!("terminal-window", "desktop"),
    app!("settings-window", "desktop"),
    app!("monitor-window", "desktop+llm"),
];

/// Notes with `kai-data`: [`APPS`]' first line with its folder of
/// `/system/apps` (`dir=apps`), where comphost keeps its saved state, so a note
/// survives a reboot. `fs` opens only `notes-window`'s own folder through it
/// (`fsserve`'s `own_folder_only`). Without `kai-data` there is no `fs`, and a
/// `dir=` line could not start, so Notes then keeps what the kernel keeps. It
/// is the one image app with `kai:app/storage`.
pub const NOTES_SAVED: &str = app!("notes-window", "desktop", "", " dir=apps");

/// The editor ([`super::EDITOR`], started on demand), with `edit`, which the
/// kernel grants comphost under this name alone. It is planned only with
/// `kai-data`: it opens and saves the person's files through the shell's
/// `files`, and a boot with no build service has no source for it to edit.
pub const EDITOR_APP: &str = app!("editor", "desktop", "+edit", "", " fuel_call=20000000");

/// The model manager's window ([`super::MODELS_WINDOW`], started on demand). Its
/// second route is `updated`, so it is planned after `updated` and the shell,
/// not with [`APPS`]; and only with `kai-data`, since without it `updated` has
/// no model store to list.
pub const MODELS_APP: &str = app!("models-window", "desktop+updated");

/// The one line apps Kai builds run on, each under its own name, as `pkg`
/// starts it from the device's `local` repository: a window and nothing else.
/// supervise's `check_line` holds a `start=local` line to this shape.
pub const LOCAL_APPS: &str = "on-this-device program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 start=local";

/// The system's lines after `llm`'s and before `updated`'s and the shell's, in
/// plan order; `files` when the disk has a `kai-data` partition, so `fs`, `pkg`
/// and `index` run.
pub fn lines(files: bool) -> Vec<&'static str> {
    let mut lines = Vec::new();
    if files {
        lines.extend([FS, PKG, INDEX]);
    }
    lines.push(CC);
    lines.push(if files { DESKTOP_PKG } else { DESKTOP });
    lines.extend(APPS.map(|app| match files && app == APPS[0] {
        true => NOTES_SAVED,
        false => app,
    }));
    if files {
        lines.extend([EDITOR_APP, LOCAL_APPS]);
    }
    lines
}

/// The system's shell line.
pub fn shell(files: bool) -> &'static str {
    match files {
        true => super::SHELL_SYSTEM,
        false => super::SHELL_DESK,
    }
}

/// The whole system plan: `llm`'s line, [`lines`], then the shell with
/// `updated` just before it, started at boot with the model download's
/// `NetDest` ([`super::UPDATED_NET`]), then with `kai-data` [`MODELS_APP`].
pub fn plan(llm: &str, files: bool) -> String {
    let mut plan = String::from(llm);
    for line in lines(files) {
        plan.push('\n');
        plan.push_str(line);
    }
    plan.push('\n');
    plan.push_str(&super::with_updated(shell(files), super::UPDATED_NET));
    if files {
        plan.push('\n');
        plan.push_str(MODELS_APP);
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// `line`'s words, its `caps=` word apart.
    fn split(line: &str) -> (Vec<&str>, Option<&str>) {
        let caps = line.split_whitespace().find(|w| w.starts_with("caps="));
        let rest = line
            .split_whitespace()
            .filter(|w| !w.starts_with("caps="))
            .collect();
        (rest, caps)
    }

    /// [`SHELL_DESK_FILES`] is [`super::super::SHELL_DESK`] with
    /// [`super::super::SHELL_FILES`]'s caps, word for word: a change to the
    /// shell's routes or limits in one fails here until the other follows.
    #[test]
    fn the_desktop_shell_with_files_is_shell_desk_with_shell_files_caps() {
        let (desk, _) = split(super::super::SHELL_DESK);
        let (files_desk, files_caps) = split(SHELL_DESK_FILES);
        let (_, files) = split(super::super::SHELL_FILES);
        assert_eq!(files_desk, desk);
        assert_eq!(files_caps, files);
    }

    /// Only the shell's lines hold the `state` capability: its `/system/state`
    /// `Dir` is what `fs` mints the `memory` volume's root on (`kai-fs 1`'s
    /// `MemoryRoot`, ADR 0013 §3), so a `state` on any other line would reach
    /// the user's memories. This fails until such a line is weighed.
    #[test]
    fn only_the_shell_lines_hold_the_state_capability() {
        let state = |line: &str| {
            line.split_whitespace()
                .filter_map(|word| word.strip_prefix("caps="))
                .any(|caps| caps.split('+').any(|cap| cap == "state"))
        };
        for files in [false, true] {
            for line in plan("llm", files).lines() {
                let name = line.split(' ').next().unwrap_or_default();
                assert!(!state(line) || name == "shell", "{line}");
            }
        }
        for line in super::super::SHELL_LINES {
            assert_eq!(state(line), line.contains("+files"), "{line}");
        }
    }

    /// No line of the plan the OS ships names a host in the `.test` zone (RFC
    /// 6761), as a destination or anywhere else: `kai.test` is the boot cases'
    /// DNS and HTTPS mock, which a shipping system must never reach (P5 close,
    /// task 15). #757 put `kai.test` in the shell's ceiling for the boot cases;
    /// this fails until it moves to the test plans.
    #[test]
    fn no_shipping_plan_line_names_a_test_host() {
        for files in [false, true] {
            for line in plan("llm", files).lines() {
                let hosts = line
                    .split_whitespace()
                    .filter_map(|word| word.strip_prefix("netdest="))
                    .flat_map(|spec| spec.split(','))
                    .filter_map(|field| field.strip_prefix("hosts:"))
                    .flat_map(|hosts| hosts.split('+'));
                for host in hosts {
                    assert!(
                        host != "test" && !host.ends_with(".test"),
                        "{host} in {line}"
                    );
                }
                assert!(!line.contains("kai.test"), "{line}");
            }
        }
    }

    /// With `kai-data` the system's shell has the route to `pkg` that the
    /// editor's builds need and the route to `index` that `search_files`
    /// asks, and `index` is planned; without it, which plans neither `pkg` nor
    /// `fs`, none.
    #[test]
    fn the_system_shell_has_routes_to_pkg_and_index_with_kai_data_and_only_then() {
        assert_eq!(shell(true), super::super::SHELL_SYSTEM);
        assert_eq!(shell(false), super::super::SHELL_DESK);
        assert!(shell(true).contains("routes=desktop+pkg+index+fetch+send "));
        assert!(lines(true).contains(&super::super::INDEX));
        assert!(!shell(false).contains("pkg") && !shell(false).contains("index"));
        assert!(!lines(false).iter().any(|line| line.starts_with("index ")));
        // `fs` before `index`, which reads the home folder through it, and
        // `pkg` and `index` before the shell, as its routes need.
        let plan = plan("llm caps=serve", true);
        let order: Vec<&str> = plan
            .lines()
            .map(|l| l.split(' ').next().unwrap_or(""))
            .collect();
        let at = |name| order.iter().position(|n| *n == name).unwrap();
        assert!(at("fs") < at("index") && at("index") < at("shell"));
        assert!(at("pkg") < at("shell") && at("desktop") < at("shell"));
    }

    /// Only the shell reaches `send`, the `fetch` that makes POSTs: no other
    /// line of the system plan, an app's or comphost's, names it in `uses=` or
    /// `routes=`, and `send` is `fetch`'s program in its post role.
    #[test]
    fn only_the_shell_names_the_send_service() {
        for files in [false, true] {
            let plan = plan("llm caps=serve", files);
            let send: Vec<&str> = plan.lines().filter(|l| l.starts_with("send ")).collect();
            assert_eq!(send, [super::super::SEND]);
            assert!(super::super::SEND.contains(" program=fetch "));
            assert!(super::super::SEND.ends_with(" role=post"));
            for line in plan.lines() {
                let names_send = line.split_whitespace().any(|word| {
                    let list = word
                        .strip_prefix("uses=")
                        .or_else(|| word.strip_prefix("routes="));
                    list.is_some_and(|list| list.split('+').any(|name| name == "send"))
                });
                assert_eq!(names_send, line.starts_with("shell "), "{line}");
            }
        }
    }

    /// With `kai-data`, Notes keeps its saved state on disk: its line is
    /// [`APPS`]' first plus ` dir=apps` and nothing else, and no other line of
    /// the plan has a `dir=apps`. Without `kai-data`, no line has a `dir=`
    /// that `fs` would have to serve.
    #[test]
    fn notes_alone_has_its_apps_folder_and_only_with_kai_data() {
        assert!(APPS[0].starts_with("notes-window "));
        assert_eq!(
            NOTES_SAVED.replacen(" dir=apps", "", 1),
            APPS[0],
            "{NOTES_SAVED}"
        );
        let with = plan("llm caps=serve", true);
        let with: Vec<&str> = with.lines().collect();
        let saved: Vec<&str> = with
            .iter()
            .copied()
            .filter(|line| line.split_whitespace().any(|w| w == "dir=apps"))
            .collect();
        assert_eq!(saved, [NOTES_SAVED]);
        assert!(!with.contains(&APPS[0]));
        let without = plan("llm caps=serve", false);
        assert!(without.lines().any(|line| line == APPS[0]));
        assert!(!without.contains("dir=apps"));
    }

    /// [`EDITOR_APP`] is the line `app-editor` boots, [`super::super::EDITOR`],
    /// started on demand; and only a boot with `kai-data` plans it.
    #[test]
    fn the_editor_is_the_app_editor_line_on_demand_with_kai_data_only() {
        let on_demand = alloc::format!("{} start=demand", super::super::EDITOR);
        assert_eq!(EDITOR_APP, on_demand);
        assert!(lines(true).contains(&EDITOR_APP));
        assert!(!lines(false).contains(&EDITOR_APP));
    }

    /// [`MODELS_APP`] is [`super::super::MODELS_WINDOW`] started on demand,
    /// planned last and only with `kai-data`; and no other line of the plan but
    /// the shell's has a route to `updated`.
    #[test]
    fn the_models_window_is_last_with_kai_data_and_the_only_app_routed_to_updated() {
        let on_demand = alloc::format!("{} start=demand", super::super::MODELS_WINDOW);
        assert_eq!(MODELS_APP, on_demand);
        let llm = "llm caps=serve+net";
        assert_eq!(plan(llm, true).lines().last(), Some(MODELS_APP));
        assert!(!plan(llm, false).contains("models-window"));
        for line in plan(llm, true).lines() {
            let name = line.split(' ').next().unwrap_or_default();
            let routes = line
                .split_whitespace()
                .find_map(|w| w.strip_prefix("uses="))
                .unwrap_or_default();
            if routes.split('+').any(|r| r == "updated") {
                assert!(["shell", "models-window"].contains(&name), "{line}");
            }
        }
    }
}

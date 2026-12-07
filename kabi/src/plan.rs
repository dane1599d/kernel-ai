//! Plan lines the kernel gives the supervisor, kept here so the supervisor's
//! host tests parse exactly what the kernel sends.

use alloc::format;
use alloc::string::String;

pub mod system;

/// The routes every shell line starts with, in its `uses=` order. A route
/// carries no name, so the shell finds these by their index ([`shell_route`]),
/// and each route after them by the name its line's `routes=` gives it
/// ([`named_route`]): `desktop` on a desktop, `pkg` where `cc build` installs.
/// A new route goes after these, named, so no route's place matters.
pub const SHELL_ROUTES: [&str; 4] = ["llm", "supervisor", "cc", "updated"];

/// Each of [`SHELL_ROUTES`]'s index, as `user::route` takes it.
pub mod shell_route {
    pub const LLM: usize = 0;
    pub const SUPERVISOR: usize = 1;
    /// The `c>` prompt's compiler.
    pub const CC: usize = 2;
    /// The model channel (P4 task 10).
    pub const UPDATED: usize = 3;
}

/// The Rhai shell: it serves the terminal, calls the llm service, the
/// supervisor, `cc` and `updated` ([`SHELL_ROUTES`]), may switch the scheduling
/// policy, and needs a large stack for Rhai's recursion. It is the agent `kai`
/// (ADR 0013 section 1): its route to `llm` carries `kai`'s badge.
pub const SHELL: &str = "shell caps=serve+call+policy+stop+power+script uses=llm+supervisor+cc+updated+fetch+send routes=fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL`] once `fs` runs: with `files`, its `Dir` for `/home/user`, for the
/// file rows (P2 task 11), and `state`, its `Dir` for `/system/state`, for the
/// action log (P2 task 12).
pub const SHELL_FILES: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+fetch+send routes=fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL`] on a desktop: with a route to `desktop`, named in `routes=`, which
/// it takes the AI panel's requests from and reports their states to (P3 task
/// 7).
pub const SHELL_DESK: &str = "shell caps=serve+call+policy+stop+power+script uses=llm+supervisor+cc+updated+desktop+fetch+send routes=desktop+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL_DESK`] with the file system too, for a case that has the desktop and
/// a state directory in one shell (`app-settings` saves a theme and shows it in
/// Settings): the same routes, and `files` and `state` added to the caps (a
/// test holds the two lines together).
pub const SHELL_DESK_FILES: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+desktop+fetch+send routes=desktop+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL_DESK_FILES`] with a route to `pkg` after the one to `desktop`, for the
/// system's shell: the editor's Ctrl-B on a C component (`cc build`'s
/// `local-next`, `local` and its undo) comes to the shell through `desktop`, and
/// the shell reaches `pkg` by `routes=` as for [`SHELL_BUILD`]. Planned when `pkg`
/// is, after it, which `system::lines` does with `kai-data`.
pub const SHELL_DESK_BUILD: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+desktop+pkg+fetch+send routes=desktop+pkg+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL_FILES`] with a route to `pkg`, for `cc build`'s `local-next`, `local`
/// and its undo (P4 task 13): planned when `pkg` is, after it.
pub const SHELL_BUILD: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+pkg+fetch+send routes=pkg+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// [`SHELL_FILES`] with a route to the search service, named `index` in
/// `routes=` (S4's `search_files`, which moves the shell's home folder's `Dir`
/// with each query). `test=search-inject` plans it after [`INDEX`], on a
/// plan with no `desktop` or `pkg`; the system's shell is [`SHELL_SYSTEM`].
pub const SHELL_SEARCH: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+index+fetch+send routes=index+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// The system's shell with `kai-data` ([`system::shell`]): [`SHELL_DESK_BUILD`]
/// with a route to the search service after `pkg`'s, named `index`, for
/// `search_files`. Planned after [`INDEX`], which `system::lines` plans with
/// `kai-data`.
pub const SHELL_SYSTEM: &str = "shell caps=serve+call+policy+stop+power+script+files+state uses=llm+supervisor+cc+updated+desktop+pkg+index+fetch+send routes=desktop+pkg+index+fetch+send netdest=proto:tcp,ports:443,hosts:any pages=4096 stack_pages=512 burst_ms=5000 agent=kai";
/// Every shell line the kernel plans, for the checks that each starts with
/// [`SHELL_ROUTES`] and names the routes after them in `routes=`.
pub const SHELL_LINES: [&str; 8] = [
    SHELL,
    SHELL_FILES,
    SHELL_DESK,
    SHELL_DESK_FILES,
    SHELL_DESK_BUILD,
    SHELL_BUILD,
    SHELL_SEARCH,
    SHELL_SYSTEM,
];

/// The index of the route named `name` among a shell line's routes, where
/// `routes` is its `routes=` value: the routes after [`SHELL_ROUTES`], in
/// order. Empty words name no route and take no place.
pub fn named_route(routes: &str, name: &str) -> Option<usize> {
    let at = routes
        .split('+')
        .filter(|word| !word.is_empty())
        .position(|word| word == name)?;
    Some(SHELL_ROUTES.len() + at)
}

/// `updated`'s words when it starts only on the shell's first model request,
/// as `cc` does: it holds no memory before then (K's condition that it does no
/// models work until the shell asks).
pub const ON_DEMAND: &str = " start=demand";

/// `shell`, a shell line, with `updated`'s line just before it, `words` after
/// that: [`ON_DEMAND`], a step (` step=check`), or nothing, for one started at
/// boot. Every plan with a shell line takes it from here: the shell's routes
/// must name services listed before it, and `updated`'s own, `llm`, comes
/// earlier still. With no step, `updated` does nothing at start but settle a
/// model trial left pending, and then answers the shell's model requests.
pub fn with_updated(shell: &str, words: &str) -> String {
    format!("{FETCH}\n{SEND}\n{UPDATED}{words}\n{shell}")
}
/// The shell's network ceiling (P5 task 11), as each shell line's `netdest=`
/// gives it: the hosts the agent's fetches may ever reach, on HTTPS. Each fetch
/// narrows it to exactly the one host consent grounded and moves that to
/// `fetch` ([`FETCH`]). Any host on HTTPS (founder, 2026-11-09: Kai may reach
/// any website the user names): `hosts:any`, which the plan takes only on the
/// shell's own line (#760). Consent decides which host a call may name; the
/// kernel holds each call to that one host.
pub const SHELL_NET: &str = "proto:tcp,ports:443,hosts:any";
/// The `c>` prompt's compiler (ADR 0012 D2; P4 task 12): xcc's cc.wasm and the
/// sessions, on wasmi, holding no authority. Planned before the shell, which
/// calls it, and started on demand: the first `c>` entry's call starts it, so
/// it holds no memory before then. Its pages cover `ccserve::budget`: the
/// program, its stack, the compiler and one compile with its scratch tree, two sessions (the user's,
/// set aside while a model's program runs: P4 task 14) and the modules they
/// keep, and a `cc build` (P4 plan's 3,680 counted the heap alone).
pub const CC: &str = "cc start=demand caps=serve pages=11008 stack_pages=512 burst_ms=5000";
/// The `fetch` service (P5 task 12): apps' and the agent's HTTPS requests, each
/// on the caller's own `NetDest` moved in with the call. NET so the kernel lets
/// it receive one (it closes NET's own handle at once); room for a TLS client
/// and one 64 KiB body. A caller's line names it in `uses=`, after this line.
pub const FETCH: &str =
    "fetch start=demand caps=serve+net pages=4096 stack_pages=64 burst_ms=30000";
/// `fetch` in its send role (ADR 0002's `Hold`, founder 2026-11-16): the one
/// service that makes a POST, and it makes nothing else. `fetch` reads
/// `role=post` and then serves only a POST, while the [`FETCH`] line refuses
/// one. Only a shell line names `send`, in `uses=` and `routes=`, so no app's
/// line (comphost's) can reach it: the kernel routes only what a plan line
/// names. Started on demand, by the shell's first send.
pub const SEND: &str = "send program=fetch start=demand caps=serve+net pages=4096 stack_pages=64 burst_ms=30000 role=post";
/// The argument that puts `fetch` in its send role ([`SEND`]).
pub const SEND_ROLE: &str = "post";
/// The file system service (ADR 0004): the only holder of the `kai-data`
/// partition. Planned before the shell, and only when the disk has `kai-data`.
/// Its pages hold a 16 MiB block cache and kaifs's working state: the floor.
/// The kernel sizes the cache from the admission budget when it starts the
/// plan, to 16, 32 or 64 MiB, and sets `pages=` and `cache_mib=` to match
/// (`supervise::budget::size_fs`, #1036). `kai-fs 1`'s
/// minicbor decoder and the request paths outgrew the default 16-page stack,
/// as filecheck's and `pkg`'s did.
pub const FS: &str = "fs caps=serve+partition pages=8192 stack_pages=64 burst_ms=5000";

/// The search service (ADR 0013 §4), run by the built-in agent `index`: the
/// home folder (`files`), the `index` volume's root and the embedder's folder,
/// read only (`dir=index+embedder`), and one route, to llm, which carries the
/// `index` badge. No `netdest=` and no `state`, so it reaches neither the
/// network nor the `memory` volume. It serves `status` and `search 1`
/// queries, each with the caller's own `Dir` moved with it: only what that
/// `Dir` reaches is ranked or returned (S3c).
/// Its pages hold a keyword index, and only that in the shipped plan: mapping
/// the 639 MB embedder needs more, which admission refuses until the line
/// grants it, and indexing waits.
/// 80 MiB: the program at boot (about 2.5 MiB, `test=search-files`), and
/// searchcore's measured peak with a keyword index at its cap (#1949), about
/// 55 MiB above that, 20 MiB of it the index held, and a margin of about
/// 22 MiB, which covers the peaks searchcore's tests assert (`tests/peak.rs`).
/// The system plans it with `kai-data`, after `fs` ([`system::lines`]), and
/// the system's shell reaches it ([`SHELL_SYSTEM`]).
pub const INDEX: &str = "index program=search caps=files+call+serve uses=llm agent=index dir=index+embedder pages=20480 stack_pages=128 burst_ms=10000";
/// The update service (ADR 0008 §10): the only holder of the slots and the boot
/// record. `kaituf`'s JSON and `kai-fs 1`'s CBOR decoders recurse, hence the
/// larger stack, which counts within its pages with a 512 KiB root buffer and
/// two 128 KiB slot buffers. It is also the model channel (P4 task 10): it
/// serves the shell's model requests, asks `llm` for its health to judge a
/// model on trial, writes the model store (`dir=models`), and reads the signed
/// `models` role from the image's repository (`bootfiles=pkgrepo`).
pub const UPDATED: &str = "updated caps=update+serve+call uses=llm \
    dir=trust+updates+restart+models bootfiles=pkgrepo pages=2048 stack_pages=128 burst_ms=5000";
/// `updated`'s words in the system plan beyond [`UPDATED`]'s (P5 task 9): the
/// `NetDest` the model download reaches Hugging Face through, on 443, its
/// resolve host and its file storage under `cdn.hf.co`, which
/// `modelchan::fetch::HUGGING_FACE` narrows to the names under it, and the
/// repository's Pages host, which serves the signed chunk lists. A test boot
/// plans its own (`kernel/src/selftest/updated.rs`), since a line takes one `netdest=`.
pub const UPDATED_NET: &str =
    " netdest=proto:tcp,ports:443,hosts:huggingface.co+cdn.hf.co+dane1599d.github.io";
/// The live `notes` component, run by the shared `comphost` program, without its
/// arguments.
const NOTES_BASE: &str =
    "notes program=comphost caps=serve+component pages=8192 stack_pages=512 burst_ms=20000";
/// The live `notes` component starting on `version`, falling back to `fallback`
/// when that cannot start. Its arguments go to the host. Version 2 is built from
/// `components/notes`, which `:edit notes` edits; the boot manifest may name a
/// version committed in git instead (M9d).
pub fn notes(version: &str, fallback: Option<&str>) -> String {
    match fallback {
        Some(fallback) => format!("{NOTES_BASE} version={version} fallback={fallback}"),
        None => format!("{NOTES_BASE} version={version}"),
    }
}
/// The Files app (P4 task 5), `comphost` serving `files-window` with a route to
/// `desktop` for its window. It reads and changes files through effects the
/// shell runs; a case without the shell leaves them unanswered.
pub const FILES_WINDOW: &str = "files-window program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 version=1";
/// The System monitor (P4 task 9), `comphost` serving `monitor-window`: a route
/// to `desktop` for its window, and after it one to `llm`, which comphost asks
/// for `health` and for nothing else. comphost takes the second route to be llm's,
/// so the order in `uses=` is part of the line (a test in `supervise` pins it);
/// the name is the grant of `kai:system`, which no other line may carry. Planned
/// after `desktop` and `llm`.
pub const MONITOR_WINDOW: &str = "monitor-window program=comphost caps=serve+component+call uses=desktop+llm pages=8192 stack_pages=512 burst_ms=20000 version=1";
/// The model manager's window (P4 task 10), `comphost` serving `models-window`:
/// a route to `desktop` for its window, and after it one to `updated`, which
/// comphost asks for `models` and which answers this name nothing else. As for
/// the Monitor, the order in `uses=` is part of the line (a test in `supervise`
/// pins it), and the name is the grant of `kai:models`, which no other line may
/// carry. Planned after `desktop` and `updated`.
pub const MODELS_WINDOW: &str = "models-window program=comphost caps=serve+component+call uses=desktop+updated pages=8192 stack_pages=512 burst_ms=20000 version=1";
/// Probation ended by calls alone, so a test runs the same under KVM and TCG.
pub const CALLS_ONLY: &str = "probation_calls=3 probation_ms=0";
/// For the M9a test: version 1, with probation ended by calls alone, so the test
/// runs the same under KVM and TCG.
pub const NOTES_TEST: &str = "notes program=comphost caps=serve+component pages=8192 stack_pages=512 burst_ms=20000 version=1 probation_calls=3 probation_ms=0";
/// For the M9b test: version 2, with probation ended by calls alone.
pub const NOTES_EDIT_TEST: &str = "notes program=comphost caps=serve+component pages=8192 stack_pages=512 burst_ms=20000 version=2 probation_calls=3 probation_ms=0";
/// The edit service, planned only when the kernel has a build service. The
/// kernel appends `host=IP:PORT token=HEX`.
pub const EDIT_BASE: &str = "edit caps=serve+publish pages=2048 burst_ms=10000";
/// The editor app (P4 task 11), `comphost` serving the `editor` component with a
/// route to `desktop` for its window. The kernel gives `cap::EDIT` to the service
/// of this name and no other, so the name is the grant of `kai:edit`, which sends
/// the app's messages to the edit service (`EDIT_CALL`). Planned after `desktop`.
/// `fuel_call=20000000`: opening a file near the editor's 60 KiB limit takes about
/// 7.5 million fuel in one call (the default is 5 million; `editcore` reads the
/// file in a byte loop), with room for a longer one.
pub const EDITOR: &str = "editor program=comphost caps=serve+component+call+edit uses=desktop pages=8192 stack_pages=512 burst_ms=20000 version=1 fuel_call=20000000";

/// What starts a plan word only a test boot passes on: `test.agent=<file>`
/// on the shell's line, `test.boot` on `pkg`'s (row P3).
pub const TEST_WORD: &str = "test.";
/// The latency case's word on the shell's line (S13-1): each request to the
/// model logs where its time went in the shell before llm saw it.
pub const ACT_TIMES: &str = "test.act_times";

/// `args` as a service is started with them: its `test.` words only in a
/// test boot. The kernel applies it at SPAWN, so a plan line alone cannot
/// open a test path in a normal boot: the kernel's own test-boot flag must be
/// set too.
pub fn test_args(args: &str, test_boot: bool) -> String {
    let mut kept = String::new();
    for word in args
        .split(' ')
        .filter(|w| test_boot || !w.starts_with(TEST_WORD))
    {
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(word);
    }
    kept
}

#[cfg(test)]
mod tests {

    /// The search service reaches no network and no memory: its line has no
    /// `netdest=`, no `net` or `state` capability, and one route, to llm; its
    /// folders are the index and the embedder's.
    #[test]
    fn the_search_line_holds_no_netdest_and_no_memory_route() {
        let words: alloc::vec::Vec<&str> = INDEX.split_whitespace().collect();
        assert_eq!(words[..2], ["index", "program=search"]);
        assert!(
            !INDEX.contains("netdest") && !INDEX.contains("routes="),
            "{INDEX}"
        );
        let field = |key: &str| {
            words
                .iter()
                .find_map(|w| w.strip_prefix(key))
                .unwrap_or_default()
        };
        let caps: alloc::vec::Vec<&str> = field("caps=").split('+').collect();
        assert_eq!(caps, ["files", "call", "serve"]);
        assert_eq!(field("uses="), "llm");
        assert_eq!(field("dir="), "index+embedder");
        assert_eq!(field("agent="), "index");
    }
    /// Row P3: a `test.` word reaches a service only in a test boot, the rest
    /// always, in order.
    #[test]
    fn test_words_reach_a_service_only_in_a_test_boot() {
        let args = "restart=0 test.agent=agent-fixture.kaipkg routes=pkg test.boot";
        assert_eq!(super::test_args(args, true), args);
        assert_eq!(super::test_args(args, false), "restart=0 routes=pkg");
        assert_eq!(super::test_args("", false), "");
        assert_eq!(super::test_args("test.boot", false), "");
        // Only the prefix: a word that merely holds it stays.
        assert_eq!(super::test_args("x=test.y", false), "x=test.y");
    }

    use super::*;
    use alloc::vec::Vec;

    fn uses(line: &str) -> Vec<&str> {
        line.split_whitespace()
            .find_map(|w| w.strip_prefix("uses="))
            .map_or_else(Vec::new, |u| u.split('+').collect())
    }

    /// `cap::POLICY` is the person's: the scheduler's controls need it, and
    /// `fs` gives its holder the person's share of the space reserve
    /// (`PART_PEER_CAPS`). Every line the system and its apps plan, test lines
    /// included, carries it only if it is the shell's (named and running
    /// `shell`); `supervise` refuses it on any other line, a package's too.
    #[test]
    fn only_the_shells_line_carries_policy() {
        use alloc::string::String;
        let mut lines: Vec<String> = Vec::new();
        for files in [false, true] {
            lines.extend(super::system::plan("llm", files).lines().map(String::from));
            lines.extend(super::system::lines(files).into_iter().map(String::from));
        }
        lines.extend(SHELL_LINES.map(String::from));
        lines.extend(super::system::APPS.map(String::from));
        lines.extend(
            [
                CC,
                FETCH,
                SEND,
                FS,
                UPDATED,
                FILES_WINDOW,
                MONITOR_WINDOW,
                MODELS_WINDOW,
                NOTES_TEST,
                NOTES_EDIT_TEST,
                EDIT_BASE,
                EDITOR,
                super::system::DESKTOP,
                super::system::DESKTOP_PKG,
                super::system::PKG,
                super::system::NOTES_SAVED,
                super::system::EDITOR_APP,
                super::system::MODELS_APP,
            ]
            .map(String::from),
        );
        lines.push(notes("2", Some("1")));
        let mut shells = 0;
        for line in &lines {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap_or_default();
            let program = line
                .split_whitespace()
                .find_map(|w| w.strip_prefix("program="))
                .unwrap_or(name);
            let policy = line
                .split_whitespace()
                .filter_map(|w| w.strip_prefix("caps="))
                .flat_map(|caps| caps.split('+'))
                .any(|cap| cap == "policy");
            let shell = name == "shell" && program == "shell";
            assert_eq!(policy, shell, "{line}");
            shells += usize::from(shell);
        }
        assert!(shells >= SHELL_LINES.len(), "the walk missed shell lines");
    }

    /// The routes after the prefix are checked by name in `supervise`
    /// (`every_shell_lines_routes_are_named_in_order`).
    #[test]
    fn each_shell_line_starts_with_the_shells_fixed_routes() {
        let named = [
            (shell_route::LLM, "llm"),
            (shell_route::SUPERVISOR, "supervisor"),
            (shell_route::CC, "cc"),
            (shell_route::UPDATED, "updated"),
        ];
        for (index, name) in named {
            assert_eq!(SHELL_ROUTES[index], name);
        }
        for line in SHELL_LINES.into_iter().chain([system::SHELL_DESK_FILES]) {
            assert_eq!(uses(line)[..SHELL_ROUTES.len()], SHELL_ROUTES, "{line}");
        }
        // Every shell reaches `fetch` and then `send`, its last two routes, on
        // its own ceiling.
        for line in SHELL_LINES.into_iter().chain([system::SHELL_DESK_FILES]) {
            let uses = uses(line);
            assert_eq!(uses[uses.len() - 2..], ["fetch", "send"], "{line}");
            assert!(
                line.contains(" routes=") && line.contains("fetch+send "),
                "{line}"
            );
            assert!(line.contains(&format!(" netdest={SHELL_NET} ")), "{line}");
        }
        assert_eq!(uses(SHELL)[..SHELL_ROUTES.len()], SHELL_ROUTES);
        assert_eq!(uses(SHELL_FILES)[..SHELL_ROUTES.len()], SHELL_ROUTES);
        assert_eq!(named_route("fetch", "fetch"), Some(4));
        assert_eq!(named_route("fetch+send", "send"), Some(5));
    }

    #[test]
    fn updated_is_planned_just_before_the_shell() {
        let plan = with_updated(SHELL, " step=check");
        let lines: Vec<&str> = plan.lines().collect();
        assert_eq!(
            lines,
            [FETCH, SEND, format!("{UPDATED} step=check").as_str(), SHELL]
        );
        assert_eq!(uses(UPDATED), ["llm"]);
        assert_eq!(with_updated(SHELL_DESK, "").lines().nth(2), Some(UPDATED));
        let demand = with_updated(SHELL_DESK, ON_DEMAND);
        assert!(demand.lines().nth(2).unwrap().ends_with(" start=demand"));
    }

    /// The system's shell is the desktop shell with files and one route more, to
    /// `pkg` after `desktop`'s, word for word.
    #[test]
    fn the_desk_shell_with_build_is_the_desk_shell_with_files_and_a_route_to_pkg() {
        assert_eq!(
            SHELL_DESK_BUILD,
            SHELL_DESK_FILES
                .replacen("+desktop+fetch+send ", "+desktop+pkg+fetch+send ", 1)
                .replacen(
                    "routes=desktop+fetch+send ",
                    "routes=desktop+pkg+fetch+send ",
                    1
                )
                .as_str()
        );
        assert_eq!(named_route("desktop+pkg", "desktop"), Some(4));
        assert_eq!(named_route("desktop+pkg", "pkg"), Some(5));
    }

    /// The system's shell is [`SHELL_DESK_BUILD`] with one route more, to
    /// `index` after `pkg`'s, word for word.
    #[test]
    fn the_system_shell_is_the_build_shell_with_a_route_to_index() {
        assert_eq!(
            SHELL_SYSTEM,
            SHELL_DESK_BUILD
                .replacen("+pkg+fetch+send ", "+pkg+index+fetch+send ", 1)
                .replacen(
                    "routes=desktop+pkg+fetch+send ",
                    "routes=desktop+pkg+index+fetch+send ",
                    1
                )
                .as_str()
        );
        assert_eq!(named_route("desktop+pkg+index", "index"), Some(6));
    }

    #[test]
    fn the_desk_shell_with_files_is_the_desk_shell_with_two_caps_more() {
        assert_eq!(
            SHELL_DESK_FILES,
            SHELL_DESK
                .replacen("+script ", "+script+files+state ", 1)
                .as_str()
        );
    }
}

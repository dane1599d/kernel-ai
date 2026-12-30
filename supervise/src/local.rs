//! Apps built on this device. `pkg` holds them in its `local` repository, and
//! no plan line names them: they run on the plan's one `start=local` line
//! ([`Plan::local`]), whose shape is fixed ([`check_line`]). The supervisor
//! decides which app may run there ([`check_run_local`]), and the kernel holds
//! each start to its own copy of the line ([`Plan::grants`], [`Plan::fits`]).

use crate::*;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use kabi::cap;

/// The most apps that hold the line at once, stopped ones too.
pub const MAX_LOCAL: usize = 4;
/// The answer to an app whose name could pass for one of the system's.
pub const RESERVED: &str =
    "err that name is one of Kernel AI's own, or too close to one: give the app another name";
/// The answer to a name no package may have (`kabi::pkgname::RULE`).
pub const BAD_NAME: &str = "err an app's name is 2-12 of a-z, 0-9 and -, starting with a letter";
/// The answer to a name `cc` cannot build, though a package may have it: it
/// names the app's WIT world too (`livecore::manifest::kebab`).
pub const BAD_PART: &str =
    "err each part of an app's name between dashes starts with a letter: give the app another name";
/// The answer to one app more than [`MAX_LOCAL`].
pub const FULL: &str = "err this system runs at most 4 apps built here: remove one first";
/// The answer to a `run-local` of an app that stays closed ([`stays_down`]).
pub const STAYS_DOWN: &str = "err it was stopped or could not run, so it stays closed";

/// The system's own names a plan may not list, beside its built-in agents':
/// its programs, the product's, the desktop's "Ask Kai", each everyday name
/// `ui_open` takes for one of its apps (`agentabi::UI_OPEN`), and what a card
/// that asks for consent says, since `desktop` puts an app's name before its
/// window's own title.
const SYSTEM: [&str; 26] = [
    "agent",
    "allow",
    "askai",
    "commandline",
    "comphost",
    "consent",
    "console",
    "controlpanel",
    "edit",
    "fileexplorer",
    "filemanager",
    "goal",
    "kaios",
    "kernel",
    "kernelai",
    "permission",
    "preferences",
    "scriptrun",
    "security",
    "supervisor",
    "system",
    "taskmanager",
    "term",
    "texteditor",
    "update",
    "updater",
];

/// Whether `spec` is the one shape a `start=local` line may have: an app's
/// host with a window, and nothing else. Every other field is held to nothing,
/// so a right added to a line later is refused here until it is weighed. Its
/// name is no package's, so no app is called it.
pub(crate) fn check_line(spec: &ServiceSpec) -> Result<(), String> {
    let only = ServiceSpec {
        name: spec.name.clone(),
        program: "comphost".into(),
        args: String::new(),
        limits: Limits {
            caps: cap::SERVE | cap::COMPONENT | cap::CALL,
            ..spec.limits
        },
        uses: Vec::from(["desktop".to_string()]),
        dirs: Vec::new(),
        boot: None,
        netdest: None,
        llm_dest: false,
        agent: None,
        agent_pkg: false,
        net_mib: None,
        start: Start::Local,
        policy: spec.policy,
        unsupervised: false,
    };
    match *spec == only && !kabi::pkgname::is_valid(&spec.name) {
        true => Ok(()),
        false => Err(format!(
            "{}: a start=local line is program=comphost caps=serve+component+call uses=desktop, its limits and no more, under a name no package may have",
            spec.name
        )),
    }
}

/// `name` as a glance reads it: no dashes, letters that look alike made one,
/// no plural.
fn glance(name: &str) -> String {
    let folded: String = name
        .chars()
        .filter(|c| *c != '-')
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '3' => 'e',
            '4' => 'a',
            '5' => 's',
            other => other,
        })
        .collect();
    let folded = folded.replace("rn", "m").replace("vv", "w");
    let folded = folded.replace("cl", "d");
    match folded.strip_suffix('s') {
        Some(one) if one.len() > 2 => one.to_string(),
        _ => folded,
    }
}

/// Whether a word of `name` starts or ends with the product's, or its words
/// spell it: `kaii`, `my-ka1`, `k-ai`, and not `task-ai`.
fn says_kai(name: &str) -> bool {
    let name = name.replace('1', "i").replace('4', "a");
    let words: Vec<&str> = name.split('-').collect();
    (0..words.len()).any(|at| words[at].ends_with("kai") || words[at..].concat().starts_with("kai"))
}

/// Whether an app built here may be called `name`: a package's name that no
/// one could take for a `planned` service or its program, a system window, a
/// built-in agent, a goal or Kai, and no group of the OS's rows, which neither
/// `cc` nor the package store takes.
fn may_be_called<'a>(name: &str, planned: impl Iterator<Item = &'a ServiceSpec>) -> bool {
    let plain = |name: &'a str| name.strip_suffix("-window").unwrap_or(name);
    let own = planned
        .filter(|spec| spec.start != Start::Local)
        .flat_map(|spec| [plain(&spec.name), &spec.program])
        .chain(SYSTEM)
        .chain(kabi::handle::agent::BUILTIN.map(|(agent, ..)| agent))
        .map(glance)
        .collect::<Vec<_>>();
    // `notes-2`, `notes-app` and `notes2app` are read as Notes too.
    let tail = |c: char| c.is_ascii_digit() || c == '-';
    let short = name.trim_end_matches(tail);
    let short = short.strip_suffix("app").unwrap_or(short);
    let short = short.trim_end_matches(tail);
    kabi::pkgname::is_valid(name)
        && !agentabi::is_reserved(name)
        && !name.ends_with("-window")
        && !["goal-", "agent-"].iter().any(|own| name.starts_with(own))
        && ![name, short]
            .iter()
            .any(|name| says_kai(name) || own.contains(&glance(name)))
}

/// Where `pkg` may start app `name` from its `local` repository: the index of
/// the app already on the `start=local` line, or `None`: a new one there, if
/// the plan has that `line`. With the line it runs there or not at all: a
/// name on a `start=pkg` line is the repository's, whose rights are not an
/// app's built here. Only a plan without the line starts it on a `start=pkg`
/// line of its own name ([`check_run_name`]). A `run` that does not say
/// `local` never gets here, so a repository's package never runs on the line.
/// With no name: whether any app built here could run.
pub fn check_run_local(
    name: &str,
    line: bool,
    services: &[(&ServiceSpec, Option<u64>)],
    caller: u64,
) -> Result<Option<usize>, &'static str> {
    match check_run_name(name, services, caller) {
        Err(NOT_PLANNED) => {}
        Ok(_) | Err(NOT_FROM_PKG) if line => return Err(RESERVED),
        checked => return checked.map(Some),
    }
    let at = services.iter().position(|(spec, _)| spec.name == name);
    let apps = services.iter().filter(|(s, _)| s.start == Start::Local);
    match line {
        _ if at.is_some() => Ok(at),
        false => Err(NOT_PLANNED),
        true if name.is_empty() => Ok(None),
        true if !kabi::pkgname::is_valid(name) => Err(BAD_NAME),
        true if !may_be_called(name, services.iter().map(|(spec, _)| *spec)) => Err(RESERVED),
        true if !livecore::manifest::kebab(name) => Err(BAD_PART),
        true if apps.count() >= MAX_LOCAL => Err(FULL),
        true => Ok(None),
    }
}

/// Whether an app that is down stays down when `pkg` names `version` for it.
/// `pkg` names every installed app after each change to one of them, and that
/// must not open one the person stopped, or that gave up or found no memory:
/// an app built here starts by itself only on a version new to it.
pub fn stays_down(spec: &ServiceSpec, record: &Record, version: &str) -> bool {
    spec.start == Start::Local && record.version.as_deref() == Some(version)
}

/// Whether a `withdraw` of `version` ends the app: the version it is on, and
/// for an app built here any other too, since an older one whose own withdraw
/// failed runs on.
pub fn withdraws(spec: &ServiceSpec, record: &Record, version: &str) -> bool {
    let on = record.version.as_deref();
    on == Some(version) || (on.is_some() && spec.start == Start::Local)
}

/// `may-run-local [<name>]`: [`check_run_local`]'s answer, `ok` or why not,
/// asked before an app is built, and before it is installed. Starts nothing.
pub const MAY_RUN_LOCAL: &str = "may-run-local";

pub fn parse_may_run_local(text: &str) -> Option<&str> {
    let name = text.strip_prefix(MAY_RUN_LOCAL)?;
    match name.strip_prefix(' ') {
        Some(name) if valid_name(name) => Some(name),
        None if name.is_empty() => Some(name),
        _ => None,
    }
}

impl Plan {
    /// The app `name` as the supervisor runs it on the `start=local` line.
    pub fn local_app(line: &ServiceSpec, name: &str) -> ServiceSpec {
        ServiceSpec {
            name: name.to_string(),
            ..line.clone()
        }
    }

    /// After a supervisor died: the apps its saved `records` had on the line,
    /// under names it could still have.
    pub fn restore_local(&mut self, records: &[Record]) {
        let Some(line) = &self.local else { return };
        for record in records.iter().filter(|r| r.version.is_some()) {
            let listed = self.services.iter().any(|s| s.name == record.name);
            if !listed && may_be_called(&record.name, self.services.iter()) {
                self.services.push(Self::local_app(line, &record.name));
            }
        }
    }

    /// What a service no line names may have, `name` running `program`: with a
    /// `start=local` line, that line's route under a name an app may take, or
    /// it does not start; without one, no routes at all.
    pub(crate) fn unlisted(&self, name: &str, program: &str) -> Result<Grants, String> {
        match &self.local {
            None => Ok(Grants::default()),
            Some(line) if program == line.program && may_be_called(name, self.services.iter()) => {
                Ok(Grants {
                    uses: line.uses.clone(),
                    ..Grants::default()
                })
            }
            Some(_) => Err(format!("{name}: no plan line runs {program} by that name")),
        }
    }

    /// Whether `limits` are the `start=local` line's own, for a service no
    /// other line names: such an app gets no more pages, time or capabilities.
    pub fn fits(&self, name: &str, limits: &Limits) -> bool {
        self.local.as_ref().is_none_or(|line| {
            line.limits == *limits || self.services.iter().any(|s| s.name == name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "on-this-device program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 start=local";
    const PKG: u64 = 11;

    fn plan() -> Plan {
        parse_plan(&kabi::plan::system::plan("llm caps=serve+net+model", true))
    }

    /// The shipped plan's services as the supervisor holds them, `pkg` running,
    /// with `apps` on the line.
    fn held(plan: &Plan, apps: &[&str]) -> Vec<ServiceSpec> {
        let line = plan.local.as_ref().unwrap();
        let apps = apps.iter().map(|name| Plan::local_app(line, name));
        plan.services.iter().cloned().chain(apps).collect()
    }

    fn asked(
        name: &str,
        specs: &[ServiceSpec],
        caller: u64,
    ) -> Result<Option<usize>, &'static str> {
        let pid = |spec: &ServiceSpec| (spec.name == "pkg").then_some(PKG);
        let held: Vec<_> = specs.iter().map(|spec| (spec, pid(spec))).collect();
        check_run_local(name, true, &held, caller)
    }

    #[test]
    fn the_shipped_line_gives_a_window_and_nothing_else() {
        let plan = plan();
        assert_eq!(plan.errors, Vec::<String>::new());
        let limits = plan.local.as_ref().unwrap().limits;
        assert_eq!(
            limits,
            Limits {
                max_pages: 8192,
                max_burst_ms: 20_000,
                caps: cap::SERVE | cap::COMPONENT | cap::CALL,
                stack_pages: 512,
            }
        );
        let grants = Grants {
            uses: Vec::from(["desktop".to_string()]),
            ..Grants::default()
        };
        assert_eq!(plan.grants("shopping", "comphost"), Ok(grants));
        assert!(plan.fits("shopping", &limits));
    }

    #[test]
    fn a_line_with_any_other_right_is_refused() {
        let line = |line: &str| parse_plan(&format!("pkg\ndesktop\nllm\nfs\n{line}"));
        assert!(line(LINE).local.is_some());
        for (from, to) in [
            ("on-this-device", "shopping"),
            ("program=comphost ", ""),
            ("+call", "+call+net"),
            ("+call", "+call+edit"),
            ("uses=desktop", "uses=desktop+llm"),
            ("uses=desktop", "uses=pkg"),
            ("uses=desktop ", ""),
            (" start", " dir=apps start"),
            (" start", " version=1 start"),
            (" start", " bootfiles=pkgrepo start"),
            (" start", " netdest=proto:tcp,hosts:example.org start"),
        ] {
            let wider = line(&LINE.replacen(from, to, 1));
            assert!(wider.local.is_none() && !wider.errors.is_empty(), "{to}");
        }
        let two = line(&format!("{LINE}\n{}", LINE.replacen("on-", "in-", 1)));
        assert_eq!(
            (two.local.unwrap().name.as_str(), two.errors.len()),
            ("on-this-device", 1)
        );
    }

    /// The kernel's own check: a name, program or limit the line does not give
    /// never starts, whatever the supervisor asks.
    #[test]
    fn the_kernel_starts_no_unlisted_service_wider_than_the_line() {
        let plan = plan();
        let limits = plan.local.as_ref().unwrap().limits;
        for (name, program) in [
            ("shopping", "fetch"),
            ("shopping", "shopping"),
            ("notes", "comphost"),
            ("goals", "comphost"),
            ("on-this-device", "comphost"),
        ] {
            assert!(plan.grants(name, program).is_err(), "{name} {program}");
        }
        for wider in [
            Limits {
                max_pages: limits.max_pages + 1,
                ..limits
            },
            Limits {
                max_burst_ms: limits.max_burst_ms + 1,
                ..limits
            },
            Limits {
                stack_pages: limits.stack_pages + 1,
                ..limits
            },
            Limits {
                caps: limits.caps | cap::EDIT,
                ..limits
            },
        ] {
            assert!(!plan.fits("shopping", &wider), "{wider:?}");
            assert!(plan.fits("notes-window", &wider), "its own line decides");
        }
        // A plan without the line starts such a service with no route, as before.
        let without = parse_plan("pkg\ndesktop");
        assert_eq!(
            without.grants("shopping", "comphost"),
            Ok(Grants::default())
        );
        assert!(without.fits("shopping", &limits));
    }

    #[test]
    fn a_name_that_could_pass_for_the_systems_is_refused() {
        let plan = plan();
        let held = held(&plan, &["timer"]);
        for name in [
            "shell",
            "she11",
            "notes",
            "note",
            "notes-2",
            "notes-app",
            "notesapp",
            "notes2app",
            "notes-2-app",
            "n0tes",
            "notes-window",
            "editor",
            "ed1tor",
            "eclitor",
            "models",
            "desktop",
            "desk-top",
            "clesktop",
            "term",
            "terminal",
            "terrninal",
            "kai",
            "kai-timer",
            "kaii",
            "kaiapp",
            "ka12",
            "ask-kai",
            "ask-ai",
            "my-kai-app",
            "k-ai",
            "k-ai-timer",
            "goal",
            "goal-1",
            "goals",
            "index",
            "search",
            "maint",
            "agent-x",
            "comphost",
            "kernel",
            "kernel-ai",
            "kaios",
            "update",
            "updates",
            "updater",
            "consent",
            "permission",
            "security",
            "allow",
            "memory",
            "media",
            "browser",
            "power",
            "set",
        ] {
            assert_eq!(asked(name, &held, PKG), Err(RESERVED), "{name}");
        }
        for name in ["my-2048", "top-10", "to--do", "todo-"] {
            assert_eq!(asked(name, &held, PKG), Err(BAD_PART), "{name}");
        }
        for name in ["Timer", "a", "toolongforapp", "to do", "on-this-device"] {
            assert_eq!(asked(name, &held, PKG), Err(BAD_NAME), "{name}");
        }
        assert!(BAD_NAME.ends_with(kabi::pkgname::RULE));
        for name in [
            "shopping",
            "timer2",
            "index-cards",
            "note-taker",
            "clock",
            "kalender",
            "whatsapp",
            "goalie",
            "task-ai",
            "book-ai",
            "talk-ai",
            "my2048",
        ] {
            assert_eq!(asked(name, &held, PKG), Ok(None), "{name}");
        }
        assert_eq!(asked("timer", &held, PKG), Ok(Some(held.len() - 1)));
    }

    /// Its rights are another line's: only a `withdraw`, or a plan that has no
    /// line for apps built here, finds the app there.
    #[test]
    fn a_name_on_a_packages_own_line_is_refused_beside_the_line() {
        let shipped = kabi::plan::system::plan("llm caps=serve+net+model", true);
        let own = "weather program=comphost caps=serve+component start=pkg";
        let plan = parse_plan(&format!("{shipped}\n{own}"));
        assert_eq!(plan.errors, Vec::<String>::new());
        let held = held(&plan, &[]);
        assert_eq!(asked("weather", &held, PKG), Err(RESERVED));
        let at = held.iter().position(|s| s.name == "weather");
        let pid = |spec: &ServiceSpec| (spec.name == "pkg").then_some(PKG);
        let held: Vec<_> = held.iter().map(|spec| (spec, pid(spec))).collect();
        assert_eq!(check_run_local("weather", false, &held, PKG), Ok(at));
        assert!(at.is_some());
    }

    #[test]
    fn a_repositorys_package_never_runs_on_the_line() {
        let plan = plan();
        let specs = held(&plan, &["shopping"]);
        let held: Vec<_> = specs
            .iter()
            .map(|spec| (spec, (spec.name == "pkg").then_some(PKG)))
            .collect();
        // Not even under the name of an app that runs there.
        for name in ["shopping", "weather"] {
            let run = Run {
                name,
                version: "p-0123456789ab",
                agent: None,
            };
            assert_eq!(check_run(run, &held, PKG), Err(NOT_PLANNED), "{name}");
        }
        // And only pkg may say that a package is local's.
        assert!(check_run_local("weather", true, &held, PKG + 1).is_err());
        assert_eq!(
            Run::parse("run-local shopping version=p-0123456789ab"),
            None
        );
    }

    #[test]
    fn one_app_too_many_is_refused_and_a_new_version_of_one_is_not() {
        let plan = plan();
        let three = held(&plan, &["one", "two", "three"]);
        assert_eq!(asked("four", &three, PKG), Ok(None));
        let full = held(&plan, &["one", "two", "three", "four"]);
        assert_eq!(asked("five", &full, PKG), Err(FULL));
        assert_eq!(asked("four", &full, PKG), Ok(Some(full.len() - 1)));
        assert_eq!(asked("", &full, PKG), Ok(None), "some app can run here");
        assert!(FULL.contains(&format!("at most {MAX_LOCAL} apps")));
    }

    #[test]
    fn only_an_app_built_here_stays_down_or_ends_whatever_its_version() {
        let plan = plan();
        let app = Plan::local_app(plan.local.as_ref().unwrap(), "shopping");
        let other = ServiceSpec {
            start: Start::Pkg,
            ..app.clone()
        };
        let (old, new) = ("p-000000000001", "p-000000000002");
        let on = |version: Option<&str>| Record {
            version: version.map(String::from),
            stopped: true,
            ..Record::new("shopping")
        };
        // Another app's install names it again; a new version of it opens it.
        assert!(stays_down(&app, &on(Some(old)), old));
        assert!(!stays_down(&app, &on(Some(old)), new));
        assert!(!stays_down(&app, &on(None), new));
        assert!(!stays_down(&other, &on(Some(old)), old));
        // A remove of the new version ends an old one that would not end.
        assert!(withdraws(&app, &on(Some(old)), new));
        assert!(!withdraws(&other, &on(Some(old)), new));
        assert!(withdraws(&other, &on(Some(old)), old));
        assert!(!withdraws(&app, &on(None), new));
    }

    #[test]
    fn a_restarted_supervisor_has_its_apps_back() {
        let mut plan = plan();
        let listed = plan.services.len();
        let record = |name: &str, version: Option<&str>| Record {
            version: version.map(String::from),
            ..Record::new(name)
        };
        let version = Some("p-0123456789ab");
        plan.restore_local(&[
            record("shopping", version),
            record("ended", None),
            record("notes", version),
            record("fs", version),
        ]);
        let names: Vec<_> = plan.services[listed..].iter().map(|s| &s.name).collect();
        assert_eq!(names, ["shopping"]);
        assert_eq!(plan.services[listed].start, Start::Local);
    }
}

//! What the shell says it can do, held to the plan the OS ships
//! (`kabi::plan::system`): a group of rows whose service that plan does not
//! run is refused with why, before a card or a model round.

use super::*;
use crate::planned::{NO_APPS, NO_GOALS, NO_PACKAGES};
use supervise::{Plan, check_run_local, parse_plan};

/// The plan line each of the pack's row groups works through. A new group
/// fails [`no_group_is_offered_without_its_service`] until it is here.
const NEEDS: &[(&str, &str)] = &[
    ("component", "supervisor"),
    ("pkg", "pkg"),
    ("files", "fs"),
    ("file_edits", "fs"),
    ("ui", "desktop"),
    ("appearance", "desktop"),
    ("models", "updated"),
    ("apps", LOCAL_APPS),
    ("net", "fetch"),
    ("goal", "goals"),
    ("memory", "fs"),
    ("agent", "llm"),
];
/// The word of the line apps built here run on.
const LOCAL_APPS: &str = "start=local";

/// A host that knows its plan and nothing else.
struct Planned {
    plan: String,
    calls: RefCell<VecDeque<Call>>,
    /// Rounds the model was asked to write something.
    written: Cell<u32>,
    /// Whether the supervisor answers.
    answers: Cell<bool>,
    /// The apps Kai built that are installed.
    apps: Vec<&'static str>,
}

impl Host for Planned {
    fn now_ns(&self) -> u64 {
        0
    }
    fn interrupted(&self) -> bool {
        false
    }
    fn heap_bytes(&self) -> u64 {
        0
    }
    fn metrics(&self) -> Result<Metrics, kabi::Error> {
        Ok(Metrics::empty())
    }
    fn set_policy(&self, _: u64) -> Result<(), kabi::Error> {
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<String, String> {
        Err(String::from("no"))
    }
    fn script(&self, _: &ScriptRequest) -> Result<Answer, AnswerError> {
        self.written.set(self.written.get() + 1);
        Err(AnswerError::Unavailable(String::from("no")))
    }
    fn act(&self, _: &ActRequest) -> Result<Call, ActError> {
        let call = self.calls.borrow_mut().pop_front();
        call.ok_or_else(|| ActError::Unavailable(String::from("no")))
    }
    fn audit(&self, _: &str) {}
    fn fs_read(&self, _: FsRead) -> Result<String, String> {
        Ok(String::new())
    }
    /// As the supervisor lists them: every line but the shell's and llm's, and
    /// the apps built here.
    fn services(&self) -> Result<Vec<crate::targets::Service>, String> {
        if !self.answers.get() {
            return Err(String::from("the supervisor did not answer"));
        }
        let names = self.plan.lines().filter_map(|l| l.split(' ').next());
        let listed = names.filter(|name| !matches!(*name, "shell" | "llm"));
        Ok(listed
            .chain(self.apps.iter().copied())
            .map(|name| crate::targets::Service {
                name: String::from(name),
                pid: 0,
                stopped: false,
            })
            .collect())
    }
    /// As `pkg` answers `opens`, by the supervisor's rule on this plan, and
    /// the next version of anything.
    fn pkg(&self, request: &str) -> Result<String, String> {
        let Some(name) = request.strip_prefix("opens") else {
            return Ok(String::from("0.0.1"));
        };
        let mut plan = parse_plan(&self.plan);
        if let Some(line) = &plan.local {
            let apps = self.apps.iter().map(|app| Plan::local_app(line, app));
            plan.services.extend(apps);
        }
        let pid = |name: &str| (name == "pkg").then_some(1);
        let held: Vec<_> = plan.services.iter().map(|s| (s, pid(&s.name))).collect();
        let answer = check_run_local(name.trim(), plan.local.is_some(), &held, 1);
        Ok(match answer {
            Ok(_) => String::from("yes"),
            Err(supervise::NOT_PLANNED) => String::from("no"),
            Err(why) => why.replacen("err", "no", 1),
        })
    }
    fn agent_quota(&self, _: &str) -> Result<String, String> {
        Ok(String::from(
            "goals background 0 none idle\nindex background 0 none idle",
        ))
    }
}

fn has(line: &str, word: &str) -> bool {
    line.split(' ').any(|w| w == word)
}

/// The shipped plan on a disk with `kai-data`, or without, and `more` lines.
fn planned(files: bool, more: &str) -> (Rc<Planned>, Shell) {
    with_apps(files, more, &[])
}

/// [`planned`], with these of Kai's apps installed.
fn with_apps(files: bool, more: &str, apps: &[&'static str]) -> (Rc<Planned>, Shell) {
    let plan = kabi::plan::system::plan("llm", files);
    on_plan(format!("{plan}{more}"), apps)
}

fn on_plan(plan: String, apps: &[&'static str]) -> (Rc<Planned>, Shell) {
    let host = Rc::new(Planned {
        plan,
        calls: RefCell::default(),
        written: Cell::new(0),
        answers: Cell::new(true),
        apps: apps.to_vec(),
    });
    let shell = Shell::new(host.clone(), crate::DEFAULT_CONFIG);
    (host, shell)
}

/// Says `line`, which the model answers with `call`.
fn said(host: &Planned, shell: &mut Shell, line: &str, call: Call) -> Reply {
    host.calls.borrow_mut().push_back(call);
    shell.eval(line)
}

fn untouched(host: &Planned, shell: &mut Shell, what: &str) {
    assert!(shell.pending.is_none(), "{what} asked");
    assert!(shell.clarifying.is_none(), "{what} asked");
    assert_eq!(host.written.get(), 0, "{what} spent a model round");
    let log = shell.log.entries();
    let done = log.filter(|e| e.state == crate::actlog::State::Done);
    assert_eq!(done.count(), 0, "{what} is recorded as done");
}

#[test]
fn no_group_is_offered_without_its_service() {
    let plan = kabi::plan::system::plan("llm", true);
    for (group, rows) in llmproto::pack::INDEX {
        let (_, need) = NEEDS
            .iter()
            .find(|(name, _)| name == group)
            .unwrap_or_else(|| panic!("add the service {group} needs to NEEDS"));
        let runs = match *need {
            "supervisor" => true,
            LOCAL_APPS => plan.lines().any(|l| has(l, LOCAL_APPS)),
            name => plan.lines().any(|l| l.split(' ').next() == Some(name)),
        };
        if runs {
            continue;
        }
        for row in *rows {
            let (host, mut shell) = planned(true, "");
            let call = Call {
                name: String::from(*row),
                arguments: serde_json::Map::new(),
            };
            let reply = said(&host, &mut shell, "please do it for me now", call);
            let text = reply.text.to_lowercase();
            assert!(
                !reply.ok && text.contains("this version of kernel ai"),
                "{row} without {need}: {reply:?}"
            );
            untouched(&host, &mut shell, row);
        }
    }
}

fn goal() -> Call {
    llmproto::act::parse(
        r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#,
    )
    .unwrap()
}

fn app() -> Call {
    llmproto::act::parse(
        r#"{"name":"app_build","arguments":{"name":"timer","request":"a countdown timer"}}"#,
    )
    .unwrap()
}

const GOAL_LINE: &str = "keep tidying the files in notes/q3 for the next two hours";
const APP_LINE: &str = "make me a countdown timer app";

/// The same lines ask, or build, once the plan holds what they need: only the
/// plan decides.
#[test]
fn a_goal_and_an_app_work_once_the_plan_runs_their_service() {
    for files in [true, false] {
        let (host, mut shell) = planned(files, "");
        let reply = said(&host, &mut shell, GOAL_LINE, goal());
        assert_eq!(reply, Reply::err(NO_GOALS), "files={files}");
        assert_eq!(
            shell.eval("goal_answer 1 yes"),
            Reply::err(NO_GOALS),
            "files={files}"
        );
        untouched(&host, &mut shell, "the shipped plan");
        assert_eq!(shell.eval("undo"), Reply::err("nothing to undo"));
    }
    let (host, mut shell) = planned(true, "\ngoals start=demand");
    let reply = said(&host, &mut shell, GOAL_LINE, goal());
    assert!(reply.to_wire().starts_with("menu "), "{reply:?}");
    // The shipped plan opens an app Kai builds, where there is a disk for it.
    let (host, mut shell) = planned(true, "");
    said(&host, &mut shell, APP_LINE, app());
    assert!(
        host.written.get() > 0,
        "the model was not asked to write it"
    );
    let (host, mut shell) = planned(false, "");
    let reply = said(&host, &mut shell, APP_LINE, app());
    assert_eq!(reply, Reply::err(NO_APPS));
    untouched(&host, &mut shell, "a plan with no disk");
}

/// A name of the system's, or one app too many, is said before the model
/// writes anything, in words the person can act on; a new version of an app
/// that is installed is neither.
#[test]
fn an_app_that_could_not_open_is_refused_with_what_to_do() {
    let apps = ["one", "two", "three", "timer"];
    for (more, apps, why) in [
        (
            "\ntimers start=demand",
            &apps[..0],
            "give the app another name",
        ),
        ("", &["one", "two", "three", "four"][..], "remove one first"),
    ] {
        let (host, mut shell) = with_apps(true, more, apps);
        let reply = said(&host, &mut shell, APP_LINE, app());
        assert!(!reply.ok && reply.text.contains(why), "{reply:?}");
        assert!(reply.text.starts_with("timer: "), "{reply:?}");
        untouched(&host, &mut shell, why);
    }
    let (host, mut shell) = with_apps(true, "", &apps);
    said(&host, &mut shell, APP_LINE, app());
    assert!(host.written.get() > 0, "timer's next version was refused");
}

/// A name `cc` and the package store would refuse is said first too: no round
/// of the model's could mend it.
#[test]
fn a_name_that_cannot_be_built_is_refused_before_the_model_writes() {
    for name in ["memory", "my-2048"] {
        let (host, mut shell) = planned(true, "");
        let mut call = app();
        call.arguments.insert("name".into(), name.into());
        let reply = said(&host, &mut shell, "make me a game to play", call);
        assert!(
            !reply.ok
                && reply.text.starts_with(&format!("{name}: "))
                && reply.text.ends_with("give the app another name"),
            "{reply:?}"
        );
        untouched(&host, &mut shell, name);
    }
}

/// A name no app may have gets the rule for one, not a word on what this
/// version cannot do, and a placeholder for a name gets the question.
#[test]
fn a_bad_name_is_answered_with_the_rule_and_a_placeholder_with_a_question() {
    let build = |files, name: &str| {
        let (host, mut shell) = planned(files, "");
        let mut call = app();
        call.arguments.insert("name".into(), name.into());
        let reply = said(&host, &mut shell, "make me an app for my shopping", call);
        assert_eq!(host.written.get(), 0, "{name} spent a model round");
        reply
    };
    let rule = "an app's name is 2-12 of a-z, 0-9 and -, starting with a letter";
    for name in ["shopping-list", "todo_list", "To Do"] {
        assert_eq!(build(true, name), Reply::err(format!("{name}: {rule}")));
        assert_eq!(build(false, name), Reply::err(NO_APPS), "{name}");
    }
    let asked = build(true, "app_name");
    assert!(
        asked.ok && asked.text.starts_with("Which name?"),
        "{asked:?}"
    );
}

/// "open console" is the Terminal, so no app Kai builds may be called that.
#[test]
fn no_app_takes_an_everyday_name_of_the_systems_apps() {
    let (host, _) = planned(true, "");
    let aliases = agentabi::UI_OPEN.args.iter().flat_map(|arg| arg.aliases);
    for (alias, app) in aliases {
        for name in [alias.replace(' ', "-"), alias.replace(' ', "")] {
            let answer = host.pkg(&format!("opens {name}")).unwrap();
            assert!(answer.starts_with("no "), "{name}, {app}: {answer}");
        }
    }
}

/// What Kai offers as a choice it does not then refuse.
#[test]
fn a_choice_that_never_works_is_not_offered() {
    let options = r#"["set a goal","install a package","build an app","show the files"]"#;
    let question =
        format!(r#"{{"name":"clarify","arguments":{{"question":"Which?","options":{options}}}}}"#);
    let asked = |files| {
        let (host, mut shell) = planned(files, "");
        let call = llmproto::act::parse(&question).unwrap();
        said(&host, &mut shell, "sort this out somehow", call).text
    };
    assert_eq!(asked(true), "Which? (build an app, show the files)");
    assert_eq!(asked(false), "Which? (show the files)");
}

#[test]
fn the_goals_agent_is_listed_only_where_goals_run() {
    for (more, shown) in [("", false), ("\ngoals start=demand", true)] {
        let (host, mut shell) = planned(true, more);
        let call = llmproto::act::parse(r#"{"name":"agent_list","arguments":{}}"#).unwrap();
        let reply = said(&host, &mut shell, "which agents are running", call);
        assert!(reply.text.contains("index "), "{reply:?}");
        assert_eq!(reply.text.contains("goals "), shown, "{reply:?}");
    }
}

/// An app Kai built before the last one, or before a restart, is not said to
/// need another build while it is open; a service's name is no app's.
#[test]
fn an_app_that_is_open_is_installed_already() {
    let (host, mut shell) = with_apps(true, "", &["timer"]);
    let again = shell.eval("install timer");
    let said = "timer is installed already: `remove timer` takes it out";
    assert_eq!(again, Reply::err(said));
    let uses = shell.eval("show uses timer").text;
    assert!(uses.contains("until Kai builds another app"), "{uses}");
    for line in ["install fs", "install clock"] {
        let reply = shell.eval(line);
        assert!(!reply.ok && !reply.text.contains("already"), "{reply:?}");
    }
    untouched(&host, &mut shell, "an app that is open");
}

/// An agent's own line lists it before it is installed, on the shipped plan
/// and on one with no line for the apps Kai builds.
#[test]
fn a_packaged_agent_not_yet_installed_is_not_said_to_be() {
    let agent =
        "helper program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg";
    let shipped = kabi::plan::system::plan("llm", true);
    let kept = shipped.lines().filter(|l| !has(l, LOCAL_APPS));
    let without = kept.collect::<Vec<_>>().join("\n");
    for plan in [shipped, without] {
        let (host, mut shell) = on_plan(format!("{plan}\n{agent}"), &[]);
        let listed = host.services().unwrap();
        assert!(listed.iter().any(|service| service.name == "helper"));
        let reply = shell.eval("install helper");
        assert!(!reply.text.contains("already"), "{reply:?}");
    }
}

/// With no data disk there is no `pkg` to ask, and the refusal is the plain one.
#[test]
fn an_install_with_no_disk_speaks_of_packages_only() {
    let (host, mut shell) = planned(false, "");
    for line in ["install weather", "remove weather"] {
        assert_eq!(shell.eval(line), Reply::err(NO_PACKAGES), "{line}");
    }
    untouched(&host, &mut shell, "a system with no disk");
}

/// A system that cannot be asked promises nothing either.
#[test]
fn no_answer_from_the_supervisor_is_not_a_yes() {
    let (host, mut shell) = planned(true, "\ngoals start=demand");
    host.answers.set(false);
    let reply = said(&host, &mut shell, GOAL_LINE, goal());
    assert!(
        !reply.ok && reply.text.contains("could not check"),
        "{reply:?}"
    );
    untouched(&host, &mut shell, "an unanswered check");
}

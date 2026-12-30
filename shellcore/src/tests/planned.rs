//! What the shell says it can do, held to the plan the OS ships
//! (`kabi::plan::system`): a group of rows whose service that plan does not
//! run is refused with why, before a card or a model round.

use super::*;
use crate::planned::{NO_APPS, NO_GOALS};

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
    ("apps", FROM_PKG),
    ("net", "fetch"),
    ("goal", "goals"),
    ("memory", "fs"),
    ("agent", "llm"),
];
/// The word of a line that runs an app `pkg` installed.
const FROM_PKG: &str = "start=pkg";

/// A host that knows its plan and nothing else.
struct Planned {
    plan: String,
    calls: RefCell<VecDeque<Call>>,
    /// Rounds the model was asked to write something.
    written: Cell<u32>,
    /// Whether the supervisor answers.
    answers: Cell<bool>,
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
    /// As the supervisor lists them: every line but the shell's and llm's.
    fn services(&self) -> Result<Vec<crate::targets::Service>, String> {
        if !self.answers.get() {
            return Err(String::from("the supervisor did not answer"));
        }
        let names = self.plan.lines().filter_map(|l| l.split(' ').next());
        let listed = names.filter(|name| !matches!(*name, "shell" | "llm"));
        Ok(listed
            .map(|name| crate::targets::Service {
                name: String::from(name),
                pid: 0,
                stopped: false,
            })
            .collect())
    }
    /// As `pkg` answers `opens`, and the next version of anything.
    fn pkg(&self, request: &str) -> Result<String, String> {
        let Some(name) = request.strip_prefix("opens ") else {
            return Ok(String::from("0.0.1"));
        };
        let from_pkg = |l: &str| l.starts_with(&format!("{name} ")) && has(l, FROM_PKG);
        let yes = self.plan.lines().any(from_pkg);
        Ok(String::from(if yes { "yes" } else { "no" }))
    }
}

fn has(line: &str, word: &str) -> bool {
    line.split(' ').any(|w| w == word)
}

/// The shipped plan on a disk with `kai-data`, or without, and `more` lines.
fn planned(files: bool, more: &str) -> (Rc<Planned>, Shell) {
    let host = Rc::new(Planned {
        plan: format!("{}{more}", kabi::plan::system::plan("llm", files)),
        calls: RefCell::default(),
        written: Cell::new(0),
        answers: Cell::new(true),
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
            FROM_PKG => plan.lines().any(|l| has(l, FROM_PKG)),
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
        let reply = said(&host, &mut shell, APP_LINE, app());
        assert_eq!(reply, Reply::err(NO_APPS), "files={files}");
        assert_eq!(
            shell.eval("goal_answer 1 yes"),
            Reply::err(NO_GOALS),
            "files={files}"
        );
        untouched(&host, &mut shell, "the shipped plan");
        assert_eq!(shell.eval("undo"), Reply::err("nothing to undo"));
    }
    let (host, mut shell) = planned(true, "\ngoals start=demand\ntimer start=pkg");
    let reply = said(&host, &mut shell, GOAL_LINE, goal());
    assert!(reply.to_wire().starts_with("menu "), "{reply:?}");
    said(&host, &mut shell, APP_LINE, app());
    assert!(
        host.written.get() > 0,
        "the model was not asked to write it"
    );
    // A line that runs the image's own version opens no built app.
    let (host, mut shell) = planned(true, "\ntimer start=demand");
    let reply = said(&host, &mut shell, APP_LINE, app());
    assert_eq!(reply, Reply::err(NO_APPS));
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

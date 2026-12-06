//! The agent's window rows on the shell's side (ADR 0005 §6, P3 task 10): what
//! the shell asks `desktop` for ([`Host::ui`]), the window list read back, the
//! State line's `app`, `window` and `windows`, and view-then-act's second
//! round.
//!
//! The second round: a call to `ui_view` is a read whose answer the model needs
//! to finish the request, so the shell reads the view and asks the model once
//! more with it (`llmproto::act::Read`). The view is `Data` (ADR 0002 D6): the
//! call that comes back is decided under a `Content("ui")` control, so a change
//! it makes asks, and it gets no third round.

use crate::state::State;
use crate::undo::{self, Inverse, Name, Refused};
use crate::{Host, Reply, Shell};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use llmproto::act::{ActError, ActRequest, Call, Read};
use serde_json::Value;

/// One request to `desktop`, or (`Open`) to the app itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiCall {
    Windows,
    View(String),
    /// Opens `app`: its first request starts it and it opens its window. The
    /// answer is `opened w5` for a new window, or `focused w3 w1` when the
    /// app's window was open already and only took focus (from `w1`).
    /// `person` is true for the person's own line (`open notes`, the Apps
    /// sheet): the window takes the keys as a click would give them (`ui
    /// activate`), a private one too, and no outline. Any other open (a model's,
    /// a script's, a goal's) is the agent's: it gets the outline (`ui focus`),
    /// a private window is refused, and so is any window after a takeover.
    Open {
        app: String,
        arg: Option<String>,
        person: bool,
    },
    Focus(String),
    /// Puts keyboard focus back where `ui_focus` found it: `w2`, `panel`, `none`.
    Refocus(String),
    Close(String),
    /// Whether `node` is in the window's latest view and takes `action`,
    /// before the call goes to consent: `Err("unknown node; view w3 first")`
    /// for a node no view showed.
    Check {
        window: String,
        node: String,
        action: u32,
    },
    /// `action` is the bit number of `surfabi::tree::action`.
    Act {
        window: String,
        node: String,
        action: u32,
        value: String,
    },
}

/// An open window as `ui_windows` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub id: String,
    pub app: String,
    pub title: String,
    pub focused: bool,
}

/// `desktop`'s window list, one line a window: `w3\tnotes\tNotes\t1`.
pub fn parse_windows(text: &str) -> Result<Vec<Window>, String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[..] {
                [id, app, title, focused @ ("0" | "1")] if id.starts_with('w') => Ok(Window {
                    id: id.to_string(),
                    app: app.to_string(),
                    title: title.to_string(),
                    focused: focused == "1",
                }),
                _ => Err(format!("desktop's window list has a bad line: {line}")),
            }
        })
        .collect()
}

/// The State line's window fields from `desktop`'s list, front to back.
pub fn state_of(windows: &[Window], base: State) -> State {
    let focused = windows.iter().find(|w| w.focused);
    State {
        app: focused.map(|w| app_of(&w.app).into()),
        window: focused.map(|w| w.title.clone()),
        windows: windows.iter().map(|w| app_of(&w.app).into()).collect(),
        ..base
    }
}

/// `app` as `ui_open` may name it: a service name's characters and length
/// (`kabi::event::valid_name`, `kabi::MAX_NAME`), so it cannot carry a second
/// request into the
/// supervisor's `app-call <app>\n<request>`.
pub fn app_name(app: &str) -> Result<&str, String> {
    match kabi::event::valid_name(app) && app.len() <= kabi::MAX_NAME {
        true => Ok(app),
        false => Err(format!("{app:?} is not an app's name")),
    }
}

/// The package an app's everyday name means, by `ui_open`'s `app` aliases
/// ("file manager" is `files`), or `app` as it is.
pub fn canonical(app: &str) -> &str {
    let aliases = agentabi::UI_OPEN
        .args
        .iter()
        .find(|arg| arg.name == "app")
        .map_or(&[][..], |arg| arg.aliases);
    aliases
        .iter()
        .find(|(written, _)| written.eq_ignore_ascii_case(app.trim()))
        .map_or(app, |(_, means)| means)
}

/// [`canonical`], except that an app the host runs or installed under that
/// very name keeps it: a package called `console` is not the terminal.
pub fn canonical_on<'a>(host: &dyn crate::Host, app: &'a str) -> &'a str {
    let named = app.trim();
    let real = host.services().is_ok_and(|services| {
        services
            .iter()
            .any(|s| app_of(&s.name).eq_ignore_ascii_case(named))
    });
    match real {
        true => named,
        false => canonical(app),
    }
}

/// The name the agent knows an app's window by: a `<pkg>-window` service is
/// `<pkg>`'s window (`notes-window` is Notes'), so `ui_open("notes")`, the
/// State line and a window's name all say `notes`.
pub fn app_of(service: &str) -> &str {
    service.strip_suffix("-window").unwrap_or(service)
}

/// `ui_act`'s action word as `surfabi`'s bit number.
pub fn action_bit(action: &str) -> Result<u32, String> {
    agentabi::ui_action_bit(action)
        .ok_or_else(|| format!("{action} is not an action a control takes"))
}

/// What the first round's call comes to: the call to execute, and whether it
/// was decided after reading a view.
pub(crate) enum Round {
    /// Nothing was read: execute it as it came.
    First(Call),
    /// The call the model made after reading a view or a refusal.
    Second(Call),
    /// A read failed, or no call came after it: this is the reply.
    Failed(Reply),
}

/// Reads the model may make before it acts: a view, and a refusal that says
/// to view first (a `ui_act` on a node no view showed). One view at most.
const MAX_READS: usize = 2;

impl Shell {
    /// `open <app>`, a line that names one app and nothing else (what the
    /// panel's Apps sheet sends): Kai's own `ui_open` call, made by code with
    /// no model, through the one door ([`Shell::execute`]) at the tier Kai's
    /// would get. A longer line ("open notes and add milk"), or a name that is
    /// no app the system has ("open garage", a file, a port), is the model's.
    pub(crate) fn open_line(&mut self, input: &str) -> Option<Reply> {
        if self.scope.contains("open") {
            return None;
        }
        let app = input.strip_prefix("open ")?.trim();
        if app.is_empty() || app.contains(char::is_whitespace) {
            return None;
        }
        app_name(app).ok()?;
        if !self.has_app(app) {
            return None;
        }
        let mut arguments = serde_json::Map::new();
        arguments.insert(String::from("app"), Value::String(String::from(app)));
        let call = Call {
            name: String::from("ui_open"),
            arguments,
        };
        let id = self.take_id();
        self.host.audit(&format!(
            "request {id}: {input:?}, opened by code with no model"
        ));
        self.person_line = true;
        let reply = self.execute(id, input, &call).reply;
        self.person_line = false;
        // As a model request would on the next line: the running apps' rows
        // are loaded, the one just opened included, so Settings and the
        // grants see them (app-settings, on #885).
        let _ = crate::apps::wire(self.host.as_ref());
        Some(reply)
    }

    /// Whether `app` is an app the system has: a service the supervisor runs
    /// as its `<app>-window`, or by that name unless the supervisor says it is
    /// no app (`crate::apps::is_app`): the image's built-ins and installed
    /// packages are apps; the shell, llm and the other services are not, so
    /// "open shell" is the model's. Without the list, none is: the model
    /// decides.
    fn has_app(&self, app: &str) -> bool {
        let window = format!("{app}-window");
        let Ok(services) = self.host.services() else {
            return false;
        };
        if services
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&window))
        {
            return true;
        }
        services
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(app))
            .is_some_and(|s| crate::apps::is_app(self.host.as_ref(), s))
    }

    /// `call`, or the call the model makes with what it read in front of it: a
    /// view it asked for, or `desktop`'s refusal of a node it guessed, which says
    /// which window to view first (the module's note).
    pub(crate) fn second_round(&mut self, id: u64, asked: &ActRequest, call: Call) -> Round {
        let (mut call, mut reads, mut viewed) = (call, 0, false);
        loop {
            let data = match call.name.as_str() {
                "ui_view" if viewed => {
                    return Round::Failed(Reply::err(
                        "I looked at the window once; say what to do in it",
                    ));
                }
                "ui_view" => match self.read_view(&call) {
                    Ok(view) => {
                        viewed = true;
                        view
                    }
                    Err(reply) => return Round::Failed(reply),
                },
                "ui_act" => match self.unknown_node(&call) {
                    Some(refusal) if reads == MAX_READS => {
                        return Round::Failed(Reply::err(refusal));
                    }
                    Some(refusal) => refusal,
                    None if reads == 0 => return Round::First(call),
                    None => return Round::Second(call),
                },
                _ if reads == 0 => return Round::First(call),
                // These do not go through a row's consent, so what was read
                // could steer them past it: after a read only rows, `say` and
                // `clarify` come.
                "script" | "undo" => {
                    return Round::Failed(Reply::err(format!(
                        "after looking at a window I act only in it; ask for {} on its own",
                        call.name
                    )));
                }
                _ => return Round::Second(call),
            };
            if reads == MAX_READS {
                return Round::Failed(Reply::err(
                    "I looked at the window once; say what to do in it",
                ));
            }
            reads += 1;
            self.host.audit(&format!(
                "request {id}: {} read for round {}",
                call.name,
                reads + 1
            ));
            let again = ActRequest {
                read: Some(Read {
                    call: call.text(),
                    data,
                }),
                ..asked.clone()
            };
            let host = Rc::clone(&self.host);
            call = match host.act_serving(&again, &mut |waiting| self.serve_waiting(waiting)) {
                Ok(next) => {
                    // A memory row's arguments may hold a memory's words.
                    let called = match crate::memrows::scrubbed(&next.name) {
                        Some(row) => String::from(row),
                        None => next.text(),
                    };
                    self.host
                        .audit(&format!("request {id}: then the model called {called}"));
                    next
                }
                Err(error @ (ActError::Local(_) | ActError::CutOff | ActError::NotACall)) => {
                    return Round::Failed(Reply::err(format!(
                        "the model gave no call after reading the window: {}",
                        error.describe()
                    )));
                }
                Err(ActError::Unavailable(why)) => return Round::Failed(Reply::err(why)),
                Err(ActError::Stopped) => {
                    return Round::Failed(Reply::err(String::from("stopped")));
                }
            };
        }
    }

    /// The view `call` (a `ui_view`) asks for, or why there is none.
    fn read_view(&self, call: &Call) -> Result<String, Reply> {
        let window = text(call, "window");
        self.host
            .ui(&UiCall::View(window.into()))
            .map_err(|why| Reply::err(format!("I could not look at {window}: {why}")))
    }

    /// `desktop`'s refusal of `call` (a `ui_act`) when its node is in no view
    /// of the window: "unknown node; view w3 first". `None` when the node is
    /// known, or when only the act itself can say (no desktop, a bad action):
    /// the call then goes on to consent as it came.
    fn unknown_node(&self, call: &Call) -> Option<String> {
        let check = UiCall::Check {
            window: text(call, "window").into(),
            node: text(call, "node").into(),
            action: action_bit(text(call, "action")).ok()?,
        };
        match self.host.ui(&check) {
            Err(why) if why.starts_with("unknown node") => Some(why),
            _ => None,
        }
    }
}

fn text<'a>(call: &'a Call, name: &str) -> &'a str {
    call.arguments
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// What `ui_open` answers for a window it opened as `id`: `opened w5`, or, when
/// `desktop` would not give it the keys (a private window, a run the person
/// took over), `opened w5 without the keys: <why>`. The window is on the desk
/// either way, so it is a change that `undo` can close.
pub fn opened_text(id: &str, keys: Result<(), String>) -> String {
    match keys {
        Ok(()) => format!("opened {id}"),
        Err(why) => format!("opened {id} without the keys: {why}"),
    }
}

/// What undoes a `ui_open` that answered `answer` for `app`: closing the
/// window it opened (the words after it, [`opened_text`]'s reason, say only why
/// it has no keys), or, when it only focused a window the user had, putting
/// focus back. `None` for an answer that says neither.
pub(crate) fn opened(answer: &str, app: &str) -> Option<Inverse> {
    let mut words = answer.split(' ');
    match (words.next()?, words.next()?, words.next()) {
        ("opened", window, _) => Some(Inverse::Reclose {
            window: Name::new(window)?,
            app: Name::new(app)?,
        }),
        ("focused", window, Some(before)) if words.next().is_none() => Some(Inverse::Refocus {
            to: Name::new(before)?,
            from: Name::new(window)?,
        }),
        _ => None,
    }
}

/// Puts back a window change (`undo`): what it did and its redo, or why not.
/// Closing a window the agent opened asks first unless `anyway`: the user may
/// have worked in it since.
pub(crate) fn revert(
    host: &dyn Host,
    inverse: Inverse,
    anyway: bool,
) -> Result<(String, Inverse), Refused> {
    match inverse {
        Inverse::Refocus { to, from } => host
            .ui(&UiCall::Refocus(to.as_str().into()))
            .map(|_| {
                let text = format!("focus back on {}", to.as_str());
                (text, Inverse::Refocus { to: from, from: to })
            })
            .map_err(Refused::Failed),
        Inverse::Reopen(app) => {
            let open = UiCall::Open {
                app: app.as_str().into(),
                arg: None,
                person: false,
            };
            let answer = host.ui(&open).map_err(Refused::Failed)?;
            let redo = opened(&answer, app.as_str()).unwrap_or(undo::reverse(inverse));
            Ok((format!("{} opened again", app.as_str()), redo))
        }
        Inverse::Reclose { .. } if !anyway => Err(Refused::Moved(String::from(
            "open, and it may hold unsaved work",
        ))),
        Inverse::Reclose { window, app } => host
            .ui(&UiCall::Close(window.as_str().into()))
            .map(|_| {
                (
                    format!("{} closed again", app.as_str()),
                    Inverse::Reopen(app),
                )
            })
            .map_err(Refused::Failed),
        _ => Err(Refused::Failed(String::from("it is not a window change"))),
    }
}

/// The host's `ui`, the default for a host with no desktop.
pub(crate) fn no_desktop() -> Result<String, String> {
    Err(String::from("there is no desktop here"))
}

/// What `host` says the open windows are.
pub fn windows(host: &dyn Host) -> Result<Vec<Window>, String> {
    parse_windows(&host.ui(&UiCall::Windows)?)
}

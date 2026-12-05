//! The Settings app's `kai:settings@0.1.0` requests, answered by the shell
//! (P4 task 7, A-core's half). comphost forwards a request with the kernel's
//! name for the app that sent it, and with `user` true only when a real key or
//! click started the call (never the agent's `ui_act`). Only the Settings app
//! may ask. Reads answer at once; a change needs `user`, runs as its typed
//! command does, and is logged as the user's click (`consent=user-click:settings`),
//! so `undo` puts it back. The grammar is exact, and every argument is
//! untrusted: a verb not listed, a name out of shape or a number with a sign is
//! refused.
//!
//! Keep-running (the founder's per-app toggle, 2026-10-28): the shell keeps the
//! apps that must not nap in `/system/state/keep`, replays them to the
//! supervisor at boot as `keep <app> on`, and a change sends `keep <app> on|off`.

use crate::actlog::{Change, Entry, Form, State};
use crate::paging;
use crate::tiers::Tier;
use crate::undo::{Inverse, Name};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use bootslot::window;
use livecore::actions::MAX_EFFECT_ROWS;

/// The app that holds the settings grant.
pub const SETTINGS_APP: &str = "settings-window";
/// The longest request (`kai:settings`' own bound).
pub const MAX_REQUEST: usize = 512;
/// The longest app or profile name.
const MAX_NAME: usize = 24;
/// The longest answer desktop's `kai:settings` wire carries; past it the
/// Settings app gets an error, never a cut answer. A copy of
/// `deskcore::settings_wire::MAX_ANSWER` (shellcore does not depend on
/// deskcore); the shell binary, which has both, checks they agree.
pub const MAX_ANSWER: usize = 4096;
// `grants` alone and `grants <app>` each fit one answer at their worst.
const _: () = assert!(crate::apps::MAX_LOADS * (MAX_NAME + 1) <= MAX_ANSWER);
const _: () = assert!(
    MAX_EFFECT_ROWS * (MAX_NAME + 1 + livecore::actions::MAX_NAME + 1 + "withheld".len() + 1)
        <= MAX_ANSWER
);
/// At most this many apps kept running.
const MAX_KEPT: usize = 64;
// `file appearance` and `file apps` each fit one answer at their worst.
const _: () = assert!(look::appearance::MAX_BYTES <= MAX_ANSWER);
const _: () = assert!(KEEP_HEADER.len() + MAX_KEPT * (MAX_NAME + 1) < MAX_ANSWER);
/// The services that are the system's, not apps that nap.
const SYSTEM: &[&str] = &[
    "shell",
    "supervisor",
    "llm",
    "fs",
    "desktop",
    "pkg",
    "updated",
    "edit",
    "build",
    "scriptrun",
    "powerbox",
];
/// The consent a Settings change is logged with.
const CLICK: &str = "user-click:settings";
/// The first line of `/system/state/keep`.
const KEEP_HEADER: &str = "kai-keep 1";
/// How often a saved kept app the supervisor could not reach is tried again.
const KEEP_RETRY_NS: u64 = 500_000_000;
/// How long after boot it is tried before it is audited and dropped.
pub const KEEP_RETRY_FOR_NS: u64 = 30_000_000_000;

/// Saved kept apps waiting to be told to the supervisor again.
#[derive(Default)]
pub(crate) struct KeepWaiting {
    apps: Vec<String>,
    next_ns: u64,
    until_ns: u64,
}

/// The supervisor's refusal for an app it runs that does not serve yet; any
/// other refusal is final.
fn not_serving_yet(why: &str) -> bool {
    why.starts_with("cannot reach ")
}

impl KeepWaiting {
    fn wait(&mut self, app: String, now: u64) {
        if self.apps.is_empty() {
            self.next_ns = now + KEEP_RETRY_NS;
            self.until_ns = now + KEEP_RETRY_FOR_NS;
        }
        self.apps.push(app);
    }

    fn due(&self, now: u64) -> bool {
        !self.apps.is_empty() && now >= self.next_ns
    }

    /// The user's own change to `app` wins over the saved one.
    fn forget(&mut self, app: &str) {
        self.apps.retain(|a| a != app);
    }
}

/// Whether a `kai:settings` request changes anything, so it needs a key or a
/// click, and waits for a line the model is answering
/// ([`crate::waiting`]); the rest only read.
pub(crate) fn is_change(request: &str) -> bool {
    let verb = request.split_once(' ').map_or(request, |(verb, _)| verb);
    matches!(
        verb,
        "appearance-set"
            | "profile-set"
            | "rules-remove"
            | "grants-revoke"
            | "grants-restore"
            | "net-revoke"
            | "keep-running"
            | "restart-window"
            | "memory-edit"
            | "memory-forget"
            | "memory-forget-all"
            | "memory-proposals"
    )
}

impl Shell {
    /// Answers a `kai:settings` request from app `app`: the answer's text, or
    /// why not.
    pub fn settings(&mut self, app: &str, request: &str, user: bool) -> Result<String, String> {
        self.forget_unknown();
        let after = self.log.last_id();
        let answered = self.settings_answer(app, request, user);
        // A change whose Commit `fs` gave no answer to is not told as made.
        match (answered, self.unknown_since(after)) {
            (Ok(text), Some(why)) => Ok(format!("{text}; {}", self.unknown_note(after, &why))),
            (answered, _) => answered,
        }
    }

    fn settings_answer(&mut self, app: &str, request: &str, user: bool) -> Result<String, String> {
        if app != SETTINGS_APP {
            return Err(String::from("only the Settings app asks for settings"));
        }
        if request.len() > MAX_REQUEST || request.chars().any(char::is_control) {
            return Err(String::from("not a settings request"));
        }
        let (verb, rest) = request.split_once(' ').unwrap_or((request, ""));
        if is_change(request) && !user {
            return Err(String::from("a change needs a key or a click"));
        }
        let logged = format!("settings: {request}");
        match (verb, rest) {
            ("rules", skip) if skip.is_empty() || paging::skip_of(skip).is_some() => {
                Ok(paging::page(
                    &paging::lines_of(&self.rules_lines()),
                    paging::skip_of(skip).unwrap_or(0),
                ))
            }
            // What each app's effects may call: its declared rows, each allowed
            // or withheld (P4 task 7). Built-in imports and its own storage are
            // not rows, so they are not listed or revocable in v0.1.
            ("grants", "") => Ok(self.granted_apps()),
            ("grants", name) if valid_name(name) => Ok(self.grant_lines(name)),
            ("grants-revoke" | "grants-restore", rest) => {
                let (name, row) = rest
                    .split_once(' ')
                    .ok_or_else(|| format!("{verb} takes an app and a row"))?;
                self.grant_by_click(&logged, name, row, verb == "grants-revoke")
            }
            // The hosts each app may reach, and their revoke (P5 task 13).
            ("net", skip) if skip.is_empty() || paging::skip_of(skip).is_some() => {
                self.net_lines().map(|all| {
                    paging::page(&paging::lines_of(&all), paging::skip_of(skip).unwrap_or(0))
                })
            }
            ("net-revoke", which) => self.net_revoke_by_click(&logged, which),
            // What Kernel AI remembers (agents M3, `crate::memsettings`): the
            // request's own words are never logged.
            ("memories", skip) if skip.is_empty() || paging::skip_of(skip).is_some() => {
                self.settings_memories(paging::skip_of(skip).unwrap_or(0))
            }
            ("memory-edit", rest) => self.settings_memory_edit(rest),
            ("memory-forget", which) => self.settings_memory_forget(which),
            ("memory-forget-all", "") => self.settings_memory_forget_all(),
            ("memory-proposals", on) => self.settings_memory_proposals(&logged, on),
            ("about", "") => Ok(about()),
            ("profiles", "") => Ok(self.profile_lines()),
            ("apps", "") => self.app_names().map(|names| names.join("\n")),
            ("file", area) => self.settings_file(area),
            ("profile-set", name) if valid_name(name) => self
                .profile_set_by_click(&logged, name)
                .map(|was| match was.split_once("; ") {
                    Some((was, note)) => format!("profile {name} (was {was}); {note}"),
                    None => format!("profile {name} (was {was})"),
                }),
            ("rules-remove", which) if valid_rule(which) => {
                let reply = match which.starts_with('S') {
                    true => {
                        let mut reply = self.remove_instruction(&logged, which);
                        // Its entry is saved now, not with the next line.
                        if reply.ok {
                            let id = self.log.last_id();
                            if let Some(why) = self.save_log_told(id) {
                                reply = Reply::ok(format!(
                                    "{}; {}",
                                    reply.text,
                                    Shell::unlanded_note(id, &why)
                                ));
                            }
                        }
                        reply
                    }
                    false => self.remove_rule(which),
                };
                answer(reply)
            }
            ("keep-running", rest) => {
                let (word, name) = rest.split_once(' ').unwrap_or((rest, ""));
                let on = match word {
                    "on" => true,
                    "off" => false,
                    _ => return Err(String::from("keep-running is on or off, then an app")),
                };
                if !valid_name(name) {
                    return Err(String::from("not an app name"));
                }
                self.keep_running(&logged, name, on)
            }
            ("appearance-set", rest) => {
                let (setting, value) = rest
                    .split_once(' ')
                    .ok_or_else(|| String::from("appearance-set takes a setting and a value"))?;
                self.appearance_by_click(&logged, setting, value)
            }
            ("restart-window", rest) => {
                let wanted = match rest.split_once(' ') {
                    None if rest == "off" => None,
                    Some((start, end)) => Some(
                        start
                            .parse()
                            .ok()
                            .zip(end.parse().ok())
                            .and_then(|(start, end)| window::window(start, end))
                            .ok_or_else(|| {
                                String::from("a restart window is two different minutes of a day")
                            })?,
                    ),
                    None => {
                        return Err(String::from(
                            "restart-window takes a start and an end, or off",
                        ));
                    }
                };
                self.restart_window(&logged, wanted)
            }
            _ => Err(String::from("not a settings request")),
        }
    }

    /// `rules` for the app: one line a rule, `#<n> ...` or `S<n> ...`; none is
    /// an empty answer.
    fn rules_lines(&self) -> String {
        match self.rules.is_empty() && self.standing.rules().is_empty() {
            true => String::new(),
            false => self.list_rules(),
        }
    }

    /// The apps that can nap: every service the supervisor runs that is not
    /// the system's.
    fn app_names(&self) -> Result<Vec<String>, String> {
        let services = self.host.services()?;
        Ok(services
            .into_iter()
            .map(|s| s.name)
            .filter(|name| !SYSTEM.contains(&name.as_str()))
            .collect())
    }

    fn profile_set_by_click(&mut self, request: &str, name: &str) -> Result<String, String> {
        let id = self.next_id;
        self.next_id += 1;
        let logged = crate::profiles::Logged {
            form: Form::Call,
            consent: String::from(CLICK),
            request,
        };
        let (was, _) = self.switch_profile(id, name, logged)?;
        // The click's entry is saved now, not with the next line: a restart
        // before then would lose it, and an unanswered Commit says so.
        Ok(match self.save_log_told(id) {
            Some(why) => format!("{was}; {}", Shell::unlanded_note(id, &why)),
            None => was,
        })
    }

    /// `appearance-set`: the `appearance_set` row's change, from a click, with
    /// its undo; the row's words. `look` refuses a setting or value it does not
    /// take, and that refusal is the answer.
    fn appearance_by_click(
        &mut self,
        request: &str,
        setting: &str,
        value: &str,
    ) -> Result<String, String> {
        let (change, words) = crate::appearance::changed(self.host.as_ref(), setting, value)?;
        let id = self.next_id;
        self.next_id += 1;
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(CLICK),
            state: State::Done,
            request: String::from(request),
            script: format!("appearance_set(\"{setting}\", \"{value}\")"),
            outcome: words.clone(),
            changes: alloc::vec![change],
        });
        let text = words;
        if let Some(why) = self.save_log_told(id) {
            return Ok(format!("{text}; {}", Shell::unlanded_note(id, &why)));
        }
        Ok(text)
    }

    /// The restart window saved for `updated`; none for no file or one out of
    /// shape, which `updated` reads as none too. An error when it could not be
    /// read: that is not "off", and a click must not be answered as if it were.
    fn saved_window(&self) -> Result<Option<(u16, u16)>, String> {
        let read = self.host.restart_read().map_err(|why| {
            format!("the saved restart window could not be read, so it is not changed: {why}")
        })?;
        Ok(read.and_then(|text| window::restart_window(&text)))
    }

    /// `restart-window`: saves the window `updated` restarts into a staged
    /// release within, or none (`off`, the default: only the user's
    /// "restart"), and logs the click. `off` is the way back, so it has no undo.
    fn restart_window(
        &mut self,
        request: &str,
        wanted: Option<(u16, u16)>,
    ) -> Result<String, String> {
        let was = self.saved_window()?;
        if was == wanted {
            return Ok(format!("restart window {} already", span(wanted)));
        }
        self.host.restart_write(&restart_text(wanted))?;
        let outcome = format!("restart window {}", span(wanted));
        let id = self.next_id;
        self.next_id += 1;
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(CLICK),
            state: State::Done,
            request: String::from(request),
            script: format!("restart_window(\"{}\")", span(wanted)),
            outcome: outcome.clone(),
            changes: alloc::vec![Change {
                action: String::from("restart_window"),
                owner: String::from("updated"),
                res: String::from("restart window"),
                before: span(was),
                after: span(wanted),
                inverse: None,
            }],
        });
        let text = outcome;
        if let Some(why) = self.save_log_told(id) {
            return Ok(format!("{text}; {}", Shell::unlanded_note(id, &why)));
        }
        Ok(text)
    }

    /// Keeps app `name` running (`on`) or lets it nap: the supervisor is told,
    /// the list is saved, and the change is logged with its undo.
    fn keep_running(&mut self, request: &str, name: &str, on: bool) -> Result<String, String> {
        if !self.app_names()?.iter().any(|app| app == name) {
            return Err(format!("{name} is no app that can nap"));
        }
        // An app still waiting at boot is kept as far as Settings shows: turning
        // it off is a change, and must stop the retry.
        let was = self.saved_keep().iter().any(|app| app == name);
        if was == on {
            return Ok(format!("{name} keep-running is {} already", word(on)));
        }
        let note = self.set_keep(name, on)?;
        let app = Name::new(name).ok_or_else(|| String::from("not an app name"))?;
        let id = self.next_id;
        self.next_id += 1;
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(CLICK),
            state: State::Done,
            request: String::from(request),
            script: format!("app_keep_running(\"{name}\", {on})"),
            outcome: format!("{name} keep-running {}", word(on)),
            changes: alloc::vec![Change {
                action: String::from("app_keep_running"),
                owner: String::from("supervisor"),
                res: format!("keep-running {name}"),
                before: String::from(word(was)),
                after: String::from(word(on)),
                inverse: Some(Inverse::Keep { app, on: was }),
            }],
        });
        let text = format!("{name} keep-running {}{note}", word(on));
        if let Some(why) = self.save_log_told(id) {
            return Ok(format!("{text}; {}", Shell::unlanded_note(id, &why)));
        }
        Ok(text)
    }

    /// `grants` alone: the apps whose packages declare effect rows, one a line,
    /// for Settings to ask `grants <app>` of each. Every app's rows at once
    /// would outgrow one answer; at most [`crate::apps::MAX_LOADS`] names fit.
    /// Both forms list only apps whose rows are loaded: an installed app shows
    /// once it has loaded.
    fn granted_apps(&self) -> String {
        let Some(apps) = self.host.apps() else {
            return String::new();
        };
        let apps = apps.borrow();
        let names: Vec<&str> = apps
            .rows
            .apps()
            .filter(|app| !apps.rows.effects_of(app).is_empty())
            .collect();
        names.join("\n")
    }

    /// `grants <app>`: one line a declared effect row, `<app>\t<row>\tallowed`
    /// or `withheld`; at most [`MAX_EFFECT_ROWS`] lines, so one answer holds it.
    fn grant_lines(&self, app: &str) -> String {
        crate::apps::load_app(self.host.as_ref(), app);
        let host = self.host.as_ref();
        let Some(apps) = host.apps() else {
            return String::new();
        };
        let allowed = crate::grants::allowed(host, app);
        let lines: Vec<String> = apps
            .borrow()
            .rows
            .effects_of(app)
            .iter()
            .map(|row| {
                let state = match allowed.contains(row) {
                    true => "allowed",
                    false => "withheld",
                };
                format!("{app}\t{row}\t{state}")
            })
            .collect();
        lines.join("\n")
    }

    /// `grants-revoke` or `grants-restore` from a click: `row` withheld from
    /// `name`'s effects or given back, logged as the user's click with its
    /// undo. Revoking takes only a row the app declares.
    fn grant_by_click(
        &mut self,
        request: &str,
        name: &str,
        row: &str,
        withhold: bool,
    ) -> Result<String, String> {
        // The names first: nothing changes, and nothing is logged, for a pair
        // the log and its undo could not hold.
        let named = valid_name(name) && crate::grants::valid_row(row);
        let (true, Some(app), Some(row_name)) = (named, Name::new(name), Name::new(row)) else {
            return Err(String::from("not an app and a row"));
        };
        let host = self.host.as_ref();
        let changed = match withhold {
            true => crate::grants::revoke(host, name, row)?,
            false => crate::grants::set(host, name, row, false)?,
        };
        let (was, now) = match withhold {
            true => ("allowed", "withheld"),
            false => ("withheld", "allowed"),
        };
        if !changed {
            return Ok(format!("{name} {row} is {now} already"));
        }
        let action = if withhold {
            "grant_revoke"
        } else {
            "grant_restore"
        };
        let id = self.next_id;
        self.next_id += 1;
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(CLICK),
            state: State::Done,
            request: String::from(request),
            script: format!("{action}(\"{name}\", \"{row}\")"),
            outcome: format!("{name} {row} {now}"),
            changes: alloc::vec![Change {
                action: String::from(action),
                owner: String::from("shell"),
                res: format!("{name}'s effects calling {row}"),
                before: String::from(was),
                after: String::from(now),
                inverse: Some(Inverse::Grant {
                    app,
                    row: row_name,
                    withheld: !withhold,
                }),
            }],
        });
        let text = format!("{name} {row} {now}");
        if let Some(why) = self.save_log_told(id) {
            return Ok(format!("{text}; {}", Shell::unlanded_note(id, &why)));
        }
        Ok(text)
    }

    /// `file <area>`: a settings page's saved state, in its one format, for the
    /// Settings app to decode. Empty is "nothing saved", which the app shows as
    /// the defaults.
    /// - `appearance`: the `kai-appearance 1` text as it is saved; text past
    ///   its bound is refused, not cut.
    /// - `apps`: the keep-running list in force, with apps still waiting at
    ///   boot, as `kai-keep 1` text (a list on disk out of shape was set aside
    ///   at start, so none is kept).
    /// - `updates`: the restart window in force as `kai-updates 1` text, or
    ///   empty for none (a saved file out of shape is none, as for `updated`).
    /// - `memory`: whether Kai's memory proposals are on, as `kai-memprefs 1`
    ///   text ([`crate::memprefs`]).
    fn settings_file(&self, area: &str) -> Result<String, String> {
        match area {
            "appearance" => match self.host.appearance_read()? {
                Some(text) if text.len() > look::appearance::MAX_BYTES => {
                    Err(String::from("the saved appearance is out of shape"))
                }
                saved => Ok(saved.unwrap_or_default()),
            },
            "apps" => match self.saved_keep() {
                saved if saved.is_empty() => Ok(String::new()),
                saved => Ok(keep_text(&saved)),
            },
            "memory" => Ok(self.memprefs_file()),
            "updates" => Ok(match self.saved_window()? {
                Some(w) => restart_text(Some(w)),
                None => String::new(),
            }),
            _ => Err(String::from("not a settings file")),
        }
    }

    /// The kept apps, with those still waiting at boot: they stay saved, and
    /// Settings shows them kept.
    fn saved_keep(&self) -> Vec<String> {
        self.keep
            .iter()
            .chain(&self.keep_waiting.apps)
            .cloned()
            .collect()
    }

    /// Tells the supervisor and saves the list: `name` kept running or not.
    /// What to add to the answer: nothing, or that the app took the switch
    /// without answering, so it may have taken effect. The supervisor then
    /// keeps its record as asked, and so does this list, so the two agree and
    /// a later switch is still sent (#1164's second review).
    pub(crate) fn set_keep(&mut self, name: &str, on: bool) -> Result<&'static str, String> {
        let saved = self.saved_keep();
        if on && !saved.iter().any(|app| app == name) && saved.len() >= MAX_KEPT {
            return Err(format!("at most {MAX_KEPT} apps are kept running"));
        }
        let note = match self.host.keep_running(name, on) {
            Ok(()) => "",
            Err(why) if kabi::live::app_call_unanswered(&why) => {
                "; the app took it without answering, so it may have taken effect"
            }
            // Off for an app still waiting at boot: the supervisor set its
            // record back when it could not reach the app, so it is off there
            // already; only this list is left to change.
            Err(why)
                if !on
                    && self.keep_waiting.apps.iter().any(|a| a == name)
                    && not_serving_yet(&why) =>
            {
                ""
            }
            Err(why) => return Err(why),
        };
        self.keep_waiting.forget(name);
        self.keep.retain(|app| app != name);
        if on {
            self.keep.push(name.to_string());
        }
        let text = keep_text(&self.saved_keep());
        let written = self
            .not_unread(crate::KEEP)
            .and_then(|()| self.host.keep_write(&text));
        if let Err(why) = written {
            self.host
                .audit(&format!("the keep-running list was not saved: {why}"));
        }
        Ok(note)
    }

    /// `undo` of a keep-running change: puts `on` back; its text.
    pub(crate) fn revert_keep(&mut self, name: &str, on: bool) -> Result<String, String> {
        let note = self.set_keep(name, on)?;
        Ok(format!("{name} keep-running {} again{note}", word(on)))
    }

    /// The keep-running list `/system/state/keep` holds, each told to the
    /// supervisor again; a list out of shape is set aside whole.
    pub(crate) fn with_saved_keep(mut self) -> Self {
        let read = self.host.keep_read();
        let Some(text) = self.read_at_start(crate::KEEP, read) else {
            return self;
        };
        let Some(apps) = parse_keep(&text) else {
            self.host
                .audit("the keep-running list is out of shape; no app is kept");
            return self;
        };
        let now = self.host.now_ns();
        for app in apps {
            match self.host.keep_running(&app, true) {
                Ok(()) => self.keep.push(app),
                // Taken and not answered: the supervisor keeps it as asked.
                Err(why) if kabi::live::app_call_unanswered(&why) => self.keep_unanswered(app),
                // An app the supervisor started may not serve yet: try again.
                Err(why) if not_serving_yet(&why) => self.keep_waiting.wait(app, now),
                Err(why) => self
                    .host
                    .audit(&format!("{app} is not kept running: {why}")),
            }
        }
        self
    }

    /// A saved kept app whose switch the app took without answering: kept, as
    /// the supervisor keeps it, and audited (#1164's review).
    fn keep_unanswered(&mut self, app: String) {
        self.host.audit(&format!(
            "{app} took keep-running without answering; it may have taken effect"
        ));
        self.keep.push(app);
    }

    /// Tries the saved kept apps the supervisor could not reach at boot again,
    /// between lines; past [`KEEP_RETRY_FOR_NS`], each is audited and dropped.
    pub fn retry_keep(&mut self) {
        let now = self.host.now_ns();
        if !self.keep_waiting.due(now) {
            return;
        }
        let waiting = core::mem::take(&mut self.keep_waiting.apps);
        let mut still = Vec::new();
        for app in waiting {
            match self.host.keep_running(&app, true) {
                Ok(()) => self.keep.push(app),
                Err(why) if kabi::live::app_call_unanswered(&why) => self.keep_unanswered(app),
                Err(why) if not_serving_yet(&why) && now < self.keep_waiting.until_ns => {
                    still.push(app)
                }
                Err(why) => self
                    .host
                    .audit(&format!("{app} is not kept running: {why}")),
            }
        }
        self.keep_waiting.apps = still;
        self.keep_waiting.next_ns = now + KEEP_RETRY_NS;
    }
}

/// A row's reply as a `kai:settings` answer.
pub(crate) fn answer(reply: Reply) -> Result<String, String> {
    match reply.ok {
        true => Ok(reply.text),
        false => Err(reply.text),
    }
}

fn word(on: bool) -> &'static str {
    match on {
        true => "on",
        false => "off",
    }
}

/// A name as an app or profile has: 1 to 24 of `a-z`, `0-9` and `-`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `<n>` or `S<n>`: decimal digits, no sign, a few at most.
fn valid_rule(which: &str) -> bool {
    let digits = which.strip_prefix('S').unwrap_or(which);
    !digits.is_empty() && digits.len() <= 9 && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `key: value` lines about this build.
fn about() -> String {
    format!(
        "version: {}\ncommit: {}\nlicence: MPL-2.0\nsource: https://github.com/dane1599d/kernel-ai\nnotices: NOTICES.txt",
        env!("CARGO_PKG_VERSION"),
        option_env!("KAI_COMMIT").unwrap_or("unknown")
    )
}

/// `kai-updates 1` text for `w`: the window's line only while one is set.
fn restart_text(w: Option<(u16, u16)>) -> String {
    match w {
        Some((start, end)) => format!("{}\n{} {start} {end}\n", window::HEADER, window::LINE),
        None => format!("{}\n", window::HEADER),
    }
}

/// `hh:mm-hh:mm UTC`, as a Settings answer and the log show a window.
fn span(w: Option<(u16, u16)>) -> String {
    let clock = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
    match w {
        Some((start, end)) => format!("{}-{} UTC", clock(start), clock(end)),
        None => String::from("off"),
    }
}

fn keep_text(apps: &[String]) -> String {
    let mut text = String::from(KEEP_HEADER);
    for app in apps {
        text.push('\n');
        text.push_str(app);
    }
    text.push('\n');
    text
}

fn parse_keep(text: &str) -> Option<Vec<String>> {
    let mut lines = text.lines();
    if lines.next() != Some(KEEP_HEADER) {
        return None;
    }
    let apps: Vec<String> = lines.filter(|l| !l.is_empty()).map(String::from).collect();
    match apps.iter().all(|app| valid_name(app)) && apps.len() <= MAX_KEPT {
        true => Some(apps),
        false => None,
    }
}

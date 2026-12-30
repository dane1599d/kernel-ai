//! The editor's file door in the shell (P4): whole files between the editor's
//! window and the user's files. `desktop` carries the bytes here in pieces
//! (`deskcore::files`); this module does the read or the write.
//!
//! A write is one logged action with undo, like any file row's: `fs_write` (the
//! file is replaced) or `fs_create` (it must not exist), the same host change the
//! agent's script makes, its `Inverse::Fs` transaction recorded, and one log
//! entry that holds a short account and never the text. No script engine is
//! involved, so no script, the model's, the panel's or `shell_line`'s, can reach
//! the door: there is no function to call. A model script that names one is
//! refused as it would be for any unknown function.
//!
//! Only the app named [`DOOR_APP`] (the kernel's name for the process, which
//! `desktop` passes on) may use it. A write needs a person's key or click, and is
//! refused when the user withheld the row from the app. Reads and writes are the
//! rows' own tiers: `fs_read`, `fs_write` and `fs_create` run at once, local and
//! undoable, as for an app's effects.
//!
//! Files' Open on a file goes through here too: the shell reads it as the
//! editor would, then asks the editor to show it ([`Shell::open_for_files`]).

use crate::actions::How;
use crate::actlog::{Form, State};
use crate::appline::only_text;
use crate::ccbuild::Asker;
use crate::grants;
use crate::script::{Checked, file_done, home_path};
use crate::ui::{UiCall, Window, windows};
use crate::{FsChange, FsRead, Shell};
use agentabi::Tier;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use appabi::{Ty, Val, wave};
use kabi::live::{FILES_APP, SHELL_EDIT};
use livecore::call::{CALL_HEADER, Reply};
use sha2::{Digest, Sha256};

/// The one app that may use the door: the plan line's name.
pub const DOOR_APP: &str = "editor";
/// The most bytes of a file the door moves.
pub const MAX_BYTES: usize = 256 * 1024;

/// The first bytes of a SHA-256, in hex, for the log's account of a save.
fn short_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

impl Shell {
    /// Why `app` may not use row `row` on `path` through the door; the path as
    /// the `fs` client takes it (relative to `/home/user`) if it may.
    fn door_gate<'a>(&self, app: &str, row: &str, path: &'a str) -> Result<&'a str, String> {
        if app != DOOR_APP {
            return Err(format!("{app} does not use the file door"));
        }
        if grants::is_withheld(self.host.as_ref(), app, row) {
            return Err(format!("{app} does not declare effects that call {row}"));
        }
        // The row's own tier: a file row runs at once only because it can be
        // undone. If that ever changes, the door asks no one and refuses.
        let found =
            agentabi::find(&agentabi::ROWS, row).ok_or_else(|| format!("{row} is not a row"))?;
        if agentabi::derive(found) != Tier::Run || found.facts.open_world || found.facts.destructive
        {
            return Err(format!(
                "{row} asks the user first, which an app cannot do on its own; ask the AI"
            ));
        }
        // The door's paths are absolute, as the editor names them.
        home_path(path)
            .filter(|rest| path.starts_with('/') && !rest.is_empty())
            .ok_or_else(|| format!("{row}: {path} is not under /home/user"))
    }

    /// A file for the editor, whole: its bytes, or why not (missing, not text,
    /// over [`MAX_BYTES`], refused).
    pub fn door_read(&mut self, app: &str, path: &str) -> Result<Vec<u8>, String> {
        let rest = self.door_gate(app, "fs_read", path)?;
        let text = self
            .host
            .fs_read(FsRead::Whole(rest))
            .map_err(|why| door_words("fs_read", path, why))?;
        self.host
            .audit(&format!("{app} read {path} ({} bytes)", text.len()));
        Ok(text.into_bytes())
    }

    /// The editor's save: `bytes` as the whole text of `path`, made when `create`
    /// (it must not exist) and replaced otherwise. One logged action; `undo`
    /// puts the file back exactly as it was. A save `fs` did not commit is an
    /// error, its entry says so, and nothing of it is undone. A save whose
    /// Commit `fs` gave no answer to is an error too, saying it may not have
    /// landed: the person is never told it was saved on a guess.
    pub fn door_write(
        &mut self,
        app: &str,
        path: &str,
        bytes: &[u8],
        create: bool,
        user: bool,
    ) -> Result<(), String> {
        let row = if create { "fs_create" } else { "fs_write" };
        let rest = self.door_gate(app, row, path)?;
        if !user {
            return Err(String::from(
                "a save needs a key or click of the person at the editor",
            ));
        }
        if bytes.len() > MAX_BYTES {
            return Err(format!("a file is at most {} KiB", MAX_BYTES / 1024));
        }
        let text = core::str::from_utf8(bytes).map_err(|_| format!("{path} would not be text"))?;
        let (change, before, after) = match create {
            true => (FsChange::Create { path: rest, text }, "absent", "created"),
            false => (
                FsChange::Write { path: rest, text },
                "its earlier text",
                "written",
            ),
        };
        self.landing_begins();
        let txn = match self.host.fs_change(change) {
            Ok(txn) => txn,
            Err(why) => {
                // A loss `fs`'s refusal brought out is told to the log now: a
                // line with no log write after would keep it for the next save.
                // Only a refusal that left a loss to tell: not every hung `fs`.
                if why.contains("Dropped") || why.contains(crate::ledger::REISSUED_BEGIN) {
                    self.settle_log();
                }
                return Err(door_words(row, path, why));
            }
        };
        let done = file_done(row, rest, before, after, Some(txn));
        // The log holds a short account, never the text: what was saved is told
        // by its size and a hash, and the file's earlier text is the undo's.
        let id = self.next_id;
        self.next_id += 1;
        let request = format!(
            "{app}: save {path} ({} bytes, sha256 {})",
            bytes.len(),
            short_hash(bytes)
        );
        let call = format!("{row}(\"{rest}\", <{} bytes>)", bytes.len());
        let how = How {
            form: Form::Call,
            tier: Tier::Run,
            consent: format!("app:{app}"),
        };
        self.log_entry(
            id,
            &request,
            &Checked::shown_only(&call),
            how,
            State::Done,
            "ran",
            alloc::vec![done],
        );
        // The log line is written into the open action, so the change and its
        // line land in one commit: one `fs` did not commit is no save.
        self.save_log();
        let unknown = self.take_commit_unknown();
        if unknown.is_some() {
            crate::ledger::mark_unconfirmed(&mut self.log, id);
            self.save_log();
        }
        self.landed()
            .map_err(|note| format!("{path} was not saved: {note}"))?;
        match unknown {
            Some(why) => Err(format!(
                "{path} may not have been saved: fs gave no answer to its Commit ({why})"
            )),
            None => Ok(()),
        }
    }
}

impl Shell {
    /// The editor's Ctrl-B on a C component: `cc build <name>` for the sources
    /// in `/home/user/c/<name>/`, as the shell runs it for a typed line, with the
    /// same install and the same `undo` (an app goes to `pkg`'s `local`, a
    /// component is built only). The log entry's consent is `app:<app>`, and
    /// its request says whose key started it.
    ///
    /// Only the editor may, and only for a person's key or click, which the
    /// editor's `comphost` and `desktop` carried here as `user` and this checks
    /// again. It is not a script's: there is no function to call, so no script
    /// (the model's, the panel's, `shell_line`'s) reaches it.
    ///
    /// The answer is the build's own report, `ok <text>` or `err <text>` with
    /// `cc`'s diagnostics after the first line, for the editor to show; or why
    /// the door refused before building anything.
    pub fn door_build(&mut self, app: &str, name: &str, user: bool) -> Result<String, String> {
        if app != DOOR_APP {
            return Err(format!("{app} does not use the file door"));
        }
        if !user {
            return Err(String::from(
                "a build needs a key or click of the person at the editor",
            ));
        }
        let request = format!("{app}: build {name}");
        let asker = Asker {
            request: &request,
            consent: &format!("app:{app}"),
            lines: true,
        };
        let reply = self.cc_build_as(&asker, name);
        Ok(format!(
            "{} {}",
            if reply.ok { "ok" } else { "err" },
            reply.text
        ))
    }
}

/// Why a `shell_edit` is not taken. It starts with the effect's name, by which
/// Files knows that it is not for the person and shows nothing.
const NOT_IN_FILES: &str = "shell_edit runs only for a key or click in the Files window in front";

impl Shell {
    /// Files' Open on a file: the editor, started if it is closed, shows it and
    /// comes to the front, unless it holds unsaved text. Only for [`FILES_APP`],
    /// for a person's key or click there (`user`), and while its window has the
    /// focus: a click that waited behind a line takes the front from nothing the
    /// person went on to, and nor does an editor that was slow to start. Files gets
    /// `opened`, or one sentence for the person.
    ///
    /// The file is read here first, with the editor's own right, because the
    /// editor starts a new file at a path that is not there.
    pub(crate) fn open_for_files(
        &mut self,
        app: &str,
        args: &str,
        user: bool,
    ) -> Result<String, String> {
        let mine = |open: Vec<Window>| open.iter().any(|w| w.focused && w.app == app);
        if app != FILES_APP || !user || !windows(self.host.as_ref()).is_ok_and(mine) {
            return Err(String::from(NOT_IN_FILES));
        }
        let path = only_text(SHELL_EDIT, "path", args)?;
        livecore::artifact::valid_path(&path)
            .map_err(|why| format!("Not opened: the Editor does not take that name: {why}"))?;
        let path = format!("/home/user/{path}");
        self.door_read(DOOR_APP, &path)
            .map_err(|why| not_opened(&why))?;
        // The call `editor_open_file` makes.
        let path = wave::print(&Val::String(path), &Ty::String)?;
        let request = format!(
            "{CALL_HEADER}\nfunc app:editor/actions@1.0.0#open-file\nargs {{path: {path}}}\n"
        );
        let text = Some(Box::new(Ty::String));
        let said = self.host.app_call(DOOR_APP, &request).and_then(|reply| {
            let result = Reply::parse(&reply)?.result.unwrap_or_default();
            wave::parse(&result, &Ty::Result(text.clone(), text))
        });
        match &said {
            Ok(Val::Result(Ok(_))) => {}
            Ok(Val::Result(Err(Some(why)))) if let Val::String(why) = &**why => {
                return Err(format!("The Editor says: {why}"));
            }
            // `supervise::appcall::NO_MEMORY`, less its `err `.
            Err(why) if why.starts_with("no memory to start ") => {
                return Err(String::from("Not enough memory to open the Editor"));
            }
            _ => return Err(String::from("Not opened: the Editor did not answer")),
        }
        let open = UiCall::Open {
            app: String::from(DOOR_APP),
            arg: None,
            person: true,
        };
        let not_up = |why| format!("The Editor has it, but did not come up: {why}");
        // Asked again after the editor's start: its own new window takes no focus
        // from Files (`Desk::may_activate`), so only the person moved it.
        let now = windows(self.host.as_ref()).map_err(not_up)?;
        match now.iter().filter(|w| w.app == app).map(|w| w.focused).max() {
            Some(true) => drop(self.host.ui(&open).map_err(not_up)?),
            Some(false) => return Err(String::from("The file is open in the Editor")),
            // Files closed: there is no one to tell.
            None => {}
        }
        Ok(String::from("opened"))
    }
}

/// Why [`Shell::door_read`] gave no file, for the person at Files.
pub(crate) fn not_opened(why: &str) -> String {
    let said = match why {
        _ if why.starts_with("missing") => "it is not there any more",
        _ if why.contains("not text") => "it is not text",
        _ if why.contains(" KiB") => "it is too big for the Editor",
        _ => "the Editor cannot read it",
    };
    format!("Not opened: {said}")
}

/// A refusal from the file service in the person's words. A path that is not
/// there starts `missing`, which the editor reads as "make a new file".
fn door_words(row: &str, path: &str, why: String) -> String {
    if why.contains("NotFound") {
        return format!("missing: {path} is not there");
    }
    if why.contains("Exists") {
        return format!("{path} exists already; a new file never overwrites");
    }
    format!("{row}: {why}")
}

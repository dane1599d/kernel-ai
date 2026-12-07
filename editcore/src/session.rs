//! One editing session: the files of the version that was opened, as lines that
//! each keep their own ending, so the bundle written back is byte for byte the one
//! read except where a line was edited.

use crate::{MAX_BUNDLE, MAX_FILES, MAX_LINES};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use livecore::artifact;

/// Edits [`Session::undo`] can take back.
pub const UNDO: usize = 32;
/// The most spaces a split indents the new line by.
pub const MAX_INDENT: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Lf,
    CrLf,
    /// The last line of a file without a final newline.
    None,
}

impl Ending {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::CrLf => b"\r\n",
            Self::None => b"",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    text: String,
    ending: Ending,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: String,
    lines: Vec<Line>,
}

impl File {
    fn parse(path: &str, bytes: &[u8]) -> Result<Self, String> {
        let text = core::str::from_utf8(bytes).map_err(|_| format!("{path} is not text"))?;
        let mut lines = Vec::new();
        for piece in text.split_inclusive('\n') {
            let (text, ending) = if let Some(text) = piece.strip_suffix("\r\n") {
                (text, Ending::CrLf)
            } else if let Some(text) = piece.strip_suffix('\n') {
                (text, Ending::Lf)
            } else {
                (piece, Ending::None)
            };
            lines.push(Line {
                text: text.to_string(),
                ending,
            });
        }
        // An empty file is one empty line, so there is a line to type into; it
        // writes back as the same no bytes.
        if lines.is_empty() {
            lines.push(Line {
                text: String::new(),
                ending: Ending::None,
            });
        }
        if lines.len() > MAX_LINES {
            return Err(format!("{path} has more than {MAX_LINES} lines"));
        }
        Ok(Self {
            path: path.to_string(),
            lines,
        })
    }

    /// Whether the file's bytes are exactly `bytes`, compared line by line with
    /// nothing copied: a whole file's copy costs a guest call far more than the
    /// compare does, and a window asks every frame.
    fn is(&self, bytes: &[u8]) -> bool {
        let mut at = 0;
        for line in &self.lines {
            for part in [line.text.as_bytes(), line.ending.bytes()] {
                match bytes.get(at..at + part.len()) {
                    Some(same) if same == part => at += part.len(),
                    _ => return false,
                }
            }
        }
        at == bytes.len()
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for line in &self.lines {
            out.extend_from_slice(line.text.as_bytes());
            out.extend_from_slice(line.ending.bytes());
        }
        out
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Line `n`, from 1.
    pub fn line(&self, n: usize) -> Option<&str> {
        n.checked_sub(1)
            .and_then(|i| self.lines.get(i))
            .map(|line| line.text.as_str())
    }

    /// The ending new lines get: the file's first, or LF.
    fn ending(&self) -> Ending {
        match self.lines.first().map(|line| line.ending) {
            Some(Ending::CrLf) => Ending::CrLf,
            _ => Ending::Lf,
        }
    }

    /// The bytes the file writes back.
    fn byte_len(&self) -> usize {
        self.lines
            .iter()
            .map(|line| line.text.len() + line.ending.bytes().len())
            .sum()
    }

    fn lacks_final_newline(&self) -> bool {
        self.lines
            .last()
            .is_some_and(|line| line.ending == Ending::None)
    }
}

/// Text typed for a line: one line, no control characters but tabs.
fn check_text(text: &str) -> Result<(), String> {
    if text.chars().any(|c| c.is_control() && c != '\t') {
        return Err("a line cannot hold a line break or control characters".into());
    }
    Ok(())
}

/// The byte offset of character `col` of `text`; one past the last character is
/// the end of the line.
fn byte_at(text: &str, col: usize) -> Option<usize> {
    let starts = text.char_indices().map(|(at, _)| at);
    starts.chain(core::iter::once(text.len())).nth(col)
}

#[derive(Clone, Debug)]
struct Snapshot {
    file: usize,
    before: File,
    line: usize,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub component: String,
    /// The version opened, which a build is based on.
    pub label: String,
    original: Vec<u8>,
    files: Vec<File>,
    current: usize,
    /// The current line, from 1; 0 before the first.
    line: usize,
    undo: Vec<Snapshot>,
    /// The upload built from exactly this text; any edit clears it.
    pub built: Option<String>,
    /// What [`Session::changed`] and [`Session::file_changed`] last found, kept
    /// until the text changes: a window asks every frame, and each answer reads
    /// the whole file, which in a guest costs far more than the call may spend.
    compared: core::cell::RefCell<Option<Compared>>,
}

/// The files against the bundle as opened: whether any differs, and each.
#[derive(Clone, Debug)]
struct Compared {
    changed: bool,
    files: Vec<bool>,
}

impl Session {
    /// Opens the source bundle of `component` version `label`.
    pub fn open(component: &str, label: &str, bundle: &[u8]) -> Result<Self, String> {
        Self::open_owned(component, label, bundle.to_vec())
    }

    /// [`Session::open`] of a bundle the caller made and gives up: it is kept as
    /// the version opened, without a copy of a file that may be 60 KiB.
    pub fn open_owned(component: &str, label: &str, owned: Vec<u8>) -> Result<Self, String> {
        let bundle = owned.as_slice();
        if bundle.len() > MAX_BUNDLE {
            return Err(format!("the source is over {} KiB", MAX_BUNDLE / 1024));
        }
        let parts = artifact::source_files(bundle).map_err(String::from)?;
        if parts.is_empty() || parts.len() > MAX_FILES {
            return Err(format!("the source has {} files", parts.len()));
        }
        let files = parts
            .iter()
            .map(|(path, bytes)| File::parse(path, bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let current = files
            .iter()
            .position(|f| f.path.ends_with("/src/lib.rs"))
            .unwrap_or(0);
        Ok(Self {
            component: component.to_string(),
            label: label.to_string(),
            original: owned,
            files,
            current,
            line: 1,
            undo: Vec::new(),
            built: None,
            compared: core::cell::RefCell::new(None),
        })
    }

    pub fn files(&self) -> &[File] {
        &self.files
    }

    pub fn current(&self) -> &File {
        &self.files[self.current]
    }

    pub fn line(&self) -> usize {
        self.line
    }

    /// The current file's place in [`Self::files`].
    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Whether an edit can be taken back.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// The bundle as opened.
    pub fn original(&self) -> &[u8] {
        &self.original
    }

    /// The edited files as a bundle, byte for byte.
    pub fn to_bundle(&self) -> Vec<u8> {
        let bytes: Vec<Vec<u8>> = self.files.iter().map(File::bytes).collect();
        let parts: Vec<(&str, &[u8])> = self
            .files
            .iter()
            .zip(&bytes)
            .map(|(file, bytes)| (file.path.as_str(), bytes.as_slice()))
            .collect();
        artifact::bundle(&parts)
    }

    /// Whether the files differ from the bundle as opened: the same paths in the
    /// same order, each with the bytes it had, checked without building the
    /// bundle again (see [`File::is`]).
    pub fn changed(&self) -> bool {
        self.compared(|c| c.changed)
    }

    /// Whether file `index` differs from the opened version.
    pub fn file_changed(&self, index: usize) -> bool {
        self.compared(|c| c.files.get(index).copied().unwrap_or(true))
    }

    /// `read` of the comparison with the bundle as opened, made once per text.
    fn compared<R>(&self, read: impl FnOnce(&Compared) -> R) -> R {
        let mut kept = self.compared.borrow_mut();
        let found = kept.get_or_insert_with(|| {
            let Ok(original) = artifact::source_files(&self.original) else {
                return Compared {
                    changed: true,
                    files: alloc::vec![true; self.files.len()],
                };
            };
            let files: Vec<bool> = self
                .files
                .iter()
                .enumerate()
                .map(|(i, file)| original.get(i).is_none_or(|(_, bytes)| !file.is(bytes)))
                .collect();
            let changed = original.len() != self.files.len()
                || original
                    .iter()
                    .zip(&self.files)
                    .any(|((path, _), file)| *path != file.path)
                || files.iter().any(|&f| f);
            Compared { changed, files }
        });
        read(found)
    }

    /// The text changed: what was compared with the opened version is stale.
    fn touched(&mut self) {
        *self.compared.get_mut() = None;
    }

    /// The file named `name`: its path, or a suffix of it after a `/` that only
    /// one file has.
    pub fn resolve(&self, name: &str) -> Result<usize, String> {
        if let Some(index) = self.files.iter().position(|f| f.path == name) {
            return Ok(index);
        }
        let suffix = format!("/{}", name.trim_start_matches('/'));
        let matches: Vec<usize> = (0..self.files.len())
            .filter(|&i| self.files[i].path.ends_with(&suffix))
            .collect();
        match matches[..] {
            [index] => Ok(index),
            [] => Err(format!("no file {name}")),
            _ => Err(format!(
                "{name} names {} files; give more of the path",
                matches.len()
            )),
        }
    }

    /// Makes `name` the current file.
    pub fn select(&mut self, name: &str) -> Result<(), String> {
        self.current = self.resolve(name)?;
        self.line = 1.min(self.current().len());
        Ok(())
    }

    /// Moves to `path` line `line`, if the session has that file.
    pub fn goto(&mut self, path: &str, line: usize) -> bool {
        let Some(index) = self.files.iter().position(|f| f.path == path) else {
            return false;
        };
        self.current = index;
        self.line = line.min(self.files[index].len());
        true
    }

    /// Every line holding `text`: (file, line), in file order.
    pub fn find(&self, text: &str) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        for (index, file) in self.files.iter().enumerate() {
            for (n, line) in file.lines.iter().enumerate() {
                if line.text.contains(text) {
                    found.push((index, n + 1));
                }
            }
        }
        found
    }

    fn check_line(&self, n: usize) -> Result<(), String> {
        let len = self.current().len();
        if n == 0 || n > len {
            return Err(format!(
                "line {n} is not in {} (1 to {len})",
                self.current().path
            ));
        }
        Ok(())
    }

    /// Whether the bundle can take `added` more bytes and still go to the build
    /// service: an edit makes a copy of the file to undo it, so a file that could
    /// grow without bound would too.
    fn check_room(&self, added: usize) -> Result<(), String> {
        // The bundle `to_bundle` makes: the `kai-source 1` line, and per file a
        // `file <path> <len>` line before its bytes. `open` refuses one longer
        // than MAX_BUNDLE, and `keep` stores exactly that bundle.
        let current = self.current;
        let now: usize = (self.files.iter().enumerate())
            .map(|(i, f)| {
                let len = f.byte_len() + if i == current { added } else { 0 };
                let digits = len.checked_ilog10().map_or(1, |d| d as usize + 1);
                "file ".len() + f.path.len() + 1 + digits + 1 + len
            })
            .sum::<usize>()
            + "kai-source 1\n".len();
        if now > MAX_BUNDLE {
            return Err(format!("the source would pass {} KiB", MAX_BUNDLE / 1024));
        }
        Ok(())
    }

    /// Runs one edit of the current file, so it can be undone.
    fn edit(&mut self, change: impl FnOnce(&mut File) -> usize) {
        let snapshot = Snapshot {
            file: self.current,
            before: self.files[self.current].clone(),
            line: self.line,
        };
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push(snapshot);
        self.line = change(&mut self.files[self.current]);
        self.built = None;
        self.touched();
    }

    /// Replaces the one occurrence of `old` in the current file, or in line `n`.
    pub fn substitute(&mut self, n: Option<usize>, old: &str, new: &str) -> Result<usize, String> {
        if old.is_empty() {
            return Err("nothing to replace".into());
        }
        check_text(new)?;
        self.check_room(new.len().saturating_sub(old.len()))?;
        if let Some(n) = n {
            self.check_line(n)?;
        }
        let file = self.current();
        let mut hits = Vec::new();
        for (i, line) in file.lines.iter().enumerate() {
            if n.is_none_or(|n| n == i + 1) {
                let starts = line.text.char_indices().map(|(at, _)| at);
                let found = starts.filter(|&at| line.text[at..].starts_with(old));
                hits.extend(found.map(|at| (i, at)));
            }
        }
        let where_ = match n {
            Some(n) => format!("line {n}"),
            None => file.path.clone(),
        };
        let (index, at) = match hits[..] {
            [hit] => hit,
            [] => return Err(format!("{old:?} is not in {where_}")),
            _ => {
                return Err(format!(
                    "{old:?} is in {where_} {} times; give a line number or more text",
                    hits.len()
                ));
            }
        };
        self.edit(|file| {
            let text = &mut file.lines[index].text;
            text.replace_range(at..at + old.len(), new);
            index + 1
        });
        Ok(index + 1)
    }

    /// Replaces line `n` of the current file.
    pub fn change(&mut self, n: usize, text: &str) -> Result<(), String> {
        self.check_line(n)?;
        check_text(text)?;
        let was = self.current().lines[n - 1].text.len();
        self.check_room(text.len().saturating_sub(was))?;
        self.edit(|file| {
            file.lines[n - 1].text = text.to_string();
            n
        });
        Ok(())
    }

    /// Inserts a line so that it becomes line `n` (1 to one past the last).
    pub fn insert(&mut self, n: usize, text: &str) -> Result<(), String> {
        let len = self.current().len();
        if n == 0 || n > len + 1 {
            return Err(format!("cannot insert at line {n} (1 to {})", len + 1));
        }
        check_text(text)?;
        if self.current().len() >= MAX_LINES {
            return Err(format!("a file holds at most {MAX_LINES} lines"));
        }
        self.check_room(text.len() + 2)?;
        self.edit(|file| {
            let mut ending = file.ending();
            if n == len + 1 && file.lacks_final_newline() {
                // The old last line now ends; the new one has no newline, as before.
                file.lines[len - 1].ending = ending;
                ending = Ending::None;
            }
            let line = Line {
                text: text.to_string(),
                ending,
            };
            file.lines.insert(n - 1, line);
            n
        });
        Ok(())
    }

    /// Breaks line `n` after its first `col` characters; the rest becomes line
    /// `n + 1`, led by `indent` spaces. One edit, so one `undo` takes it back.
    pub fn split(&mut self, n: usize, col: usize, indent: usize) -> Result<(), String> {
        self.check_line(n)?;
        if self.current().len() >= MAX_LINES {
            return Err(format!("a file holds at most {MAX_LINES} lines"));
        }
        if indent > MAX_INDENT {
            return Err(format!("an indent is at most {MAX_INDENT} spaces"));
        }
        let Some(at) = byte_at(&self.current().lines[n - 1].text, col) else {
            return Err(format!("line {n} has no column {col}"));
        };
        // The new line has the indent and an ending of its own: the head's, or
        // the file's when the line was the last and had none.
        let file = self.current();
        let line = &file.lines[n - 1];
        let ending = if line.ending == Ending::None {
            file.ending()
        } else {
            line.ending
        };
        self.check_room(indent + ending.bytes().len())?;
        self.edit(|file| {
            let last = n == file.len();
            let mut ending = file.lines[n - 1].ending;
            if last && file.lacks_final_newline() {
                // The head now ends; the tail has no newline, as the line had none.
                file.lines[n - 1].ending = file.ending();
                ending = Ending::None;
            }
            let tail = file.lines[n - 1].text.split_off(at);
            let mut text = " ".repeat(indent);
            text.push_str(&tail);
            file.lines.insert(n, Line { text, ending });
            n + 1
        });
        Ok(())
    }

    /// Joins line `n + 1` onto the end of line `n`. One edit.
    pub fn join(&mut self, n: usize) -> Result<(), String> {
        self.check_line(n)?;
        self.check_line(n + 1)?;
        self.edit(|file| {
            let next = file.lines.remove(n);
            let line = &mut file.lines[n - 1];
            line.text.push_str(&next.text);
            line.ending = next.ending;
            n
        });
        Ok(())
    }

    /// Deletes lines `from` to `to`.
    pub fn delete(&mut self, from: usize, to: usize) -> Result<(), String> {
        self.check_line(from)?;
        self.check_line(to)?;
        if to < from {
            return Err(format!("{from},{to} is not a range"));
        }
        self.edit(|file| {
            let lacked = file.lacks_final_newline() && to == file.len();
            file.lines.drain(from - 1..to);
            if lacked && let Some(last) = file.lines.last_mut() {
                last.ending = Ending::None;
            }
            from.min(file.len())
        });
        Ok(())
    }

    /// Takes back the last edit; false when there is none.
    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        self.files[snapshot.file] = snapshot.before;
        self.current = snapshot.file;
        self.line = snapshot.line;
        self.built = None;
        self.touched();
        true
    }

    /// Takes `bytes` as the current file's text, as one edit that `undo` takes
    /// back. The version opened stays what it was, so [`Session::changed`] says
    /// whether the text differs from it. Why not: it is not text, has too many
    /// lines, or the bundle would pass its size.
    pub fn replace_current(&mut self, bytes: &[u8]) -> Result<(), String> {
        let path = self.current().path.clone();
        let file = File::parse(&path, bytes)?;
        if file == *self.current() {
            return Ok(());
        }
        let was = self.current().byte_len();
        self.check_room(file.byte_len().saturating_sub(was))?;
        self.edit(|current| {
            *current = file;
            1
        });
        Ok(())
    }

    /// Takes the text as it stands for the version as opened (a file just saved):
    /// nothing is changed against it, and `reset` comes back to it. The edits
    /// already made cannot be undone any more.
    pub fn keep(&mut self) {
        self.original = self.to_bundle();
        self.undo.clear();
        self.touched();
    }

    /// Takes `bundle` for the version as opened: what a save wrote when the
    /// text moved on while the write was out. [`Session::changed`] and `reset`
    /// compare against it, and the edits already made can still be undone.
    pub fn keep_as(&mut self, bundle: Vec<u8>) {
        self.original = bundle;
        self.touched();
    }

    /// Back to the version as opened. Why not, if that bundle no longer opens
    /// (the session is left as it is).
    pub fn reset(&mut self) -> Result<(), String> {
        *self = Self::open(&self.component, &self.label, &self.original)?;
        Ok(())
    }
}

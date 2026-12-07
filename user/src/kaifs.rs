//! A download's bytes in kaifs, through the `fs` service (`kai-fs 1`): the
//! [`Partial`] `kainet::download` writes to. `dlcheck` (the `net-download`
//! case) and `updated`'s model download (P5 task 9) use it; `updated` takes
//! a finished model into the store as a sealed copy rather than the rename.
//!
//! A target `<name>` grows as `<name>.partial` in the downloads folder, beside
//! `<name>.mark`, which holds how many chunks are checked and written, in
//! decimal. Each chunk and its mark are one action, so a cut or a reboot
//! leaves both as they were after the last whole chunk: the mark never names
//! a chunk that is not on disk. `finish` renames the partial to `<name>`. fs
//! renames only within one folder, so the partial sits beside its target
//! rather than in a `.partial/` folder of its own. A file is made at the first
//! write, so a download refused before its first chunk leaves nothing.

use crate::sys;
use alloc::format;
use alloc::string::String;
use fsproto::{Error, How, Reply, Request};
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP, MAX_TRANSFER, Rights};
use kainet::download::{DownloadError, Partial, SHORT_READ};

const CALL_MS: u64 = 30_000;

/// The `Dir` handle FILES gave at startup: `/home/user`.
pub fn home() -> Option<Handle> {
    let mut handles = [HandleInfo::default(); MAX_STARTUP];
    let count = sys::startup(&mut handles).ok()?;
    handles[..count.min(MAX_STARTUP)]
        .iter()
        .find(|h| h.kind() == Some(Kind::Dir))
        .map(|h| Handle(h.handle))
}

/// `once` as [`fsproto::busy::retried`] asks it, while `busy` says its answer
/// is Busy, with this process's sleep: the last answer. A wait is said on the
/// console, so a boot case can see that one happened.
pub fn unbusy<T>(
    once: impl FnMut() -> Result<T, String>,
    busy: impl Fn(&T) -> bool,
) -> Result<T, String> {
    let (answer, waited) = fsproto::busy::retried(once, busy, sys::sleep_ms);
    if waited > 0 {
        crate::println!("fs was busy with another caller's action; waited {waited} ms");
    }
    answer
}

/// One request on `on`: the reply, and the handle it moved, if any; asked
/// again while another caller's action keeps it Busy ([`unbusy`]).
pub fn ask(on: Handle, request: Request) -> Result<(Reply, Option<Handle>), String> {
    unbusy(
        || ask_once(on, &request),
        |(reply, _)| fsproto::busy::is_busy(reply),
    )
}

fn ask_once(on: Handle, request: &Request) -> Result<(Reply, Option<Handle>), String> {
    let bytes = fsproto::encode_request(request);
    let mut reply = alloc::vec![0u8; fsproto::MAX_MESSAGE];
    let mut moved = [Handle::NONE; MAX_TRANSFER];
    let (len, came) = sys::call_h(on, &bytes, &mut reply, CALL_MS, &[], &mut moved)
        .map_err(|e| format!("CALL_H: {e:?}"))?;
    let reply = fsproto::decode_reply(&reply[..len]).map_err(|e| format!("a reply: {e:?}"))?;
    Ok((reply, (came > 0).then_some(moved[0])))
}

fn done(on: Handle, request: Request) -> Result<(), String> {
    let what = format!("{request:?}");
    match ask(on, request)? {
        (Reply::Done, _) => Ok(()),
        (other, _) => Err(format!("{what}: {other:?}")),
    }
}

/// Opens `path` under `dir` as `how` says: its handle, or `None` if it is
/// not there.
pub fn open(dir: Handle, path: &str, how: How, rights: Rights) -> Result<Option<Handle>, String> {
    let request = Request::Open {
        path: path.into(),
        rights: rights.bits(),
        how,
    };
    match ask(dir, request)? {
        (Reply::Opened(..), Some(handle)) => Ok(Some(handle)),
        (Reply::Failed(Error::NotFound), _) if how == How::Existing => Ok(None),
        other => Err(format!("opening {path}: {other:?}")),
    }
}

/// The folder `name` under `home`, made if it is not there.
pub fn folder(home: Handle, name: &str) -> Result<Handle, String> {
    let rights = Rights::READ | Rights::WRITE | Rights::ENUMERATE | Rights::CREATE | Rights::DELETE;
    if let Some(dir) = open(home, name, How::Existing, rights)? {
        return Ok(dir);
    }
    open(home, name, How::Mkdir, rights)?.ok_or_else(|| format!("{name} was not made"))
}

/// The size of `name` under `dir`, or `None` if it is not there.
pub fn size(dir: Handle, name: &str) -> Result<Option<u64>, String> {
    let Some(file) = open(dir, name, How::Existing, Rights::READ)? else {
        return Ok(None);
    };
    let stat = ask(file, Request::Stat);
    let _ = sys::handle_close(file);
    match stat? {
        (Reply::Stat(stat), _) => Ok(Some(stat.size)),
        (other, _) => Err(format!("{name}'s stat: {other:?}")),
    }
}

/// Fills `buf` from `file` at `off`: how many bytes it filled, short where
/// the file ends. Past one message's worth, in a process that reserved a bulk
/// `Shm`, it goes up to 1 MiB a round trip ([`bulk`]); else a message at a time.
pub fn read_at(file: Handle, off: u64, buf: &mut [u8]) -> Result<usize, String> {
    if buf.len() > fsproto::MAX_DATA
        && let Some(read) = bulk::read_at(file, off, buf)?
    {
        return Ok(read);
    }
    read_small(file, off, buf)
}

/// [`read_at`] a message at a time.
fn read_small(file: Handle, off: u64, buf: &mut [u8]) -> Result<usize, String> {
    let mut at = 0;
    while at < buf.len() {
        let len = (buf.len() - at).min(fsproto::MAX_DATA) as u32;
        let request = Request::Read {
            off: off + at as u64,
            len,
        };
        match ask(file, request)? {
            // fs answers nothing at the file's end.
            (Reply::Data(data), _) if data.is_empty() => break,
            (Reply::Data(data), _) if data.len() <= buf.len() - at => {
                buf[at..at + data.len()].copy_from_slice(&data);
                at += data.len();
            }
            other => return Err(format!("a read at {}: {other:?}", off + at as u64)),
        }
    }
    Ok(at)
}

/// Writes `bytes` to `file` from `off`: up to 1 MiB a round trip past one
/// message's worth, in a process that reserved a bulk `Shm` ([`bulk`]); else a
/// message at a time.
pub fn write_at(file: Handle, off: u64, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > fsproto::MAX_DATA && bulk::write_at(file, off, bytes)? {
        return Ok(());
    }
    write_small(file, off, bytes)
}

/// [`write_at`] a message at a time.
fn write_small(file: Handle, off: u64, bytes: &[u8]) -> Result<(), String> {
    for (i, piece) in bytes.chunks(fsproto::MAX_DATA).enumerate() {
        let request = Request::Write {
            off: off + (i * fsproto::MAX_DATA) as u64,
            data: piece.to_vec(),
        };
        done(file, request)?;
    }
    Ok(())
}

/// How many chunks of `name` its mark says are checked and written: 0 if it
/// has none.
pub fn marked(dir: Handle, name: &str) -> Result<usize, String> {
    let mut partial = Kaifs::new(dir, name);
    let got = partial.read_mark();
    partial.close();
    got
}

/// A download's partial target and its mark, in `dir`.
pub struct Kaifs {
    dir: Handle,
    name: String,
    file: Option<Handle>,
    mark: Option<Handle>,
    /// The action open since the last chunk's write, closed by its mark.
    open: bool,
    actions: u64,
    /// The last error, in words: [`DownloadError::Store`] takes only a
    /// static text.
    pub why: Option<String>,
}

impl Kaifs {
    pub fn new(dir: Handle, name: &str) -> Self {
        Self {
            dir,
            name: name.into(),
            file: None,
            mark: None,
            open: false,
            actions: 0,
            why: None,
        }
    }

    /// The folder the partial target and its mark are in.
    pub fn dir(&self) -> Handle {
        self.dir
    }

    pub fn partial_name(&self) -> String {
        format!("{}.partial", self.name)
    }

    pub fn mark_name(&self) -> String {
        format!("{}.mark", self.name)
    }

    /// A failed store request ends the open action: `fs` may have dropped it
    /// ([`Error::Dropped`], which a read that writes out the pending run can
    /// answer too), and a retry that wrote on with `open` still set would land
    /// outside any action. Aborting is always safe, since the mark names only
    /// what was committed: the resume fetches the rest again. A short read is
    /// no failure of the store and leaves it.
    fn failed(&mut self, why: String, what: &'static str) -> DownloadError {
        if self.open && what != SHORT_READ {
            let _ = ask(self.dir, Request::Abort);
            self.open = false;
        }
        self.why = Some(why);
        DownloadError::Store(what)
    }

    /// The handle for `name`, opened or made at first use.
    fn handle(&mut self, mark: bool, make: bool) -> Result<Option<Handle>, String> {
        let held = if mark { self.mark } else { self.file };
        if held.is_some() {
            return Ok(held);
        }
        let name = if mark {
            self.mark_name()
        } else {
            self.partial_name()
        };
        let rights = Rights::READ | Rights::WRITE;
        let mut got = open(self.dir, &name, How::Existing, rights)?;
        if got.is_none() && make {
            got = open(self.dir, &name, How::CreateFile, rights)?;
        }
        if mark {
            self.mark = got;
        } else {
            self.file = got;
        }
        Ok(got)
    }

    fn begin(&mut self) -> Result<(), String> {
        if !self.open {
            self.actions += 1;
            done(
                self.dir,
                Request::Begin {
                    action: self.actions,
                },
            )?;
            self.open = true;
        }
        Ok(())
    }

    /// Commits the open action. If the commit fails or its answer is lost,
    /// the action is aborted, so `fs` is never left holding one this side
    /// thinks closed: the next chunk's write begins afresh, and the mark
    /// still names only what was committed.
    fn commit(&mut self) -> Result<(), String> {
        let got = ask(self.dir, Request::Commit);
        self.open = false;
        match got {
            Ok((Reply::Committed { .. }, _)) => Ok(()),
            other => {
                let _ = ask(self.dir, Request::Abort);
                Err(format!("a commit: {other:?}"))
            }
        }
    }

    fn read_mark(&mut self) -> Result<usize, String> {
        let Some(mark) = self.handle(true, false)? else {
            return Ok(0);
        };
        let size = match ask(mark, Request::Stat)? {
            (Reply::Stat(stat), _) => stat.size as usize,
            (other, _) => return Err(format!("the mark's stat: {other:?}")),
        };
        let mut text = alloc::vec![0u8; size.min(20)];
        let got = read_at(mark, 0, &mut text)?;
        core::str::from_utf8(&text[..got])
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .ok_or_else(|| String::from("the mark is not a number"))
    }

    fn write_mark(&mut self, done: usize) -> Result<(), String> {
        self.begin()?;
        let mark = self
            .handle(true, true)?
            .ok_or_else(|| String::from("no mark"))?;
        // Twenty digits, so the mark's size never changes after its first write.
        let text = format!("{done:020}");
        write_at(mark, 0, text.as_bytes())?;
        self.commit()
    }

    /// Closes what it holds; an action left open is dropped.
    pub fn close(&mut self) {
        if self.open {
            let _ = ask(self.dir, Request::Abort);
            self.open = false;
        }
        for handle in [self.file.take(), self.mark.take()].into_iter().flatten() {
            let _ = sys::handle_close(handle);
        }
    }
}

impl Partial for Kaifs {
    fn checkpoint(&mut self) -> Result<usize, DownloadError> {
        self.read_mark().map_err(|e| self.failed(e, "the mark"))
    }

    fn record(&mut self, done: usize) -> Result<(), DownloadError> {
        self.write_mark(done)
            .map_err(|e| self.failed(e, "the mark"))
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<(), DownloadError> {
        let result = self.begin().and_then(|()| {
            let file = self
                .handle(false, true)?
                .ok_or_else(|| String::from("no partial"))?;
            write_at(file, offset, bytes)
        });
        result.map_err(|e| self.failed(e, "a write"))
    }

    /// A read the partial ends before, or of a partial that is not there,
    /// fails with [`SHORT_READ`], which a resume counts as a chunk to fetch
    /// again; any other failure is the store's.
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), DownloadError> {
        let result = self.handle(false, false).and_then(|file| match file {
            Some(file) => read_at(file, offset, buf),
            None => Ok(0),
        });
        match result {
            Ok(got) if got == buf.len() => Ok(()),
            Ok(got) => {
                let why = format!("{got} of {} bytes at {offset}", buf.len());
                Err(self.failed(why, SHORT_READ))
            }
            Err(e) => Err(self.failed(e, "a read")),
        }
    }

    /// The partial's length, by `Stat` on its handle: what `download` holds
    /// to the target's before it moves the partial in.
    fn size(&mut self) -> Result<u64, DownloadError> {
        let result = self.handle(false, false).and_then(|file| {
            let file = file.ok_or_else(|| String::from("no partial"))?;
            match ask(file, Request::Stat)? {
                (Reply::Stat(stat), _) => Ok(stat.size),
                (other, _) => Err(format!("the partial's stat: {other:?}")),
            }
        });
        result.map_err(|e| self.failed(e, "the partial's length"))
    }

    fn finish(&mut self) -> Result<(), DownloadError> {
        // The partial's handle goes first: a rename of an open file is fine
        // in kaifs, but nothing more is written through it.
        if let Some(file) = self.file.take() {
            let _ = sys::handle_close(file);
        }
        let request = Request::Rename {
            from: self.partial_name(),
            to: self.name.clone(),
        };
        done(self.dir, request).map_err(|e| self.failed(e, "the rename"))
    }
}

pub mod bulk;

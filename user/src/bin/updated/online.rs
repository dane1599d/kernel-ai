//! An update over the network (P5 task 10; ADR 0008 §9 and §12): `updated`
//! streams the next release into the idle slot from the update repository, on
//! the `NetDest` its plan line gives it, and `updatenet` does the checking.
//!
//! - The metadata is the repository's, refreshed by `kaituf` from the root this
//!   slot was built with (or the newer one `/system/trust` keeps), on the Pages
//!   host; the release it names must be newer than every release this machine
//!   has committed, fit the idle slot, and not be staged already.
//! - The image comes in 2 MiB chunks by `Range` from the release host (through
//!   GitHub's redirect to its release-assets host), each checked against the
//!   signed chunk list before it is written. The slot is marked Updating first,
//!   and a record of the last chunk checked (a file in `/system/updates`, when
//!   `kai-data` is there) lets a later run resume where this one stopped.
//! - Before the slot becomes a trial the whole image is read back and hashed, the
//!   metadata is asked again (a long download can span a newer release), and the
//!   update snapshot of the system volume is taken, as `step=update` does for
//!   the update disk; then the restart is set, at once or in the restart window.
//!
//! `step=online` takes `online=test` from the plan line, which names xtask's HTTPS
//! mock (the same hosts as `pkg`'s `Hosts::mock`; its test CA is the bundle's
//! `netroots/1.der`, which `user::tls` trusts). In slot R (`:reinstall`) `into=A`
//! or `into=B` names the slot to write. The shipping system's repository waits
//! for the follow-up that gives `updated` a request for it.

use crate::disk::{Trusted, trusted};
use crate::folders::{self, Folders};
use crate::split::{Split, Timed};
use crate::window::Staged;
use crate::{pause, record, restore, set, slot_of};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bootslot::{Nv, Record, Slot};
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP};
use kabi::update::{MAX_IO, SECTOR};
use kainet::chunks::{CHUNK, MAX_LIST};
use kainet::download::Report;
use kainet::http::{Keep, TlsConnect, Url};
use kaipkg::online::{Hosts, Online};
use updatenet::blocks;
use updatenet::net::Over;
use updatenet::plan::{self, Job, Machine, Refused};
use updatenet::slot::{Checkpoint, Mark, SlotIo, SlotPartial};
use updatenet::stage::{self, Boot, Stop};
use user::tls::{self, NetDial};
use user::{println, sys};

/// How long one request may take, redirects included: a full handshake on an
/// emulated CPU takes seconds.
const REQUEST_NS: u64 = 120_000_000_000;
/// How many times a network stop is tried again, and how long to wait when the
/// server did not say (at most [`MAX_WAIT_S`] when it did).
const MAX_RETRIES: u32 = 3;
const RETRY_S: u32 = 2;
const MAX_WAIT_S: u32 = 30;
/// The record of the last chunk checked, in `/system/updates`.
const MARK_FILE: &str = "online.mark";
/// A mark is the image's SHA-256 and the number of chunks done.
const MARK_BYTES: usize = 32 + 8;

/// How many times a network stop is tried again: `retries=N` in the plan words
/// (a case that wants the stop to end the run, as a reboot would, says 0),
/// else [`MAX_RETRIES`].
fn max_retries(args: &str) -> u32 {
    args.split_whitespace()
        .find_map(|w| w.strip_prefix("retries="))
        .and_then(|n| n.parse().ok())
        .unwrap_or(MAX_RETRIES)
}

/// Whether the plan line asks for xtask's HTTPS mock (`online=test`).
fn test_repository(args: &str) -> bool {
    args.split_whitespace().any(|w| w == "online=test")
}

/// In slot R, the slot `into=` names.
fn into(args: &str) -> Option<Slot> {
    match args
        .split_whitespace()
        .find_map(|w| w.strip_prefix("into="))?
    {
        "A" => Some(Slot::A),
        "B" => Some(Slot::B),
        _ => None,
    }
}

/// The `NetDest` handle among the startup handles.
fn netdest() -> Option<Handle> {
    let mut list = [HandleInfo::default(); MAX_STARTUP];
    let count = sys::startup(&mut list).ok()?.min(MAX_STARTUP);
    list[..count]
        .iter()
        .find(|info| info.kind() == Some(Kind::NetDest))
        .map(|info| Handle(info.handle))
}

/// The slot `slot`, as `updatenet` writes and reads it: by byte offset, in the
/// kernel's largest I/O. A write starts on a 4 KiB block and its partial last
/// block is padded with zeros ([`blocks::write_blocks`]); a read starts on a
/// sector.
struct Slots<'a> {
    handle: Handle,
    slot: u64,
    buf: Vec<u8>,
    split: &'a Split,
}

impl SlotIo for Slots<'_> {
    fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<(), &'static str> {
        let (handle, slot, split) = (self.handle, self.slot, self.split);
        blocks::write_blocks(offset, bytes, &mut self.buf, |sector, piece| {
            let began = sys::time_ns();
            sys::slot_write(handle, slot, sector, piece).map_err(|_| "SLOT_WRITE failed")?;
            split.wrote(began, sys::time_ns().saturating_sub(began));
            pause(sector + piece.len() as u64 / SECTOR);
            Ok(())
        })
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), &'static str> {
        if !offset.is_multiple_of(SECTOR) {
            return Err("a slot read starts on a sector");
        }
        let mut done = 0;
        while done < buf.len() {
            let began = sys::time_ns();
            let n = (buf.len() - done).min(MAX_IO as usize);
            let padded = n.next_multiple_of(SECTOR as usize);
            let sector = (offset + done as u64) / SECTOR;
            sys::slot_read(self.handle, self.slot, sector, &mut self.buf[..padded])
                .map_err(|_| "SLOT_READ failed")?;
            buf[done..done + n].copy_from_slice(&self.buf[..n]);
            self.split.read(sys::time_ns().saturating_sub(began));
            done += n;
            pause(sector + (n as u64).div_ceil(SECTOR));
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        let began = sys::time_ns();
        let flushed = sys::slot_flush(self.handle, self.slot)
            .map(|_| ())
            .map_err(|_| "SLOT_FLUSH failed");
        self.split.flushed(sys::time_ns().saturating_sub(began));
        flushed
    }
}

/// Where the last chunk checked is kept: a file in `/system/updates`, so a later
/// run (after a cut, or a reboot) resumes there; in memory with no `kai-data`.
struct Marks<'a> {
    dir: Option<Handle>,
    memory: Option<Mark>,
    split: &'a Split,
}

impl Checkpoint for Marks<'_> {
    fn load(&mut self) -> Result<Option<Mark>, &'static str> {
        let Some(dir) = self.dir else {
            return Ok(self.memory);
        };
        match folders::read(dir, MARK_FILE) {
            // A file of the wrong size is no mark: the download starts over.
            Ok(Some(bytes)) if bytes.len() == MARK_BYTES => {
                let sha256 = <[u8; 32]>::try_from(&bytes[..32]).map_err(|_| "a bad mark")?;
                let done = u64::from_le_bytes(
                    <[u8; 8]>::try_from(&bytes[32..]).map_err(|_| "a bad mark")?,
                );
                Ok(Some(Mark {
                    sha256,
                    done: usize::try_from(done).map_err(|_| "a bad mark")?,
                }))
            }
            Ok(_) => Ok(None),
            Err(_) => Err("the download's mark cannot be read"),
        }
    }

    fn save(&mut self, mark: Option<Mark>) -> Result<(), &'static str> {
        self.memory = mark;
        let Some(dir) = self.dir else {
            return Ok(());
        };
        let began = sys::time_ns();
        let bytes = mark.map_or_else(Vec::new, |mark| {
            let mut bytes = Vec::with_capacity(MARK_BYTES);
            bytes.extend_from_slice(&mark.sha256);
            bytes.extend_from_slice(&(mark.done as u64).to_le_bytes());
            bytes
        });
        let saved = folders::write(dir, MARK_FILE, &bytes)
            .map_err(|_| "the download's mark cannot be saved");
        self.split.marked(sys::time_ns().saturating_sub(began));
        saved
    }
}

/// The boot record, and the snapshot a failed first boot goes back to.
struct Lever<'a> {
    handle: Handle,
    dirs: &'a Folders,
}

impl Boot for Lever<'_> {
    fn set(&mut self, nv: &Nv) -> Result<(), &'static str> {
        set(self.handle, nv, false).map_err(|why| {
            println!("updated: {why}");
            "the boot record cannot be written"
        })
    }

    /// Before the new slot's first boot: if it fails before it commits, the old
    /// slot boots on this snapshot of `system` (ADR 0008 §10). `home` is never in it.
    fn before_trial(&mut self, job: &Job) -> Result<(), &'static str> {
        let Some(updates) = self.dirs.updates else {
            return Ok(());
        };
        let id = folders::update_snapshot(updates).map_err(|why| {
            println!("updated: {why}");
            "the update snapshot cannot be taken"
        })?;
        println!("updated: took update snapshot {id} of the system volume");
        let pending = bootslot::pending::Pending {
            snapshot: id,
            slot: job.slot,
            release_seq: job.release.seq,
        };
        restore::record_pending(updates, pending).map_err(|why| {
            println!("updated: {why}");
            "the pending update cannot be recorded"
        })
    }
}

/// What a stop says, as the step's failure: a refusal of the repository or the
/// image is `refused:`, as the update disk's are.
fn stopped(stop: &Stop) -> String {
    match stop {
        Stop::Bad(_) => format!("refused: {}", stop.why()),
        _ => stop.why(),
    }
}

/// The machine as `plan` asks about it: the record, which slot runs, and the room
/// the idle slot has.
fn machine(record: &Record, running: Slot, into: Option<Slot>, room: u64) -> Machine<'_> {
    Machine {
        record,
        running,
        into,
        room,
    }
}

/// How fast the image came, for the case to print: the bytes fetched this run (a
/// resumed run kept the first chunks), over the whole stage (the chunks, their
/// checks, the writes and the read-back), in MB/s to one place. The chunks'
/// connections are kept between them (`kainet::http::Keep`, one a host), so
/// the split's count says how many TLS connections they took.
fn speed_line(job: &Job, report: &Report, elapsed_ns: u64) -> String {
    let kept = (report.kept as u64).saturating_mul(CHUNK);
    let bytes = job.release.length.saturating_sub(kept);
    let elapsed_ns = elapsed_ns.max(1);
    // bytes / (ns / 1e9) / 1e6 = bytes * 1000 / ns, in tenths.
    let tenths = u128::from(bytes) * 10_000 / u128::from(elapsed_ns);
    format!(
        "updated: downloaded {bytes} bytes in {} ms: {}.{} MB/s ({} chunks of up to 2 MiB, on kept connections)",
        elapsed_ns / 1_000_000,
        tenths / 10,
        tenths % 10,
        report.fetched
    )
}

/// TUF's reference time (ADR 0008 §7), for [`plan::refresh`] to read as each
/// refresh starts: the metadata asked again after a long download is held to the
/// time it is asked at, not to the time the update started.
fn trust_now(handle: Handle) -> Result<u64, Refused> {
    sys::trust_time(handle).map_err(|e| Refused::Repository(format!("TRUST_TIME: {e:?}")))
}

/// `step=online`: stages the repository's release into the idle slot (in R, the
/// slot `into=` names), and restarts into it at once when `restart_now`;
/// otherwise its one-shot is set and the restart waits (`window.rs`).
pub fn update(handle: Handle, restart_now: bool, args: &str) -> Result<Staged, String> {
    if !test_repository(args) {
        return Err(String::from("step=online takes online=test"));
    }
    let Trusted {
        dirs, mut cache, ..
    } = trusted(handle)?;
    let dest = netdest().ok_or("updated has no NetDest handle")?;
    let info = sys::slot_info(handle, 1).map_err(|e| format!("SLOT_INFO: {e:?}"))?;
    let active = slot_of(info.active)?;
    let mut nv = Nv {
        record: record(handle)?,
        one_shot: Some(active),
    };
    let into = into(args);
    let slot = machine(&nv.record, active, into, 0)
        .slot()
        .map_err(|why| format!("refused: {}", why.why()))?;
    let room = sys::slot_info(handle, slot as u64)
        .map_err(|e| format!("SLOT_INFO: {e:?}"))?
        .sectors
        * SECTOR;

    let config = tls::config().map_err(|e| format!("no TLS configuration: {e:?}"))?;
    let clock = || sys::time_ns();
    let now = || trust_now(handle);
    let hosts = Hosts::mock();
    // Where the time goes, summed over the stage (`split.rs`).
    let split = Split::default();
    let online = |hosts: &Hosts, bulk: bool| {
        // The image is a download: bulk streams have the larger receive buffer.
        // A process gets two, and the download keeps both (the releases host's
        // and the assets host's): the metadata asked again goes on plain ones.
        // No deadline of the dial's own: `Online` ends each request at `REQUEST_NS`.
        let dial = NetDial {
            dest,
            bulk,
            deadline_ns: u64::MAX,
        };
        // The chunks' connections are kept, one a host (the releases host and
        // its assets host): a chunk no longer pays two TLS handshakes.
        let connect = Keep::new(Timed {
            inner: TlsConnect {
                config: config.clone(),
                dial,
            },
            split: &split,
        });
        Online::new(hosts.clone(), connect, &clock, REQUEST_NS)
    };

    let mut repository = online(&hosts, true);
    let (image, list) = plan::refresh(&mut repository, &mut cache, &now)
        .map_err(|why| format!("refused: {}", why.why()))?;
    let release = plan::release_of(&image).map_err(|why| format!("refused: {}", why.why()))?;
    println!(
        "updated: the online repository verifies: slot.img is release {}, {} bytes",
        release.seq, release.length
    );
    let job = plan::plan(
        &image,
        &list,
        &machine(&nv.record, active, into, room),
        &hosts,
    )
    .map_err(|why| format!("refused: {}", why.why()))?;
    let mut over = Over::of(&mut repository);
    let (status, bytes) = over
        .small(&job.list_url, MAX_LIST as u64)
        .map_err(|e| format!("the chunk list: {e:?}"))?;
    if status != 200 {
        return Err(format!("the chunk list answered {status}"));
    }
    let chunks = job
        .chunks(&bytes)
        .map_err(|why| format!("refused: {}", why.why()))?;
    let url = Url::parse(&job.image_url).map_err(|e| format!("the image's address: {e:?}"))?;

    let mut slots = Slots {
        handle,
        slot: job.slot as u64,
        buf: vec![0u8; MAX_IO as usize],
        split: &split,
    };
    let mut marks = Marks {
        dir: dirs.updates,
        memory: None,
        split: &split,
    };
    let mut partial = SlotPartial::new(&mut slots, &mut marks, &job.release);
    let mut lever = Lever {
        handle,
        dirs: &dirs,
    };
    // The metadata again, from a connection of its own and at the time it is
    // asked, once the image has checked out: a long download can span a newer
    // release, or the expiry of the metadata the update started from.
    let mut recheck = || plan::refresh(&mut online(&hosts, false), &mut cache, &now);
    let started = sys::time_ns();
    // A stop that is the network's (a cut, a timeout, a busy server) is not the end:
    // the checked chunks are kept, and another call resumes at the first unchecked.
    let (mut retries, max) = (0, max_retries(args));
    let staged = loop {
        let stopped_at = stage::stage(
            &job,
            &chunks,
            &mut nv,
            &mut lever,
            &mut partial,
            &mut recheck,
            &mut |range, sink| {
                split.begin_call();
                let answer = over.range(&url, range, sink);
                split.end_call();
                answer
            },
        );
        match stopped_at {
            Ok(staged) => break staged,
            Err(stop @ Stop::Retry { .. }) if retries < max => {
                retries += 1;
                let wait_s = match &stop {
                    Stop::Retry { after_s, .. } => after_s.unwrap_or(RETRY_S).min(MAX_WAIT_S),
                    _ => RETRY_S,
                };
                println!(
                    "updated: {}; trying again in {wait_s} s ({retries} of {max})",
                    stop.why()
                );
                sys::sleep_ms(u64::from(wait_s) * 1_000);
            }
            Err(stop) => return Err(stopped(&stop)),
        }
    };
    let elapsed_ns = sys::time_ns().saturating_sub(started);
    println!(
        "updated: wrote release {} into {:?} over TLS and checked it: {} chunks kept, {} fetched",
        staged.release_seq, staged.slot, staged.report.kept, staged.report.fetched
    );
    println!("{}", speed_line(&job, &staged.report, elapsed_ns));
    println!("{}", split.line(elapsed_ns));
    if dirs.trust.is_some() {
        println!("updated: the verified metadata is in /system/trust");
    }
    let (other, release_seq) = (staged.slot, staged.release_seq);
    bootslot::restart_into(&mut nv, other);
    if restart_now {
        println!("updated: restarting into {other:?}");
    }
    // If this set fails the pending record stays as `before_trial` wrote it. `stage`
    // stored `stage_end` already, so the slot is a trial with tries left (above the
    // running slot) whether or not the restart was stored; `step=update` writes both
    // in one set, which is why it can clear the record when that set fails. Here the
    // next start's `reconcile` settles every outcome: the slot committed (held), it
    // never booted (cleared, snapshot dropped) or it failed before it committed (the
    // system volume goes back to the snapshot).
    set(handle, &nv, restart_now).map(|()| Staged {
        slot: other,
        release_seq,
    })
}

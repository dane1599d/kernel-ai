//! Starting the component host from the kernel's ledger: finish a swap a dead host
//! left open, restore the active version with its checkpoint, or start the
//! configured version fresh, or its fallback when that one cannot start (M9d: a
//! boot manifest's good version falls back to 2).

use crate::host::{
    Core, EXIT_NO_VERSION, EXIT_REFUSED, Env, Exit, Host, Mode, Report, Restored, Version, exit,
    export_own,
};
use crate::settings::Settings;
use crate::{Fault, Instance, Reason};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::live::{is_package_label, kind, phase};

impl<E: Env> Host<E> {
    /// Starts from the kernel's ledger: finishes a swap a dead host left open,
    /// restores the active version, or starts the configured one fresh.
    pub fn start(env: E, name: &str, settings: Settings) -> Result<Self, Exit> {
        let mut core = Core::new(env, name, settings);
        let mut restored = core
            .env
            .restore()
            .map_err(|error| exit(EXIT_REFUSED, format!("cannot read the ledger: {error:?}")))?;
        if restored.phase == phase::SWAPPING {
            core.report(&Report {
                reason: Some(Reason::HostRestart),
                label: &restored.candidate,
                ..Report::new(kind::ROLLBACK)
            })?;
            restored.phase = phase::STEADY;
        }
        if restored.phase == phase::EMPTY && !restored.checkpoint.is_empty() {
            let mode = Self::from_saved(&mut core, &restored)?;
            return Ok(Self { core, mode });
        }
        if restored.phase == phase::EMPTY {
            let mode = Self::first(&mut core)?;
            return Ok(Self { core, mode });
        }
        let label = restored.active.clone();
        let mut version = load(&mut core, &label)?;
        let mode = if restored.disabled {
            Mode::Disabled {
                version,
                why: String::from("it was disabled before this host started"),
            }
        } else {
            match restore_saved(&mut core, &mut version, &restored) {
                Ok(blob) => {
                    core.report(&Report {
                        label: &label,
                        schema: u64::from(version.schema),
                        blob: &blob,
                        ..Report::new(kind::RESTORED)
                    })?;
                    core.checkpoint = blob;
                    Mode::Serving(version)
                }
                Err(fault) => {
                    core.report(&Report {
                        reason: Some(fault.reason),
                        detail: &fault.detail,
                        ..Report::new(kind::DISABLED)
                    })?;
                    Mode::Disabled {
                        version,
                        why: format!("{}: {}", fault.reason.name(), fault.detail),
                    }
                }
            }
        };
        let mode = Self::follow_pkg(&mut core, mode)?;
        Ok(Self { core, mode })
    }

    /// `pkg` names the package version an app runs; after an undo or an update
    /// withdrew the one the ledger still names active, it names another, older
    /// or newer. That one is swapped in and committed at once, with no
    /// probation, since the withdrawn one must not answer first; the state
    /// moves and the candidate is checked as in any swap, even one that failed
    /// before. If the swap fails, the named version starts empty: the
    /// withdrawn one never serves again, which `pkg` told the person.
    /// A disabled app does not follow: it waits for `ctl reset`, after which
    /// the empty ledger starts the version `pkg` names. Only a package version
    /// replaces a package version: a build the person swapped in stays.
    fn follow_pkg(core: &mut Core<E>, mode: Mode<E::Instance>) -> Result<Mode<E::Instance>, Exit> {
        let named = core.settings.version.clone();
        let Mode::Serving(active) = mode else {
            return Ok(mode);
        };
        if active.label == named || !is_package_label(&named) || !is_package_label(&active.label) {
            return Ok(Mode::Serving(active));
        }
        let was = active.label.clone();
        let (mode, reply) = crate::swap::swap(core, active, &named, true, false)?;
        let reply = String::from_utf8_lossy(&reply).into_owned();
        core.env.log(&format!(
            "{} runs {was} but pkg names {named}: {reply}",
            core.name
        ));
        if matches!(&mode, Mode::Serving(now) if now.label == named) {
            return Ok(mode);
        }
        // Loaded first: one that cannot load ends the host and costs no state.
        let mut version = load(core, &named)?;
        core.report(&Report {
            reason: Some(Reason::Migrate),
            detail: "pkg names another version, which did not take the state",
            ..Report::new(kind::DISABLED)
        })?;
        core.report(&Report::new(kind::RESET))?;
        core.storage.clear();
        version.instance.view(&core.storage);
        Self::fresh(core, version)
    }

    /// A fresh start on the configured version, or on the fallback when that one
    /// cannot be fetched, staged or started; why goes to the log.
    fn first(core: &mut Core<E>) -> Result<Mode<E::Instance>, Exit> {
        let label = core.settings.version.clone();
        let failed = match load(core, &label).and_then(|version| Self::fresh(core, version)) {
            Ok(mode) => return Ok(mode),
            Err(failed) if failed.code == EXIT_NO_VERSION => failed,
            Err(refused) => return Err(refused),
        };
        let Some(fallback) = core.settings.fallback.clone().filter(|f| *f != label) else {
            return Err(failed);
        };
        core.env
            .log(&format!("{}; starting {fallback} instead", failed.why));
        load(core, &fallback).and_then(|version| Self::fresh(core, version))
    }

    /// After a reboot: the kernel has nothing, but the app's own folder held a
    /// checkpoint ([`crate::saved`]). The configured version imports it, as a
    /// restore from the ledger would, and the kernel is told; a checkpoint it
    /// refuses disables the app until `ctl reset`, never starting it empty over
    /// what was saved.
    fn from_saved(core: &mut Core<E>, saved: &Restored) -> Result<Mode<E::Instance>, Exit> {
        let label = core.settings.version.clone();
        let mut version = load(core, &label)?;
        match restore_saved(core, &mut version, saved) {
            Ok(blob) => {
                let storage = core.storage.clone();
                core.report(&Report {
                    label: &label,
                    schema: u64::from(version.schema),
                    blob: &blob,
                    storage: Some(&storage),
                    ..Report::new(kind::RESTORED)
                })?;
                core.env.log(&format!(
                    "live: {} {label} restored from its saved state",
                    core.name
                ));
                core.checkpoint = blob;
                Ok(Mode::Serving(version))
            }
            Err(fault) => {
                // The kernel's ledger is empty after a reboot: it learns the
                // version from an empty start first, then that it is disabled.
                // Requests are refused until `ctl reset`, so the saved state is
                // not written over until the user chooses to.
                let mode = Self::fresh(core, version)?;
                let Mode::Serving(version) = mode else {
                    return Ok(mode);
                };
                core.report(&Report {
                    reason: Some(fault.reason),
                    detail: &fault.detail,
                    ..Report::new(kind::DISABLED)
                })?;
                Ok(Mode::Disabled {
                    version,
                    why: format!("its saved state: {}: {}", fault.reason.name(), fault.detail),
                })
            }
        }
    }

    /// Starts `version` empty.
    pub(crate) fn fresh(
        core: &mut Core<E>,
        mut version: Version<E::Instance>,
    ) -> Result<Mode<E::Instance>, Exit> {
        let fail = |why: String| exit(EXIT_NO_VERSION, why);
        match version.instance.init() {
            Ok(0) => {}
            Ok(code) => {
                return Err(fail(format!(
                    "version {} failed to start ({code})",
                    version.label
                )));
            }
            Err(fault) => {
                return Err(fail(format!(
                    "version {} failed to start: {}",
                    version.label, fault.detail
                )));
            }
        }
        // After a refused restore the storage is still the saved one, which a
        // state that is small alone can still push over the kernel's limit.
        let blob = export_own(&mut version)
            .and_then(|blob| crate::state::fits(&blob, &core.storage).map(|()| blob))
            .map_err(|fault| {
                fail(format!(
                    "version {} failed to start: {}",
                    version.label, fault.detail
                ))
            })?;
        core.report(&Report {
            label: &version.label,
            schema: u64::from(version.schema),
            blob: &blob,
            ..Report::new(kind::RESTORED)
        })?;
        core.checkpoint = blob;
        Ok(Mode::Serving(version))
    }
}

/// Fetches and stages version `label` to start.
fn load<E: Env>(core: &mut Core<E>, label: &str) -> Result<Version<E::Instance>, Exit> {
    let artifact = core.env.fetch(label).map_err(|error| {
        exit(
            EXIT_NO_VERSION,
            format!("cannot fetch version {label}: {error:?}"),
        )
    })?;
    core.stage(label, artifact, None, false).map_err(|fault| {
        exit(
            EXIT_NO_VERSION,
            format!("cannot load version {label}: {}", fault.detail),
        )
    })
}

/// Splits what was saved into the state and the storage, imports the state into
/// `version`, and re-exports it in the version's schema. What does not split
/// back is never handed to `import` as if it were a state, and an export that
/// does not fit with the storage is refused here, not by the kernel's `TooBig`
/// on RESTORED, which would end the host at every start.
fn restore_saved<E: Env>(
    core: &mut Core<E>,
    version: &mut Version<E::Instance>,
    saved: &Restored,
) -> Result<Vec<u8>, Fault> {
    core.checkpoint = saved.checkpoint.clone();
    let (state, storage) = crate::state::split(&saved.checkpoint).map_err(|why| {
        Fault::new(
            Reason::Migrate,
            format!("the saved state does not read back: {why}"),
        )
    })?;
    core.checkpoint = state;
    core.storage = storage;
    // The version was staged before the storage was read, and its view is a
    // snapshot: its migration must see what was stored, not nothing.
    version.instance.view(&core.storage);
    let blob = restore_into(version, &core.checkpoint, saved.schema)?;
    crate::state::fits(&blob, &core.storage)?;
    Ok(blob)
}

/// Imports `checkpoint` into `version` and re-exports it in the version's schema.
fn restore_into<I: Instance>(
    version: &mut Version<I>,
    checkpoint: &[u8],
    schema: u64,
) -> Result<Vec<u8>, Fault> {
    let from =
        u32::try_from(schema).map_err(|_| Fault::new(Reason::Migrate, "schema out of range"))?;
    match version.instance.import(checkpoint, from)? {
        0 => export_own(version),
        code => Err(Fault::new(
            Reason::Migrate,
            format!("version {} refused the checkpoint ({code})", version.label),
        )),
    }
}

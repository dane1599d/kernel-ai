//! `install-agent <name> badge=<n>` (row P3): the shell's test install of a
//! packaged agent, the package moved as its File handle, run under the badge
//! the shell's roster minted. Until P4's install ask, a test boot's alone.
//!
//! - **From the shell alone**, by the name the kernel gave it (`from_shell`).
//! - **Only in a test boot**: `pkg`'s plan line carries `test.boot`, which
//!   the kernel passes on only in one (`kabi::plan::test_args`). Elsewhere
//!   every agent package, a test fixture or not, is refused.
//! - **Checked before anything is added**: `kaiagent::package::check` reads
//!   the bytes as hostile, as an agent package, and its name must be `name`.
//! - **Then the OS's own path**: the supervisor is told the badge first
//!   (`installed-agent`, which it takes only from this process and only for
//!   an `agent=pkg` line), then the component is added as a package version
//!   (COMP_ADD), and `run <name> version=<label> agent=<n>` starts it, which
//!   the kernel holds to the line's `agent=pkg`.

use super::super::{CALL_MS, supervisor};
use alloc::format;
use alloc::string::String;
use kabi::handle::{Handle, Kind};
use kaipkg::fsvol::FsVolume;
use user::sys;

/// The plan word a test boot's `pkg` line carries (`kabi::plan::TEST_WORD`).
pub(crate) const TEST_BOOT: &str = "test.boot";
/// The most bytes an agent package may be: its component and a header.
const MAX_PACKAGE: u64 = kabi::live::MAX_ARTIFACT as u64 + 64 * 1024;

/// Whether this `pkg` was started in a test boot: the kernel left its
/// `test.boot` word in.
fn test_boot() -> bool {
    let mut args = [0u8; kabi::MAX_ARGS];
    let len = sys::args(&mut args).unwrap_or(0);
    let args = core::str::from_utf8(&args[..len.min(args.len())]).unwrap_or("");
    args.split(' ').any(|word| word == TEST_BOOT)
}

/// `install-agent <name> badge=<n>`, from the shell, with the package's File
/// handle: `ok <name> as <label>`, or why not.
pub(crate) fn install(
    vol: &mut FsVolume<super::super::Calls>,
    rest: &str,
    handles: &[Handle],
) -> Result<String, String> {
    if !test_boot() {
        return Err("an agent package installs only in a test boot until P4".into());
    }
    let text = format!("installed-agent {rest}");
    let installed =
        supervise::InstalledAgent::parse(&text).ok_or("install-agent takes <name> badge=<n>")?;
    let [file] = handles else {
        return Err("install-agent takes the package's File handle and nothing else".into());
    };
    let info = sys::handle_info(*file).map_err(|e| format!("the handle: {e:?}"))?;
    if info.kind() != Some(Kind::File) {
        return Err("install-agent takes a File handle, not another kind".into());
    }
    let package = vol.read_handle(*file, MAX_PACKAGE)?;
    // Read as hostile, before anything is added.
    let checked = kaiagent::package::check(&package)?;
    if checked.header.name != installed.name {
        return Err(format!(
            "the package is {}, not {}",
            checked.header.name, installed.name
        ));
    }
    let files = kaipkg::bundle::files(&package)?;
    let component = files
        .get(1)
        .map(|(_, bytes)| *bytes)
        .ok_or("the package has no component")?;
    // The supervisor first: it takes the badge only for an `agent=pkg` line,
    // so nothing is added under another line's name.
    tell(&installed.encode())?;
    let sha = kaipkg::sha256(component);
    match sys::comp_add(installed.name, component, &sha) {
        Ok(()) | Err(kabi::Error::Busy) => {}
        Err(e) => return Err(format!("COMP_ADD {}: {e:?}", installed.name)),
    }
    let label = kabi::live::package_label(&sha);
    let run = supervise::Run {
        name: installed.name,
        version: &label,
        agent: Some(installed.badge),
    };
    tell(&run.encode())?;
    Ok(format!("ok {} as {label}", installed.name))
}

/// Sends `text` to the supervisor: Ok on its `ok`, else its words.
fn tell(text: &str) -> Result<(), String> {
    let mut reply = [0u8; 256];
    let len = sys::call_route(supervisor(), text.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("the supervisor did not answer {text:?}: {e:?}"))?;
    match core::str::from_utf8(&reply[..len.min(reply.len())]).unwrap_or("") {
        "ok" => Ok(()),
        other => Err(format!("the supervisor refused {text:?}: {other}")),
    }
}

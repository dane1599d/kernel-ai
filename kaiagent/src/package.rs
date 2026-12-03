//! An agent package, checked at install (ADR 0013 section 6, ADR 0011 section 11):
//! a `kai-package 1` header with `kind agent`, then the component `agent.wasm`,
//! whose `kai.app` custom section holds the manifest, the text [`Manifest::parse`]
//! reads, with no second copy of its rules or budgets.
//!
//! The bytes are a package's own, so they are read as hostile. A package is
//! refused unless it is exactly those two files, the header and the manifest are
//! each valid on their own, and the manifest's `id` is the header's `name`: the
//! package that is installed and the agent whose grants are asked for are one.
//!
//! Every install path but one parses headers with
//! [`kaipkg::header::Header::parse`], which refuses `kind agent` by name. The
//! one is `pkg`'s agent path (P4b), which calls [`check`] on the bytes first and
//! then `kaipkg::store::Store::install_agent`: nothing installs an agent package
//! that has not been through here.

use crate::Manifest;
use alloc::format;
use alloc::string::{String, ToString};
use kaipkg::bundle;
use kaipkg::header::{Header, Kind};

/// The component's custom section that holds the manifest, as an app's holds its
/// `kai-app 1` text (ADR 0011 section 1).
pub const MANIFEST_SECTION: &str = "kai.app";

/// What a checked agent package is.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub header: Header,
    pub manifest: Manifest,
}

/// Checks `package`, a `.kpkg`'s bytes, as an agent package.
pub fn check(package: &[u8]) -> Result<Checked, String> {
    let files = bundle::files(package)?;
    let [(_, header), (path, component)] = files.as_slice() else {
        return Err("an agent package is exactly kai-package and agent.wasm".into());
    };
    if *path != bundle::AGENT {
        return Err(format!(
            "an agent package's second file is {}",
            bundle::AGENT
        ));
    }
    let header = core::str::from_utf8(header).map_err(|_| "the header is not text")?;
    let header = Header::parse_with(header, true)?;
    if header.kind != Kind::Agent {
        return Err(format!("a {} package is not an agent", header.kind.name()));
    }
    if component.len() > kabi::live::MAX_ARTIFACT {
        return Err("the component is over 1 MiB".into());
    }
    let text = livecore::artifact::custom_section(component, MANIFEST_SECTION)?
        .ok_or("the component has no kai.app section")?;
    let text = core::str::from_utf8(text).map_err(|_| "the manifest is not text")?;
    let manifest = Manifest::parse(text).map_err(|why| why.to_string())?;
    if manifest.id != header.name {
        return Err(format!(
            "the manifest's id {} is not the package's name {}",
            manifest.id, header.name
        ));
    }
    Ok(Checked { header, manifest })
}

/// An image's offer of `package`, whose index entry's grants are `grants`:
/// checked as [`check`] checks it, and its one grant must be its manifest's
/// count of actions (`kaipkg::catalog::agent_grant`), so the catalogue's row
/// says what the card will (agents plan P4b).
pub fn offered(package: &[u8], grants: &[String]) -> Result<Checked, String> {
    let checked = check(package)?;
    let count = kaipkg::catalog::agent_grant(checked.manifest.actions.len());
    match grants == [count.clone()] {
        true => Ok(checked),
        false => Err(format!("its index grant is not {count}")),
    }
}

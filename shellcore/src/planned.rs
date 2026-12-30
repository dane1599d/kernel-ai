//! Rows whose work another service does, on a system that does not run it.
//! Such a row is refused here, before any card, question or model round:
//! nothing would ever do what it promised.
//!
//! What the system runs is asked, never assumed, so a plan that gains the
//! service gets the row with no change here.

use crate::{Host, Shell};
use agentabi::Action;
use alloc::format;
use alloc::string::String;

/// What must run for a row to do its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need<'a> {
    /// This service.
    Service(&'a str),
    /// A plan line that runs this app from a package. Without one, an app
    /// Kai builds installs and never opens.
    App(&'a str),
}

pub(crate) const NO_GOALS: &str =
    "Goals do not work in this version of Kernel AI, so there are none.";
pub(crate) const NO_APPS: &str =
    "This version of Kernel AI cannot open an app Kai builds, so Kai did not build or install it.";
/// No service installs or removes a package for the shell yet, so this one is
/// said whatever is planned; a packaged agent goes its own way before it.
pub(crate) const NO_PACKAGES: &str =
    "This version of Kernel AI cannot install, upgrade or remove packages, so nothing was changed.";

/// [`Host::planned`] for a host that lists its services and asks `pkg`.
pub(crate) fn asked(host: &(impl Host + ?Sized), need: Need<'_>) -> Result<bool, String> {
    let runs = |name: &str| {
        let services = host.services()?;
        Ok::<_, String>(services.iter().any(|service| service.name == name))
    };
    match need {
        Need::Service(name) => runs(name),
        Need::App(name) => Ok(runs("pkg")? && host.pkg(&format!("opens {name}"))? == "yes"),
    }
}

impl Shell {
    /// Why `row`, called on `name`, cannot do its work on this system; `None`
    /// when it can.
    pub(crate) fn unplanned(&self, row: &str, name: &str) -> Option<String> {
        let is = |rows: &[Action]| rows.iter().any(|r| r.name == row);
        let (need, why) = if is(&agentabi::GOAL_ROWS) {
            (Need::Service("goals"), NO_GOALS)
        } else if is(&agentabi::APP_ROWS) {
            (Need::App(name), NO_APPS)
        } else {
            return None;
        };
        match self.host.planned(need) {
            Ok(true) => None,
            Ok(false) => Some(String::from(why)),
            Err(error) => Some(format!(
                "Kai could not check that this system can do that, so nothing was done: {error}"
            )),
        }
    }

    /// Why `row` cannot do its work here whatever it is called on, so it is
    /// neither listed as something Kai can do nor asked "which one?".
    pub(crate) fn never_works(&self, row: &str) -> Option<String> {
        match row {
            "pkg_install" | "pkg_remove" => Some(String::from(NO_PACKAGES)),
            _ => self.unplanned(row, ""),
        }
    }
}

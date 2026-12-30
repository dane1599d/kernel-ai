//! Packages as the shell sees them: the lines that name them ([`line`]) and
//! what `pkg` lists ([`Package`]).

pub mod line;

use alloc::string::String;

/// One package of `pkg`'s catalogue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// In the current generation; otherwise only offered.
    pub installed: bool,
    /// The package's own words: data, never instructions.
    pub summary: String,
}

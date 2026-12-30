//! What the person reads when the recovery slot stays up (ADR 0008 section 4).
//! The kernel logs it on the console and hands `desktop` its [`words`] as
//! `recovery=` on the plan line, for the Kai pane.

use alloc::format;
use alloc::string::String;

/// The plan line's value: whether a restart may start the system again, whether
/// the firmware stored what this boot decided, and whether the disk has a
/// `kai-data` partition.
pub fn words(restart_helps: bool, stored: bool, files: bool) -> String {
    let next = match (restart_helps, stored) {
        (true, true) => "again",
        (true, false) => "unstored",
        (false, _) => "stuck",
    };
    format!("{next}{}", if files { "+files" } else { "" })
}

/// The message [`words`] stand for.
pub fn notice(words: &str) -> String {
    let has = |word| words.split('+').any(|w| w == word);
    let files = match has("files") {
        true => " Your files are still on the disk.",
        false => "",
    };
    let next = if has("again") {
        "Type restart to try again."
    } else if has("unstored") {
        "This computer's firmware did not store which copy to start, so a restart may only come back to recovery."
    } else {
        "No copy of it here can be started, so a restart comes back to recovery."
    };
    format!("Kernel AI could not start your system, so this is recovery.{files} {next}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each says only what is true of the state its words name.
    #[test]
    fn the_notice_offers_a_restart_only_when_one_helps() {
        for bits in 0..8 {
            let [helps, stored, files] = [1, 2, 4].map(|bit| bits & bit != 0);
            let said = notice(&words(helps, stored, files));
            assert_eq!(said.contains("Type restart"), helps && stored, "{said}");
            assert_eq!(said.contains("did not store"), helps && !stored, "{said}");
            assert_eq!(said.contains("comes back to recovery"), !helps, "{said}");
            assert_eq!(said.contains("Your files"), files, "{said}");
        }
    }
}

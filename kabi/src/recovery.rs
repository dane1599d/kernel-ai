//! What the person reads when the recovery slot stays up (ADR 0008 section 4).
//! The kernel logs it on the console and hands `desktop` its [`words`] as
//! `recovery=` on the plan line, for the Kai pane.

use alloc::format;
use alloc::string::String;

/// The plan line's value: whether a restart may start the system again, and
/// whether the disk has a `kai-data` partition.
pub fn words(restart_helps: bool, files: bool) -> String {
    let next = if restart_helps { "again" } else { "stuck" };
    format!("{next}{}", if files { "+files" } else { "" })
}

/// The message [`words`] stand for.
pub fn notice(words: &str) -> String {
    let has = |word| words.split('+').any(|w| w == word);
    let files = match has("files") {
        true => " Your files are still on the disk.",
        false => "",
    };
    let next = match has("again") {
        true => "Type restart to try again.",
        false => "No copy of it here can be started, so a restart comes back to recovery.",
    };
    format!("Kernel AI could not start your system, so this is recovery.{files} {next}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each says only what is true of the state its words name.
    #[test]
    fn the_notice_offers_a_restart_only_when_one_helps() {
        for (restart_helps, files) in [(true, true), (true, false), (false, true), (false, false)] {
            let said = notice(&words(restart_helps, files));
            assert_eq!(said.contains("Type restart"), restart_helps, "{said}");
            assert_eq!(said.contains("comes back to recovery"), !restart_helps);
            assert_eq!(said.contains("Your files"), files, "{said}");
        }
    }
}

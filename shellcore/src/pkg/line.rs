//! Package lines (ADR 0011 §9), caught before Rhai: `install notes`, and the
//! other systems' spellings of the same few commands. A leading `sudo`, `-y` and
//! `--yes` are ignored: the tier decides, never a flag.

use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Install(Vec<String>),
    Remove(Vec<String>),
    Upgrade,
    Search(String),
    Info(String),
    List,
}

/// The spellings that start each command, longest first so `apt-get install`
/// is not read as `apt` with a stray word.
const INSTALL: &[&[&str]] = &[
    &["apt-get", "install"],
    &["apt", "install"],
    &["dnf", "install"],
    &["brew", "install"],
    &["winget", "install"],
    &["pacman", "-S"],
    &["install"],
];
const REMOVE: &[&[&str]] = &[
    &["apt-get", "remove"],
    &["apt", "remove"],
    &["dnf", "remove"],
    &["brew", "uninstall"],
    &["winget", "uninstall"],
    &["pacman", "-R"],
    &["uninstall"],
    &["remove"],
];
const UPGRADE: &[&[&str]] = &[
    &["apt", "upgrade"],
    &["dnf", "upgrade"],
    &["brew", "upgrade"],
    &["upgrade"],
];

/// Whether `name` is a package name: `[a-z][a-z0-9-]{1,11}`, perhaps with an
/// `@` and a version range after it.
fn is_name(name: &str) -> bool {
    let (base, range) = name.split_once('@').unwrap_or((name, ""));
    let base_ok = kabi::pkgname::is_valid(base);
    let range_ok = !name.contains('@')
        || (!range.is_empty()
            && range.bytes().all(|b| {
                b.is_ascii_digit() || matches!(b, b'.' | b'^' | b'~' | b'=' | b'<' | b'>')
            }));
    base_ok && range_ok
}

fn starts(words: &[&str], spellings: &[&[&str]]) -> Option<usize> {
    spellings
        .iter()
        .find(|s| words.starts_with(s))
        .map(|s| s.len())
}

/// The package names after a command, or why they are not names.
fn names(rest: &[&str]) -> Result<Vec<String>, String> {
    if rest.is_empty() {
        return Err(String::from("name a package, such as `install notes`"));
    }
    rest.iter()
        .map(|word| match is_name(word) {
            true => Ok(String::from(*word)),
            false => Err(alloc::format!("{word} is not a package name")),
        })
        .collect()
}

/// Reads `text` as a package line. `None` when it is not one, so the line goes
/// on to Rhai or the AI; `Some(Err)` when it starts like one but is not right.
pub fn parse(text: &str) -> Option<Result<Command, String>> {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    if words.first() == Some(&"sudo") {
        words.remove(0);
    }
    words.retain(|w| !matches!(*w, "-y" | "--yes"));
    Some(if let Some(n) = starts(&words, INSTALL) {
        names(&words[n..]).map(Command::Install)
    } else if let Some(n) = starts(&words, REMOVE) {
        names(&words[n..]).map(Command::Remove)
    } else if let Some(n) = starts(&words, UPGRADE) {
        match &words[n..] {
            [] => Ok(Command::Upgrade),
            [name] if is_name(name) => Ok(Command::Upgrade),
            _ => Err(String::from("upgrade takes one package, or none for all")),
        }
    } else {
        let query = |rest: &[&str]| rest.join(" ");
        match words.as_slice() {
            ["pkg", "search", rest @ ..] | ["apt", "search", rest @ ..] if !rest.is_empty() => {
                Ok(Command::Search(query(rest)))
            }
            ["pkg", "info", name] | ["apt", "show", name] => match is_name(name) {
                true => Ok(Command::Info(String::from(*name))),
                false => Err(alloc::format!("{name} is not a package name")),
            },
            ["pkg", "list"] | ["apt", "list", "--installed"] => Ok(Command::List),
            ["pkg", ..] => Err(String::from("pkg list, search or info")),
            _ => return None,
        }
    })
}

/// The first word of a package line, which must not be a variable in scope for
/// the line to be one (ADR 0011 §9).
pub fn first_word(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    match words.next()? {
        "sudo" => words.next(),
        word => Some(word),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn install(names: &[&str]) -> Command {
        Command::Install(names.iter().map(|n| String::from(*n)).collect())
    }

    #[test]
    fn every_spelling_of_install_and_remove_reads_alike() {
        for text in [
            "install notes",
            "apt install notes",
            "apt-get install notes",
            "dnf install notes",
            "brew install notes",
            "winget install notes",
            "pacman -S notes",
            "apt install -y notes",
            "install notes --yes",
            "sudo apt install notes",
        ] {
            assert_eq!(parse(text), Some(Ok(install(&["notes"]))), "{text}");
        }
        for text in [
            "remove notes",
            "uninstall notes",
            "apt remove notes",
            "brew uninstall notes",
            "pacman -R notes",
        ] {
            assert_eq!(
                parse(text).unwrap().unwrap(),
                Command::Remove(vec![String::from("notes")]),
                "{text}"
            );
        }
    }

    #[test]
    fn the_other_commands_and_what_is_not_a_package_line() {
        for (text, command) in [
            ("upgrade", Command::Upgrade),
            ("apt upgrade notes", Command::Upgrade),
            (
                "pkg search word list",
                Command::Search(String::from("word list")),
            ),
            ("apt show notes", Command::Info(String::from("notes"))),
            ("apt list --installed", Command::List),
            ("install notes@^2.0", install(&["notes@^2.0"])),
        ] {
            assert_eq!(parse(text), Some(Ok(command)), "{text}");
        }
        assert_eq!(first_word("sudo apt install x"), Some("apt"));
        // Bare search and list stay free for files; other words go on to Rhai.
        for text in [
            "search notes",
            "list",
            "let install = 1",
            "installing is fun",
            "apt",
            "",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        for text in [
            "install",
            "install Notes",
            "install n",
            "install a-name-too-long",
            "install notes@x",
            "install ../x",
            "pkg rollback 3",
            "pkg frobnicate",
            "upgrade a b",
        ] {
            assert!(matches!(parse(text), Some(Err(_))), "{text}");
        }
    }
}

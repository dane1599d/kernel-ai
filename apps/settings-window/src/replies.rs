//! What the system answers a read with, and what the pages make of it. An answer
//! comes from outside the app, so each is checked: text is cut to a line and
//! stripped of control characters, a list is cut to a count, and anything that
//! does not parse is refused with a reason and leaves the page as it was.
//!
//! | Read | Answer |
//! |---|---|
//! | `rules`, `rules <from>` | one line a rule: `<n> <words>` or `S<n> <words>`; a last line `more <n>` when lines are left, which `rules <n>` goes on from |
//! | `grants` | the names of the apps that have effect rows, one a line |
//! | `grants <app>` | one line a row of that app: `<app>`, `<row>` and `allowed` or `withheld`, tab apart |
//! | `about` | `<key>: <value>` lines for `version`, `commit`, `licence`, `source` and `notices` |
//! | `profiles` | one name a line, the one in use marked `* ` |
//! | `apps` | the names of the apps that can nap, one a line |
//! | `file appearance`, `file apps`, `file updates`, `file memory` | the settings file's bytes |
//! | `net`, `net <from>` | one line a network grant: `#<n> <app> <host> <session or always>`, and `more <n>` as `rules` |
//! | `memories`, `memories <from>` | one line a memory: `<n> <words>`, an agent's own `<n> (<agent>) <words>`, the words printable ASCII as the shell's cards show them, and `more <n>` as `rules` |

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use comp_settings::access;
use comp_settings::files::{Appearance, Apps, Memory, Updates};
use comp_settings::{MemoryLine, NetLine, RuleLine, RuleRef, Settings};
use comp_settings_ui::clock;

/// Most lines kept of a list.
pub const MAX_LINES: usize = 64;
/// Longest line kept, in characters.
pub const MAX_LINE: usize = 200;
/// Longest name kept, in bytes.
pub const MAX_NAME: usize = 64;
/// Largest answer read (the host gives no more: `wasmhost::settings::MAX_REPLY`).
pub const MAX_ANSWER: usize = 64 << 10;
/// Most memories kept: all the shell can hold, the person's and agents'
/// together, so the page reaches every one. A list longer than this is not
/// shown cut: the page says it could not be read.
pub const MAX_MEMORIES: usize = kaimem::record::MAX_MEMORIES;
/// A memory's number: at most a `u64`'s 20 digits.
const MAX_MEMORY_ID: usize = 20;
/// The most a `memories` line holds after its number and space: an agent's
/// own memory's `(<agent>) ` and then its words (the shell's
/// `shellcore::memsettings`), as many characters as bytes, since the shell
/// lists the words in printable ASCII.
pub const MAX_MEMORY_WORDS: usize =
    "(".len() + kaimem::record::MAX_AGENT_NAME + ") ".len() + kaimem::record::MAX_TEXT;
/// The widest `memories` line, without its newline.
pub const MAX_MEMORY_LINE: usize = MAX_MEMORY_ID + " ".len() + MAX_MEMORY_WORDS;
/// The most `memories` can come to over all its pages: every memory on the
/// widest line, each with its newline. Each page of it is at most the host's
/// reply.
pub const MAX_MEMORIES_ANSWER: usize = MAX_MEMORIES * (MAX_MEMORY_LINE + 1);

impl Read {
    /// The largest whole answer this read takes, over all its pages.
    pub const fn limit(self) -> usize {
        match self {
            Read::Memories => MAX_MEMORIES_ANSWER,
            _ => MAX_ANSWER,
        }
    }
}

/// `answer` without its last line, and the line after it, if that line is
/// `more <n>`: a long list's page, with the line the next one starts from.
pub fn split_more(answer: &[u8]) -> Option<(&[u8], usize)> {
    let at = answer
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let last = core::str::from_utf8(&answer[at..]).ok()?;
    let n = last.strip_prefix("more ")?;
    let n = (!n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| n.parse().ok())
        .flatten()?;
    Some((&answer[..at.saturating_sub(1)], n))
}

/// The reads the window makes: those it makes when the app starts
/// ([`Read::ALL`]), and `file memory`, which follows each read of the
/// memories, so the start's reads stay within half the host's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    Rules,
    Grants,
    About,
    Profiles,
    Apps,
    FileAppearance,
    FileApps,
    FileUpdates,
    Net,
    Memories,
    FileMemory,
}

impl Read {
    /// All of them: no more than a call may queue (`wasmhost::settings::MAX_QUEUED`).
    pub const ALL: [Read; 10] = [
        Read::Rules,
        Read::Grants,
        Read::About,
        Read::Profiles,
        Read::Apps,
        Read::FileAppearance,
        Read::FileApps,
        Read::FileUpdates,
        Read::Net,
        Read::Memories,
    ];

    /// The request that asks for it.
    pub const fn request(self) -> &'static str {
        match self {
            Read::Rules => "rules",
            Read::Grants => "grants",
            Read::About => "about",
            Read::Profiles => "profiles",
            Read::Apps => "apps",
            Read::FileAppearance => "file appearance",
            Read::FileApps => "file apps",
            Read::FileUpdates => "file updates",
            Read::Net => "net",
            Read::Memories => "memories",
            Read::FileMemory => "file memory",
        }
    }

    /// Puts the answer on the pages, or says why it cannot. `grants` gives the
    /// apps whose rows are still to be read (`grants <app>`, [`apply_rows`]);
    /// the other reads give none.
    pub fn apply(self, settings: &mut Settings, answer: &[u8]) -> Result<Vec<String>, String> {
        if answer.len() > self.limit() {
            return Err(String::from("the answer is too large"));
        }
        match self {
            Read::FileAppearance => settings.appearance = Appearance::decode(answer),
            Read::FileApps => settings.apps = Apps::decode(answer),
            Read::FileUpdates => settings.updates = Updates::decode(answer),
            Read::FileMemory => settings.memory = Memory::decode(answer),
            _ => {
                let text = core::str::from_utf8(answer)
                    .map_err(|_| String::from("the answer is not text"))?;
                match self {
                    Read::Rules => {
                        settings.rules = rules(text);
                        settings.rules_unread = false;
                    }
                    Read::Grants => {
                        let apps = access::parse_apps(text)
                            .ok_or_else(|| String::from("the apps with rows are not readable"))?;
                        // An app no longer listed has nothing left to show.
                        settings.access.retain(|a| apps.contains(&a.app));
                        return Ok(apps);
                    }
                    Read::About => settings.about = about(text),
                    Read::Profiles => {
                        let (names, current) = profiles(text);
                        settings.profiles = names;
                        settings.profile = current;
                    }
                    Read::Apps => settings.nappable = names(text),
                    Read::Net => {
                        settings.net = net(text);
                        settings.net_unread = false;
                    }
                    Read::Memories => {
                        if text.lines().count() > MAX_MEMORIES {
                            return Err(format!("more than {MAX_MEMORIES} memories"));
                        }
                        settings.memories = memories(text);
                        settings.memories_unread = false;
                    }
                    _ => {}
                }
            }
        }
        Ok(Vec::new())
    }
}

impl Read {
    /// One line saying what the answer put on the page, for the log: counts and
    /// the names the pages show, never a rule's or a grant's words, since the
    /// window is private to the agent. `apps` is what [`Read::apply`] gave.
    pub fn summary(self, settings: &Settings, apps: usize) -> String {
        match self {
            Read::Rules => format!("rules {}", settings.rules.len()),
            Read::Grants => format!("grants {apps} apps"),
            Read::About => format!("about {}", settings.about.version),
            Read::Profiles => format!(
                "profiles {}, in force {}",
                settings.profiles.len(),
                settings.profile.as_deref().unwrap_or("none")
            ),
            Read::Apps => format!("apps {} can nap", settings.nappable.len()),
            Read::FileAppearance => format!("appearance theme {}", settings.appearance.theme),
            Read::FileApps => format!("keep running {}", settings.apps.keep_running.len()),
            Read::Net => format!("net {} grants", settings.net.len()),
            // How many, never their words.
            Read::Memories => format!("memories {}", settings.memories.len()),
            Read::FileMemory => format!("memory proposals {}", on_off(settings.memory.proposals)),
            Read::FileUpdates => match settings.updates.restart_window {
                Some((start, end)) => format!("restart window {}-{}", clock(start), clock(end)),
                None => String::from("restart window off"),
            },
        }
    }
}

fn on_off(on: bool) -> &'static str {
    match on {
        true => "on",
        false => "off",
    }
}

/// What `grants <app>` left on the page for the log: how many rows the app has
/// and how many are withheld. Counts only, never a row's name.
pub fn rows_summary(settings: &Settings, app: &str) -> String {
    let rows = settings
        .access
        .iter()
        .find(|a| a.app == app)
        .map_or(&[][..], |a| a.access.as_slice());
    let withheld = rows.iter().filter(|x| !x.allowed).count();
    format!("grants {app} {} rows, {withheld} withheld", rows.len())
}

/// Puts the answer to `grants <app>` on the Access page: that app's rows, and
/// no other app's. An app with no rows left is taken off the page.
pub fn apply_rows(settings: &mut Settings, app: &str, answer: &[u8]) -> Result<(), String> {
    if answer.len() > MAX_ANSWER {
        return Err(String::from("the answer is too large"));
    }
    let text = core::str::from_utf8(answer).map_err(|_| String::from("the answer is not text"))?;
    let rows =
        access::parse_app(app, text).ok_or_else(|| String::from("the rows are not readable"))?;
    access::put(&mut settings.access, app, rows);
    Ok(())
}

/// What the shell said about a change it took, for the log, when it said
/// anything: a removal it could not save says it holds for this boot only and
/// may come back after a restart (#1344's review), which the page alone, with
/// the rule gone, does not show. One line, cut and cleaned as every answer is.
pub fn change_note(answer: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(answer);
    let text = line(text.trim(), 300);
    (!text.is_empty()).then(|| format!("settings: {text}"))
}

/// Characters that are not drawn as themselves: controls, and those that draw
/// nothing or reorder the text around them ([`textsafe::draws_nothing`]). A
/// prepended mark (an Arabic number sign) draws a sign, so a name may hold one.
fn hidden(c: char) -> bool {
    c.is_control() || (textsafe::draws_nothing(c) && !textsafe::prepended_mark(c))
}

/// `text` as one line: a control character or a line or paragraph separator
/// becomes a space, a character that draws nothing goes (so one inside a word
/// does not split it), and it is cut.
fn line(text: &str, max: usize) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\u{2028}' | '\u{2029}' => Some(' '),
            c if c.is_control() => Some(' '),
            c if textsafe::draws_nothing(c) => None,
            c => Some(c),
        })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// A name: non-empty, within [`MAX_NAME`] bytes and free of hidden characters.
fn name(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.len() <= MAX_NAME && !text.chars().any(hidden))
        .then(|| text.to_string())
}

fn names(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in text.lines().filter_map(name) {
        if out.len() < MAX_LINES && !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// `net`'s lines as the Network page shows them; a line out of shape is left
/// out, so it offers no Revoke.
fn net(text: &str) -> Vec<NetLine> {
    let mut out: Vec<NetLine> = Vec::new();
    for l in text.lines() {
        let mut words = l.split(' ');
        let (Some(id), Some(app), Some(host), Some(life), None) = (
            words.next(),
            words.next(),
            words.next(),
            words.next(),
            words.next(),
        ) else {
            continue;
        };
        let id = id
            .strip_prefix('#')
            .filter(|d| d.bytes().all(|b| b.is_ascii_digit()));
        let life = match life {
            "session" => "this session",
            "always" => "always",
            _ => continue,
        };
        let (Some(id), true) = (id.and_then(|d| d.parse().ok()), access::app_ok(app)) else {
            continue;
        };
        if out.len() < MAX_LINES && !out.iter().any(|n| n.id == id) {
            let text = line(&format!("{app}: {host} ({life})"), MAX_LINE);
            out.push(NetLine { id, text });
        }
    }
    out
}

/// `memories`' lines as the page shows them, the first [`MAX_MEMORIES`]; a line
/// out of shape is left out, so it offers no Change or Forget.
fn memories(text: &str) -> Vec<MemoryLine> {
    let mut out: Vec<MemoryLine> = Vec::new();
    for l in text.lines() {
        let Some((id, words)) = l.split_once(' ') else {
            continue;
        };
        let digits = id.len() <= MAX_MEMORY_ID && id.bytes().all(|b| b.is_ascii_digit());
        let id = (!id.is_empty() && digits)
            .then(|| id.parse::<u64>().ok())
            .flatten();
        let text = line(words, MAX_MEMORY_WORDS);
        if let (Some(id), false) = (id, text.is_empty())
            && out.len() < MAX_MEMORIES
            && !out.iter().any(|m| m.id == id)
        {
            out.push(MemoryLine { id, text });
        }
    }
    out
}

fn rules(text: &str) -> Vec<RuleLine> {
    let mut out: Vec<RuleLine> = Vec::new();
    for l in text.lines() {
        let (word, words) = l.split_once(' ').unwrap_or((l, ""));
        // The shell numbers its rules `#2`; the number is what counts.
        let Some(id) = RuleRef::parse(word.strip_prefix('#').unwrap_or(word)) else {
            continue;
        };
        if out.len() < MAX_LINES && !out.iter().any(|r| r.id == id) {
            out.push(RuleLine {
                id,
                text: line(words, MAX_LINE),
            });
        }
    }
    out
}

fn about(text: &str) -> comp_settings::About {
    let mut about = comp_settings::About::default();
    for l in text.lines() {
        let Some((key, value)) = l.split_once(": ") else {
            continue;
        };
        let value = line(value, MAX_LINE);
        match key {
            "version" => about.version = value,
            "commit" => about.commit = value,
            "licence" => about.licence = value,
            "source" => about.source = value,
            "notices" => about.notices = value,
            _ => {}
        }
    }
    about
}

/// The names, and the one marked `* `.
fn profiles(text: &str) -> (Vec<String>, Option<String>) {
    let mut current = None;
    let mut all = Vec::new();
    for l in text.lines() {
        let (marked, rest) = match l.strip_prefix("* ") {
            Some(rest) => (true, rest),
            None => (false, l),
        };
        let Some(found) = name(rest) else { continue };
        if all.len() < MAX_LINES && !all.contains(&found) {
            if marked && current.is_none() {
                current = Some(found.clone());
            }
            all.push(found);
        }
    }
    (all, current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmhost::settings::{Kind, MAX_QUEUED, classify};

    fn read(read: Read, text: &str) -> Settings {
        let mut s = Settings::default();
        read.apply(&mut s, text.as_bytes()).unwrap();
        s
    }

    #[test]
    fn file_memory_is_the_proposals_switch_and_a_read() {
        assert_eq!(classify(Read::FileMemory.request()), Ok(Kind::Read));
        let off = read(Read::FileMemory, "kai-memprefs 1\nproposals off\n");
        assert!(!off.memory.proposals);
        assert_eq!(Read::FileMemory.summary(&off, 0), "memory proposals off");
        let on = read(Read::FileMemory, "");
        assert_eq!(Read::FileMemory.summary(&on, 0), "memory proposals on");
    }

    #[test]
    fn a_change_the_shell_could_not_save_is_noted_and_a_silent_one_is_not() {
        let unsaved = b"Removed rule #1 (process_stop) for this boot: the rules were not \
            saved (no /system/state here), so it may come back after a restart\n";
        let note = change_note(unsaved).unwrap();
        assert!(note.starts_with("settings: Removed rule #1"), "{note}");
        assert!(note.ends_with("may come back after a restart"), "{note}");
        assert_eq!(change_note(b""), None);
        assert_eq!(change_note(b"\n"), None);
    }

    #[test]
    fn memories_lines_become_the_page_and_bad_ones_are_left_out() {
        let s = read(
            Read::Memories,
            concat!(
                "2 My sister is Ana\n",
                "1 I use metric units\n",
                "x not a number\n",
                "3\n",
                "1 again\n",
                "-4 negative\n",
            ),
        );
        let got: Vec<(u64, &str)> = s.memories.iter().map(|m| (m.id, m.text.as_str())).collect();
        assert_eq!(got, [(2, "My sister is Ana"), (1, "I use metric units")]);
        assert!(!s.memories_unread);
        // The log counts them, never their words.
        assert_eq!(Read::Memories.summary(&s, 0), "memories 2");
        assert_eq!(read(Read::Memories, "").memories, []);
    }

    #[test]
    fn net_lines_become_the_network_page_and_bad_ones_are_left_out() {
        let s = read(
            Read::Net,
            concat!(
                "#1 weather api.weather.example session\n",
                "#7 weather maps.weather.example always\n",
                "#x weather a.example session\n",
                "#2 Weather a.example session\n",
                "#3 weather a.example forever\n",
                "#4 weather a.example session extra\n",
                "#1 weather again.example session\n",
            ),
        );
        let texts: Vec<(u32, &str)> = s.net.iter().map(|n| (n.id, n.text.as_str())).collect();
        assert_eq!(
            texts,
            [
                (1, "weather: api.weather.example (this session)"),
                (7, "weather: maps.weather.example (always)"),
            ]
        );
        assert_eq!(Read::Net.summary(&s, 0), "net 2 grants");
        assert_eq!(read(Read::Net, "").net, []);
    }

    #[test]
    fn the_start_reads_fit_one_call_and_are_all_reads() {
        assert!(Read::ALL.len() <= MAX_QUEUED);
        for r in Read::ALL {
            assert_eq!(classify(r.request()), Ok(Kind::Read), "{}", r.request());
        }
    }

    #[test]
    fn rules_are_numbered_lines_and_standing_instructions_carry_an_s() {
        let s = read(
            Read::Rules,
            "1 allow stop of cache\nS2 on minimize(notes) -> app_suspend(notes)\nbad line\n1 again\n\u{1b}[31m3 x",
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].id, RuleRef::Rule(1));
        assert_eq!(s.rules[0].text, "allow stop of cache");
        assert_eq!(s.rules[1].id, RuleRef::Instruction(2));
    }

    #[test]
    fn the_shells_numbered_lines_read_too() {
        let s = read(
            Read::Rules,
            "#1 allow stop of cache\n#S2 on idle -> x\n#x nope",
        );
        assert_eq!(s.rules.len(), 2);
        assert_eq!(s.rules[0].id, RuleRef::Rule(1));
        assert_eq!(s.rules[1].id, RuleRef::Instruction(2));
    }

    #[test]
    fn characters_that_are_not_drawn_as_themselves_are_taken_out() {
        let s = read(
            Read::Rules,
            "1 allow\u{202e}evil\u{200b}\u{2028}tail\n2 ok\u{feff}",
        );
        assert_eq!(s.rules[0].text, "allowevil tail");
        assert_eq!(s.rules[1].text, "ok");
        let s = read(Read::Apps, "no\u{200b}tes\nfiles\n");
        assert_eq!(s.nappable, ["files"]);
        let s = read(Read::Profiles, "qui\u{202e}et\nfocus");
        assert_eq!(s.profiles, ["focus"]);
        // textsafe's list: the soft hyphen, the Arabic letter mark, a
        // variation selector and the tag characters were drawn before; one
        // inside a word goes and does not split it.
        let s = read(Read::Rules, "1 a\u{ad}b\u{61c}c\u{fe0f}d\u{e0041}e");
        assert_eq!(s.rules[0].text, "abcde");
        // A name may hold an Arabic number sign, which draws.
        let s = read(Read::Apps, "files\u{600}2\nno\u{fe0f}tes\n");
        assert_eq!(s.nappable, ["files\u{600}2"]);
    }

    #[test]
    fn an_answer_over_the_host_s_limit_is_refused() {
        let mut s = Settings::default();
        let big = alloc::vec![b'a'; MAX_ANSWER + 1];
        assert!(Read::Apps.apply(&mut s, &big).is_err());
        assert!(Read::FileAppearance.apply(&mut s, &big).is_err());
        assert!(s.nappable.is_empty());
        let edge = alloc::vec![b'\n'; MAX_ANSWER];
        assert!(Read::Apps.apply(&mut s, &edge).is_ok());
        assert_eq!(MAX_ANSWER, wasmhost::settings::MAX_REPLY);
    }

    #[test]
    fn about_takes_its_known_keys_and_cuts_the_rest() {
        let long = "x".repeat(500);
        let s = read(
            Read::About,
            &format!(
                "version: 0.1.0-dev\ncommit: abc123\nlicence: MPL-2.0\nsource: github.com/x/y\nnotices: {long}\nother: 1\nno colon"
            ),
        );
        assert_eq!(s.about.version, "0.1.0-dev");
        assert_eq!(s.about.licence, "MPL-2.0");
        assert_eq!(s.about.notices.chars().count(), MAX_LINE);
    }

    #[test]
    fn profiles_mark_the_one_in_use() {
        let s = read(
            Read::Profiles,
            "balanced\n* quiet\nfocus\n* second\nquiet\n",
        );
        assert_eq!(s.profiles, ["balanced", "quiet", "focus", "second"]);
        assert_eq!(s.profile.as_deref(), Some("quiet"));
        let s = read(Read::Profiles, "a\nb");
        assert_eq!(s.profile, None);
    }

    #[test]
    fn apps_are_names_without_repeats_or_control_characters() {
        let s = read(Read::Apps, "notes\nfiles\nnotes\nbad\u{7}name\n\n");
        assert_eq!(s.nappable, ["notes", "files"]);
    }

    #[test]
    fn lists_are_cut_to_a_count() {
        let many: String = (0..200).map(|i| format!("app{i}\n")).collect();
        assert_eq!(read(Read::Apps, &many).nappable.len(), MAX_LINES);
        let rules: String = (1..200).map(|i| format!("{i} rule\n")).collect();
        assert_eq!(read(Read::Rules, &rules).rules.len(), MAX_LINES);
    }

    #[test]
    fn grants_names_the_apps_and_an_app_no_longer_named_leaves_the_page() {
        let mut s = Settings::default();
        assert!(Read::Grants.apply(&mut s, b"Not An App").is_err());
        assert!(Read::Grants.apply(&mut s, &[0xff, 0xfe]).is_err());
        assert_eq!(
            Read::Grants.apply(&mut s, b"").unwrap(),
            Vec::<String>::new()
        );
        let apps = Read::Grants
            .apply(&mut s, b"notes\nfiles\nnotes\n")
            .unwrap();
        assert_eq!(apps, ["notes", "files"]);
        apply_rows(&mut s, "notes", b"notes\tnotes_add\tallowed\n").unwrap();
        apply_rows(&mut s, "files", b"files\tfs_list\twithheld\n").unwrap();
        assert_eq!(s.access.len(), 2);
        // A later list without `files` takes its rows off the page; one with
        // nothing readable leaves the page as it was.
        assert_eq!(Read::Grants.apply(&mut s, b"notes\n").unwrap(), ["notes"]);
        assert_eq!(s.access.len(), 1);
        assert!(Read::Grants.apply(&mut s, b"junk here").is_err());
        assert_eq!(s.access.len(), 1);
    }

    #[test]
    fn an_apps_rows_are_its_own_and_nothing_else_is_put_on_the_page() {
        let mut s = Settings::default();
        let rows = "notes\tnotes_add\tallowed\nnotes\tfs_write\twithheld\n";
        apply_rows(&mut s, "notes", rows.as_bytes()).unwrap();
        assert_eq!(s.access.len(), 1);
        assert_eq!(s.access[0].access.len(), 2);
        // Another app's lines in this app's answer are not put on the page.
        let mixed = "notes\tnotes_add\tallowed\nbrowser\tnet_fetch\tallowed\n";
        apply_rows(&mut s, "notes", mixed.as_bytes()).unwrap();
        assert_eq!(s.access.len(), 1);
        assert_eq!(s.access[0].access.len(), 1);
        // Only another app's lines, or junk, is refused and leaves the page.
        assert!(apply_rows(&mut s, "notes", b"browser\tnet_fetch\tallowed\n").is_err());
        assert!(apply_rows(&mut s, "notes", b"junk").is_err());
        assert!(apply_rows(&mut s, "notes", &[0xff, 0xfe]).is_err());
        assert_eq!(s.access[0].access.len(), 1);
        // No rows left takes the app off the page.
        apply_rows(&mut s, "notes", b"").unwrap();
        assert!(s.access.is_empty());
        let big = alloc::vec![b'\n'; MAX_ANSWER + 1];
        assert!(apply_rows(&mut s, "notes", &big).is_err());
    }

    /// What the app takes from the shell is what it can send back.
    #[test]
    fn every_app_and_row_listed_is_one_the_host_takes_in_a_request() {
        let mut s = Settings::default();
        let apps = Read::Grants.apply(&mut s, b"a-b\nc2\n").unwrap();
        for app in &apps {
            let read = alloc::format!("grants {app}");
            assert_eq!(classify(&read), Ok(Kind::Read), "{read}");
        }
        apply_rows(&mut s, "a-b", b"a-b\tfs_list\tallowed\n").unwrap();
        apply_rows(&mut s, "c2", b"c2\tx9\twithheld\n").unwrap();
        for app in &s.access {
            for x in &app.access {
                for verb in ["grants-revoke", "grants-restore"] {
                    let request = alloc::format!("{verb} {} {}", app.app, x.row);
                    assert_eq!(classify(&request), Ok(Kind::Change), "{request}");
                }
            }
        }
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_the_default() {
        let mut s = Settings::default();
        let before = s.clone();
        Read::FileAppearance.apply(&mut s, b"junk").unwrap();
        Read::FileApps.apply(&mut s, &[0xff; 32]).unwrap();
        Read::FileUpdates.apply(&mut s, b"").unwrap();
        assert_eq!(s, before);
    }

    #[test]
    fn a_settings_file_is_read_with_its_own_decoder() {
        let mut s = Settings::default();
        Read::FileApps
            .apply(&mut s, b"kai-keep 1\nnotes\n")
            .unwrap();
        assert!(s.apps.keeps("notes"));
        Read::FileAppearance
            .apply(&mut s, b"kai-appearance 1\ntheme = light\nlegible = on\n")
            .unwrap();
        assert_eq!(s.appearance.theme, "light");
        assert!(s.appearance.legible);
        Read::FileUpdates
            .apply(&mut s, b"kai-updates 1\nrestart-window 120 300\n")
            .unwrap();
        assert_eq!(s.updates.restart_window, Some((120, 300)));
    }

    #[test]
    fn each_read_says_what_it_put_on_the_pages_without_the_words_of_a_rule() {
        let mut s = Settings::default();
        let mut say = |read: Read, text: &str| {
            let apps = read.apply(&mut s, text.as_bytes()).unwrap();
            read.summary(&s, apps.len())
        };
        let rules = "1 allow stop of cache\nS2 on idle -> x\n";
        assert_eq!(say(Read::Rules, rules), "rules 2");
        assert_eq!(say(Read::Grants, "notes\nfiles\n"), "grants 2 apps");
        assert_eq!(
            say(Read::About, "version: 0.1.0-dev\ncommit: abc\n"),
            "about 0.1.0-dev"
        );
        assert_eq!(
            say(Read::Profiles, "balanced\n* quiet\nfocus\n"),
            "profiles 3, in force quiet"
        );
        assert_eq!(say(Read::Apps, "notes\nfiles\n"), "apps 2 can nap");
        assert_eq!(
            say(Read::FileAppearance, "kai-appearance 1\ntheme = light\n"),
            "appearance theme light"
        );
        assert_eq!(say(Read::FileApps, "kai-keep 1\nnotes\n"), "keep running 1");
        assert_eq!(say(Read::FileUpdates, ""), "restart window off");
        assert_eq!(
            say(Read::FileUpdates, "kai-updates 1\nrestart-window 120 300\n"),
            "restart window 02:00-05:00"
        );
        assert!(!say(Read::Rules, rules).contains("cache"));
    }
}

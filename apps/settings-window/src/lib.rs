//! The Settings app in the OS (P4 task 7): [`SettingsWindow`] is
//! `comp-settings`'s model with the window `comp-settings-ui` builds from it. It
//! opens its window when it starts and redraws after each event. It reads and
//! changes the system through `kai:settings`, a granted interface
//! (`wit/kai-settings/settings.wit`): when it starts it asks for everything the
//! pages show ([`replies::Read`]); a choice in the window becomes a request
//! ([`requests`]); and the pages change only when the answer says it is done.
//! A refused request, such as a change comphost will not pass on because no
//! person pressed the key, is put back by the redraw.
//!
//! The requests are queued by `send` and answered in a later call
//! (`replies.on-reply`), so nothing here waits on the system.

#![cfg_attr(target_family = "wasm", no_std)]

extern crate alloc;

#[cfg(target_family = "wasm")]
mod bind;
pub mod replies;
pub mod requests;

use alloc::string::String;
use alloc::vec::Vec;
use comp_settings::{Intent, Page, Settings};
use comp_settings_ui::{SIZE, View};
use comp_ui_bind::{OnUi, Shown, Sink};
use compsdk::app::{Event, Events};
use compsdk::{Component, ImportError};
use minicbor::{Decode, Encode};
use replies::Read;
use requests::Applied;
use uikit::widget::{UiError, UiEvent, Value};

/// The component's state schema.
pub const SCHEMA: u32 = 1;
/// The window's title.
pub const TITLE: &str = "Settings";
/// Most requests waiting for an answer.
const MAX_PENDING: usize = 32;
/// Most `grants <app>` reads waiting at once. The host keeps at most
/// `wasmhost::settings::MAX_QUEUED` requests of a call, and the shell lists up
/// to 32 apps, so the rest are asked as these are answered.
const ROWS_IN_FLIGHT: usize = 4;

/// What the checkpoint keeps: nothing. The page shown is not state, because
/// `settings_open` moves it and is a read-only row, and the host refuses a
/// read-only row that changes the checkpoint (the desktop tour caught it). A
/// restart starts on the first page; everything the pages show is read again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Encode, Decode)]
pub struct V1 {}

/// What a request is waiting to do when its answer comes.
enum Pending {
    /// Put the answer on a page.
    Read(Read),
    /// Put the answer on a page as the rows of this app.
    Rows(String),
    /// A long list's later page: the answer so far, and the page to come.
    More(Read, Vec<u8>),
    /// Show the change.
    Change(Applied),
}

/// `kai:settings/settings.send`; on the host, where there is no system, the
/// ticket of a request that is never answered.
fn send(request: &str) -> u32 {
    #[cfg(target_family = "wasm")]
    return bind::send(request);
    #[cfg(not(target_family = "wasm"))]
    {
        let _ = request;
        0
    }
}

fn log(text: &str) {
    #[cfg(target_family = "wasm")]
    compsdk::log(text);
    #[cfg(not(target_family = "wasm"))]
    let _ = text;
}

/// The word `settings_open` takes for `page`. A match, so a page added to
/// [`Page::ALL`] is a compile error here and not a page that cannot be named.
fn page_word(page: Page) -> &'static str {
    match page {
        Page::Appearance => "appearance",
        Page::Access => "access",
        Page::Rules => "rules",
        Page::Apps => "apps",
        Page::Updates => "updates",
        Page::Network => "network",
        Page::About => "about",
        Page::Memories => "memories",
    }
}

pub struct SettingsWindow {
    pub settings: Settings,
    view: View,
    shown: Shown,
    /// Requests sent and not answered, by ticket.
    pending: Vec<(u32, Pending)>,
    /// Apps whose rows are still to be asked for, next first.
    to_ask: Vec<String>,
    /// An edit or Forget all went to the shell's card, whose answer Settings
    /// is not told: the memories are read again on the window's next event.
    memories_stale: bool,
}

impl SettingsWindow {
    fn new(page: usize) -> Self {
        Self {
            settings: Settings::default(),
            view: View::page(page),
            // The rules and grants it shows are typed-only data: Kai must not
            // read them or park the focus on Revoke.
            shown: Shown::private(),
            pending: Vec::new(),
            to_ask: Vec::new(),
            memories_stale: false,
        }
    }

    /// Draws the window through `sink`: opens it if it is closed.
    pub fn present(&mut self, sink: &mut dyn Sink) -> Result<(), UiError> {
        let tree = comp_settings_ui::build(&self.settings, &mut self.view);
        self.shown.present(sink, TITLE, SIZE, tree)
    }

    /// Draws the window, or logs why it could not.
    #[cfg(target_family = "wasm")]
    fn present_logged(&mut self) {
        if let Err(e) = self.present(&mut comp_ui_bind::bind::View) {
            compsdk::log(&alloc::format!("settings window: {e:?}"));
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn present_logged(&mut self) {}

    /// The window's open id, if it is open.
    pub fn window(&self) -> Option<u32> {
        self.shown.id()
    }

    /// The page the window shows.
    pub fn page(&self) -> usize {
        self.view.page
    }

    /// Marks `read`'s list as not read, so its page says so and not that it
    /// is empty.
    fn unread(&mut self, read: Read) {
        self.settings
            .set_unread(read == Read::Net, read == Read::Rules);
        // A list kept from an earlier read would show as the whole of it.
        if read == Read::Memories {
            self.settings.memories.clear();
            self.settings.memories_unread = true;
        }
    }

    fn wait_for(&mut self, ticket: u32, what: Pending) {
        if self.pending.len() == MAX_PENDING {
            self.pending.remove(0);
        }
        self.pending.push((ticket, what));
    }

    /// Asks for the rows of the next apps, as many as may wait at once.
    fn ask_rows(&mut self) {
        let waiting = |p: &Vec<(u32, Pending)>| {
            p.iter()
                .filter(|(_, what)| matches!(what, Pending::Rows(_)))
                .count()
        };
        while waiting(&self.pending) < ROWS_IN_FLIGHT && !self.to_ask.is_empty() {
            let app = self.to_ask.remove(0);
            let ticket = send(&alloc::format!("grants {app}"));
            self.wait_for(ticket, Pending::Rows(app));
        }
    }

    /// Asks for everything the pages show.
    fn read_all(&mut self) {
        self.to_ask.clear();
        for read in Read::ALL {
            let ticket = send(read.request());
            self.wait_for(ticket, Pending::Read(read));
        }
    }

    /// Sends the requests for `intent`.
    fn carry_out(&mut self, intent: &Intent) {
        for p in requests::plan(&self.settings.appearance, intent) {
            let ticket = send(&p.request);
            self.wait_for(ticket, Pending::Change(p.then));
        }
    }

    /// The answer to the request with `ticket`.
    pub fn on_reply(&mut self, ticket: u32, outcome: Result<Vec<u8>, String>) {
        let Some(at) = self.pending.iter().position(|(t, _)| *t == ticket) else {
            return;
        };
        let (_, what) = self.pending.remove(at);
        match (what, outcome) {
            (what, Err(why)) => {
                // A list that could not be read is not an empty one.
                if let Pending::Read(read) | Pending::More(read, _) = what {
                    self.unread(read);
                }
                log(&alloc::format!("settings: refused: {why}"));
            }
            (Pending::More(read, have), Ok(answer)) => self.page_of(read, have, answer),
            (Pending::Read(read), Ok(answer)) => self.page_of(read, Vec::new(), answer),
            (Pending::Rows(app), Ok(answer)) => {
                match replies::apply_rows(&mut self.settings, &app, &answer) {
                    Ok(()) => log(&alloc::format!(
                        "settings: {}",
                        replies::rows_summary(&self.settings, &app)
                    )),
                    Err(why) => log(&alloc::format!("settings: grants {app}: {why}")),
                }
            }
            (Pending::Change(then), Ok(answer)) => {
                // Its ok text is kept (#1344's review): a removal the shell could
                // not save holds for this boot only, and the log says so.
                if let Some(note) = replies::change_note(&answer) {
                    log(&note);
                }
                // What the shell kept is read again, so the page shows its word
                // for it and not only what was asked.
                let again = then.read_back();
                // The card's answer comes later: the next event reads again.
                if let Applied::Intent(Intent::EditMemory { .. } | Intent::ForgetAllMemories) =
                    &then
                {
                    self.memories_stale = true;
                }
                // A row withheld or given back is read again for that app.
                let rows = match &then {
                    Applied::Intent(Intent::Revoke { app, .. } | Intent::Restore { app, .. }) => {
                        Some(app.clone())
                    }
                    _ => None,
                };
                match then {
                    Applied::Theme(theme) => self.settings.appearance.theme = theme,
                    Applied::Legible(on) => self.settings.appearance.legible = on,
                    Applied::ReducedMotion(on) => self.settings.appearance.reduced_motion = on,
                    Applied::TimeZone(min) => self.settings.appearance.time_zone_min = min,
                    Applied::Intent(intent) => self.settings.applied(&intent),
                }
                if let Some(read) = again {
                    let ticket = send(read.request());
                    self.wait_for(ticket, Pending::Read(read));
                }
                if let Some(app) = rows {
                    let ticket = send(&alloc::format!("grants {app}"));
                    self.wait_for(ticket, Pending::Rows(app));
                }
            }
        }
        // Whatever the answer was, the next apps' rows are asked for as room
        // comes.
        self.ask_rows();
        self.present_logged();
    }

    /// A read's answer, or one page of it: `net` and `rules` end in `more <n>`
    /// when lines are left, and the next page is asked for; the whole is put
    /// on the pages when the last one comes.
    fn page_of(&mut self, read: Read, mut have: Vec<u8>, answer: Vec<u8>) {
        let paged = matches!(read, Read::Net | Read::Rules | Read::Memories);
        // The memories are read whole, up to all the shell can hold: with
        // that many already and more to come, no page past it is asked for,
        // and the list is unread, never shown cut.
        let full = |have: &[u8]| {
            read == Read::Memories
                && have.iter().filter(|&&b| b == b'\n').count() >= replies::MAX_MEMORIES
        };
        if let Some((body, next)) = replies::split_more(&answer).filter(|_| paged) {
            have.extend_from_slice(body);
            have.push(b'\n');
            if have.len() > read.limit() || full(&have) {
                self.unread(read);
                log(&alloc::format!(
                    "settings: {}: the answer is too large",
                    read.request()
                ));
                return;
            }
            let ticket = send(&alloc::format!("{} {next}", read.request()));
            self.wait_for(ticket, Pending::More(read, have));
            return;
        }
        have.extend_from_slice(&answer);
        self.put(read, &have);
    }

    /// The read that follows `read`: the memory-proposals switch after the
    /// memories, which its page shows above them.
    fn after(&mut self, read: Read) {
        if read == Read::Memories {
            let ticket = send(Read::FileMemory.request());
            self.wait_for(ticket, Pending::Read(Read::FileMemory));
        }
    }

    /// Puts a read's whole answer on the pages.
    fn put(&mut self, read: Read, answer: &[u8]) {
        match read.apply(&mut self.settings, answer) {
            Ok(apps) => {
                // What each page was given, for the log: the window is
                // private to the agent, so a case reads it here.
                log(&alloc::format!(
                    "settings: {}",
                    read.summary(&self.settings, apps.len())
                ));
                // Only `grants` names apps to ask for; another read's answer
                // must not empty the queue.
                if read == Read::Grants {
                    self.to_ask = apps;
                }
                self.after(read);
            }
            Err(why) => {
                self.unread(read);
                log(&alloc::format!("settings: {}: {why}", read.request()));
            }
        }
    }

    /// Reads the memories again before `event` is handled, if a card may have
    /// changed them since the last read, or `event` turns to their page; not
    /// while a read of them is waiting.
    fn read_memories_for(&mut self, event: &UiEvent) {
        let to_page = matches!(event, UiEvent::Changed(comp_settings_ui::TABS, Value::Index(i))
            if Page::ALL.get(*i as usize) == Some(&Page::Memories));
        let waiting = self.pending.iter().any(|(_, p)| {
            matches!(
                p,
                Pending::Read(Read::Memories) | Pending::More(Read::Memories, _)
            )
        });
        if (self.memories_stale || to_page) && !waiting {
            self.memories_stale = false;
            let ticket = send(Read::Memories.request());
            self.wait_for(ticket, Pending::Read(Read::Memories));
        }
    }

    /// `settings_open`: shows a page, by the word the agent uses for it.
    pub fn act_open(&mut self, word: &str) -> Result<String, String> {
        let word = word.trim().to_ascii_lowercase();
        // The agent never opens the memories' page: it would put Forget under
        // the person's keys. Kai's `memory_list` shows them.
        let opens = |page: &&Page| **page != Page::Memories;
        let at = Page::ALL
            .iter()
            .position(|page| opens(&page) && page_word(*page) == word)
            .ok_or_else(|| {
                let words: Vec<&str> = Page::ALL
                    .iter()
                    .filter(opens)
                    .map(|page| page_word(*page))
                    .collect();
                alloc::format!("Pages: {}.", words.join(", "))
            })?;
        self.view = View::page(at);
        self.present_logged();
        Ok(alloc::format!("Showing {}.", Page::ALL[at].title()))
    }
}

impl OnUi for SettingsWindow {
    fn on_ui(&mut self, sink: &mut dyn Sink, window: u32, event: &UiEvent) -> Result<(), UiError> {
        if self.shown.id() != Some(window) {
            return Ok(());
        }
        if *event == UiEvent::CloseRequested {
            return self.shown.closed(sink, window).map(|_| ());
        }
        self.shown.heard(event);
        self.read_memories_for(event);
        let (redraw, intent) = comp_settings_ui::on_ui(&self.settings, &mut self.view, event);
        if let Some(intent) = intent {
            self.carry_out(&intent);
        }
        match redraw {
            true => self.present(sink),
            false => Ok(()),
        }
    }
}

impl Events for SettingsWindow {
    /// Reads the settings when the OS says the app started; it has no effects.
    fn on_event(&mut self, event: Event) {
        if event == Event::Started {
            self.read_all();
        }
    }
}

impl Component for SettingsWindow {
    const SCHEMA: u32 = SCHEMA;

    /// A window on the first page, with the model's defaults until the reads
    /// come back.
    fn init() -> Self {
        let mut app = Self::new(0);
        app.present_logged();
        app
    }

    /// A new version starts on the first page; a state it cannot read, or of
    /// another schema, is refused.
    fn import(state: &[u8], from_schema: u32) -> Result<Self, ImportError> {
        if from_schema != SCHEMA {
            return Err(ImportError::Unsupported);
        }
        let _: V1 = compsdk::state::decode(state, SCHEMA).ok_or(ImportError::Bad)?;
        let mut app = Self::new(0);
        app.present_logged();
        Ok(app)
    }

    /// The same bytes whatever page is shown.
    fn export(&self, schema: u32) -> Option<Vec<u8>> {
        (schema == SCHEMA).then(|| compsdk::state::encode(SCHEMA, &V1 {}))
    }

    fn health(&self) -> u32 {
        0
    }

    fn self_test(&self) -> u32 {
        0
    }
}

compsdk::component!(SettingsWindow);
compsdk::events!(SettingsWindow);
#[cfg(target_family = "wasm")]
comp_ui_bind::input!(SettingsWindow);

#[cfg(test)]
mod tests {
    use super::*;
    use comp_ui_bind::tree::Entry;
    use uikit::widget::NodeId;

    /// `kai:ui/view` that notes each call, and may refuse to keep a window
    /// from the agent.
    #[derive(Default)]
    struct Calls {
        said: Vec<&'static str>,
        shares: bool,
    }

    impl Sink for Calls {
        fn open(&mut self, _: &str, _: u16, _: u16) -> Result<u32, UiError> {
            self.said.push("open");
            Ok(1)
        }
        fn put(&mut self, _: u32, _: &Entry) -> Result<(), UiError> {
            self.said.push("put");
            Ok(())
        }
        fn remove(&mut self, _: u32, _: NodeId) -> Result<(), UiError> {
            self.said.push("remove");
            Ok(())
        }
        fn commit(&mut self, _: u32) -> Result<(), UiError> {
            self.said.push("commit");
            Ok(())
        }
        fn close(&mut self, _: u32) -> Result<(), UiError> {
            self.said.push("close");
            Ok(())
        }
        fn set_agent_private(&mut self, _: u32, private: bool) -> Result<(), UiError> {
            self.said.push(if private { "private" } else { "shared" });
            match self.shares {
                true => Err(UiError::NoWindow),
                false => Ok(()),
            }
        }
    }

    /// Each time the window opens it is kept from the agent before any of its
    /// tree is sent; a system that will not keep it shows nothing.
    #[test]
    fn the_window_is_private_before_any_of_it_is_sent() {
        let mut app = SettingsWindow::new(0);
        for _ in 0..2 {
            let mut os = Calls::default();
            app.present(&mut os).unwrap();
            assert_eq!(os.said[..3], ["open", "private", "put"]);
            app.on_ui(&mut os, 1, &UiEvent::CloseRequested).unwrap();
            assert_eq!((os.said.last(), app.window()), (Some(&"close"), None));
        }
        let mut os = Calls {
            shares: true,
            ..Calls::default()
        };
        assert_eq!(app.present(&mut os), Err(UiError::NoWindow));
        assert_eq!(os.said, ["open", "private", "close"]);
        assert_eq!(app.window(), None);
    }

    /// The window moves a switch itself; the page changes only when the answer
    /// says it is done, so until then the switch is put back.
    #[test]
    fn a_switch_is_put_back_until_its_change_is_done() {
        let mut app = SettingsWindow::new(0);
        let mut os = Calls::default();
        app.present(&mut os).unwrap();
        os.said.clear();
        let moved = UiEvent::Changed(comp_settings_ui::LEGIBLE, Value::On(true));
        app.on_ui(&mut os, 1, &moved).unwrap();
        assert_eq!(os.said, ["put", "commit"]);
    }

    #[test]
    fn every_page_opens_by_its_word_and_a_wrong_word_lists_them_all() {
        let mut app = SettingsWindow::new(0);
        let opened = Page::ALL.iter().filter(|p| **p != Page::Memories);
        for &page in opened.clone() {
            let said = app.act_open(&page_word(page).to_ascii_uppercase());
            assert_eq!(said, Ok(format!("Showing {}.", page.title())), "{page:?}");
            assert_eq!(Page::ALL[app.page()], page);
        }
        let why = app.act_open("everything").unwrap_err();
        for &page in opened {
            assert!(why.contains(page_word(page)), "{why}");
        }
        assert!(why.contains("network"), "{why}");
    }

    /// The agent's `settings_open` never shows the memories' page, where
    /// Forget would sit under the person's keys.
    #[test]
    fn the_agent_cannot_open_the_memories_page() {
        let mut app = SettingsWindow::new(0);
        let why = app.act_open("memories").unwrap_err();
        assert!(!why.contains("memories"), "{why}");
        assert_eq!(app.page(), 0);
    }

    /// Each read of the memories is followed by the proposals switch, which
    /// the page shows above them: off is shown off.
    #[test]
    fn the_memories_read_is_followed_by_the_proposals_switch() {
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Memories)));
        app.on_reply(7, Ok(b"1 I use metric units".to_vec()));
        let ticket = app
            .pending
            .iter()
            .find(|(_, p)| matches!(p, Pending::Read(Read::FileMemory)))
            .map(|(t, _)| *t)
            .expect("the switch is read");
        assert!(app.settings.memory.proposals);
        app.on_reply(ticket, Ok(b"kai-memprefs 1\nproposals off\n".to_vec()));
        assert!(!app.settings.memory.proposals);
    }

    /// An edit's card is answered outside Settings: the window's next event
    /// reads the memories again, and the page shows the words the yes kept.
    #[test]
    fn after_an_edit_asks_on_the_card_the_next_event_shows_the_new_words() {
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Memories)));
        app.on_reply(7, Ok(b"1 I use metric units".to_vec()));
        let edit = Intent::EditMemory {
            id: 1,
            text: "I use imperial units".into(),
        };
        let then = requests::plan(&app.settings.appearance, &edit)
            .remove(0)
            .then;
        app.pending.push((8, Pending::Change(then)));
        app.on_reply(8, Ok(b"it asks first: answer it on the card".to_vec()));
        // On the host every ticket is 0: the switch's reads that follow the
        // memories' are let go, so each answer here is the memories'.
        app.pending
            .retain(|(_, p)| !matches!(p, Pending::Read(Read::FileMemory)));
        // Its read-back, before the card's answer, still shows the old words.
        let back = app.pending.last().unwrap().0;
        app.on_reply(back, Ok(b"1 I use metric units".to_vec()));
        assert_eq!(app.settings.memories[0].text, "I use metric units");
        // The person answers y on the card, then presses a key in Settings.
        // (On the host no window opens, so `on_ui`'s first step is called.)
        app.read_memories_for(&UiEvent::Pressed(comp_settings_ui::THEME));
        let again = app
            .pending
            .iter()
            .rev()
            .find(|(_, p)| matches!(p, Pending::Read(Read::Memories)))
            .map(|(t, _)| *t)
            .expect("the memories are read again");
        app.pending
            .retain(|(_, p)| !matches!(p, Pending::Read(Read::FileMemory)));
        app.on_reply(again, Ok(b"1 I use imperial units".to_vec()));
        assert_eq!(app.settings.memories[0].text, "I use imperial units");
        assert!(!app.memories_stale);
        // Turning to the page reads them too; one read waits at a time.
        let to_page = UiEvent::Changed(comp_settings_ui::TABS, Value::Index(7));
        app.read_memories_for(&to_page);
        app.read_memories_for(&to_page);
        let reads = app
            .pending
            .iter()
            .filter(|(_, p)| matches!(p, Pending::Read(Read::Memories)))
            .count();
        assert_eq!(reads, 1);
    }

    /// The answer to `net` in pages: the second is asked for when the first
    /// ends in `more`, and the lists of both are put on the page together.
    #[test]
    fn a_list_in_pages_is_asked_for_again_and_shown_whole() {
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Net)));
        let first = b"#1 weather a.example always\n#2 weather b.example always\nmore 2".to_vec();
        app.on_reply(7, Ok(first));
        assert!(app.settings.net.is_empty(), "not shown until the last page");
        assert!(matches!(
            app.pending.last(),
            Some((_, Pending::More(Read::Net, _)))
        ));
        let last = b"#3 weather c.example session".to_vec();
        let ticket = app.pending.last().unwrap().0;
        app.on_reply(ticket, Ok(last));
        let ids: Vec<u32> = app.settings.net.iter().map(|n| n.id).collect();
        assert_eq!(ids, [1, 2, 3]);
        assert!(!app.settings.net_unread);
    }

    /// Answers the waiting `memories` read in pages of 20 lines, as the shell
    /// does, until no more page is asked for; how many pages were sent. Each
    /// line's words are `words` bytes.
    fn memories_in_pages(app: &mut SettingsWindow, all: usize, words: usize) -> usize {
        let line = |id: usize| alloc::format!("{id} {}", "w".repeat(words));
        let mut from = 0;
        let mut pages = 0;
        while let Some(ticket) = app.pending.iter().rev().find_map(|(t, p)| {
            matches!(
                p,
                Pending::Read(Read::Memories) | Pending::More(Read::Memories, _)
            )
            .then_some(*t)
        }) {
            let to = (from + 20).min(all);
            let mut page: Vec<String> = (from..to).map(|i| line(i + 1)).collect();
            if to < all {
                page.push(alloc::format!("more {to}"));
            }
            app.on_reply(ticket, Ok(page.join("\n").into_bytes()));
            from = to;
            pages += 1;
        }
        pages
    }

    /// Every memory the shell holds is read, page by page, past the 64 a
    /// list keeps: the page reaches each of them. No page past 512 is asked.
    #[test]
    fn every_memory_is_read_page_by_page_up_to_all_the_shell_holds() {
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Memories)));
        assert_eq!(memories_in_pages(&mut app, 300, 180), 15);
        assert_eq!(app.settings.memories.len(), 300);
        assert_eq!(app.settings.memories[299].id, 300);
        assert!(!app.settings.memories_unread);
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Memories)));
        assert!(memories_in_pages(&mut app, 600, 180) <= 27);
        assert!(app.settings.memories.is_empty() && app.settings.memories_unread);
    }

    /// A list cut short is never shown as the whole: one longer than the
    /// shell holds, or over the bound, is unread, and the list an earlier
    /// read gave is not kept in its place.
    #[test]
    fn a_memory_list_past_the_bound_is_unread_not_shown_cut() {
        let read = |all: usize, words: usize| {
            let mut app = SettingsWindow::new(0);
            app.pending.push((7, Pending::Read(Read::Memories)));
            memories_in_pages(&mut app, 300, 180);
            assert_eq!(app.settings.memories.len(), 300);
            // The test's tickets are not the host's: none may still wait.
            app.pending.clear();
            app.pending.push((8, Pending::Read(Read::Memories)));
            memories_in_pages(&mut app, all, words);
            app.settings
        };
        // Every memory at the widest line is taken whole.
        let widest = replies::MAX_MEMORY_LINE - 21;
        let all = read(replies::MAX_MEMORIES, widest);
        assert_eq!(all.memories.len(), replies::MAX_MEMORIES);
        assert_eq!(all.memories[0].text.len(), widest);
        assert!(!all.memories_unread);
        for (all, words) in [(replies::MAX_MEMORIES + 1, 10), (400, 400)] {
            let settings = read(all, words);
            assert!(settings.memories.is_empty(), "{all} of {words}");
            assert!(settings.memories_unread, "{all} of {words}");
        }
    }

    /// A refused read is not an empty list: the page says it could not be read.
    #[test]
    fn a_refused_list_is_unread_not_empty() {
        let mut app = SettingsWindow::new(0);
        app.pending.push((7, Pending::Read(Read::Net)));
        app.on_reply(7, Err(String::from("too long")));
        assert!(app.settings.net_unread && !app.settings.rules_unread);
        app.pending.push((8, Pending::Read(Read::Net)));
        app.on_reply(8, Ok(b"#1 weather a.example always".to_vec()));
        assert!(!app.settings.net_unread && app.settings.net.len() == 1);
    }
}

//! The tree builder's rules for closing and reopening elements: scopes,
//! the implied closes of `p`, list items and table parts, end tags, and the
//! list of active formatting elements. Every step is charged to the read's
//! work budget.

use super::{Entry, Ns, Reader};
use crate::Error;
use crate::names::{
    BLOCK, FOREIGN_ONLY, FORMATTING, IMPLIED, SCOPE, SPECIAL, TABLE_PARTS, TABLE_SCOPE, has,
};
use crate::tokenize::Tag;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl Reader<'_> {
    /// Keeps at most three entries alike (name and attributes) since the
    /// last marker, as a browser does, taking out the earliest.
    pub(super) fn noahs_ark(&mut self, tag: &Tag) {
        let since = self.last_marker();
        self.charge((self.active.len() - since) as u64);
        let alike = |e: &Entry| matches!(e, Entry::Formatting { tag: t, .. } if **t == *tag);
        if self.active[since..].iter().filter(|e| alike(e)).count() >= 3
            && let Some(first) = self.active[since..].iter().position(alike)
        {
            self.active.remove(since + first);
        }
    }

    /// The index just past the last marker on the active list.
    pub(super) fn last_marker(&self) -> usize {
        let at = self.active.iter().rposition(|e| matches!(e, Entry::Marker));
        self.charge((self.active.len() - at.unwrap_or(0)) as u64);
        at.map_or(0, |i| i + 1)
    }

    /// Reopens the formatting elements a misnested end tag closed, with their
    /// attributes, from the earliest not open since the last marker. Each
    /// reopening is charged and checked against the work budget.
    pub(super) fn reconstruct(&mut self) -> Result<(), Error> {
        let open = |e: &Entry| matches!(e, Entry::Marker | Entry::Formatting { id: Some(_), .. });
        let Some(last) = self.active.last() else {
            return Ok(());
        };
        if open(last) {
            return Ok(());
        }
        let mut from = self.active.len() - 1;
        while from > 0 && !open(&self.active[from - 1]) {
            from -= 1;
        }
        self.charge((self.active.len() - from) as u64);
        for i in from..self.active.len() {
            self.check_work()?;
            let Entry::Formatting { tag, own, .. } = &self.active[i] else {
                continue;
            };
            let (tag, own) = (Rc::clone(tag), *own);
            let id = self.push(&tag, &own, Ns::Html, false, false, true)?;
            self.active[i] = Entry::Formatting {
                tag,
                own,
                id: Some(id),
            };
        }
        Ok(())
    }

    /// A new `a` while one is on the active list: the browser runs the
    /// adoption agency for `a`, then takes the old one off the list and the
    /// stack wherever it is.
    pub(super) fn close_open_a(&mut self) {
        let since = self.last_marker();
        let found = self.active[since..]
            .iter()
            .rposition(|e| matches!(e, Entry::Formatting { tag, .. } if tag.name == "a"));
        let Some(at) = found.map(|i| since + i) else {
            return;
        };
        let Entry::Formatting { id, .. } = &self.active[at] else {
            return;
        };
        let id = *id;
        // An `a` inside an `a`: a parse error.
        self.page.unverified = true;
        self.end_formatting("a");
        self.charge(self.active.len() as u64 + self.stack.len() as u64);
        let still = self.active.iter().position(
            |e| matches!(e, Entry::Formatting { id: i, tag, .. } if *i == id && tag.name == "a"),
        );
        if let Some(at) = still {
            self.active.remove(at);
        }
        if let Some(at) = id.and_then(|id| self.stack.iter().position(|o| o.id == id)) {
            self.remove_at(at);
        }
    }

    /// Whether the element at `i` ends a scope of `ends`: an HTML element
    /// named in them (not one of [`FOREIGN_ONLY`]), or, for a scope built on
    /// the default one, a MathML text or annotation point or an SVG
    /// integration point.
    fn ends_scope(&self, i: usize, ends: &[&str]) -> bool {
        let open = &self.stack[i];
        let name = &*open.name;
        match open.ns {
            Ns::Html => ends.contains(&name) && !has(FOREIGN_ONLY, name),
            Ns::Math => {
                ends.contains(&name)
                    && matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml")
            }
            Ns::Svg => {
                ends.contains(&"foreignobject")
                    && matches!(name, "foreignobject" | "desc" | "title")
            }
        }
    }

    /// The index of the nearest open element named in `names`, looking no
    /// further than the scope's ends.
    pub(super) fn in_scope(&self, names: &[&str], ends: &[&str]) -> Option<usize> {
        for i in (0..self.stack.len()).rev() {
            self.charge(1);
            let open = &self.stack[i];
            if open.ns == Ns::Html && names.contains(&&*open.name) {
                return Some(i);
            }
            if self.ends_scope(i, ends) {
                return None;
            }
        }
        None
    }

    pub(super) fn in_button_scope(&self, name: &str) -> Option<usize> {
        let at = self.in_scope(&[name], SCOPE)?;
        let button = self.stack[at..].iter().any(|o| o.name == "button");
        (!button).then_some(at)
    }

    pub(super) fn close_p(&mut self) {
        if let Some(at) = self.in_button_scope("p") {
            self.close_at(at, &[]);
        }
    }

    /// `li`, `dd` and `dt` close an open one, looking past only `address`,
    /// `div` and `p` among the special elements.
    pub(super) fn close_list_item(&mut self, names: &[&str]) {
        for i in (0..self.stack.len()).rev() {
            self.charge(1);
            let name = &*self.stack[i].name;
            if self.stack[i].ns == Ns::Html && names.contains(&name) {
                self.close_at(i, &[]);
                return;
            }
            if self.special(i) && !matches!(name, "address" | "div" | "p") {
                return;
            }
        }
    }

    pub(super) fn close_in_table_scope(&mut self, names: &[&str]) {
        if let Some(at) = self.in_scope(names, TABLE_SCOPE) {
            self.close_at(at, TABLE_PARTS);
        }
    }

    /// Whether the element at `i` is special: an HTML one in [`SPECIAL`]
    /// (not one of [`FOREIGN_ONLY`]), or a MathML or SVG one the standard
    /// lists.
    pub(super) fn special(&self, i: usize) -> bool {
        let open = &self.stack[i];
        let name = &*open.name;
        match open.ns {
            Ns::Html => has(SPECIAL, name) && !has(FOREIGN_ONLY, name),
            Ns::Math => matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml"),
            Ns::Svg => matches!(name, "foreignobject" | "desc" | "title"),
        }
    }

    /// Closes the element at `at` and all above it, as an end tag or an
    /// implied close does once the implied end tags are generated: any
    /// element above it but those ([`IMPLIED`]) and `extra` was misnested, a
    /// parse error, flagged. Each cell or caption closed clears the list of
    /// active formatting elements to its last marker.
    pub(super) fn close_at(&mut self, at: usize, extra: &[&str]) {
        self.charge((self.stack.len() - at) as u64);
        let misnested = self.stack[at + 1..]
            .iter()
            .any(|o| o.ns != Ns::Html || !(has(IMPLIED, &o.name) || extra.contains(&&*o.name)));
        self.page.unverified |= misnested;
        while self.stack.len() > at {
            let top = &self.stack[self.stack.len() - 1];
            let cell = top.ns == Ns::Html && matches!(&*top.name, "td" | "th" | "caption");
            self.pop();
            if cell {
                self.clear_to_marker();
            }
        }
    }

    /// Clears the list of active formatting elements to the last marker,
    /// the marker too.
    pub(super) fn clear_to_marker(&mut self) {
        while let Some(entry) = self.active.pop() {
            self.charge(1);
            if matches!(entry, Entry::Marker) {
                break;
            }
        }
    }

    /// Pops elements until the one at `at` is popped.
    pub(super) fn pop_to(&mut self, at: usize) {
        while self.stack.len() > at {
            self.pop();
        }
    }

    pub(super) fn pop(&mut self) {
        if let Some(at) = self.stack.len().checked_sub(1) {
            self.remove_at(at);
        }
    }

    /// Takes the element at `at` off the stack: the block it held ends, its
    /// link ends, and its formatting entry is no longer open. A marker it
    /// set stays: a browser clears one only on the closes that
    /// [`Self::close_at`] and [`Self::end_html`] make.
    pub(super) fn remove_at(&mut self, at: usize) {
        self.charge(1);
        let html = self.stack[at].ns == Ns::Html;
        if html && has(BLOCK, &self.stack[at].name) {
            self.flush();
        }
        let open = self.stack.remove(at);
        if self.link.as_ref().is_some_and(|d| d.id == open.id) {
            self.end_link();
        }
        if open.formatting {
            self.charge(self.active.len() as u64);
            for entry in &mut self.active {
                if let Entry::Formatting { id, .. } = entry
                    && *id == Some(open.id)
                {
                    *id = None;
                }
            }
        }
    }

    /// An end tag read by the HTML rules. One that finds nothing to close,
    /// or closes past an element it should not, is a parse error: flagged.
    pub(super) fn end_html(&mut self, name: &str) {
        match name {
            "" | "html" | "body" | "head" => {}
            "title" if self.in_title => {
                self.in_title = false;
                self.capture_title = false;
            }
            // `</br>` is read as `<br>`, and `</p>` with no `p` opens an
            // empty one: both parse errors.
            "br" => {
                self.page.unverified = true;
                self.flush();
            }
            "p" => match self.in_button_scope("p") {
                Some(at) => self.close_at(at, &[]),
                None => {
                    self.page.unverified = true;
                    self.flush();
                }
            },
            "li" => {
                let ends: Vec<&str> = SCOPE.iter().copied().chain(["ol", "ul"]).collect();
                self.close_found(self.in_scope(&["li"], &ends), &[]);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let at = self.in_scope(&["h1", "h2", "h3", "h4", "h5", "h6"], SCOPE);
                self.page.unverified |= at.is_some_and(|at| self.stack[at].name != name);
                self.close_found(at, &[]);
            }
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "table" | "caption" => {
                self.close_found(self.in_scope(&[name], TABLE_SCOPE), TABLE_PARTS);
            }
            // `</form>` takes the form off the stack and leaves what is open
            // inside it open.
            // The implied elements above it close first.
            "form" => match self.in_scope(&["form"], SCOPE) {
                Some(at) => {
                    self.generate_implied(&[]);
                    self.page.unverified |= at + 1 != self.stack.len();
                    self.remove_at(at);
                }
                None => self.page.unverified = true,
            },
            _ if has(FORMATTING, name) => self.end_formatting(name),
            _ if (has(SPECIAL, name) && !has(FOREIGN_ONLY, name)) || name == "dialog" => {
                // `</template>` finds its template anywhere on the stack.
                let at = match name {
                    "template" => {
                        self.charge(self.stack.len() as u64);
                        self.stack
                            .iter()
                            .rposition(|o| o.ns == Ns::Html && o.name == "template")
                    }
                    _ => self.in_scope(&[name], SCOPE),
                };
                let found = at.is_some();
                // `</template>` closes cells and table parts in it first, no
                // error ("thoroughly"), and clears the formatting list once.
                match (name, at) {
                    ("template", Some(at)) => self.close_template(at),
                    _ => self.close_found(at, &[]),
                }
                // Their own end tags clear the formatting list to its last
                // marker, as a cell's close does.
                if found && matches!(name, "applet" | "marquee" | "object" | "template") {
                    self.clear_to_marker();
                }
            }
            _ => self.end_other(name),
        }
    }

    /// Closes the template at `at`: what is above it but implied elements
    /// and table parts was misnested, flagged; nothing above it clears the
    /// formatting list (its end tag clears it once, after).
    fn close_template(&mut self, at: usize) {
        self.charge((self.stack.len() - at) as u64);
        let misnested = self.stack[at + 1..]
            .iter()
            .any(|o| o.ns != Ns::Html || !(has(IMPLIED, &o.name) || has(TABLE_PARTS, &o.name)));
        self.page.unverified |= misnested;
        self.pop_to(at);
    }

    /// Closes the element an end tag found ([`Self::close_at`]); one that
    /// found nothing is ignored, a parse error: flagged.
    fn close_found(&mut self, at: Option<usize>, extra: &[&str]) {
        match at {
            Some(at) => self.close_at(at, extra),
            None => self.page.unverified = true,
        }
    }

    /// An end tag for a formatting element: closes it only when no special
    /// element is open above it (the adoption agency's case with no
    /// furthest block); otherwise it is left open.
    pub(super) fn end_formatting(&mut self, name: &str) {
        let since = self.last_marker();
        let found = self.active[since..]
            .iter()
            .rposition(|e| matches!(e, Entry::Formatting { tag, .. } if tag.name == name));
        let Some(at) = found.map(|i| since + i) else {
            return self.end_other(name);
        };
        // Any other case than closing the current node is a parse error: the
        // adoption agency's (flagged, whatever this does).
        let Entry::Formatting { id: Some(id), .. } = self.active[at] else {
            // On the list but no longer open: only the entry goes.
            self.page.unverified = true;
            self.active.remove(at);
            return;
        };
        for i in (0..self.stack.len()).rev() {
            self.charge(1);
            if self.stack[i].id == id {
                self.page.unverified |= i + 1 != self.stack.len();
                self.pop_to(i);
                self.active.remove(at);
                return;
            }
            if self.special(i) || self.ends_scope(i, SCOPE) {
                self.page.unverified = true;
                return;
            }
        }
        self.page.unverified = true;
    }

    /// Any other end tag: closes the nearest open element of that name,
    /// unless a special element is open above it.
    pub(super) fn end_other(&mut self, name: &str) {
        for i in (0..self.stack.len()).rev() {
            self.charge(1);
            if self.stack[i].ns == Ns::Html && self.stack[i].name == name {
                self.close_at(i, &[]);
                return;
            }
            if self.special(i) {
                break;
            }
        }
        // Ignored: a parse error.
        self.page.unverified = true;
    }
}

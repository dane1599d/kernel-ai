//! An SMBIOS string, cleaned for showing. The spec asks for ASCII; firmware
//! writes what it likes, so the bytes are read as UTF-8, each byte that is
//! not becomes U+FFFD, control characters (C0, DEL, C1) and the characters
//! textsafe lists as drawing nothing are dropped, and spaces at either end
//! are trimmed (boards pad "To Be Filled By O.E.M." and the like).

use core::fmt;

/// One string of a structure's set, raw; [`Text::chars`] and `Display` give
/// it cleaned.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Text<'a> {
    raw: &'a [u8],
}

impl<'a> Text<'a> {
    pub(crate) fn new(raw: &'a [u8]) -> Self {
        Text { raw }
    }

    /// The bytes as the firmware wrote them.
    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    /// No string, or one that cleans to nothing.
    pub fn is_empty(&self) -> bool {
        self.chars().next().is_none()
    }

    /// The characters, cleaned and trimmed.
    pub fn chars(&self) -> impl Iterator<Item = char> + 'a {
        let kept = self.raw.utf8_chunks().flat_map(|chunk| {
            let bad = (!chunk.invalid().is_empty()).then_some(char::REPLACEMENT_CHARACTER);
            chunk.valid().chars().chain(bad)
        });
        let kept = kept.filter(|c| !c.is_control() && !textsafe::draws_nothing(*c));
        // Leading spaces go here; trailing ones are held until something
        // that is not a space follows them.
        let mut kept = kept.skip_while(|c| c.is_whitespace()).peekable();
        let mut spaces = 0usize;
        core::iter::from_fn(move || {
            loop {
                if spaces > 0 {
                    spaces -= 1;
                    return Some(' ');
                }
                let c = kept.next()?;
                if !c.is_whitespace() {
                    return Some(c);
                }
                // A run of spaces is kept only when something follows it.
                let mut run = 1;
                while kept.peek().is_some_and(|c| c.is_whitespace()) {
                    kept.next();
                    run += 1;
                }
                kept.peek()?;
                spaces = run;
            }
        })
    }

    /// Whether the cleaned text is `text`.
    pub fn is(&self, text: &str) -> bool {
        self.chars().eq(text.chars())
    }
}

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.chars() {
            fmt::Write::write_char(f, c)?;
        }
        Ok(())
    }
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Text(\"{}\")", self.raw.escape_ascii())
    }
}

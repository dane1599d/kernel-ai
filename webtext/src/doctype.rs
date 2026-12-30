//! The mode a doctype puts a document in, by the HTML Standard's rules for
//! the initial insertion mode: the doctype token as the tokenizer reads it
//! (a name, a public and a system identifier, force-quirks), then the fixed
//! lists of identifiers that mean quirks or limited quirks.

/// A document's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    NoQuirks,
    LimitedQuirks,
    Quirks,
}

/// A doctype token: its name, identifiers, and whether it forces quirks.
#[derive(Debug, Default, PartialEq, Eq)]
struct Token<'a> {
    name: &'a [u8],
    public: Option<&'a [u8]>,
    system: Option<&'a [u8]>,
    force_quirks: bool,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ')
}

/// Reads `decl`, what follows `<!doctype` up to and with its `>` (none if
/// the input ended inside it).
fn token(decl: &[u8]) -> Token<'_> {
    let quirks = Token {
        force_quirks: true,
        ..Token::default()
    };
    let Some(body) = decl.strip_suffix(b">") else {
        return quirks;
    };
    let skip = |at: usize| at + body[at..].iter().take_while(|b| is_ws(**b)).count();
    let start = skip(0);
    let end = start + body[start..].iter().take_while(|b| !is_ws(**b)).count();
    if start == end {
        return quirks;
    }
    let mut token = Token {
        name: &body[start..end],
        ..Token::default()
    };
    // A quoted identifier at `at`: its text and the index past it.
    let quoted = |at: usize| -> Option<(&[u8], usize)> {
        let quote = *body.get(at).filter(|q| matches!(q, b'"' | b'\''))?;
        let len = body[at + 1..].iter().position(|b| *b == quote)?;
        Some((&body[at + 1..at + 1 + len], at + len + 2))
    };
    let mut at = skip(end);
    if at == body.len() {
        return token;
    }
    let keyword = |word: &[u8]| {
        body.get(at..at + word.len())
            .is_some_and(|k| k.eq_ignore_ascii_case(word))
    };
    if keyword(b"public") {
        let Some((public, past)) = quoted(skip(at + 6)) else {
            return Token {
                name: token.name,
                ..quirks
            };
        };
        token.public = Some(public);
        at = skip(past);
        if at == body.len() {
            return token;
        }
        match quoted(at) {
            Some((system, _)) => token.system = Some(system),
            None => token.force_quirks = true,
        }
    } else if keyword(b"system") {
        match quoted(skip(at + 6)) {
            Some((system, _)) => token.system = Some(system),
            None => token.force_quirks = true,
        }
    } else {
        token.force_quirks = true;
    }
    token
}

/// Public identifiers whose start means quirks mode.
const QUIRKS_PREFIXES: &[&str] = &[
    "+//silmaril//dtd html pro v0r11 19970101//",
    "-//as//dtd html 3.0 aswedit + extensions//",
    "-//advasoft ltd//dtd html 3.0 aswedit + extensions//",
    "-//ietf//dtd html 2.0 level 1//",
    "-//ietf//dtd html 2.0 level 2//",
    "-//ietf//dtd html 2.0 strict level 1//",
    "-//ietf//dtd html 2.0 strict level 2//",
    "-//ietf//dtd html 2.0 strict//",
    "-//ietf//dtd html 2.0//",
    "-//ietf//dtd html 2.1e//",
    "-//ietf//dtd html 3.0//",
    "-//ietf//dtd html 3.2 final//",
    "-//ietf//dtd html 3.2//",
    "-//ietf//dtd html 3//",
    "-//ietf//dtd html level 0//",
    "-//ietf//dtd html level 1//",
    "-//ietf//dtd html level 2//",
    "-//ietf//dtd html level 3//",
    "-//ietf//dtd html strict level 0//",
    "-//ietf//dtd html strict level 1//",
    "-//ietf//dtd html strict level 2//",
    "-//ietf//dtd html strict level 3//",
    "-//ietf//dtd html strict//",
    "-//ietf//dtd html//",
    "-//metrius//dtd metrius presentational//",
    "-//microsoft//dtd internet explorer 2.0 html strict//",
    "-//microsoft//dtd internet explorer 2.0 html//",
    "-//microsoft//dtd internet explorer 2.0 tables//",
    "-//microsoft//dtd internet explorer 3.0 html strict//",
    "-//microsoft//dtd internet explorer 3.0 html//",
    "-//microsoft//dtd internet explorer 3.0 tables//",
    "-//netscape comm. corp.//dtd html//",
    "-//netscape comm. corp.//dtd strict html//",
    "-//o'reilly and associates//dtd html 2.0//",
    "-//o'reilly and associates//dtd html extended 1.0//",
    "-//o'reilly and associates//dtd html extended relaxed 1.0//",
    "-//sq//dtd html 2.0 hotmetal + extensions//",
    "-//softquad software//dtd hotmetal pro 6.0::19990601::extensions to html 4.0//",
    "-//softquad//dtd hotmetal pro 4.0::19971010::extensions to html 4.0//",
    "-//spyglass//dtd html 2.0 extended//",
    "-//sun microsystems corp.//dtd hotjava html//",
    "-//sun microsystems corp.//dtd hotjava strict html//",
    "-//w3c//dtd html 3 1995-03-24//",
    "-//w3c//dtd html 3.2 draft//",
    "-//w3c//dtd html 3.2 final//",
    "-//w3c//dtd html 3.2//",
    "-//w3c//dtd html 3.2s draft//",
    "-//w3c//dtd html 4.0 frameset//",
    "-//w3c//dtd html 4.0 transitional//",
    "-//w3c//dtd html experimental 19960712//",
    "-//w3c//dtd html experimental 970421//",
    "-//w3c//dtd w3 html//",
    "-//w3o//dtd w3 html 3.0//",
    "-//webtechs//dtd mozilla html 2.0//",
    "-//webtechs//dtd mozilla html//",
];

/// Public identifiers that are quirks as a whole.
const QUIRKS_PUBLIC: &[&str] = &[
    "-//w3o//dtd w3 html strict 3.0//en//",
    "-/w3c/dtd html 4.0 transitional/en",
    "html",
];

/// HTML 4.01's loose public identifiers: quirks without a system
/// identifier, limited quirks with one.
const HTML401_LOOSE: &[&str] = &[
    "-//w3c//dtd html 4.01 frameset//",
    "-//w3c//dtd html 4.01 transitional//",
];

/// XHTML 1.0's loose public identifiers: limited quirks.
const XHTML_LOOSE: &[&str] = &[
    "-//w3c//dtd xhtml 1.0 frameset//",
    "-//w3c//dtd xhtml 1.0 transitional//",
];

/// The mode the doctype `decl` (what follows `<!doctype`, with its `>`)
/// sets.
pub fn mode(decl: &[u8]) -> Mode {
    let token = token(decl);
    let lower = |id: Option<&[u8]>| id.map(|id| id.to_ascii_lowercase());
    let public = lower(token.public);
    let system = lower(token.system);
    let public = public.as_deref().unwrap_or(b"");
    let starts = |list: &[&str]| list.iter().any(|p| public.starts_with(p.as_bytes()));
    let quirks = token.force_quirks
        || !token.name.eq_ignore_ascii_case(b"html")
        || QUIRKS_PUBLIC.iter().any(|p| public == p.as_bytes())
        || system.as_deref()
            == Some(b"http://www.ibm.com/data/dtd/v11/ibmxhtml1-transitional.dtd".as_slice())
        || starts(QUIRKS_PREFIXES)
        || (system.is_none() && starts(HTML401_LOOSE));
    if quirks {
        Mode::Quirks
    } else if starts(XHTML_LOOSE) || (system.is_some() && starts(HTML401_LOOSE)) {
        Mode::LimitedQuirks
    } else {
        Mode::NoQuirks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(doctype: &str) -> Mode {
        let lower = doctype.to_ascii_lowercase();
        let at = lower.find("<!doctype").unwrap() + 9;
        mode(&doctype.as_bytes()[at..])
    }

    #[test]
    fn the_standards_doctypes_set_their_modes() {
        for (doctype, want) in [
            ("<!DOCTYPE html>", Mode::NoQuirks),
            ("<!doctype HTML>", Mode::NoQuirks),
            (
                "<!DOCTYPE html SYSTEM \"about:legacy-compat\">",
                Mode::NoQuirks,
            ),
            (
                "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"http://www.w3.org/TR/html4/strict.dtd\">",
                Mode::NoQuirks,
            ),
            (
                "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Strict//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-strict.dtd\">",
                Mode::NoQuirks,
            ),
            (
                "<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\" \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\">",
                Mode::LimitedQuirks,
            ),
            (
                "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\" \"http://www.w3.org/TR/html4/loose.dtd\">",
                Mode::LimitedQuirks,
            ),
            (
                "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\">",
                Mode::Quirks,
            ),
            (
                "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 3.2 Final//EN\">",
                Mode::Quirks,
            ),
            ("<!DOCTYPE svg>", Mode::Quirks),
            ("<!DOCTYPE>", Mode::Quirks),
            ("<!DOCTYPE html PUBLIC>", Mode::Quirks),
            ("<!DOCTYPE html PUBLIC \"unclosed>", Mode::Quirks),
            ("<!DOCTYPE html bogus>", Mode::Quirks),
            ("<!DOCTYPE html", Mode::Quirks),
            ("<!DOCTYPE html PUBLIC \"HTML\">", Mode::Quirks),
        ] {
            assert_eq!(of(doctype), want, "{doctype}");
        }
    }
}

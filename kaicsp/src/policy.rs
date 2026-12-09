//! One policy: its directives and their source lists (CSP3 2.2.1 "Parse a
//! serialized CSP"), and the checks one policy makes (6.7 and 6.8).

use alloc::string::String;
use alloc::vec::Vec;

use crate::inline::{self, Digests};
use crate::source::{self, Origin, Src, Token, U};
use crate::{Directive, Disposition, Error, Inline, Kind, MAX_SOURCES, Url};

const COUNT: usize = 21;

const NAMES: [(&str, Directive); COUNT] = [
    ("default-src", Directive::DefaultSrc),
    ("script-src", Directive::ScriptSrc),
    ("script-src-elem", Directive::ScriptSrcElem),
    ("script-src-attr", Directive::ScriptSrcAttr),
    ("style-src", Directive::StyleSrc),
    ("style-src-elem", Directive::StyleSrcElem),
    ("style-src-attr", Directive::StyleSrcAttr),
    ("img-src", Directive::ImgSrc),
    ("connect-src", Directive::ConnectSrc),
    ("frame-src", Directive::FrameSrc),
    ("child-src", Directive::ChildSrc),
    ("worker-src", Directive::WorkerSrc),
    ("object-src", Directive::ObjectSrc),
    ("media-src", Directive::MediaSrc),
    ("font-src", Directive::FontSrc),
    ("manifest-src", Directive::ManifestSrc),
    ("form-action", Directive::FormAction),
    ("base-uri", Directive::BaseUri),
    ("frame-ancestors", Directive::FrameAncestors),
    (
        "upgrade-insecure-requests",
        Directive::UpgradeInsecureRequests,
    ),
    ("sandbox", Directive::Sandbox),
];

use Directive as D;

/// CSP3 6.8.3 "Get the fallback list", for the effective directive of each
/// kind (6.8.1 and 6.8.2). The first directive present in the policy governs.
fn chain(kind: Kind) -> &'static [Directive] {
    match kind {
        Kind::Script => &[D::ScriptSrcElem, D::ScriptSrc, D::DefaultSrc],
        Kind::Style => &[D::StyleSrcElem, D::StyleSrc, D::DefaultSrc],
        Kind::Image => &[D::ImgSrc, D::DefaultSrc],
        Kind::Connect => &[D::ConnectSrc, D::DefaultSrc],
        Kind::Frame => &[D::FrameSrc, D::ChildSrc, D::DefaultSrc],
        Kind::Worker => &[D::WorkerSrc, D::ChildSrc, D::ScriptSrc, D::DefaultSrc],
        Kind::Object => &[D::ObjectSrc, D::DefaultSrc],
        Kind::Media => &[D::MediaSrc, D::DefaultSrc],
        Kind::Font => &[D::FontSrc, D::DefaultSrc],
        Kind::Manifest => &[D::ManifestSrc, D::DefaultSrc],
        Kind::FormAction => &[D::FormAction],
        Kind::BaseUri => &[D::BaseUri],
    }
}

fn inline_chain(kind: Inline) -> &'static [Directive] {
    match kind {
        Inline::Script | Inline::JavascriptUrl => chain(Kind::Script),
        Inline::ScriptAttr => &[D::ScriptSrcAttr, D::ScriptSrc, D::DefaultSrc],
        Inline::Style => chain(Kind::Style),
        Inline::StyleAttr => &[D::StyleSrcAttr, D::StyleSrc, D::DefaultSrc],
    }
}

/// A directive's source list as parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceList {
    start: u32,
    end: u32,
    nothing: bool,
    unsafe_inline: bool,
    strict_dynamic: bool,
    nonce_or_hash: bool,
}

impl SourceList {
    /// It allows nothing: empty, `'none'`, or not well formed.
    pub fn allows_nothing(&self) -> bool {
        self.nothing
    }

    /// It has `'unsafe-inline'` (which a nonce, a hash or, for scripts,
    /// `'strict-dynamic'` beside it turns off).
    pub fn unsafe_inline(&self) -> bool {
        self.unsafe_inline
    }

    /// It has `'strict-dynamic'`.
    pub fn strict_dynamic(&self) -> bool {
        self.strict_dynamic
    }

    /// It has a nonce or a hash.
    pub fn has_nonce_or_hash(&self) -> bool {
        self.nonce_or_hash
    }

    /// How many source expressions it keeps (keywords that are flags, and
    /// everything in a list that allows nothing, are not kept).
    pub fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// One policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    text: String,
    sources: Vec<Src>,
    lists: [Option<SourceList>; COUNT],
    disposition: Disposition,
    blocks_everything: bool,
}

fn is_ws(c: char) -> bool {
    c.is_ascii_whitespace()
}

/// The tokens of `s` between ASCII whitespace, each with its offset.
fn tokens(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    core::iter::from_fn(move || {
        let rest = &s[at..];
        let start = at + (rest.len() - rest.trim_start_matches(is_ws).len());
        if start >= s.len() {
            at = s.len();
            return None;
        }
        let end = s[start..].find(is_ws).map_or(s.len(), |i| start + i);
        at = end;
        Some((start, &s[start..end]))
    })
}

impl Policy {
    /// CSP3 2.2.1: directives split at `;`, the name up to whitespace in any
    /// case, the first of a name kept. `None` when no directive is one this
    /// crate reads, so the policy restricts nothing. The `<meta>` form drops
    /// `frame-ancestors` and `sandbox` (CSP3 3.3).
    pub(crate) fn parse(
        text: &str,
        disposition: Disposition,
        meta: bool,
    ) -> Result<Option<Policy>, Error> {
        let mut p = Policy {
            text: String::new(),
            sources: Vec::new(),
            lists: [None; COUNT],
            disposition,
            blocks_everything: false,
        };
        let mut at = 0;
        while at <= text.len() {
            let end = text[at..].find(';').map_or(text.len(), |i| at + i);
            let raw = &text[at..end];
            let lead = raw.len() - raw.trim_start_matches(is_ws).len();
            let token = raw.trim_matches(is_ws);
            let base = at + lead;
            at = end + 1;
            if token.is_empty() {
                continue;
            }
            let name_end = token.find(is_ws).unwrap_or(token.len());
            let name = &token[..name_end];
            if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
                // Not a directive name at all: fail closed, whatever it was.
                p.blocks_everything = true;
                p.text = String::new();
                p.sources = Vec::new();
                p.lists = [None; COUNT];
                return Ok(Some(p));
            }
            let Some(&(_, d)) = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) else {
                continue;
            };
            if p.lists[d as usize].is_some()
                || (meta && matches!(d, D::FrameAncestors | D::Sandbox))
            {
                continue;
            }
            // Flags: their values are not read.
            let list = if matches!(d, D::UpgradeInsecureRequests | D::Sandbox) {
                SourceList {
                    start: 0,
                    end: 0,
                    nothing: true,
                    unsafe_inline: false,
                    strict_dynamic: false,
                    nonce_or_hash: false,
                }
            } else {
                parse_list(&token[name_end..], base + name_end, &mut p.sources)?
            };
            p.lists[d as usize] = Some(list);
        }
        if p.lists.iter().all(Option::is_none) {
            return Ok(None);
        }
        if !p.sources.is_empty() {
            p.text = String::from(text);
        }
        Ok(Some(p))
    }

    /// Enforced or report-only.
    pub fn disposition(&self) -> Disposition {
        self.disposition
    }

    /// A directive name was not well formed, so this policy blocks every
    /// check.
    pub fn blocks_everything(&self) -> bool {
        self.blocks_everything
    }

    /// The directive's source list, when the policy has it.
    pub fn directive(&self, d: Directive) -> Option<SourceList> {
        self.lists[d as usize]
    }

    /// The policy has `upgrade-insecure-requests`.
    pub fn upgrade_insecure_requests(&self) -> bool {
        self.lists[D::UpgradeInsecureRequests as usize].is_some()
    }

    /// The policy has `sandbox` (never one from `<meta>`). Its value is not
    /// read; see [`crate::PolicyList::sandbox`].
    pub fn sandbox(&self) -> bool {
        self.lists[D::Sandbox as usize].is_some()
    }

    /// CSP3 6.8.4 "Should fetch directive execute": the first of the chain
    /// present governs; none present, the policy does not restrict.
    fn governing(&self, chain: &[Directive]) -> Option<(SourceList, &[Src])> {
        let l = chain.iter().find_map(|d| self.lists[*d as usize])?;
        Some((l, &self.sources[l.start as usize..l.end as usize]))
    }

    /// CSP3 6.7.1.1 (script), the style-src and default pre-request checks,
    /// and 6.7.2.6 "Does url match source list".
    pub(crate) fn allows(&self, o: &Origin, kind: Kind, url: Option<&U<'_>>, nonce: &str) -> bool {
        if self.blocks_everything {
            return false;
        }
        let Some((l, srcs)) = self.governing(chain(kind)) else {
            return true;
        };
        if l.nothing {
            return false;
        }
        let scripty = matches!(kind, Kind::Script | Kind::Worker);
        if (scripty || kind == Kind::Style) && inline::nonce_matches(&self.text, srcs, nonce) {
            return true;
        }
        if scripty && l.strict_dynamic {
            return false;
        }
        url.is_some_and(|u| srcs.iter().any(|s| source::matches(s, &self.text, u, o)))
    }

    /// CSP3 6.7.3.2 and 6.7.3.3, for the directive the inline kind's chain
    /// picks (6.8.2).
    pub(crate) fn allows_inline(&self, kind: Inline, nonce: &str, d: &mut Digests<'_>) -> bool {
        if self.blocks_everything {
            return false;
        }
        let Some((l, srcs)) = self.governing(inline_chain(kind)) else {
            return true;
        };
        if l.nothing {
            return false;
        }
        let scripty = matches!(
            kind,
            Inline::Script | Inline::ScriptAttr | Inline::JavascriptUrl
        );
        if l.unsafe_inline && !l.nonce_or_hash && !(scripty && l.strict_dynamic) {
            return true;
        }
        if !matches!(kind, Inline::Script | Inline::Style) {
            return false;
        }
        inline::nonce_matches(&self.text, srcs, nonce) || inline::hash_matches(&self.text, srcs, d)
    }

    /// CSP3 6.4.2 frame-ancestors: every ancestor's origin must match. An
    /// origin parsed as a URL has the path `/`, so the ancestor's own path is
    /// never compared.
    pub(crate) fn allows_ancestors(&self, o: &Origin, ancestors: &[Url<'_>]) -> bool {
        if self.blocks_everything {
            return false;
        }
        let Some((l, srcs)) = self.governing(&[D::FrameAncestors]) else {
            return true;
        };
        ancestors.iter().all(|a| {
            !l.nothing
                && source::url(&Url { path: "/", ..*a })
                    .is_some_and(|u| srcs.iter().any(|s| source::matches(s, &self.text, &u, o)))
        })
    }
}

/// A directive's value: tokens between ASCII whitespace, each a source
/// expression (CSP3 2.3.1). Anything outside the grammar makes the list allow
/// nothing.
fn parse_list(value: &str, base: usize, sources: &mut Vec<Src>) -> Result<SourceList, Error> {
    let start = sources.len();
    let mut l = SourceList {
        start: start as u32,
        end: start as u32,
        nothing: false,
        unsafe_inline: false,
        strict_dynamic: false,
        nonce_or_hash: false,
    };
    let mut none = false;
    let mut any = false;
    if !value.is_ascii() {
        l.nothing = true;
        return Ok(l);
    }
    for (off, tok) in tokens(value) {
        any = true;
        match source::parse(tok, base + off) {
            Token::None => none = true,
            Token::UnsafeInline => l.unsafe_inline = true,
            Token::StrictDynamic => l.strict_dynamic = true,
            Token::Keyword => {}
            Token::Src(s) => {
                if sources.len() >= MAX_SOURCES {
                    return Err(Error::TooMany);
                }
                l.nonce_or_hash |= matches!(s, Src::Nonce(_) | Src::Hash(..));
                sources.push(s);
            }
            Token::Invalid => {
                l.nothing = true;
                break;
            }
        }
    }
    if none || !any {
        l.nothing = true;
    }
    if l.nothing {
        sources.truncate(start);
    }
    l.end = sources.len() as u32;
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_carry_their_offsets() {
        let t: Vec<_> = tokens("  a\tbb \n c ").collect();
        assert_eq!(t, [(2, "a"), (4, "bb"), (9, "c")]);
        assert_eq!(tokens(" \t ").count(), 0);
        assert_eq!(tokens("").count(), 0);
    }

    #[test]
    fn spans_point_into_the_kept_text() {
        let p = Policy::parse(
            " img-src  https://a.test ; script-src 'nonce-xyz'",
            Disposition::Enforce,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(p.sources.len(), 2);
        match p.sources[1] {
            Src::Nonce(sp) => assert_eq!(sp.of(&p.text), "xyz"),
            ref s => panic!("{s:?}"),
        }
    }
}

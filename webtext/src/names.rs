//! The element names the reader treats alike, from the WHATWG tree builder's
//! lists, and the elements whose text a person cannot see.

/// Elements that hold no content and are never left open.
pub const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "image", "img",
    "input", "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// The tree builder's "special" category: an end tag for another element
/// never closes past one of these.
pub const SPECIAL: &[&str] = &[
    "address",
    "annotation-xml",
    "applet",
    "area",
    "article",
    "aside",
    "base",
    "basefont",
    "bgsound",
    "blockquote",
    "body",
    "br",
    "button",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "desc",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "foreignobject",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "iframe",
    "img",
    "input",
    "keygen",
    "li",
    "link",
    "listing",
    "main",
    "marquee",
    "menu",
    "meta",
    "mi",
    "mn",
    "mo",
    "ms",
    "mtext",
    "nav",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "ol",
    "p",
    "param",
    "plaintext",
    "pre",
    "script",
    "search",
    "section",
    "select",
    "source",
    "style",
    "summary",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
    "wbr",
    "xmp",
];

/// The formatting elements, which a browser reopens after a misnested end
/// tag closes them (the list of active formatting elements).
pub const FORMATTING: &[&str] = &[
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// Elements that put a marker on the list of active formatting elements, so
/// formatting opened outside them is not reopened inside.
pub const MARKERS: &[&str] = &[
    "applet", "caption", "marquee", "object", "td", "template", "th",
];

/// Start tags that close an open `p` in button scope.
pub const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "plaintext",
    "pre",
    "search",
    "section",
    "summary",
    "ul",
    "xmp",
];

/// Elements whose start and end end a block of text.
pub const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "ol",
    "optgroup",
    "option",
    "p",
    "plaintext",
    "pre",
    "search",
    "section",
    "select",
    "summary",
    "table",
    "tbody",
    "td",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "xmp",
];

/// Elements whose text keeps its line breaks.
pub const PRE: &[&str] = &["listing", "plaintext", "pre", "textarea", "xmp"];

/// Elements whose content a person does not see: scripts, styles, inert
/// templates, `noscript` (read with scripting on), the fallback content of
/// embedded things a browser shows instead, `svg` and `math` (read
/// fail-closed: their own parsing rules differ), and `rp`, `datalist`.
pub const UNSEEN: &[&str] = &[
    "audio", "canvas", "datalist", "iframe", "math", "meter", "noembed", "noframes", "noscript",
    "object", "progress", "rp", "script", "style", "svg", "template", "video",
];

/// Special elements before whose start a browser still reopens the
/// formatting elements a misnested end tag closed.
pub const RECONSTRUCT_TOO: &[&str] = &[
    "applet", "area", "br", "embed", "img", "input", "keygen", "marquee", "object", "select",
    "wbr", "xmp",
];

/// Start tags that break out of `svg` and `math` content back into HTML
/// (and `font` with `color`, `face` or `size`).
pub const BREAKOUT: &[&str] = &[
    "b",
    "big",
    "blockquote",
    "body",
    "br",
    "center",
    "code",
    "dd",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "hr",
    "i",
    "img",
    "li",
    "listing",
    "menu",
    "meta",
    "nobr",
    "ol",
    "p",
    "pre",
    "ruby",
    "s",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tt",
    "u",
    "ul",
    "var",
];

/// Ends of the default scope: an end tag looks for its element no further
/// down than one of these.
pub const SCOPE: &[&str] = &[
    "annotation-xml",
    "applet",
    "caption",
    "desc",
    "foreignobject",
    "html",
    "marquee",
    "mi",
    "mn",
    "mo",
    "ms",
    "mtext",
    "object",
    "table",
    "td",
    "template",
    "th",
];

/// The end tags the tree builder generates on its own ("generate implied
/// end tags"): closing one of these by another end tag is no parse error.
pub const IMPLIED: &[&str] = &[
    "dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt", "rtc",
];

/// Names in [`SPECIAL`] and [`SCOPE`] that are special only as MathML or SVG
/// elements: an HTML element so named is an ordinary one.
pub const FOREIGN_ONLY: &[&str] = &[
    "annotation-xml",
    "desc",
    "foreignobject",
    "mi",
    "mn",
    "mo",
    "ms",
    "mtext",
];

/// Table parts: a browser ignores their start tags outside a table.
pub const TABLE_PARTS: &[&str] = &[
    "caption", "col", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// Ends of table scope.
pub const TABLE_SCOPE: &[&str] = &["html", "table", "template"];

/// The level of a heading element, 1 to 6.
pub fn heading(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'h', d @ b'1'..=b'6'] => Some(d - b'0'),
        _ => None,
    }
}

/// Other elements common enough to name without an allocation.
const INLINE: &[&str] = &[
    "abbr", "bdi", "bdo", "cite", "colgroup", "data", "del", "dfn", "dialog", "ins", "kbd",
    "label", "legend", "map", "mark", "meter", "optgroup", "option", "output", "picture",
    "progress", "q", "rb", "rt", "rtc", "ruby", "samp", "slot", "span", "sub", "sup", "time",
    "var",
];

/// The known element name `raw` spells, ASCII case aside: a binary search
/// in each sorted list.
pub fn known(raw: &[u8]) -> Option<&'static str> {
    if raw.len() > 16 {
        return None;
    }
    let mut lower = [0u8; 16];
    lower[..raw.len()].copy_from_slice(raw);
    lower[..raw.len()].make_ascii_lowercase();
    let lower = core::str::from_utf8(&lower[..raw.len()]).ok()?;
    [VOID, SPECIAL, FORMATTING, UNSEEN, BLOCK, INLINE]
        .into_iter()
        .find_map(|list| list.binary_search(&lower).ok().map(|at| list[at]))
}

/// Whether `name` is in `list`, which is sorted.
pub fn has(list: &[&str], name: &str) -> bool {
    list.binary_search(&name).is_ok()
}

/// Attribute names read here, and the common others.
const ATTRS: &[&str] = &[
    "alt",
    "aria-hidden",
    "bgcolor",
    "charset",
    "class",
    "color",
    "content",
    "dir",
    "encoding",
    "face",
    "height",
    "hidden",
    "href",
    "http-equiv",
    "id",
    "lang",
    "multiple",
    "name",
    "open",
    "popover",
    "rel",
    "role",
    "selected",
    "shadowrootmode",
    "size",
    "src",
    "style",
    "target",
    "text",
    "title",
    "type",
    "value",
    "width",
];

/// The known attribute name `raw` spells, ASCII case aside.
pub fn known_attr(raw: &[u8]) -> Option<&'static str> {
    if raw.len() > 16 {
        return None;
    }
    let mut lower = [0u8; 16];
    lower[..raw.len()].copy_from_slice(raw);
    lower[..raw.len()].make_ascii_lowercase();
    let lower = core::str::from_utf8(&lower[..raw.len()]).ok()?;
    ATTRS.binary_search(&lower).ok().map(|at| ATTRS[at])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every list is sorted, for the binary searches.
    #[test]
    fn the_lists_are_sorted() {
        for list in [
            VOID,
            SPECIAL,
            FORMATTING,
            MARKERS,
            CLOSES_P,
            BLOCK,
            PRE,
            UNSEEN,
            RECONSTRUCT_TOO,
            BREAKOUT,
            SCOPE,
            TABLE_SCOPE,
            IMPLIED,
            FOREIGN_ONLY,
            TABLE_PARTS,
            INLINE,
            ATTRS,
        ] {
            assert!(list.windows(2).all(|w| w[0] < w[1]), "{list:?}");
        }
        assert_eq!(known(b"DIV"), Some("div"));
        assert_eq!(known(b"x-custom"), None);
        assert_eq!(known_attr(b"HREF"), Some("href"));
    }
}

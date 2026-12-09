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
    // MathML and SVG's own special elements.
    "mi",
    "mo",
    "mn",
    "ms",
    "mtext",
    "annotation-xml",
    "foreignobject",
    "desc",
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
    "applet",
    "caption",
    "html",
    "marquee",
    "object",
    "table",
    "td",
    "template",
    "th",
    // In MathML and SVG.
    "mi",
    "mo",
    "mn",
    "ms",
    "mtext",
    "annotation-xml",
    "foreignobject",
    "desc",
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
    "abbr", "bdi", "bdo", "cite", "data", "del", "dfn", "ins", "kbd", "label", "mark", "q", "rb",
    "rt", "rtc", "ruby", "samp", "span", "sub", "sup", "time", "var", "picture", "map", "slot",
    "colgroup", "legend", "output", "progress", "meter", "optgroup", "option", "dialog",
];

/// The known element name `raw` spells, ASCII case aside.
pub fn known(raw: &[u8]) -> Option<&'static str> {
    [VOID, SPECIAL, FORMATTING, UNSEEN, BLOCK, INLINE]
        .into_iter()
        .flat_map(|list| list.iter())
        .find(|name| name.as_bytes().eq_ignore_ascii_case(raw))
        .copied()
}

/// Attribute names read here, and the common others.
const ATTRS: &[&str] = &[
    "aria-hidden",
    "hidden",
    "href",
    "open",
    "style",
    "type",
    "alt",
    "class",
    "id",
    "lang",
    "name",
    "rel",
    "role",
    "src",
    "target",
    "title",
    "value",
    "width",
    "height",
    "content",
    "charset",
    "popover",
    "shadowrootmode",
    "bgcolor",
    "color",
    "text",
    "encoding",
    "size",
    "multiple",
    "selected",
    "dir",
    "http-equiv",
    "face",
];

/// The known attribute name `raw` spells, ASCII case aside.
pub fn known_attr(raw: &[u8]) -> Option<&'static str> {
    ATTRS
        .iter()
        .find(|name| name.as_bytes().eq_ignore_ascii_case(raw))
        .copied()
}

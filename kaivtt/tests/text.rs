//! Cue text markup to spans.

use kaivtt::*;

fn nodes(text: &str) -> Vec<Node> {
    let file = format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{text}\n");
    kaivtt::parse(file.as_bytes()).unwrap().cues.remove(0).text
}

fn t(s: &str) -> Node {
    Node::Text(s.into())
}

fn el(kind: Kind, classes: &[&str], annotation: Option<&str>, children: Vec<Node>) -> Node {
    Node::Element {
        kind,
        classes: classes.iter().map(|c| c.to_string()).collect(),
        annotation: annotation.map(String::from),
        children,
    }
}

#[test]
fn the_elements() {
    assert_eq!(
        nodes("a <i>b</i> <b>c</b> <u>d</u>"),
        vec![
            t("a "),
            el(Kind::Italic, &[], None, vec![t("b")]),
            t(" "),
            el(Kind::Bold, &[], None, vec![t("c")]),
            t(" "),
            el(Kind::Underline, &[], None, vec![t("d")]),
        ]
    );
    assert_eq!(
        nodes("<c.yellow.bg_blue>x</c>"),
        vec![el(Kind::Class, &["yellow", "bg_blue"], None, vec![t("x")])]
    );
    assert_eq!(
        nodes("<v.loud  Esme  Smith>Hi</v>"),
        vec![el(
            Kind::Voice,
            &["loud"],
            Some("Esme Smith"),
            vec![t("Hi")]
        )]
    );
    assert_eq!(
        nodes("<lang en-GB>colour</lang>"),
        vec![el(Kind::Lang, &[], Some("en-GB"), vec![t("colour")])]
    );
    assert_eq!(
        nodes("<i.a.b>x</i>"),
        vec![el(Kind::Italic, &["a", "b"], None, vec![t("x")])]
    );
    assert_eq!(
        nodes("<c..a.>x</c>"),
        vec![el(Kind::Class, &["a"], None, vec![t("x")])]
    );
}

#[test]
fn ruby() {
    assert_eq!(
        nodes("<ruby>漢<rt>kan</rt>字<rt>ji</rt></ruby>"),
        vec![el(
            Kind::Ruby,
            &[],
            None,
            vec![
                t("漢"),
                el(Kind::RubyText, &[], None, vec![t("kan")]),
                t("字"),
                el(Kind::RubyText, &[], None, vec![t("ji")]),
            ]
        )]
    );
    // An end ruby inside rt closes both.
    assert_eq!(
        nodes("<ruby>a<rt>b</ruby>c"),
        vec![
            el(
                Kind::Ruby,
                &[],
                None,
                vec![t("a"), el(Kind::RubyText, &[], None, vec![t("b")])]
            ),
            t("c")
        ]
    );
    // rt outside ruby is not an element; its text stays.
    assert_eq!(nodes("<rt>x</rt>"), vec![t("x")]);
}

#[test]
fn timestamps_in_text() {
    assert_eq!(
        nodes("one <00:00.500>two <01:02:03.004>three"),
        vec![
            t("one "),
            Node::Timestamp(500),
            t("two "),
            Node::Timestamp(3_723_004),
            t("three")
        ]
    );
    // A bad stamp is dropped like an unknown tag.
    assert_eq!(nodes("a<00:61.000>b<0:1.000>c"), vec![t("abc")]);
}

#[test]
fn character_references() {
    assert_eq!(nodes("a &amp; b &lt;c&gt; &nbsp;&lrm;&rlm;").len(), 1);
    assert_eq!(
        nodes("&amp;&lt;&gt;&nbsp;&lrm;&rlm;"),
        vec![t("&<>\u{a0}\u{200e}\u{200f}")]
    );
    assert_eq!(nodes("&#65;&#x42;&#X43;&#x1F600;"), vec![t("ABC😀")]);
    // Zero, a surrogate and past the end are U+FFFD.
    assert_eq!(
        nodes("&#0;&#xD800;&#x110000;"),
        vec![t("\u{fffd}\u{fffd}\u{fffd}")]
    );
    // Not references: they stay as written.
    assert_eq!(
        nodes("&bogus; &amp &#; &#x; &#xZZ; &#123456789; & &; AT&T"),
        vec![t("&bogus; &amp &#; &#x; &#xZZ; &#123456789; & &; AT&T")]
    );
    assert_eq!(nodes("&quot;&apos;"), vec![t("\"'")]);
    // Signs and other non-digits are not digits.
    assert_eq!(
        nodes("&#+65; &#x+41; &#-1; &#x4G;"),
        vec![t("&#+65; &#x+41; &#-1; &#x4G;")]
    );
    // A reference is not a tag.
    assert_eq!(nodes("&lt;i&gt;x"), vec![t("<i>x")]);
}

#[test]
fn references_in_annotations() {
    assert_eq!(
        nodes("<v Tom &amp; Jerry &#65;>x</v>"),
        vec![el(Kind::Voice, &[], Some("Tom & Jerry A"), vec![t("x")])]
    );
    assert_eq!(
        nodes("<lang en&bogus;>x</lang>"),
        vec![el(Kind::Lang, &[], Some("en&bogus;"), vec![t("x")])]
    );
}

#[test]
fn end_tag_names_are_the_whole_text() {
    // `</i >` and `</i.x>` do not close `<i>`.
    assert_eq!(
        nodes("<i>a</i >b</i.x>c</i>d"),
        vec![el(Kind::Italic, &[], None, vec![t("abc")]), t("d")]
    );
}

#[test]
fn unclosed_and_mis_nested_tags() {
    // Open at the end: closed.
    assert_eq!(
        nodes("<i>a<b>b"),
        vec![el(
            Kind::Italic,
            &[],
            None,
            vec![t("a"), el(Kind::Bold, &[], None, vec![t("b")])]
        )]
    );
    // An end tag for what is not open is dropped.
    assert_eq!(nodes("a</i>b"), vec![t("ab")]);
    // `</i>` while bold is open does nothing; `</b>` closes bold; z is in italic.
    assert_eq!(
        nodes("<i><b>x</i>y</b>z"),
        vec![el(
            Kind::Italic,
            &[],
            None,
            vec![el(Kind::Bold, &[], None, vec![t("xy")]), t("z")]
        )]
    );
}

#[test]
fn unknown_tags_and_odd_tag_text() {
    assert_eq!(nodes("a<blink>b</blink>c"), vec![t("abc")]);
    assert_eq!(nodes("a<I>b</I>"), vec![t("ab")]);
    assert_eq!(nodes("a<>b"), vec![t("ab")]);
    assert_eq!(nodes("a</>b"), vec![t("ab")]);
    // No `>`: the tag runs to the end of the text, as the spec has it.
    assert_eq!(
        nodes("a<i"),
        vec![t("a"), el(Kind::Italic, &[], None, vec![])]
    );
    assert_eq!(
        nodes("a<b>c<"),
        vec![t("a"), el(Kind::Bold, &[], None, vec![t("c")])]
    );
    assert_eq!(
        nodes("<v>x</v>"),
        vec![el(Kind::Voice, &[], None, vec![t("x")])]
    );
    // A `<` inside a tag is part of it.
    assert_eq!(nodes("<i<>x"), vec![t("x")]);
    // Line ends in the text and in a tag.
    assert_eq!(nodes("a\nb"), vec![t("a\nb")]);
    assert_eq!(
        nodes("<v\nBob>x</v>"),
        vec![el(Kind::Voice, &[], Some("Bob"), vec![t("x")])]
    );
}

#[test]
fn nesting_to_the_cap_and_past_it() {
    let limits = Limits {
        max_depth: 3,
        ..Limits::default()
    };
    let file = |text: &str| format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{text}\n");
    assert!(Track::parse(file("<i><b><u>x</u></b></i>").as_bytes(), &limits).is_ok());
    // Past the cap the cue is dropped and counted; the file is still read.
    let t = Track::parse(file("<i><b><u><c>x</c></u></b></i>").as_bytes(), &limits).unwrap();
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
    // Siblings and closed elements do not add up.
    let many = "<i>x</i>".repeat(1000);
    assert!(Track::parse(file(&many).as_bytes(), &limits).is_ok());
    // Unknown tags cost no depth.
    let junk = "<x>".repeat(100);
    assert!(Track::parse(file(&junk).as_bytes(), &limits).is_ok());
}

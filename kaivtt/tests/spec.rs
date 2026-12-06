//! Files as the spec describes them parse to the expected cues.

use kaivtt::*;

fn parse(text: &str) -> Track {
    kaivtt::parse(text.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"))
}

fn plain(t: &str) -> Vec<Node> {
    vec![Node::Text(t.into())]
}

#[test]
fn a_file_with_voices() {
    let t = parse(
        "WEBVTT\n\n\
         00:11.000 --> 00:13.000\n<v Roger Bingham>We are in New York City\n\n\
         00:13.000 --> 00:16.000\n<v Roger Bingham>We're actually at the Lucern Hotel\n\n\
         00:16.000 --> 00:18.000\n<v Roger Bingham>from the American Museum\n",
    );
    assert_eq!(t.header, "");
    assert_eq!(t.skipped, 0);
    assert_eq!(t.cues.len(), 3);
    let c = &t.cues[0];
    assert_eq!((c.start, c.end, c.id.as_deref()), (11_000, 13_000, None));
    assert_eq!(
        c.text,
        vec![Node::Element {
            kind: Kind::Voice,
            classes: vec![],
            annotation: Some("Roger Bingham".into()),
            children: plain("We are in New York City"),
        }]
    );
    assert_eq!(t.cues[2].plain(), "from the American Museum");
    assert_eq!(t.cues[1].start, 13_000);
}

#[test]
fn ids_header_title_and_extra_header_lines() {
    let t = parse(
        "WEBVTT - Translation of that film\nKind: captions\nLanguage: en\n\n\
         intro\n00:00:01.000 --> 00:00:02.500\nHello\n\n\
         2\n01:02:03.004 --> 01:02:04.000\nWorld\nsecond line\n",
    );
    assert_eq!(t.header, "- Translation of that film");
    assert_eq!(t.header_lines, ["Kind: captions", "Language: en"]);
    assert_eq!(t.cues[0].id.as_deref(), Some("intro"));
    assert_eq!((t.cues[0].start, t.cues[0].end), (1000, 2500));
    assert_eq!(t.cues[1].id.as_deref(), Some("2"));
    assert_eq!(t.cues[1].start, (62 * 60 + 3) * 1000 + 4);
    assert_eq!(t.cues[1].plain(), "World\nsecond line");
}

#[test]
fn timestamps_with_hours_and_minutes_only() {
    let t = parse("WEBVTT\n\n00:01.000 --> 100:00:00.000\na\n\n00:00:00.001 --> 00:59.999\nb\n");
    assert_eq!((t.cues[0].start, t.cues[0].end), (1000, 360_000_000));
    assert_eq!((t.cues[1].start, t.cues[1].end), (1, 59_999));
}

#[test]
fn no_settings_gives_the_defaults() {
    let t = parse("WEBVTT\n\n00:00.000 --> 00:01.000\nx\n");
    let s = &t.cues[0].settings;
    assert_eq!(*s, Settings::default());
    assert_eq!(s.vertical, None);
    assert_eq!(s.line, Line::Auto);
    assert_eq!(s.line_align, LineAlign::Start);
    assert_eq!(s.position, Position::Auto);
    assert_eq!(s.position_align, PositionAlign::Auto);
    assert_eq!(s.size, Percent(100_000));
    assert_eq!(s.align, Align::Center);
    assert_eq!(s.region, None);
}

fn settings(tail: &str) -> Settings {
    parse(&format!("WEBVTT\n\n00:00.000 --> 00:01.000 {tail}\nx\n")).cues[0]
        .settings
        .clone()
}

#[test]
fn every_setting() {
    let s = settings(
        "vertical:rl line:-1,end position:35.5%,line-right size:80% align:right region:r1",
    );
    assert_eq!(s.vertical, Some(Vertical::Rl));
    assert_eq!((s.line, s.line_align), (Line::Number(-1), LineAlign::End));
    assert_eq!(
        (s.position, s.position_align),
        (Position::At(Percent(35_500)), PositionAlign::LineRight)
    );
    assert_eq!(s.size, Percent(80_000));
    assert_eq!(s.align, Align::Right);
    assert_eq!(s.region.as_deref(), Some("r1"));
    let s = settings("vertical:lr line:50% align:start");
    assert_eq!(s.vertical, Some(Vertical::Lr));
    assert_eq!(s.line, Line::Percent(Percent(50_000)));
    assert_eq!(s.align, Align::Start);
    assert_eq!(settings("line:3,center").line_align, LineAlign::Center);
    assert_eq!(settings("position:0%").position, Position::At(Percent(0)));
    assert_eq!(settings("size:100%").size, Percent(100_000));
    assert_eq!(settings("size:0.0005%").size, Percent(0));
    assert_eq!(settings("align:left").align, Align::Left);
    assert_eq!(settings("align:end").align, Align::End);
    assert_eq!(
        settings("position:50%,center").position_align,
        PositionAlign::Center
    );
    assert_eq!(
        settings("position:50%,line-left").position_align,
        PositionAlign::LineLeft
    );
}

#[test]
fn settings_not_understood_are_ignored_and_the_rest_read() {
    let d = Settings::default();
    for bad in [
        "vertical:up",
        "line:",
        "line:x",
        "line:1.5",
        "line:101%",
        "line:-5%",
        "line:1,middle",
        "position:101%",
        "position:50",
        "position:50%,left",
        "size:150%",
        "size:abc",
        "size:5",
        "align:top",
        "bogus:1",
        "nocolon",
        ":x",
        "x:",
        "line:--1",
        "line:-",
    ] {
        assert_eq!(settings(bad), d, "{bad}");
    }
    let s = settings("size:x align:end line:oops position:20%");
    assert_eq!(s.align, Align::End);
    assert_eq!(s.position, Position::At(Percent(20_000)));
    assert_eq!(s.line, Line::Auto);
    // The last of a repeated setting wins, and a bad later one keeps the earlier.
    assert_eq!(settings("align:left align:right").align, Align::Right);
    assert_eq!(settings("align:left align:top").align, Align::Left);
    // Tabs and runs of spaces separate.
    assert_eq!(settings("\talign:end \t  size:50%").size, Percent(50_000));
}

#[test]
fn overlapping_cues_are_active_together() {
    let t = parse(
        "WEBVTT\n\n\
         a\n00:01.000 --> 00:05.000\nA\n\n\
         b\n00:03.000 --> 00:07.000\nB\n\n\
         c\n00:03.000 --> 00:04.000\nC\n\n\
         d\n00:09.000 --> 00:10.000\nD\n",
    );
    let at = |ms| t.active(ms).map(|c| c.plain()).collect::<Vec<_>>();
    assert!(at(0).is_empty());
    assert_eq!(at(999), Vec::<String>::new());
    assert_eq!(at(1000), ["A"]);
    assert_eq!(at(2999), ["A"]);
    assert_eq!(at(3000), ["A", "B", "C"]);
    assert_eq!(at(3999), ["A", "B", "C"]);
    // The end is not inside: C is gone at 4000, A at 5000.
    assert_eq!(at(4000), ["A", "B"]);
    assert_eq!(at(5000), ["B"]);
    assert_eq!(at(7000), Vec::<String>::new());
    assert_eq!(at(9500), ["D"]);
    assert_eq!(at(10_000), Vec::<String>::new());
    assert_eq!(at(u64::MAX), Vec::<String>::new());
}

#[test]
fn regions_styles_and_notes() {
    let t = parse(
        "WEBVTT\n\n\
         REGION\nid:fred\nwidth:40%\nlines:3\n\n\
         STYLE\n::cue {\n  color: red;\n}\n\n\
         NOTE this is a comment\nover two lines\n\n\
         REGION  \nid:bill\n\n\
         00:00.000 --> 00:01.000 region:fred\nhi\n\n\
         STYLE\nlate: not a style once a cue has come\n",
    );
    assert_eq!(t.regions, ["id:fred\nwidth:40%\nlines:3", "id:bill"]);
    assert_eq!(t.styles, ["::cue {\n  color: red;\n}"]);
    assert_eq!(t.cues.len(), 1);
    assert_eq!(t.cues[0].settings.region.as_deref(), Some("fred"));
    // The note, and the late style (no timing): two blocks dropped.
    assert_eq!(t.skipped, 2);
}

#[test]
fn line_ends_bom_and_missing_blank_lines() {
    let crlf = "\u{feff}WEBVTT\r\n\r\n00:00.000 --> 00:01.000\r\na\r\nb\r\n\r\n00:01.000 --> 00:02.000\rc\r";
    let t = parse(crlf);
    assert_eq!(t.cues[0].plain(), "a\nb");
    assert_eq!(t.cues[1].plain(), "c");
    // A timing line ends the text above it, and that block's id is lost.
    let t = parse("WEBVTT\n\n00:00.000 --> 00:01.000\nfirst\n00:01.000 --> 00:02.000\nsecond\n");
    assert_eq!(t.cues.len(), 2);
    assert_eq!(t.cues[0].plain(), "first");
    assert_eq!(t.cues[1].plain(), "second");
    // A timing line straight after the header, no blank line.
    let t = parse("WEBVTT\n00:00.000 --> 00:01.000\nx\n");
    assert_eq!(t.cues.len(), 1);
    assert!(t.header_lines.is_empty());
}

#[test]
fn empty_cue_text_and_a_file_with_no_cues() {
    let t = parse("WEBVTT\n\n00:00.000 --> 00:01.000\n\n00:01.000 --> 00:02.000\nx");
    assert_eq!(t.cues.len(), 2);
    assert!(t.cues[0].text.is_empty());
    assert_eq!(t.cues[1].plain(), "x");
    assert_eq!(parse("WEBVTT").cues.len(), 0);
    assert_eq!(parse("WEBVTT\n").cues.len(), 0);
    assert_eq!(parse("WEBVTT \t title\n\n\n\n").header, "title");
}

#[test]
fn alignment_survives_a_later_setting_without_one() {
    assert_eq!(settings("line:1,end line:2").line_align, LineAlign::End);
    assert_eq!(settings("line:1,end line:2").line, Line::Number(2));
    assert_eq!(
        settings("position:10%,center position:20%").position_align,
        PositionAlign::Center
    );
    assert_eq!(
        settings("line:1,end line:2,start").line_align,
        LineAlign::Start
    );
}

#[test]
fn percentage_edges() {
    assert_eq!(settings("size:50% size:100.0005%").size, Percent(50_000));
    assert_eq!(settings("size:50% size:100.000%").size, Percent(100_000));
    assert_eq!(settings("size:100.0%").size, Percent(100_000));
    assert_eq!(settings("size:100.000000%").size, Percent(100_000));
    assert_eq!(settings("size:99.9999%").size, Percent(99_999));
    assert_eq!(settings("size:0050%").size, Percent(50_000));
    assert_eq!(settings("size:000%").size, Percent(0));
    assert_eq!(settings("size:1000%").size, Percent(100_000));
    assert_eq!(settings("size:050.5%").size, Percent(50_500));
    assert_eq!(settings("size:.5%").size, Percent(100_000));
}

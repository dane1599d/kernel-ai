use super::*;

#[test]
fn every_hiding_form_hides() {
    for style in [
        "display:none",
        "DISPLAY : NONE !important",
        "display: none ! important",
        "display:none!/**/important",
        "display:/* x */none",
        "color:red; display: none",
        "d\\isplay:none",
        "display: var(--d)",
        "visibility:hidden",
        "visibility: collapse",
        "content-visibility: hidden",
        "opacity:0",
        "opacity: .05",
        "opacity: 5%",
        "opacity: calc(0)",
        "font-size:0",
        "font-size: 1px",
        "font-size: 0.1vw",
        "font: 0/0 a",
        "font-size: var(--x)",
        "font: var(--f)",
        "color: transparent",
        "color: rgba(0,0,0,0)",
        "color: #0000",
        "color: #ffffff00",
        "color: rgb(1 2 3 / 0%)",
        "-webkit-text-fill-color: transparent",
        "color:#fff;background:#fff",
        "color:white;background-color:#fefefe",
        "width:0;height:0;overflow:hidden",
        "position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)",
        "clip: rect(0, 0, 0, 0)",
        "clip-path: inset(50%)",
        "clip-path: inset(0 0 60% 0)",
        "clip-path: circle(0)",
        "clip-path: ellipse(0 10px)",
        "clip-path: xywh(0 0 0 10px)",
        "mask-image: linear-gradient(transparent, transparent)",
        "transform: scale(0)",
        "transform: rotate(0) scaleX(0)",
        "transform: scale(1, 0)",
        "transform: matrix(0, 0, 0, 0, 0, 0)",
        "transform: matrix(1, 2, 2, 4, 0, 0)",
        "transform: rotateX(90deg)",
        "transform: rotateY(0.25turn)",
        "transform: translateX(-9999px)",
        "transform: translate(-100vw)",
        "scale: 0",
        "zoom: 0",
        "zoom: 5%",
        "position:absolute; left:-9999px",
        "position:absolute; top: -10000px",
        "text-indent:-9999em",
        "margin-left: -2000px",
        "margin-inline-start: -2000px",
        "inset-inline-start: -200vw",
        "left: -100%",
        "left: -1e5px",
        "filter: opacity(0)",
        "filter: blur(1px) opacity(5%)",
        "content:'/*'; display:none",
        "transform: scale(0.01)",
        "scale: 0.05",
        "transform: matrix(0.005, 0, 0, 1, 0, 0)",
        "background-color: currentcolor",
    ] {
        assert!(hides(style), "{style} {:?}", read(style));
    }
}

#[test]
fn ordinary_styles_show() {
    for style in [
        "",
        "color:red",
        "display:block",
        "display: inline-flex",
        "font-size:12px",
        "font-size: small",
        "font-size: 2vw",
        "opacity: 0.9",
        "width:0",
        "overflow:hidden",
        "height:200px; overflow:hidden",
        "margin-left: 20px",
        "left: 50%",
        "left: calc(50% - 10px)",
        "transform: translateX(10px) scale(1.5)",
        "transform: matrix(0, 1, -1, 0, 0, 0)",
        "transform: rotateX(45deg)",
        "color: rgba(0,0,0,0.8)",
        "color:#000;background:#fff",
        "background: url(a.png)",
        "filter: opacity(0.5)",
        "width: calc(100% - 20px)",
        "mask: none",
        "font: italic bold 12px/30px Georgia",
        "font: 700 12px Arial",
        "transform: scale(0.5)",
    ] {
        assert!(!hides(style), "{style}");
    }
}

#[test]
fn sizes_opacity_and_colours_are_read_for_the_reader() {
    assert_eq!(read("opacity: .3").opacity, Some(0.3));
    assert_eq!(read("opacity: 30%").opacity, Some(0.3));
    assert_eq!(read("font-size: 0.5em").font, Some(Font::Scale(0.5)));
    assert_eq!(read("font-size: 50%").font, Some(Font::Scale(0.5)));
    assert_eq!(read("font-size: 10px").font, Some(Font::Px(10.0)));
    assert_eq!(read("font-size: 1vw").font, Some(Font::Px(10.0)));
    assert_eq!(read("color: #fff").color, Some(Paint::Rgb(255, 255, 255)));
    assert_eq!(
        read("background: #000 url(x)").background,
        Some(Paint::Rgb(0, 0, 0))
    );
    assert!(read("width: 100px; overflow: hidden").unverified);
    assert!(read("unicode-bidi: bidi-override").unverified);
    assert!(read("clip-path: polygon(0 0, 1px 0, 0 1px)").unverified);
    assert!(!read("color: red").unverified);
    assert!(read("color: var(--c)").unverified);
    assert!(read("color: oklch(0.9 0 0)").unverified);
    assert!(read("background-color: var(--bg)").unverified);
    assert_eq!(read("font: 700 12px Arial").font, Some(Font::Px(12.0)));
}

/// A transform is read in one pass: its steps stay within twice its bytes
/// however many unclosed parentheses it holds (rc238 MEDIUM 8).
#[test]
fn a_transform_is_read_in_one_pass() {
    for value in [
        "(".repeat(2040),
        "scale(".repeat(340),
        "translate(1px) ".repeat(130),
        "a(b(c(d(e(".repeat(200),
    ] {
        let read = transform(&value);
        assert!(
            read.steps <= 2 * value.len() + 2,
            "{} steps for {}",
            read.steps,
            value.len()
        );
    }
}

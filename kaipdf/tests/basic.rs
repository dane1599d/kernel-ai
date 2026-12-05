//! kaipdf on a one-page PDF made here: no corpus, so it runs everywhere.

use kaipdf::{Document, Error, FontFile, Fonts, Limits, Standard};
use std::sync::Arc;

struct Embedded;

impl Fonts for Embedded {
    fn standard(&self, font: Standard) -> Option<FontFile> {
        let (data, index) = font.get_font_data();
        Some(FontFile {
            data: Arc::new((*data).as_ref().to_vec()),
            index,
        })
    }
}

/// A one-page PDF, 200 x 100 points, with a line of Helvetica.
fn tiny() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R \\
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .replace("\\\n         ", ""),
        {
            let body = "BT /F1 24 Tf 10 40 Td (Kai PDF) Tj ET";
            format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len())
        },
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut at = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        at.push(out.len());
        out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in at {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

fn open() -> Document {
    Document::open(tiny(), Arc::new(Embedded)).expect("opens")
}

#[test]
fn a_page_renders_to_opaque_rgba_with_ink_on_white() {
    let doc = open();
    assert_eq!(doc.pages(), 1);
    assert_eq!(doc.page_size(1), Ok((200.0, 100.0)));
    let page = doc.render(1, 72.0, Limits::default()).expect("renders");
    assert_eq!((page.width, page.height), (200, 100));
    assert_eq!(page.pixels.len(), 200 * 100 * 4);
    assert!(page.pixels.chunks(4).all(|p| p[3] == 255), "opaque");
    let dark = page.pixels.chunks(4).filter(|p| p[0] < 128).count();
    let white = page.pixels.chunks(4).filter(|p| p[0] == 255).count();
    assert!(dark > 50, "the text left ink: {dark}");
    assert!(white > 200 * 100 / 2, "most of the page is white: {white}");
}

#[test]
fn a_bitmap_past_the_ceiling_is_refused_before_it_is_made() {
    let doc = open();
    // 200 x 100 points at 720 dpi is 2000 x 1000 pixels, 8 MB.
    let small = Limits { max_bytes: 1 << 20 };
    match doc.render(1, 720.0, small) {
        Err(Error::TooBig { bytes, max }) => {
            assert_eq!((bytes, max), (2000 * 1000 * 4, 1 << 20));
        }
        other => panic!("{:?}", other.map(|p| p.width)),
    }
    // A scale past hayro's 16-bit bitmap is refused the same way.
    assert!(matches!(
        doc.render(
            1,
            72.0 * 400.0,
            Limits {
                max_bytes: usize::MAX
            }
        ),
        Err(Error::TooBig { .. })
    ));
}

#[test]
fn a_page_that_is_not_there_and_a_file_that_is_not_a_pdf_are_plain_errors() {
    let doc = open();
    assert_eq!(doc.page_size(0), Err(Error::NoSuchPage(0)));
    assert_eq!(
        doc.render(2, 72.0, Limits::default()),
        Err(Error::NoSuchPage(2))
    );
    let not = Document::open(b"this is not a PDF".to_vec(), Arc::new(Embedded));
    assert!(matches!(not, Err(Error::Unreadable(_))));
}

#[test]
fn the_error_words_are_the_persons() {
    assert_eq!(
        Error::NeedsPassword.to_string(),
        "this PDF needs a password"
    );
    assert_eq!(Error::NoSuchPage(9).to_string(), "this PDF has no page 9");
}

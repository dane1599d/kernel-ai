//! The M-3 gate over spike G13's 20 PDFs (`.github/workflows/kaipdf-gate.yml`).
//! No PDF is committed: the workflow makes the corpus with the spike's own
//! `make_corpus.py` and a `pdftoppm` reference for each, and runs this under
//! `/usr/bin/time` for the peak memory. With `KAIPDF_CORPUS` unset the test
//! says so and passes, so a plain `cargo test` stays green.
//!
//! - `KAIPDF_CORPUS`: the corpus directory (`index.tsv`: file, kind, dpi).
//! - `KAIPDF_REFS`: `<stem>/<anything>-<n>.png`, `pdftoppm -r <dpi> -png`'s.
//! - `KAIPDF_CJK_FONT`: NotoSansCJK-Regular.ttc, for the CJK fallback.
//! - `KAIPDF_ONLY`: one file's name, so the workflow measures each alone.
//!
//! A page differs from the reference as the spike's `pdfdiff` counted it: over
//! the area both share, aligned top-left, a pixel differs when a channel is
//! more than 48 apart. Each PDF's mean and worst page must stay within the
//! spike's (run 45728927723) plus [`SLACK`].

use kaipdf::{Cjk, Document, Error, FontFile, Fonts, Limits, Standard};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Pages rendered a PDF at most, as the spike did.
const MAX_PAGES: usize = 50;
/// Room over the spike's figures, in percent of pixels.
const SLACK: f64 = 0.5;

/// What the spike measured: file, pages, mean and worst % of pixels differing;
/// `None` for a PDF poppler refused or the one that needs a password.
type Row = (&'static str, usize, Option<(f64, f64)>);

const SPIKE: &[Row] = &[
    ("gen-text-30p.pdf", 30, Some((8.12, 8.43))),
    ("gen-scan-300dpi.pdf", 1, Some((8.06, 8.06))),
    ("gen-form.pdf", 1, Some((0.32, 0.32))),
    ("gen-cjk.pdf", 1, Some((2.60, 2.60))),
    ("gen-vector.pdf", 1, Some((0.15, 0.15))),
    ("gen-enc-aes256.pdf", 30, Some((8.12, 8.43))),
    ("gen-enc-rc4.pdf", 30, Some((8.12, 8.43))),
    ("gen-enc-password.pdf", 0, None),
    ("gen-broken-truncated.pdf", 30, None),
    ("gen-broken-xref.pdf", 30, Some((8.12, 8.43))),
    ("gen-broken-bytes.pdf", 30, Some((3.29, 8.43))),
    ("gen-huge-500p.pdf", 500, Some((8.16, 8.46))),
    ("gen-huge-image.pdf", 1, Some((4.75, 4.75))),
    ("tracemonkey.pdf", 14, Some((5.23, 6.87))),
    ("TAMReview.pdf", 23, Some((4.46, 6.72))),
    ("alphatrans.pdf", 1, Some((0.37, 0.37))),
    ("vertical.pdf", 3, Some((0.19, 0.27))),
    ("annotation-text-widget.pdf", 1, Some((1.03, 1.03))),
    ("shading_extend.pdf", 1, Some((0.69, 0.69))),
    ("ccitt_EndOfBlock_false.pdf", 1, Some((0.44, 0.44))),
];

struct Gate {
    cjk: Option<Arc<Vec<u8>>>,
}

fn file(data: Vec<u8>, index: u32) -> FontFile {
    FontFile {
        data: Arc::new(data),
        index,
    }
}

impl Fonts for Gate {
    fn standard(&self, font: Standard) -> Option<FontFile> {
        let (data, index) = font.get_font_data();
        Some(file((*data).as_ref().to_vec(), index))
    }

    fn cjk(&self, collection: Cjk) -> Option<FontFile> {
        // NotoSansCJK-Regular.ttc: JP, KR, SC, TC.
        let index = match collection {
            Cjk::Japanese => 0,
            Cjk::Korean => 1,
            Cjk::SimplifiedChinese => 2,
            Cjk::TraditionalChinese => 3,
        };
        Some(FontFile {
            data: self.cjk.clone()?,
            index,
        })
    }
}

/// `<anything>-<n>.png` in `dir`, by `n`.
fn pages_of(dir: &Path) -> std::collections::BTreeMap<usize, PathBuf> {
    let mut found = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if path.extension().and_then(|e| e.to_str()) != Some("png") {
            continue;
        }
        if let Some(n) = stem.rsplit('-').next().and_then(|n| n.parse().ok()) {
            found.insert(n, path);
        }
    }
    found
}

/// Percent of pixels differing, over the shared area.
fn differing(ours: &kaipdf::Rgba, theirs: &image::RgbImage) -> f64 {
    let w = ours.width.min(theirs.width());
    let h = ours.height.min(theirs.height());
    let mut count = 0u64;
    for y in 0..h {
        for x in 0..w {
            let at = ((y * ours.width + x) * 4) as usize;
            let q = theirs.get_pixel(x, y).0;
            let most = (0..3)
                .map(|c| ours.pixels[at + c].abs_diff(q[c]))
                .max()
                .unwrap_or(0);
            count += u64::from(most > 48);
        }
    }
    100.0 * count as f64 / (f64::from(w) * f64::from(h)).max(1.0)
}

#[test]
fn the_corpus_renders_within_the_spikes_limits() {
    let Ok(corpus) = std::env::var("KAIPDF_CORPUS") else {
        eprintln!("kaipdf gate: KAIPDF_CORPUS is not set; skipped");
        return;
    };
    let corpus = PathBuf::from(corpus);
    let refs = std::env::var("KAIPDF_REFS").map(PathBuf::from).ok();
    let only = std::env::var("KAIPDF_ONLY").ok();
    let cjk = std::env::var("KAIPDF_CJK_FONT")
        .ok()
        .and_then(|path| std::fs::read(path).ok())
        .map(Arc::new);
    let fonts: Arc<dyn Fonts> = Arc::new(Gate { cjk });
    let dpi = |name: &str| -> f32 {
        let index = std::fs::read_to_string(corpus.join("index.tsv")).expect("index.tsv");
        let line = index
            .lines()
            .find(|l| l.split('\t').next() == Some(name))
            .unwrap_or_else(|| panic!("{name} is not in index.tsv"));
        line.split('\t')
            .nth(2)
            .and_then(|d| d.parse().ok())
            .expect("a dpi")
    };
    let mut failures = Vec::new();
    for &(name, pages, limits) in SPIKE {
        if only.as_deref().is_some_and(|only| only != name) {
            continue;
        }
        let bytes = std::fs::read(corpus.join(name)).expect("the PDF");
        let opened = Document::open(bytes, fonts.clone());
        if name == "gen-enc-password.pdf" {
            match opened {
                Err(Error::NeedsPassword) => {
                    let words = Error::NeedsPassword.to_string();
                    assert!(words.contains("needs a password"), "{words}");
                    println!("kaipdf gate {name}: needs a password");
                }
                other => failures.push(format!(
                    "{name}: expected NeedsPassword, got {:?}",
                    other.err()
                )),
            }
            continue;
        }
        let doc = match opened {
            Ok(doc) => doc,
            Err(why) => {
                failures.push(format!("{name}: did not open: {why}"));
                continue;
            }
        };
        if doc.pages() != pages {
            failures.push(format!(
                "{name}: {} pages, the spike had {pages}",
                doc.pages()
            ));
        }
        let dpi = dpi(name);
        let stem = name.trim_end_matches(".pdf");
        let refs_here = refs.as_ref().map(|r| pages_of(&r.join(stem)));
        let (mut sum, mut worst, mut compared, mut rendered) = (0.0, 0.0f64, 0u32, 0usize);
        for n in 1..=doc.pages().min(MAX_PAGES) {
            let page = match doc.render(n, dpi, Limits::default()) {
                Ok(page) => page,
                Err(why) => {
                    failures.push(format!("{name}: page {n}: {why}"));
                    break;
                }
            };
            rendered += 1;
            let Some(reference) = refs_here.as_ref().and_then(|r| r.get(&n)) else {
                continue;
            };
            let theirs = image::open(reference).expect("a reference PNG").to_rgb8();
            let pct = differing(&page, &theirs);
            sum += pct;
            worst = worst.max(pct);
            compared += 1;
        }
        let mean = sum / f64::from(compared.max(1));
        println!(
            "kaipdf gate {name}: {rendered} pages rendered, {compared} compared, mean {mean:.2}% worst {worst:.2}%"
        );
        if let (Some((spike_mean, spike_worst)), true) = (limits, compared > 0) {
            if mean > spike_mean + SLACK || worst > spike_worst + SLACK {
                failures.push(format!(
                    "{name}: mean {mean:.2}% worst {worst:.2}%, the spike's {spike_mean}% and {spike_worst}% (+{SLACK})"
                ));
            }
        } else if limits.is_some() && refs.is_some() {
            failures.push(format!("{name}: no pdftoppm reference to compare with"));
        }
        if rendered != doc.pages().min(MAX_PAGES) {
            failures.push(format!("{name}: only {rendered} pages rendered"));
        }
    }
    assert!(
        failures.is_empty(),
        "the gate failed:\n{}",
        failures.join("\n")
    );
}

# kaipdf

PDF's host half (P6 plan M-3): a wrapper over hayro 0.9 that applies spike G13's
findings. Pages render to RGBA on white under a memory ceiling (`Limits`), the
standard-14 fonts are the caller's (`Fonts`), and a password-protected file is
`Error::NeedsPassword`, "this PDF needs a password". Host-only; no fuzz target yet.

## The gate

`tests/corpus.rs` runs spike G13's 20 PDFs against `pdftoppm` references, within
the spike's pixel limits (run 45728927723), and checks page counts and the
password PDF's error. No PDF is committed. With `KAIPDF_CORPUS` unset it skips,
so `cargo test` stays green.

To make the corpus, on a machine with `poppler-utils`, `qpdf`, Python with
`reportlab==4.2.5` and `pillow==11.0.0`, and network for the one pinned pdf.js
commit, take the spike's own script and run it:

    git show origin/spike/hayro-pdf:spikes/p6-pdf/make_corpus.py > make_corpus.py
    python3 make_corpus.py corpus

then make references with `pdftoppm -r 150 -l 50 -png corpus/<name>.pdf refs/<stem>/page`
and run the test with `KAIPDF_CORPUS=corpus KAIPDF_REFS=refs
KAIPDF_CJK_FONT=<NotoSansCJK-Regular.ttc>`. In CI that is
`.github/workflows/kaipdf-gate.yml`, on a GitHub runner, which also measures each
file's peak memory (under 384 MiB); its results are in the job's log.

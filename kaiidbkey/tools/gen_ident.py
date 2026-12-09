#!/usr/bin/env python3
"""Writes kaiidbkey/src/ident_table.rs: Unicode's ID_Start and ID_Continue as
inclusive code point ranges, for the identifier rule of key paths.

Usage, from the repository root:

    python3 kaiidbkey/tools/gen_ident.py [OUT]

OUT defaults to the crate's src/ident_table.rs. Rerun it with a newer Python
to move to its Unicode version; the version used is written in the table's
header. The output is laid out as rustfmt leaves it, so `cargo fmt` changes
nothing, and the same Python gives the same bytes.

Standard library only, nothing downloaded. The general categories come from
`unicodedata`. The definitions (UAX #31; DerivedCoreProperties.txt) are

    ID_Start    = L + Nl + Other_ID_Start - Pattern_Syntax - Pattern_White_Space
    ID_Continue = ID_Start + Mn + Mc + Nd + Pc + Other_ID_Continue
                  - Pattern_Syntax - Pattern_White_Space

and the four PropList.txt properties in them, which `unicodedata` does not
carry, are written out below as Unicode 16.0.0 has them. Pattern_Syntax and
Pattern_White_Space never change (Unicode's stability policy); Other_ID_Start
and Other_ID_Continue may grow. So the output is checked against Python's own
identifiers, which come from the same Unicode data: every character
`str.isidentifier` takes as XID_Start or XID_Continue must be in ID_Start or
ID_Continue here, and every character here that Python does not take must
change under NFKC, the one way XID_* differs from ID_* (UAX #31 section 5.1).
If a newer Unicode adds to the lists, that check fails; copy the new entries
from that version's PropList.txt.
"""
import sys
import unicodedata
from pathlib import Path

OTHER_ID_START = [(0x1885, 0x1886), (0x2118, 0x2118), (0x212E, 0x212E), (0x309B, 0x309C)]

OTHER_ID_CONTINUE = [
    (0x00B7, 0x00B7),
    (0x0387, 0x0387),
    (0x1369, 0x1371),
    (0x19DA, 0x19DA),
    (0x200C, 0x200D),
    (0x30FB, 0x30FB),
    (0xFF65, 0xFF65),
]

PATTERN_SYNTAX = [
    (0x0021, 0x002F),
    (0x003A, 0x0040),
    (0x005B, 0x005E),
    (0x0060, 0x0060),
    (0x007B, 0x007E),
    (0x00A1, 0x00A7),
    (0x00A9, 0x00A9),
    (0x00AB, 0x00AC),
    (0x00AE, 0x00AE),
    (0x00B0, 0x00B1),
    (0x00B6, 0x00B6),
    (0x00BB, 0x00BB),
    (0x00BF, 0x00BF),
    (0x00D7, 0x00D7),
    (0x00F7, 0x00F7),
    (0x2010, 0x2027),
    (0x2030, 0x203E),
    (0x2041, 0x2053),
    (0x2055, 0x205E),
    (0x2190, 0x245F),
    (0x2500, 0x2775),
    (0x2794, 0x2BFF),
    (0x2E00, 0x2E7F),
    (0x3001, 0x3003),
    (0x3008, 0x3020),
    (0x3030, 0x3030),
    (0xFD3E, 0xFD3F),
    (0xFE45, 0xFE46),
]

PATTERN_WHITE_SPACE = [
    (0x0009, 0x000D),
    (0x0020, 0x0020),
    (0x0085, 0x0085),
    (0x200E, 0x200F),
    (0x2028, 0x2029),
]

START_CATEGORIES = {"Lu", "Ll", "Lt", "Lm", "Lo", "Nl"}
CONTINUE_CATEGORIES = {"Mn", "Mc", "Nd", "Pc"}
WIDTH = 100


def expand(ranges):
    return {c for lo, hi in ranges for c in range(lo, hi + 1)}


def scalar_values():
    return (c for c in range(0x110000) if not 0xD800 <= c <= 0xDFFF)


def derive():
    other_start = expand(OTHER_ID_START)
    other_continue = expand(OTHER_ID_CONTINUE)
    pattern = expand(PATTERN_SYNTAX) | expand(PATTERN_WHITE_SPACE)
    start, cont = set(), set()
    for c in scalar_values():
        if c in pattern:
            continue
        category = unicodedata.category(chr(c))
        if category in START_CATEGORIES or c in other_start:
            start.add(c)
            cont.add(c)
        elif category in CONTINUE_CATEGORIES or c in other_continue:
            cont.add(c)
    return start, cont


def check(start, cont):
    """Agrees with Python's XID_Start and XID_Continue, NFKC apart."""
    bad = []
    for c in scalar_values():
        ch = chr(c)
        # Python takes "_" as a start of its own accord.
        xid_start = ch != "_" and ch.isidentifier()
        xid_continue = ("a" + ch).isidentifier()
        changes = unicodedata.normalize("NFKC", ch) != ch
        for name, ours, python in (
            ("ID_Start", c in start, xid_start),
            ("ID_Continue", c in cont, xid_continue),
        ):
            if python and not ours:
                bad.append(f"U+{c:04X} is XID but not {name} here")
            elif ours and not python and not changes:
                bad.append(f"U+{c:04X} is {name} here, not XID, and NFKC keeps it")
    if not start <= cont:
        bad.append("ID_Start is not within ID_Continue")
    if bad:
        sys.exit("gen_ident: " + "\n".join(bad[:20]))


def ranges(points):
    out = []
    for c in sorted(points):
        if out and out[-1][1] + 1 == c:
            out[-1][1] = c
        else:
            out.append([c, c])
    return out


def table(name, doc, points):
    rs = ranges(points)
    lines = [f"/// {line}" for line in doc]
    lines += ["#[rustfmt::skip]", f"pub(crate) const {name}: &[(u32, u32)] = &["]
    line = "   "
    for lo, hi in rs:
        item = f"(0x{lo:04X}, 0x{hi:04X}),"
        if len(line) + 1 + len(item) > WIDTH:
            lines.append(line)
            line = "   "
        line += " " + item
    lines += [line, "];"]
    return lines, len(rs)


def main():
    here = Path(__file__).resolve().parent
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else here.parent / "src" / "ident_table.rs"
    version = unicodedata.unidata_version
    start, cont = derive()
    check(start, cont)
    starts, n_start = table(
        "ID_START",
        [
            "ID_Start: letters (L), letter numbers (Nl) and Other_ID_Start, less",
            "Pattern_Syntax and Pattern_White_Space.",
        ],
        start,
    )
    conts, n_cont = table(
        "ID_CONTINUE",
        [
            "ID_Continue: ID_Start, combining marks (Mn, Mc), decimal digits (Nd),",
            "connector punctuation (Pc) and Other_ID_Continue, less Pattern_Syntax",
            "and Pattern_White_Space.",
        ],
        cont,
    )
    head = [
        f"//! Unicode's ID_Start and ID_Continue (UAX #31), Unicode {version}: inclusive",
        "//! code point ranges, sorted, apart and not touching.",
        "//!",
        "//! Generated by `kaiidbkey/tools/gen_ident.py` from Python's `unicodedata`;",
        "//! don't edit it by hand. To regenerate, run `python3",
        "//! kaiidbkey/tools/gen_ident.py` from the repository root.",
        "",
    ]
    text = "\n".join(head + starts + [""] + conts) + "\n"
    out.write_text(text, encoding="utf-8", newline="\n")
    print(
        f"gen_ident: Unicode {version}: ID_Start {len(start)} code points in {n_start} ranges,"
        f" ID_Continue {len(cont)} in {n_cont}; wrote {out}"
    )


if __name__ == "__main__":
    main()

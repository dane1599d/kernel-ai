//! The Netscape bookmark file, written as Firefox and Chrome write it.

use crate::{Folder, Item};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

const HEAD: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">
<TITLE>Bookmarks</TITLE>
";

/// `s` with `&`, `<`, `>` and `"` as references, for text and for quoted
/// attribute values alike.
fn escape(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// Indentation stops growing past this depth, which is import's default
/// depth cap, so a deep tree can't make the file grow with the square of it.
const MAX_INDENT: usize = 64;

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth.min(MAX_INDENT) {
        out.push_str("    ");
    }
}

fn date(out: &mut String, name: &str, value: Option<u64>) {
    if let Some(v) = value {
        // Writing to a String can't fail.
        let _ = write!(out, " {name}=\"{v}\"");
    }
}

/// `root` as a Netscape bookmark file. [`import`](crate::import) reads it
/// back to the same tree, as long as the tree is within the import limits
/// and its titles and URLs are as [`clean_title`](crate::clean_title) and
/// [`clean_url`](crate::clean_url) leave them.
///
/// The walk keeps its own stack, so a tree of any depth is written without
/// recursion.
pub fn export(root: &Folder) -> String {
    let mut out = String::from(HEAD);
    out.push_str("<H1>");
    escape(&mut out, &root.title);
    out.push_str("</H1>\n<DL><p>\n");
    // Each open folder's remaining children.
    let mut stack: Vec<core::slice::Iter<'_, Item>> = alloc::vec![root.children.iter()];
    loop {
        let depth = stack.len();
        let Some(children) = stack.last_mut() else {
            break;
        };
        let Some(item) = children.next() else {
            stack.pop();
            indent(&mut out, depth - 1);
            out.push_str("</DL><p>\n");
            continue;
        };
        indent(&mut out, depth);
        match item {
            Item::Link(link) => {
                out.push_str("<DT><A HREF=\"");
                escape(&mut out, &link.url);
                out.push('"');
                date(&mut out, "ADD_DATE", link.add_date);
                out.push('>');
                escape(&mut out, &link.title);
                out.push_str("</A>\n");
            }
            Item::Folder(f) => {
                out.push_str("<DT><H3");
                date(&mut out, "ADD_DATE", f.add_date);
                date(&mut out, "LAST_MODIFIED", f.last_modified);
                if f.toolbar {
                    out.push_str(" PERSONAL_TOOLBAR_FOLDER=\"true\"");
                }
                out.push('>');
                escape(&mut out, &f.title);
                out.push_str("</H3>\n");
                indent(&mut out, depth);
                out.push_str("<DL><p>\n");
                stack.push(f.children.iter());
            }
        }
    }
    out
}

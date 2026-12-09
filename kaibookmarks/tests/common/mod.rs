//! Helpers the test files share.

#![allow(dead_code)]

use kaibookmarks::{Folder, Item, Limits, Link, Report, import};

pub fn imp(html: &str) -> (Folder, Report) {
    import(html.as_bytes(), Limits::default()).unwrap()
}

/// Every item, depth first, as `depth title` for folders and
/// `depth title <url>` for links.
pub fn outline(root: &Folder) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(0usize, root.children.iter())];
    while let Some((depth, it)) = stack.last_mut() {
        let depth = *depth;
        match it.next() {
            None => {
                stack.pop();
            }
            Some(Item::Link(l)) => out.push(format!("{depth} {} <{}>", l.title, l.url)),
            Some(Item::Folder(f)) => {
                out.push(format!("{depth} {}", f.title));
                stack.push((depth + 1, f.children.iter()));
            }
        }
    }
    out
}

pub fn link(title: &str, url: &str, add_date: Option<u64>) -> Item {
    Item::Link(Link {
        title: title.into(),
        url: url.into(),
        add_date,
    })
}

pub fn folder(title: &str, children: Vec<Item>) -> Item {
    Item::Folder(Folder {
        title: title.into(),
        children,
        ..Folder::default()
    })
}

/// A folder nested `n` deep, as a bookmark file.
pub fn nested(n: usize, closed: bool) -> String {
    let mut s = String::from("<DL><p>\n");
    for i in 0..n {
        s.push_str(&format!("<DT><H3>f{i}</H3>\n<DL><p>\n"));
    }
    s.push_str("<DT><A HREF=\"https://deep.example/\">deep</A>\n");
    if closed {
        for _ in 0..=n {
            s.push_str("</DL><p>\n");
        }
    }
    s
}

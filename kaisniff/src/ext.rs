//! Extensions, and which reader takes a type.

/// A merged reader crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// `kaimedia`: PNG, JPEG, GIF, WebP.
    Media,
    /// `kaibmp`: BMP, ICO and CUR.
    Bmp,
    /// `kaipdf`.
    Pdf,
    /// `kaiaudio`: FLAC and Ogg.
    Audio,
    /// `kaiwebm`.
    Webm,
    /// `kaidoc`: DOCX and ODT.
    Doc,
    /// `kaizip`: any zip, the other office files among them.
    Zip,
}

/// The reader for a type (`type/subtype`, lower case), if there is one.
pub fn reader_for(essence: &str) -> Option<Reader> {
    Some(match essence {
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => Reader::Media,
        "image/bmp" | "image/x-icon" => Reader::Bmp,
        "application/pdf" => Reader::Pdf,
        "audio/flac" | "application/ogg" | "audio/ogg" => Reader::Audio,
        "video/webm" | "audio/webm" => Reader::Webm,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.oasis.opendocument.text" => Reader::Doc,
        "application/zip"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/vnd.oasis.opendocument.spreadsheet"
        | "application/vnd.oasis.opendocument.presentation"
        | "application/vnd.oasis.opendocument.graphics" => Reader::Zip,
        _ => return None,
    })
}

/// What the file name's extension says against what the content is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtCheck {
    Agrees,
    /// The extension names a type the content is not.
    Disagrees {
        expected: &'static str,
    },
    /// No extension, or one not in the table.
    Unknown,
}

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// An extension's type, and other types of content it may carry.
fn table(ext: &str) -> Option<(&'static str, &'static [&'static str])> {
    const ZIP: &[&str] = &["application/zip"];
    const OGG: &[&str] = &["audio/ogg", "video/ogg"];
    const MP4: &[&str] = &["audio/mp4"];
    Some(match ext {
        "png" => ("image/png", &[]),
        "jpg" | "jpeg" | "jpe" => ("image/jpeg", &[]),
        "gif" => ("image/gif", &[]),
        "webp" => ("image/webp", &[]),
        "bmp" => ("image/bmp", &[]),
        "ico" | "cur" => ("image/x-icon", &[]),
        "pdf" => ("application/pdf", &[]),
        "zip" => ("application/zip", &[]),
        "docx" => (DOCX, ZIP),
        "xlsx" => (XLSX, ZIP),
        "pptx" => (PPTX, ZIP),
        "odt" => ("application/vnd.oasis.opendocument.text", ZIP),
        "ods" => ("application/vnd.oasis.opendocument.spreadsheet", ZIP),
        "odp" => ("application/vnd.oasis.opendocument.presentation", ZIP),
        "gz" => ("application/x-gzip", &[]),
        "rar" => ("application/x-rar-compressed", &[]),
        "mp3" => ("audio/mpeg", &[]),
        "wav" => ("audio/wave", &[]),
        "flac" => ("audio/flac", &[]),
        "ogg" | "oga" | "ogv" => ("application/ogg", OGG),
        "webm" => ("video/webm", &[]),
        "mp4" | "m4a" | "m4v" => ("video/mp4", MP4),
        "aif" | "aiff" => ("audio/aiff", &[]),
        "mid" | "midi" => ("audio/midi", &[]),
        "avi" => ("video/avi", &[]),
        "ttf" => ("font/ttf", &[]),
        "otf" => ("font/otf", &[]),
        "woff" => ("font/woff", &[]),
        "woff2" => ("font/woff2", &[]),
        // A name that says script-bearing markup is not met by plain text.
        "html" | "htm" => ("text/html", &[]),
        "xhtml" => ("text/html", &["text/xml", "application/xhtml+xml"]),
        "xml" => ("text/xml", &["application/xml"]),
        "svg" => ("image/svg+xml", &["text/xml"]),
        "txt" | "text" | "log" => ("text/plain", &[]),
        _ => return None,
    })
}

/// The extension of a file name, lower case, if it is short and plain.
fn extension(name: &str) -> Option<([u8; 8], usize)> {
    let ext = name.rsplit_once('.')?.1;
    if ext.is_empty() || ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let mut buf = [0u8; 8];
    for (i, b) in ext.bytes().enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    Some((buf, ext.len()))
}

/// Compares a file name's extension with the sniffed `essence` of its
/// content. A document extension agrees with a plain `application/zip` (the
/// zip may be one that `refine_zip` could not read), and `.txt` with
/// `text/plain`. An extension that names markup that can carry script (`html`,
/// `htm`, `xhtml`, `xml`, `svg`) disagrees with any content that is not that
/// markup, plain text included.
pub fn check_extension(file_name: &str, essence: &str) -> ExtCheck {
    let Some((buf, n)) = extension(file_name) else {
        return ExtCheck::Unknown;
    };
    let Ok(ext) = core::str::from_utf8(&buf[..n]) else {
        return ExtCheck::Unknown;
    };
    let Some((expected, also)) = table(ext) else {
        return ExtCheck::Unknown;
    };
    if essence == expected || also.contains(&essence) {
        ExtCheck::Agrees
    } else {
        ExtCheck::Disagrees { expected }
    }
}

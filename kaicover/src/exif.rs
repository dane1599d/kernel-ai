//! An Exif thumbnail.

use crate::block::image_type;
use crate::{Ceiling, Claim, Covers, Data, Error, Kind, Limits, Picture, Refusal, Refused, Source};
use alloc::string::String;

/// The thumbnail in the Exif block of a JPEG, PNG or WebP file, through
/// kaiexif. Its range is checked to lie inside `file`, and its bytes must
/// sniff as an image (they are a JPEG in practice). A file with no Exif block
/// or no thumbnail gives no pictures; a thumbnail that is not an image, or is
/// past `max_picture`, is refused.
pub fn read_exif(file: &[u8], l: &Limits) -> Result<Covers, Error> {
    if file.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let mut out = Covers::default();
    let exif = kaiexif::read(file, &l.exif).map_err(Error::Exif)?;
    let Some(range) = exif.and_then(|e| e.thumbnail) else {
        return Ok(out);
    };
    if l.max_pictures == 0 {
        out.dropped = 1;
        return Ok(out);
    }
    if range.start >= range.end || range.end > file.len() {
        out.refused.push(Refused {
            index: 0,
            why: Refusal::Length,
        });
        return Ok(out);
    }
    if range.end - range.start > l.max_picture {
        out.refused.push(Refused {
            index: 0,
            why: Refusal::TooBig,
        });
        return Ok(out);
    }
    match image_type(&file[range.clone()], l) {
        Some(mime) => out.pictures.push(Picture {
            source: Source::Exif,
            kind: Kind::Thumbnail,
            claimed: String::new(),
            mime,
            claim: Claim::Unclaimed,
            description: String::new(),
            width: 0,
            height: 0,
            depth: 0,
            colors: 0,
            data: Data::Range(range),
        }),
        None => out.refused.push(Refused {
            index: 0,
            why: Refusal::NotAnImage,
        }),
    }
    Ok(out)
}

//! PNG through `png` 0.18: the header is read, and checked against the
//! ceilings, before the image's buffer is made. Colour profiles and text are
//! not read (nothing here uses them), and `png`'s own scratch (the chunks it
//! keeps, its inflater, a row) is a fixed allowance charged to the budget
//! first, so no pool of its own sits beside it. 16-bit
//! samples are cut to 8, palettes and low bit depths widened, and every colour
//! type made RGBA. An animated PNG is composed by `apng`.

use crate::{Budget, Error, Format, Frame, Image, Info, Limits, check_size, rgba_bytes, to_rgba};
use png::{ColorType, Decoder, Transformations};
use std::io::Cursor;

pub(crate) fn bad(e: png::DecodingError) -> Error {
    match e {
        png::DecodingError::LimitsExceeded => Error::TooBig(crate::Ceiling::Bytes),
        e => Error::Bad(Format::Png, e.to_string()),
    }
}

/// What `png` may hold for itself (a few rows, the small chunks it keeps),
/// counted in the budget before it reads anything: 16 KiB, four rows of the
/// widest sample (16-bit RGBA and a filter byte) by the width the header
/// claims, and twice each `eXIf` chunk before the image data (`png` cannot skip
/// it, and keeps it in a buffer that doubles). Lies only make this larger, and
/// the budget caps it.
fn scratch_for(bytes: &[u8]) -> u64 {
    let width = bytes.get(16..20).map_or(0, |w| {
        u64::from(u32::from_be_bytes([w[0], w[1], w[2], w[3]]))
    });
    let mut total = (16 << 10) + 4 * (width * 8 + 1);
    let mut at = 8usize;
    while let Some(head) = at.checked_add(8).and_then(|end| bytes.get(at..end)) {
        let size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        match &head[4..8] {
            b"IDAT" | b"IEND" => break,
            b"eXIf" => total = total.saturating_add(size.saturating_mul(2)),
            _ => {}
        }
        // Length, type, data and CRC.
        match usize::try_from(size)
            .ok()
            .and_then(|n| at.checked_add(12)?.checked_add(n))
        {
            Some(next) => at = next,
            None => break,
        }
    }
    total
}

fn reader(bytes: &[u8], scratch: u64) -> Result<png::Reader<Cursor<&[u8]>>, Error> {
    let limits = png::Limits {
        bytes: usize::try_from(scratch).unwrap_or(usize::MAX),
    };
    let mut decoder = Decoder::new_with_limits(Cursor::new(bytes), limits);
    decoder.set_transformations(Transformations::normalize_to_color8());
    // A profile is inflated whole into `png`'s pool, and nothing here uses it.
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_ignore_text_chunk(true);
    decoder.read_info().map_err(bad)
}

pub(crate) fn probe(bytes: &[u8], limits: &Limits) -> Result<Info, Error> {
    let reader = reader(bytes, limits.max_bytes.min(scratch_for(bytes)))?;
    let info = reader.info();
    Ok(Info {
        format: Format::Png,
        width: info.width,
        height: info.height,
        frames: Some(info.animation_control().map_or(1, |a| a.num_frames)),
    })
}

pub(crate) fn decode(bytes: &[u8], budget: &mut Budget) -> Result<Image, Error> {
    let scratch = budget.left().min(scratch_for(bytes));
    budget.reserve(scratch)?;
    let mut reader = reader(bytes, scratch)?;
    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    check_size(budget.limits, width, height)?;
    let (color, _) = reader.output_color_type();
    let channels = match color {
        ColorType::Grayscale => 1,
        ColorType::GrayscaleAlpha => 2,
        ColorType::Rgb => 3,
        ColorType::Rgba => 4,
        // `normalize_to_color8` expands palettes.
        ColorType::Indexed => {
            return Err(Error::Bad(
                Format::Png,
                String::from("a palette left unexpanded"),
            ));
        }
    };
    if reader.info().animation_control().is_some() {
        return crate::apng::decode(reader, budget, channels);
    }
    let size = reader
        .output_buffer_size()
        .ok_or(Error::TooBig(crate::Ceiling::Bytes))?;
    budget.frame()?;
    let mut raw = budget.buffer(size as u64)?;
    let out = reader.next_frame(&mut raw).map_err(bad)?;
    if (out.width, out.height) != (width, height) {
        return Err(Error::Bad(
            Format::Png,
            String::from("its first frame is not the whole image"),
        ));
    }
    let rgba = if channels == 4 && out.line_size == width as usize * 4 {
        raw.truncate(rgba_bytes(width, height) as usize);
        raw
    } else {
        let mut rgba = budget.buffer(rgba_bytes(width, height))?;
        for (row, dst) in raw
            .chunks(out.line_size)
            .take(height as usize)
            .zip(rgba.chunks_exact_mut(width as usize * 4))
        {
            to_rgba(&row[..width as usize * channels], channels, dst);
        }
        rgba
    };
    Ok(Image {
        format: Format::Png,
        width,
        height,
        frames: vec![Frame { rgba, delay_ms: 0 }],
        loops: None,
    })
}

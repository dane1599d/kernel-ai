//! The reference gate. `KAIAUDIO_CLIPS` names a directory the CI workflow made
//! (`.github/workflows/kaiaudio-gate.yml`, with `ci/make_clips.py` and the
//! reference encoders and decoder): for each `NAME.flac` and each `NAME.wav`,
//! `NAME.pcm` is the source the encoder was given (the WAV is the file the
//! clip maker wrote with Python's `wave` module or by hand), and the decode
//! must equal it bit for bit; for
//! each `NAME.ogg`, `NAME.ref` is what `oggdec` (libvorbis) made of it, as
//! little-endian i16, and ours must have the same length and stay within the
//! bound below; and bit flips in the Ogg's pages, with their CRCs made again
//! so that they reach the decoder, must never panic it. Unset, the gate prints that it skipped and passes: nothing is
//! committed and the clips are not made on a developer's PC.

mod common;

use kaiaudio::{Error, Format, Limits, decode};
use std::path::Path;

/// The Vorbis bound, in units of one 16-bit step: the largest single difference
/// from libvorbis, and the RMS difference. Measured on the runner (run
/// 47610635531): never more than 1 step, and an RMS of 0.707 = sqrt(1/2) on
/// ordinary clips, i.e. about half the samples one step apart: the two round
/// the float output to 16 bits differently (lewton truncates, libvorbis
/// rounds), a bias and not an error. The bound leaves a little room above it.
const MAX_STEPS: i32 = 1;
const RMS_STEPS: f64 = 0.75;

fn i32s(path: &Path) -> Vec<i32> {
    let b = std::fs::read(path).unwrap();
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect()
}

fn i16s(path: &Path) -> Vec<i32> {
    let b = std::fs::read(path).unwrap();
    b.as_chunks::<2>()
        .0
        .iter()
        .map(|c| i32::from(i16::from_le_bytes(*c)))
        .collect()
}

#[test]
fn against_the_reference_clips() {
    let Some(dir) = std::env::var_os("KAIAUDIO_CLIPS") else {
        eprintln!("KAIAUDIO_CLIPS is not set: the reference gate is skipped");
        return;
    };
    let dir = Path::new(&dir);
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let (mut flacs, mut oggs, mut wavs) = (0, 0, 0);
    let mut failed = Vec::new();
    for path in names {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "flac" && ext != "ogg" && ext != "wav" {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let audio = match decode(&bytes, &Limits::default()) {
            Ok(a) => a,
            Err(e) => {
                failed.push(format!("{name}: refused: {e}"));
                continue;
            }
        };
        if ext == "wav" {
            // The same WAV the encoders were given (Python's `wave`, or packed
            // 24-bit by hand), so a file the PR's own writer did not make.
            wavs += 1;
            let want = i32s(&path.with_extension("pcm"));
            assert_eq!(audio.format, Format::Wav);
            if audio.samples != want {
                failed.push(format!(
                    "{name}: not bit-exact ({} vs {} samples)",
                    audio.samples.len(),
                    want.len()
                ));
            } else {
                println!(
                    "{name}: bit-exact, {} frames at {} bits",
                    audio.frames(),
                    audio.bits
                );
            }
        } else if ext == "flac" {
            flacs += 1;
            let want = i32s(&path.with_extension("pcm"));
            assert_eq!(audio.format, Format::Flac);
            if audio.samples != want {
                let at = audio.samples.iter().zip(&want).position(|(a, b)| a != b);
                failed.push(format!(
                    "{name}: not bit-exact ({} vs {} samples, first difference at {at:?})",
                    audio.samples.len(),
                    want.len()
                ));
            } else {
                println!(
                    "{name}: bit-exact, {} frames at {} bits",
                    audio.frames(),
                    audio.bits
                );
            }
        } else {
            oggs += 1;
            let want = i16s(&path.with_extension("ref"));
            assert_eq!(audio.format, Format::Vorbis);
            if audio.samples.len() != want.len() {
                failed.push(format!(
                    "{name}: {} samples, libvorbis made {}",
                    audio.samples.len(),
                    want.len()
                ));
                continue;
            }
            let mut worst = 0;
            let mut sum = 0f64;
            for (a, b) in audio.samples.iter().zip(&want) {
                let d = (a - b).abs();
                worst = worst.max(d);
                sum += f64::from(d) * f64::from(d);
            }
            let rms = (sum / want.len().max(1) as f64).sqrt();
            println!(
                "{name}: {} frames, {} ch, {} Hz; largest difference {worst} steps (bound {MAX_STEPS}), rms {rms:.4} (bound {RMS_STEPS})",
                audio.frames(),
                audio.channels,
                audio.rate
            );
            if worst > MAX_STEPS || rms > RMS_STEPS {
                failed.push(format!("{name}: largest {worst}, rms {rms:.4}"));
            }
            damaged(&name, &bytes, &mut failed);
        }
    }
    assert!(
        flacs >= 4 && oggs >= 4 && wavs >= 4,
        "only {flacs} FLAC, {oggs} Vorbis and {wavs} WAVE clips were found"
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Flips bits in `bytes` (an Ogg Vorbis file from a real encoder), fixes the
/// page CRCs, and decodes: any outcome but a codec panic is fine.
fn damaged(name: &str, bytes: &[u8], failed: &mut Vec<String>) {
    let mut seed = 0xDA3A_6ED0u64 ^ bytes.len() as u64;
    let (mut ok, mut refused) = (0, 0);
    for _ in 0..400 {
        let mut b = bytes.to_vec();
        for _ in 0..1 + seed % 3 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            // Half the flips land in the first pages, where the headers are.
            let span = if (seed >> 60).is_multiple_of(2) {
                b.len().min(8192)
            } else {
                b.len()
            };
            let at = (seed >> 20) as usize % span;
            b[at] ^= 1 << ((seed >> 50) % 8);
        }
        common::vorbis::recrc(&mut b);
        match decode(&b, &Limits::default()) {
            Err(Error::Codec) => {
                failed.push(format!("{name}: the codec panicked on a damaged copy"));
                return;
            }
            Err(_) => refused += 1,
            Ok(_) => ok += 1,
        }
    }
    println!("{name}: 400 damaged copies: {ok} decoded, {refused} refused, none panicked");
}

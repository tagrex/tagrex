//! An acoustic fingerprint of a file's opening minutes, for the duplicate
//! scan's "likely the same recording" criterion (#894).
//!
//! Unlike the digest of [`crate::digest`], which matches only the very same
//! samples, a fingerprint describes how the music sounds: the same recording
//! saved as FLAC and as MP3, at another bitrate, resampled or folded to mono
//! gets nearly the same fingerprint. It is the Chromaprint algorithm, computed
//! here from the samples the playback decoder gives; nothing is looked up
//! online. A match is evidence for a person to review, not proof.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rodio::Source;
use rusty_chromaprint::{match_fingerprints, Configuration, Fingerprinter};

use crate::digest::DigestError;

/// Seconds from the start of a file that its fingerprint covers. Two minutes
/// tell a recording apart from another while decoding only part of a track.
pub const PRINT_SECONDS: u32 = 120;

/// Share of the shorter fingerprint that has to line up with the other for two
/// files to sound alike.
const MATCH_SHARE: f64 = 0.85;

/// Mean differing bits (of 32) per fingerprint item that a lined-up stretch
/// may have and still count as the same sound. The matcher itself gives up on
/// a stretch at 10.
const MATCH_MAX_SCORE: f64 = 4.0;

/// A fingerprint shorter than this (about eight seconds) says too little.
const MIN_ITEMS: usize = 64;

/// Samples handed to the fingerprinter between two looks at the cancel flag.
const CHUNK_SAMPLES: usize = 16 * 1024;

/// The acoustic fingerprint of a file. Cheap to clone.
#[derive(Clone, Debug)]
pub struct SoundPrint {
    items: Arc<[u32]>,
    usable: bool,
}

impl SoundPrint {
    fn new(items: &[u32]) -> Self {
        // Silence, or a single held tone, prints the same few items over and
        // over and would match anything else like it.
        let distinct: std::collections::HashSet<_> = items.iter().take(4096).collect();
        let usable = items.len() >= MIN_ITEMS && distinct.len() >= 8;
        Self {
            items: items.into(),
            usable,
        }
    }

    /// Whether the print says enough about the sound to be compared: a file
    /// of a few seconds, or of silence, never sounds like anything.
    pub fn usable(&self) -> bool {
        self.usable
    }

    /// The print as bytes, to keep between launches (#988).
    pub fn to_bytes(&self) -> Vec<u8> {
        self.items
            .iter()
            .flat_map(|item| item.to_le_bytes())
            .collect()
    }

    /// A print kept by [`SoundPrint::to_bytes`]; `None` for bytes that are not one.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if !bytes.len().is_multiple_of(4) {
            return None;
        }
        let items: Vec<u32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|item| u32::from_le_bytes(*item))
            .collect();
        Some(Self::new(&items))
    }
}

/// The fingerprint of the first [`PRINT_SECONDS`] of `path`.
///
/// Blocking, and as slow as decoding that much of the file. Keep it off the
/// main thread.
pub fn sound_print(path: &Path, cancel: &AtomicBool) -> Result<SoundPrint, DigestError> {
    let decoder = crate::open_decoder(path).map_err(DigestError::Failed)?;
    let channels = decoder.channels().get();
    let rate = decoder.sample_rate().get();
    print_samples(decoder, rate, channels, cancel)
}

/// [`sound_print`] over interleaved samples.
fn print_samples(
    samples: impl Iterator<Item = f32>,
    rate: u32,
    channels: u16,
    cancel: &AtomicBool,
) -> Result<SoundPrint, DigestError> {
    let limit = u64::from(PRINT_SECONDS) * u64::from(rate) * u64::from(channels);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    // The fingerprinter takes whole frames only.
    let chunk = CHUNK_SAMPLES - CHUNK_SAMPLES % usize::from(channels.max(1));
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut printer = Fingerprinter::new(&Configuration::preset_test2());
        printer
            .start(rate, u32::from(channels))
            .map_err(|err| DigestError::Failed(err.to_string()))?;
        let mut buffer: Vec<i16> = Vec::with_capacity(chunk);
        let mut count = 0usize;
        for sample in samples.take(limit) {
            buffer.push((sample * 32768.0).round().clamp(-32768.0, 32767.0) as i16);
            count += 1;
            if buffer.len() == chunk {
                if cancel.load(Ordering::Relaxed) {
                    return Err(DigestError::Cancelled);
                }
                printer.consume(&buffer);
                buffer.clear();
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(DigestError::Cancelled);
        }
        if count == 0 {
            return Err(DigestError::Failed("nothing decoded".to_string()));
        }
        // A file that ends part-way through a frame loses that frame only.
        buffer.truncate(buffer.len() - buffer.len() % usize::from(channels.max(1)));
        printer.consume(&buffer);
        printer.finish();
        Ok(SoundPrint::new(printer.fingerprint()))
    }))
    .unwrap_or_else(|_| {
        Err(DigestError::Failed(
            "the fingerprint could not be taken".to_string(),
        ))
    })
}

/// Whether two prints sound like the same recording: lined up at their best
/// offset, stretches covering at least [`MATCH_SHARE`] of the shorter print
/// differ in no more than [`MATCH_MAX_SCORE`] bits per item on average.
///
/// Measured on real club tracks (#894): copies in another format, bitrate,
/// sample rate, in mono, shifted by a second or louder with another EQ line up
/// over 96-100%; other mixes of the same song, some within a second of the
/// same length, over 4% at most.
pub fn sounds_alike(a: &SoundPrint, b: &SoundPrint) -> bool {
    a.usable && b.usable && matched_share(a, b) >= MATCH_SHARE
}

/// The share of the shorter print that lines up with the other closely enough.
fn matched_share(a: &SoundPrint, b: &SoundPrint) -> f64 {
    let Ok(segments) = match_fingerprints(&a.items, &b.items, &Configuration::preset_test2())
    else {
        return 0.0;
    };
    let covered: usize = segments
        .iter()
        .filter(|segment| segment.score <= MATCH_MAX_SCORE)
        .map(|segment| segment.items_count)
        .sum();
    covered as f64 / a.items.len().min(b.items.len()).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few seconds of a melody: notes of changing pitch with a beat, so the
    /// print has something to describe. `seed` picks another melody.
    fn melody(rate: u32, seconds: u32, seed: u32) -> Vec<f32> {
        let notes = [220.0, 247.0, 262.0, 294.0, 330.0, 349.0, 392.0, 440.0];
        let note_len = rate / 4;
        (0..rate * seconds)
            .map(|i| {
                let n = i / note_len;
                let pick = (n.wrapping_mul(2_654_435_761).wrapping_add(seed * 97) >> 7) as usize;
                let f = notes[pick % notes.len()] * if seed.is_multiple_of(2) { 1.0 } else { 1.5 };
                let t = i as f32 / rate as f32;
                let fade = 1.0 - (i % note_len) as f32 / note_len as f32;
                0.4 * fade * (2.0 * std::f32::consts::PI * f * t).sin()
            })
            .collect()
    }

    fn print(samples: &[f32], rate: u32, channels: u16) -> SoundPrint {
        print_samples(
            samples.iter().copied(),
            rate,
            channels,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    // The same melody sounds alike at another rate, quieter, in stereo and
    // slightly noisier; another melody does not.
    #[test]
    fn the_same_music_sounds_alike_however_it_is_stored() {
        let base = melody(44_100, 30, 1);
        let original = print(&base, 44_100, 1);
        assert!(original.usable());

        let other_rate: Vec<f32> = melody(22_050, 30, 1);
        let quieter: Vec<f32> = base.iter().map(|s| s * 0.5).collect();
        let stereo: Vec<f32> = base.iter().flat_map(|&s| [s, s]).collect();
        let noisy: Vec<f32> = base
            .iter()
            .enumerate()
            .map(|(i, s)| s + 0.01 * (((i * 7919) % 200) as f32 / 100.0 - 1.0))
            .collect();

        assert!(sounds_alike(&original, &print(&other_rate, 22_050, 1)));
        assert!(sounds_alike(&original, &print(&quieter, 44_100, 1)));
        assert!(sounds_alike(&original, &print(&stereo, 44_100, 2)));
        assert!(sounds_alike(&original, &print(&noisy, 44_100, 1)));
        assert!(!sounds_alike(
            &original,
            &print(&melody(44_100, 30, 2), 44_100, 1)
        ));
    }

    // Silence and a few seconds of sound say too little to match anything,
    // even themselves.
    #[test]
    fn silence_and_short_files_never_match() {
        let silence = print(&vec![0.0; 44_100 * 30], 44_100, 1);
        assert!(!silence.usable());
        assert!(!sounds_alike(&silence, &silence));
        let short = print(&melody(44_100, 3, 1), 44_100, 1);
        assert!(!short.usable());
        assert!(!sounds_alike(&short, &short));
    }

    // #988: a print kept as bytes comes back the same, usable or not.
    #[test]
    fn a_print_survives_its_bytes() {
        let tune = print(&melody(44_100, 20, 1), 44_100, 1);
        let back = SoundPrint::from_bytes(&tune.to_bytes()).unwrap();
        assert_eq!(back.items, tune.items);
        assert!(back.usable() && sounds_alike(&back, &tune));
        let silence = print(&vec![0.0; 44_100 * 30], 44_100, 1);
        assert!(!SoundPrint::from_bytes(&silence.to_bytes())
            .unwrap()
            .usable());
        assert!(SoundPrint::from_bytes(&[1, 2, 3]).is_none());
    }

    #[test]
    fn a_print_stops_when_asked() {
        let stop = AtomicBool::new(true);
        let samples = std::iter::repeat_n(0.25f32, CHUNK_SAMPLES * 3);
        assert!(matches!(
            print_samples(samples, 44_100, 2, &stop),
            Err(DigestError::Cancelled)
        ));
    }

    #[test]
    fn nothing_decoded_has_no_print() {
        let never = AtomicBool::new(false);
        assert!(matches!(
            print_samples(std::iter::empty(), 44_100, 2, &never),
            Err(DigestError::Failed(_))
        ));
    }
}

//! A folder of small real audio files with a chosen length and chosen tags,
//! for the tests of `App::pair_release` (#1050). The journal lies outside the
//! opened folder.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use tagrex_commands::{App, ImportTrackDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagEngine, TagField, TrackFile};

/// A FLAC of one silent frame. Its header states the length, 44.1 kHz stereo.
const FLAC: [u8; 76] = [
    0x66, 0x4c, 0x61, 0x43, 0x00, 0x00, 0x00, 0x22, 0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x10, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xf8,
    0xc9, 0x18, 0x00, 0xc2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xb8, 0xee,
];

/// The low 32 bits of the total sample count in the FLAC header.
const FLAC_SAMPLES: std::ops::Range<usize> = 22..26;

/// A silent FLAC that states a length of `secs`; 0 states none.
pub fn flac(secs: u32) -> Vec<u8> {
    let mut bytes = FLAC.to_vec();
    bytes[FLAC_SAMPLES].copy_from_slice(&(secs * 44_100).to_be_bytes());
    bytes
}

/// A silent MPEG-1 Layer III stream, 128 kbit/s at 44.1 kHz.
pub fn mp3(secs: u32) -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat((secs * 44_100).div_ceil(1152) as usize)
}

/// A silent WAV, 8 bit mono at 8 kHz.
pub fn wav(secs: u32) -> Vec<u8> {
    let data = secs * 8_000;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&8_000u32.to_le_bytes());
    bytes.extend_from_slice(&8_000u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&8u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    bytes.resize(bytes.len() + data as usize, 0x80);
    bytes
}

/// The databases that the app makes in an empty data folder: name and content.
/// To make them is about 30 writes that wait for the disk, and a test file opens
/// hundreds of libraries, so this happens once and each library gets a copy (#1068).
fn empty_data() -> &'static [(String, Vec<u8>)] {
    static DATA: OnceLock<Vec<(String, Vec<u8>)>> = OnceLock::new();
    DATA.get_or_init(|| {
        let base =
            std::env::temp_dir().join(format!("tagrex-pairing-test-{}-empty", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("Album")).unwrap();
        // Closed at once: the files are complete only then.
        drop(App::open(base.join("Album"), &base.join(JOURNAL)).unwrap());
        let files = std::fs::read_dir(&base)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| {
                let name = entry.file_name().into_string().unwrap();
                (name, std::fs::read(entry.path()).unwrap())
            })
            .collect::<Vec<_>>();
        assert!(files.iter().any(|(name, _)| name == JOURNAL), "no journal");
        let _ = std::fs::remove_dir_all(&base);
        files
    })
}

const JOURNAL: &str = "journal.sqlite";

/// What makes a tagged file: extension, bytes without tags, and the tags.
type Recipe = (String, Vec<u8>, BTreeMap<TagField, String>);

/// The tagged files written so far. The same file again is a copy (#1068).
fn written() -> &'static Mutex<BTreeMap<Recipe, Vec<u8>>> {
    static WRITTEN: OnceLock<Mutex<BTreeMap<Recipe, Vec<u8>>>> = OnceLock::new();
    WRITTEN.get_or_init(Mutex::default)
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().into_owned()
}

pub struct Library {
    base: PathBuf,
    pub dir: PathBuf,
    pub app: App,
}

impl Library {
    pub fn open(name: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("tagrex-pairing-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("Album");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in empty_data() {
            std::fs::write(base.join(name), bytes).unwrap();
        }
        let app = App::open(dir.clone(), &base.join(JOURNAL)).unwrap();
        Self { base, dir, app }
    }

    /// Write `bytes` as they are, with no tag added.
    pub fn raw(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Write `bytes` and tag them.
    pub fn tagged(
        &self,
        name: &str,
        format: AudioFormat,
        bytes: &[u8],
        tags: &[(TagField, &str)],
    ) -> PathBuf {
        let tags: BTreeMap<_, _> = tags
            .iter()
            .map(|(field, value)| (field.clone(), value.to_string()))
            .collect();
        let recipe = (extension(Path::new(name)), bytes.to_vec(), tags.clone());
        let known = written().lock().unwrap().get(&recipe).cloned();
        if let Some(bytes) = known {
            return self.raw(name, &bytes);
        }
        let path = self.raw(name, bytes);
        if !tags.is_empty() {
            TagEngine::write(&TrackFile {
                path: path.clone(),
                format,
                tags,
            })
            .unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        written().lock().unwrap().insert(recipe, bytes);
        path
    }

    /// A FLAC of `secs` (0: no length) with a track number and a title. An
    /// empty value writes no tag. The length the app will see is checked, so a
    /// test never relies on a length the file does not state.
    pub fn flac(&self, name: &str, secs: u32, number: &str, title: &str) -> PathBuf {
        let mut tags = Vec::new();
        if !number.is_empty() {
            tags.push((TagField::TrackNumber, number));
        }
        if !title.is_empty() {
            tags.push((TagField::Title, title));
        }
        let path = self.tagged(name, AudioFormat::Flac, &flac(secs), &tags);
        assert_eq!(
            TagEngine::read_duration(&path).unwrap().as_secs(),
            u64::from(secs),
            "the length of {name}"
        );
        path
    }

    pub fn pair(&self, paths: &[PathBuf], tracks: &[ImportTrackDto]) -> PairingDto {
        let pairing = self.app.pair_release(paths, tracks).unwrap();
        assert_eq!(pairing.pairs.len(), paths.len(), "one entry per file");
        pairing
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A release track. `secs` 0: the release states no length.
pub fn track(position: &str, title: &str, secs: u64) -> ImportTrackDto {
    ImportTrackDto {
        position: position.to_string(),
        disc: None,
        artist: String::new(),
        title: title.to_string(),
        duration_secs: (secs > 0).then_some(secs),
        isrc: None,
        bpm: None,
        key: None,
        composers: Vec::new(),
        lyricists: Vec::new(),
        remixers: Vec::new(),
        disc_subtitle: None,
    }
}

//! Tag data model and the tag I/O engine facade.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use encoding_rs::Encoding;
use lofty::aac::AacFile;
use lofty::ape::{ApeFile, ApeItem, ApeTag, APE_PICTURE_TYPES};
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::error::{FileEncodingError, FileParseError, TagEncodingError};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::id3::v1::Id3v1Tag;
use lofty::id3::v2::{
    BinaryFrame, CommentFrame, ExtendedTextFrame, ExtendedUrlFrame, Frame, FrameId, FrameList,
    Id3v2Tag, Id3v2Version, TextInformationFrame, UnsynchronizedTextFrame,
};
use lofty::iff::aiff::{AiffFile, AiffTextChunks};
use lofty::iff::wav::{RiffInfoList, WavFile};
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::musepack::MpcFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, SpeexFile, VorbisFile};
use lofty::picture::{MimeType, Picture, PictureInformation, PictureType};
use lofty::probe::Probe;
use lofty::tag::items::{Lang, Timestamp};
use lofty::tag::{Accessor, ItemKey, ItemValue, MergeTag, SplitTag, Tag, TagExt, TagItem, TagType};
use lofty::wavpack::WavPackFile;
use lofty::TextEncoding;
use thiserror::Error;

use crate::room;
pub use crate::room::{NoRoom, ROOM_TO_SPARE};
use crate::second_tag;

/// Whether ID3v2 tags are written as v2.3 (`true`) or v2.4 (`false`, the
/// default). App-wide preference (Settings › Tag defaults, #79). Kept as a
/// process global rather than threaded through every `write` call because it is
/// a rarely-changed, app-wide default; the app sets it from saved settings via
/// [`set_write_id3v23`].
static WRITE_ID3V23: AtomicBool = AtomicBool::new(false);

/// The silent MPEG frame [`TagEngine::restore_id3v2_bytes`] pads a journaled
/// ID3v2 chunk with, and how many of them. Enough audio for the backend to
/// recognize the bytes as an MP3 and hand the tag back; never written to disk.
const SILENT_MPEG_FRAME_LEN: usize = 417;
const SILENT_MPEG_FRAMES: usize = 5;

/// Set the ID3v2 version future writes use (`true` = v2.3, `false` = v2.4).
pub fn set_write_id3v23(v23: bool) {
    WRITE_ID3V23.store(v23, Ordering::Relaxed);
}

/// The code pages Latin-1 text can be read in (#698), by the label the settings
/// store. A label not listed here, the empty one included, is Latin-1 itself:
/// the text is read as the standard says.
pub const LEGACY_CODE_PAGES: [&str; 12] = [
    "windows-1251",
    "koi8-r",
    "koi8-u",
    "windows-1252",
    "windows-1250",
    "windows-1253",
    "windows-1254",
    "windows-1257",
    "shift_jis",
    "gbk",
    "big5",
    "euc-kr",
];

/// The code page Latin-1 text is read in (#698), `None` for Latin-1 itself.
/// App-wide and rarely changed, like the two preferences around it.
static LEGACY_CODE_PAGE: RwLock<Option<&'static Encoding>> = RwLock::new(None);

/// Set the code page future reads take Latin-1 text to be in (#698).
pub fn set_legacy_code_page(label: &str) {
    let page = LEGACY_CODE_PAGES
        .contains(&label)
        .then(|| Encoding::for_label(label.as_bytes()))
        .flatten();
    if let Ok(mut current) = LEGACY_CODE_PAGE.write() {
        *current = page;
    }
}

fn legacy_code_page() -> Option<&'static Encoding> {
    LEGACY_CODE_PAGE.read().ok().and_then(|page| *page)
}

/// The write options for an ID3v2 save, honoring the version preference.
/// Every write's options: the backend's defaults, with the junk window the
/// reader already allows (#204, #506). The backend checks a file's format again
/// before it writes, looking a bounded distance past the tag for the audio, so
/// a file with more than 1024 bytes of junk there — padding left by an encoder
/// — was read fine and then refused on every write.
fn write_options() -> WriteOptions {
    WriteOptions::default().parse_options(ParseOptions::new().max_junk_bytes(STUBBORN_JUNK_BYTES))
}

fn id3_write_options() -> WriteOptions {
    write_options().use_id3v23(WRITE_ID3V23.load(Ordering::Relaxed))
}

/// User-preferred order for choosing which tag block a multi-tag file is read
/// from (Settings › Tag defaults › Read priority, #84). Empty (the default) =
/// follow lofty's order: the primary tag, then the first present. App-wide,
/// rarely changed, set from saved settings via [`set_read_priority`] — the same
/// process-global model as [`WRITE_ID3V23`]. Held behind a lock rather than an
/// atomic because it is an ordered list, not a flag.
static READ_PRIORITY: RwLock<Vec<TagType>> = RwLock::new(Vec::new());

/// Map a settings key to a lofty [`TagType`]. Unknown keys are ignored so a
/// stale or partial setting can never break reading.
fn tag_type_from_key(key: &str) -> Option<TagType> {
    match key {
        "id3v2" => Some(TagType::Id3v2),
        "id3v1" => Some(TagType::Id3v1),
        "vorbis" => Some(TagType::VorbisComments),
        "ape" => Some(TagType::Ape),
        "mp4" => Some(TagType::Mp4Ilst),
        _ => None,
    }
}

/// Set the app-wide tag-read priority from an ordered list of settings keys
/// (e.g. `["id3v2", "vorbis", "ape"]`). Later reads pick their values from the
/// first listed tag block that is present in the file. An empty list restores
/// the backend's default order.
pub fn set_read_priority(order: &[String]) {
    let mapped: Vec<TagType> = order.iter().filter_map(|k| tag_type_from_key(k)).collect();
    if let Ok(mut guard) = READ_PRIORITY.write() {
        *guard = mapped;
    }
}

/// Choose which tag block to read from, given the tag types `present` in the
/// file and the configured `priority` order. Returns the first prioritized type
/// that is present, or `None` (the caller then falls back to lofty's primary /
/// first tag) when the priority is empty or none of its types are present.
fn choose_priority_type(present: &[TagType], priority: &[TagType]) -> Option<TagType> {
    priority.iter().copied().find(|tt| present.contains(tt))
}

/// The text that joins several values of one field into the single string
/// [`TagMap`] holds, and splits them apart again on write (#46).
pub const DEFAULT_MULTI_VALUE_SEPARATOR: &str = "; ";

/// The configured separator, empty until the app sets one. App-wide and rarely
/// changed, the same process-global model as [`WRITE_ID3V23`] and
/// [`READ_PRIORITY`], behind a lock because it is a string.
static MULTI_VALUE_SEPARATOR: RwLock<String> = RwLock::new(String::new());

/// Set the separator multi-value fields are joined with on read and split on
/// write (#46). An empty string restores [`DEFAULT_MULTI_VALUE_SEPARATOR`].
pub fn set_multi_value_separator(separator: &str) {
    if let Ok(mut guard) = MULTI_VALUE_SEPARATOR.write() {
        *guard = separator.to_string();
    }
}

/// The separator in force. Falls back to the default when unset, and — because
/// splitting on an empty string would explode every value into characters —
/// whenever the configured one is blank.
pub fn multi_value_separator() -> String {
    MULTI_VALUE_SEPARATOR
        .read()
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| s.clone())
        .unwrap_or_else(|| DEFAULT_MULTI_VALUE_SEPARATOR.to_string())
}

/// Split a stored value back into the individual values to write (#46).
/// Whitespace around a part is separator formatting, never part of the value;
/// an empty part is a stray separator, not a value to write. A value carrying
/// no separator comes back as itself, so the ordinary single-value case is
/// untouched.
///
/// Takes the separator rather than reading the global so it can be tested
/// without a process-wide setting the rest of the suite would race against.
fn split_multi_value_with(value: &str, separator: &str) -> Vec<String> {
    let parts: Vec<String> = value
        .split(separator)
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        // The whole value was separators and space. Keep it verbatim rather
        // than writing nothing, so nothing is silently dropped here either.
        return vec![value.to_string()];
    }
    parts
}

pub(crate) fn split_multi_value(value: &str) -> Vec<String> {
    split_multi_value_with(value, &multi_value_separator())
}

/// Audio container formats we read and write. Covers everything the tag backend
/// (lofty) supports; the preview player already decodes all of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Mp3,
    Flac,
    OggVorbis,
    M4a,
    Aac,
    Aiff,
    Wav,
    Opus,
    Speex,
    Musepack,
    MonkeysAudio,
    WavPack,
    /// Matroska audio (`.mka`), read by this crate itself (#1023): the tag
    /// backend has no Matroska support.
    Matroska,
}

impl AudioFormat {
    fn from_lofty(file_type: FileType) -> Result<Self, TagIoError> {
        match file_type {
            FileType::Mpeg => Ok(Self::Mp3),
            FileType::Flac => Ok(Self::Flac),
            FileType::Vorbis => Ok(Self::OggVorbis),
            FileType::Mp4 => Ok(Self::M4a),
            FileType::Aac => Ok(Self::Aac),
            FileType::Aiff => Ok(Self::Aiff),
            FileType::Wav => Ok(Self::Wav),
            FileType::Opus => Ok(Self::Opus),
            FileType::Speex => Ok(Self::Speex),
            FileType::Mpc => Ok(Self::Musepack),
            FileType::Ape => Ok(Self::MonkeysAudio),
            FileType::WavPack => Ok(Self::WavPack),
            other => Err(TagIoError::UnsupportedFormat(format!("{other:?}"))),
        }
    }

    /// A short, display-ready name for the container (#147) — what `%_codec%`
    /// renders and what a UI shows in a format column. Deliberately the common
    /// spelling rather than the variant name (`APE`, not `MonkeysAudio`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC",
            Self::OggVorbis => "Vorbis",
            Self::M4a => "M4A",
            Self::Aac => "AAC",
            Self::Aiff => "AIFF",
            Self::Wav => "WAV",
            Self::Opus => "Opus",
            Self::Speex => "Speex",
            Self::Musepack => "Musepack",
            Self::MonkeysAudio => "APE",
            Self::WavPack => "WavPack",
            Self::Matroska => "MKA",
        }
    }

    /// The tag type each format is read and written through, matching
    /// [`lofty::file::FileType::primary_tag_type`]. `None` for Matroska, whose
    /// tags the backend does not handle (#1023).
    fn primary_tag_type(self) -> Option<TagType> {
        Some(match self {
            Self::Mp3 | Self::Aac | Self::Aiff | Self::Wav => TagType::Id3v2,
            Self::Flac | Self::OggVorbis | Self::Opus | Self::Speex => TagType::VorbisComments,
            Self::Musepack | Self::MonkeysAudio | Self::WavPack => TagType::Ape,
            Self::M4a => TagType::Mp4Ilst,
            Self::Matroska => return None,
        })
    }

    /// The backend container this format is, for the concrete reads a write
    /// needs. The inverse of [`from_lofty`](Self::from_lofty), and the reason
    /// the write path never has to sniff the file again: the format on a
    /// [`TrackFile`] came from a parse that already succeeded (#204). `None`
    /// for Matroska, which the backend does not handle (#1023).
    fn to_lofty(self) -> Option<FileType> {
        Some(match self {
            Self::Mp3 => FileType::Mpeg,
            Self::Flac => FileType::Flac,
            Self::OggVorbis => FileType::Vorbis,
            Self::M4a => FileType::Mp4,
            Self::Aac => FileType::Aac,
            Self::Aiff => FileType::Aiff,
            Self::Wav => FileType::Wav,
            Self::Opus => FileType::Opus,
            Self::Speex => FileType::Speex,
            Self::Musepack => FileType::Mpc,
            Self::MonkeysAudio => FileType::Ape,
            Self::WavPack => FileType::WavPack,
            Self::Matroska => return None,
        })
    }

    /// Whether this format keeps its tags in an ID3v2 tag. Those need the
    /// concrete-`Id3v2Tag` write path so binary frames (DJ cue points, ratings,
    /// ReplayGain) survive — lofty's generic tag doesn't even surface them on
    /// read (see [`write_id3v2`] and #52).
    fn uses_id3v2(self) -> bool {
        matches!(self, Self::Mp3 | Self::Aac | Self::Aiff | Self::Wav)
    }
}

/// A tag field. Well-known fields are first-class variants so the table UI,
/// masks and providers can address them without string matching; anything
/// else round-trips through `Custom`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TagField {
    Artist,
    Title,
    Album,
    AlbumArtist,
    TrackNumber,
    TrackTotal,
    DiscNumber,
    /// Total number of discs in the set — the "of N" half of the disc pairing,
    /// written to the standard disc-total frame (ID3v2 `TPOS` total, Vorbis
    /// `DISCTOTAL`). Mirrors [`TrackTotal`](Self::TrackTotal).
    DiscTotal,
    Year,
    Genre,
    Comment,
    Composer,
    Publisher,
    /// Beats per minute, written to the canonical integer BPM frame so DJ
    /// software reads it.
    Bpm,
    /// International Standard Recording Code — a per-recording identifier, and
    /// the highest-precision key available for matching.
    Isrc,
    /// Musical key of the recording (harmonic mixing).
    InitialKey,
    /// Label catalogue number — also the highest-precision Discogs search key.
    CatalogNumber,
    /// A webpage for the release/recording, written to the ID3v2 `WOAF` URL
    /// frame (a proper URL link, not plain text) so players treat it as a link.
    Url,
    /// Physical/source medium of the release (Vinyl / CD / Cassette / File),
    /// written to the standard media frame (ID3v2 `TMED`, Vorbis `MEDIA`). Drives
    /// the vinyl side-notation view (#106).
    MediaType,
    Custom(String),
}

impl TagField {
    /// Lossless string encoding for persistence (the journal). Distinct from
    /// the `lofty` `ItemKey` mapping and the mask placeholder names: those can
    /// be lossy or format-specific, this must round-trip exactly. `Custom`
    /// values are prefixed so a `Custom("artist")` can never collide with the
    /// first-class `Artist`.
    pub fn to_storage_key(&self) -> String {
        match self {
            Self::Artist => "artist".to_string(),
            Self::Title => "title".to_string(),
            Self::Album => "album".to_string(),
            Self::AlbumArtist => "albumartist".to_string(),
            Self::TrackNumber => "track".to_string(),
            Self::TrackTotal => "tracktotal".to_string(),
            Self::DiscNumber => "disc".to_string(),
            Self::DiscTotal => "disctotal".to_string(),
            Self::Year => "year".to_string(),
            Self::Genre => "genre".to_string(),
            Self::Comment => "comment".to_string(),
            Self::Composer => "composer".to_string(),
            Self::Publisher => "publisher".to_string(),
            Self::Bpm => "bpm".to_string(),
            Self::Isrc => "isrc".to_string(),
            Self::InitialKey => "key".to_string(),
            Self::CatalogNumber => "catalognumber".to_string(),
            Self::Url => "url".to_string(),
            Self::MediaType => "media".to_string(),
            Self::Custom(name) => format!("custom:{name}"),
        }
    }

    /// Whether this field genuinely holds several values (#46).
    ///
    /// A track can have two artists and three genres, and both ID3v2.4 (several
    /// values in one frame) and Vorbis comments (a repeated key) can say so.
    /// Those values are joined into one string for [`TagMap`] and split apart
    /// again on write — see [`multi_value_separator`].
    ///
    /// The list is deliberately short. Splitting a field that is *not* on it
    /// would turn a title reading `Hello; Goodbye` into two titles, and the tags
    /// that are repeatable in practice are the credit and classification ones.
    /// Every other field keeps its previous behaviour exactly: the last value
    /// present wins on read, one value is written.
    pub fn is_multi_value(&self) -> bool {
        matches!(
            self,
            Self::Artist | Self::AlbumArtist | Self::Genre | Self::Composer
        )
    }

    /// Inverse of [`to_storage_key`](Self::to_storage_key).
    pub fn from_storage_key(key: &str) -> Self {
        if let Some(name) = key.strip_prefix("custom:") {
            return Self::Custom(name.to_string());
        }
        match key {
            "artist" => Self::Artist,
            "title" => Self::Title,
            "album" => Self::Album,
            "albumartist" => Self::AlbumArtist,
            "track" => Self::TrackNumber,
            "tracktotal" => Self::TrackTotal,
            "disc" => Self::DiscNumber,
            "disctotal" => Self::DiscTotal,
            "year" => Self::Year,
            "genre" => Self::Genre,
            "comment" => Self::Comment,
            "composer" => Self::Composer,
            "publisher" => Self::Publisher,
            "bpm" => Self::Bpm,
            "isrc" => Self::Isrc,
            "key" => Self::InitialKey,
            "catalognumber" => Self::CatalogNumber,
            "url" => Self::Url,
            "media" => Self::MediaType,
            // Only reachable if the database holds a key this build didn't
            // write; preserve it verbatim rather than losing it.
            other => Self::Custom(other.to_string()),
        }
    }
}

/// Field -> value map. BTreeMap keeps a stable, predictable field order for
/// previews and diffs.
pub type TagMap = BTreeMap<TagField, String>;

/// What an embedded image depicts (#56). Every tag format we write can hold
/// several pictures distinguished by exactly this, so it is part of the image
/// rather than something a caller decides on the way past.
///
/// A deliberately short list: the handful of types that appear on real releases
/// and that a person would pick from a menu. Everything else lofty knows about —
/// and anything a file happens to carry — reads back as [`Other`](Self::Other)
/// rather than being dropped, so a round trip never loses the image itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CoverKind {
    /// The front cover — what "the cover" means everywhere else in the app.
    #[default]
    Front,
    Back,
    /// The disc, cassette or record itself.
    Media,
    Leaflet,
    /// A picture of the artist or band.
    Artist,
    /// The label's or publisher's logo.
    Logo,
    Icon,
    Other,
}

impl CoverKind {
    /// Lossless string encoding, for the DTO boundary and the journal.
    pub fn to_storage_key(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::Media => "media",
            Self::Leaflet => "leaflet",
            Self::Artist => "artist",
            Self::Logo => "logo",
            Self::Icon => "icon",
            Self::Other => "other",
        }
    }

    /// Inverse of [`to_storage_key`](Self::to_storage_key). An unknown key is
    /// `Other`, never an error: a journal or a frontend from another build must
    /// not be able to make an image unreadable.
    pub fn from_storage_key(key: &str) -> Self {
        match key {
            "front" => Self::Front,
            "back" => Self::Back,
            "media" => Self::Media,
            "leaflet" => Self::Leaflet,
            "artist" => Self::Artist,
            "logo" => Self::Logo,
            "icon" => Self::Icon,
            _ => Self::Other,
        }
    }

    fn to_picture_type(self) -> PictureType {
        match self {
            Self::Front => PictureType::CoverFront,
            Self::Back => PictureType::CoverBack,
            Self::Media => PictureType::Media,
            Self::Leaflet => PictureType::Leaflet,
            Self::Artist => PictureType::Artist,
            Self::Logo => PictureType::PublisherLogo,
            Self::Icon => PictureType::Icon,
            Self::Other => PictureType::Other,
        }
    }

    fn from_picture_type(picture_type: PictureType) -> Self {
        match picture_type {
            PictureType::CoverFront => Self::Front,
            PictureType::CoverBack => Self::Back,
            PictureType::Media => Self::Media,
            PictureType::Leaflet => Self::Leaflet,
            // Three ways of saying "a person on the release"; one menu entry.
            PictureType::Artist | PictureType::LeadArtist | PictureType::Band => Self::Artist,
            PictureType::PublisherLogo | PictureType::BandLogo => Self::Logo,
            PictureType::Icon | PictureType::OtherIcon => Self::Icon,
            _ => Self::Other,
        }
    }
}

/// An embedded image: raw bytes, its MIME type, what it depicts and its
/// description (#56). Kept out of [`TagMap`] (which is text-only) so binary art
/// doesn't have to pretend to be a string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CoverArt {
    pub mime: String,
    pub data: Vec<u8>,
    /// What the image depicts. Defaults to the front cover, which is what a
    /// picked or fetched image is meant as unless said otherwise.
    pub kind: CoverKind,
    /// The description the format stores beside the picture. Usually empty;
    /// carried so a round trip doesn't quietly drop it.
    pub description: String,
}

/// A file's audio properties beyond its tags (#40).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioProps {
    pub duration_secs: u64,
    /// Audio bitrate in kbps, when the backend reports one.
    pub bitrate_kbps: Option<u32>,
    /// Sample rate in Hz, when the backend reports one (#147).
    pub sample_rate_hz: Option<u32>,
    /// Channel count, when the backend reports one (#147).
    pub channels: Option<u8>,
}

/// A kind of tag block a file can carry (#47).
///
/// The app's own vocabulary, not the backend's: a container is allowed several
/// of these at once, and which ones a file actually has is the difference
/// between "the edit didn't take" and "you were reading the other block" — the
/// confusion behind #194.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagBlockKind {
    Id3v1,
    Id3v2,
    VorbisComments,
    Ape,
    Mp4Ilst,
    RiffInfo,
    AiffText,
    /// The `Tags` of a Matroska file, with its `Info` `Title` (#1023).
    Matroska,
}

impl TagBlockKind {
    /// What the block is called where a person reads it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Id3v1 => "ID3v1",
            Self::Id3v2 => "ID3v2",
            Self::VorbisComments => "Vorbis Comments",
            Self::Ape => "APE",
            Self::Mp4Ilst => "MP4",
            Self::RiffInfo => "RIFF INFO",
            Self::AiffText => "AIFF Text",
            Self::Matroska => "Matroska",
        }
    }

    fn from_tag_type(tag_type: TagType) -> Option<Self> {
        Some(match tag_type {
            TagType::Id3v1 => Self::Id3v1,
            TagType::Id3v2 => Self::Id3v2,
            TagType::VorbisComments => Self::VorbisComments,
            TagType::Ape => Self::Ape,
            TagType::Mp4Ilst => Self::Mp4Ilst,
            TagType::RiffInfo => Self::RiffInfo,
            TagType::AiffText => Self::AiffText,
            // The backend's list is open-ended; a kind the app has no name for
            // is left out of the report rather than shown as a guess.
            _ => return None,
        })
    }

    /// A lossless string form, for the journal (#47). Distinct from
    /// [`name`](Self::name), which is for reading: that one can be reworded, this
    /// one is written into a database that outlives the build that wrote it.
    pub fn to_storage_key(self) -> &'static str {
        match self {
            Self::Id3v1 => "id3v1",
            Self::Id3v2 => "id3v2",
            Self::VorbisComments => "vorbis",
            Self::Ape => "ape",
            Self::Mp4Ilst => "mp4",
            Self::RiffInfo => "riff",
            Self::AiffText => "aiff",
            Self::Matroska => "matroska",
        }
    }

    /// Inverse of [`to_storage_key`](Self::to_storage_key), or `None` for a key
    /// this build does not know — a journal written by a newer one.
    pub fn from_storage_key(key: &str) -> Option<Self> {
        Some(match key {
            "id3v1" => Self::Id3v1,
            "id3v2" => Self::Id3v2,
            "vorbis" => Self::VorbisComments,
            "ape" => Self::Ape,
            "mp4" => Self::Mp4Ilst,
            "riff" => Self::RiffInfo,
            "aiff" => Self::AiffText,
            "matroska" => Self::Matroska,
            _ => return None,
        })
    }

    /// The backend's tag type for this kind. `None` for Matroska, which the
    /// backend does not handle (#1023).
    fn to_tag_type(self) -> Option<TagType> {
        Some(match self {
            Self::Id3v1 => TagType::Id3v1,
            Self::Id3v2 => TagType::Id3v2,
            Self::VorbisComments => TagType::VorbisComments,
            Self::Ape => TagType::Ape,
            Self::Mp4Ilst => TagType::Mp4Ilst,
            Self::RiffInfo => TagType::RiffInfo,
            Self::AiffText => TagType::AiffText,
            Self::Matroska => return None,
        })
    }

    /// Whether a block of this kind can hold an embedded image. ID3v1 has room
    /// for seven text fields and nothing else, so removing one can never cost a
    /// picture — which is what makes it the one kind undo restores exactly.
    pub fn holds_pictures(self) -> bool {
        matches!(
            self,
            Self::Id3v2 | Self::VorbisComments | Self::Mp4Ilst | Self::Ape | Self::Matroska
        )
    }

    /// Every kind, in the order the app offers them: the ones a file is most
    /// likely to be converted *to* first.
    pub const ALL: [Self; 7] = [
        Self::Id3v2,
        Self::VorbisComments,
        Self::Ape,
        Self::Mp4Ilst,
        Self::Id3v1,
        Self::RiffInfo,
        Self::AiffText,
    ];

    /// The kinds a container can actually be given (#205) — asked of the
    /// backend, which knows both what each container may hold and which of
    /// those it can only read. Offering a kind a format cannot carry would
    /// produce a conversion that silently writes nothing.
    pub fn writable_for(format: AudioFormat) -> Vec<Self> {
        // Matroska holds no other kind, and its own is not converted to (#1023).
        let Some(file_type) = format.to_lofty() else {
            return Vec::new();
        };
        Self::ALL
            .into_iter()
            .filter(|kind| {
                kind.to_tag_type()
                    .is_some_and(|tag_type| file_type.tag_support(tag_type).is_writable())
            })
            .collect()
    }
}

/// What converting a block's contents into another kind would cost (#205).
///
/// Worked out by putting the values through the backend's own conversion for
/// the target kind and seeing what comes back, rather than from a table of our
/// own: which fields a kind can hold is the backend's business, it differs in
/// ways no summary captures — ID3v1's seven fixed slots, RIFF INFO's short list
/// — and a table would drift the first time the backend learns a mapping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConversionLoss {
    /// Fields that would not come back the way they went in — the target has no
    /// key for them, or its own conversion changes the value.
    pub fields: Vec<TagField>,
    /// Images the target kind cannot hold.
    pub pictures: usize,
}

impl ConversionLoss {
    /// Whether the conversion keeps everything, and so needs no warning.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.pictures == 0
    }
}

/// Which ID3v2 revision a block is written in (#47). The one tag kind whose
/// version is worth stating: 2.3 and 2.4 differ in ways DJ hardware notices,
/// and the app already has a preference for which one it writes (#79).
///
/// Read on demand, per file, by [`TagEngine::id3v2_revision`] — deliberately not
/// part of the per-file report. The backend only reveals it on a concrete tag,
/// and reading one for every file in a library measured at roughly the cost of
/// the whole listing again. Getting it from the conversion the read already does
/// looked free and isn't: that conversion keeps the revision only when the tag
/// has a frame the generic one cannot represent, so a plainly-tagged file would
/// have reported 2.4 whatever it really was. A value that is right most of the
/// time is worse than one asked for when it matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Id3v2Revision {
    V2,
    V3,
    V4,
}

impl Id3v2Revision {
    pub fn name(self) -> &'static str {
        match self {
            Self::V2 => "2.2",
            Self::V3 => "2.3",
            Self::V4 => "2.4",
        }
    }

    fn from_lofty(version: Id3v2Version) -> Self {
        match version {
            Id3v2Version::V2 => Self::V2,
            Id3v2Version::V3 => Self::V3,
            _ => Self::V4,
        }
    }

    /// A lossless string form, for the journal and the IPC boundary — the same
    /// split between reading and storage as [`TagBlockKind::to_storage_key`].
    pub fn to_storage_key(self) -> &'static str {
        match self {
            Self::V2 => "id3v22",
            Self::V3 => "id3v23",
            Self::V4 => "id3v24",
        }
    }

    /// Inverse of [`to_storage_key`](Self::to_storage_key), or `None` for a key
    /// this build does not know.
    pub fn from_storage_key(key: &str) -> Option<Self> {
        Some(match key {
            "id3v22" => Self::V2,
            "id3v23" => Self::V3,
            "id3v24" => Self::V4,
            _ => return None,
        })
    }

    /// The revisions the app will write. 2.2 is read and reported — plenty of
    /// old files are still in it — but the backend writes only 2.3 and 2.4, so
    /// offering 2.2 as a conversion target would be offering a write that
    /// quietly produced something else.
    pub const WRITABLE: [Self; 2] = [Self::V3, Self::V4];
}

/// One tag block a file carries (#47).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagBlock {
    pub kind: TagBlockKind,
    /// Whether this is the block the app reads its values from, and the one a
    /// write goes to. Decided by the read priority (#84).
    pub read_from: bool,
}

impl TagBlock {
    /// What to show for this block. The kind alone: see [`Id3v2Revision`] for
    /// why the ID3v2 revision is not part of a per-file report.
    pub fn label(&self) -> &'static str {
        self.kind.name()
    }
}

/// What a tag block held, in enough detail to put it back (#47).
///
/// A rebuild, not a copy of the bytes: the backend can write a tag block out but
/// offers no way to read one back in, so undo reconstructs the block from what
/// it said rather than restoring it verbatim. For ID3v1 that is the whole block
/// — seven text fields, no room for anything else — and the round trip is exact.
/// For every other kind it is the text and the pictures, and a frame the model
/// cannot express (a DJ cue point, a rating) does not come back. That is what
/// [`exact`](Self::exact) is for, and why a preview says so before the removal
/// is staged.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TagBlockContent {
    /// What the block held, in the model's own field vocabulary.
    ///
    /// Deliberately not the format's own spelling of each key: ID3v1 has no
    /// named keys at all — it is a fixed binary layout, and the backend maps
    /// none of them — so a snapshot keyed that way comes out empty for the one
    /// kind this has to be exact about. [`TagField`] round-trips losslessly and
    /// is already what the journal persists.
    pub tags: TagMap,
    /// The images the block held.
    pub covers: Vec<CoverArt>,
}

impl TagBlockContent {
    /// Whether putting this block back would restore it whole.
    ///
    /// True only for ID3v1, and deliberately by *kind* rather than by
    /// inspection: erring towards warning costs a sentence, and erring the other
    /// way costs somebody their cue points. A block that turns out to have held
    /// nothing exotic is warned about needlessly; one that did is never removed
    /// silently.
    pub fn exact(kind: TagBlockKind) -> bool {
        kind == TagBlockKind::Id3v1
    }

    /// What writing this content as a block of `kind` would drop (#205).
    ///
    /// Computed against the backend's own conversion, in memory — nothing is
    /// written and no file is touched — so the preview can state the cost of a
    /// conversion before it is staged.
    pub fn conversion_loss(&self, kind: TagBlockKind) -> ConversionLoss {
        // Nothing converts to the Matroska kind (#1023).
        let Some(tag_type) = kind.to_tag_type() else {
            return ConversionLoss {
                fields: self.tags.keys().cloned().collect(),
                pictures: self.covers.len(),
            };
        };
        let mut survived = tag_to_map(&round_trip_through(
            kind,
            tag_for_block(kind, tag_type, self),
        ));
        // What the generic tag cannot carry is written by name (#616), onto the
        // block kinds that have names to write it under.
        if matches!(
            kind,
            TagBlockKind::Id3v2
                | TagBlockKind::VorbisComments
                | TagBlockKind::Ape
                | TagBlockKind::Mp4Ilst
        ) {
            for (field, value) in &self.tags {
                let by_name = match field {
                    TagField::Custom(name) => item_key_for_custom_name(tag_type, name).is_none(),
                    other => field_name_on_tag(other, tag_type).is_some(),
                };
                if by_name {
                    survived.insert(field.clone(), value.clone());
                }
            }
        }
        ConversionLoss {
            fields: self
                .tags
                .iter()
                .filter(|(field, value)| survived.get(*field) != Some(*value))
                .map(|(field, _)| field.clone())
                .collect(),
            pictures: if kind.holds_pictures() {
                0
            } else {
                self.covers.len()
            },
        }
    }
}

/// The generic tag one block's worth of content becomes on the way to disk.
/// `tag_type` is the backend's type for `kind`.
fn tag_for_block(kind: TagBlockKind, tag_type: TagType, content: &TagBlockContent) -> Tag {
    let mut tag = Tag::new(tag_type);
    for (field, value) in &content.tags {
        // A field this block type has no key for is dropped rather than guessed
        // at — the same silent-drop rule the writer follows (#165), and part of
        // what makes a rebuild exact only for ID3v1.
        if item_key_for(field, tag_type).is_some() {
            if kind == TagBlockKind::Id3v1 {
                // Nothing but the code page can say this text in that block.
                let width = if *field == TagField::Comment { 28 } else { 30 };
                let spelled = id3v1_spelling(value, width);
                push_field_items(&mut tag, field, spelled.as_deref().unwrap_or(value));
            } else {
                push_field_items(&mut tag, field, value);
            }
        }
    }
    for cover in &content.covers {
        tag.push_picture(picture_from_cover(cover));
    }
    tag
}

/// Put a generic tag through the concrete type for `kind` and back, which is
/// what a write of that block does and therefore what survives it.
fn round_trip_through(kind: TagBlockKind, tag: Tag) -> Tag {
    match kind {
        TagBlockKind::Id3v1 => Tag::from(id3v1_as_written(Id3v1Tag::from(tag))),
        TagBlockKind::Id3v2 => Tag::from(Id3v2Tag::from(tag)),
        TagBlockKind::VorbisComments => Tag::from(vorbis_comments_from(tag)),
        TagBlockKind::Ape => Tag::from(ApeTag::from(tag)),
        TagBlockKind::Mp4Ilst => Tag::from(Ilst::from(tag)),
        TagBlockKind::RiffInfo => Tag::from(RiffInfoList::from(tag)),
        TagBlockKind::AiffText => Tag::from(AiffTextChunks::from(tag)),
        // Never converted to (#1023).
        TagBlockKind::Matroska => tag,
    }
}

/// An ID3v1 tag as it reads back once written (#617).
///
/// In memory the tag holds any text; on disk it is 30 bytes of Latin-1 per
/// field, so what survives is only known from the bytes. They are written out
/// and read back the way [`TagEngine::restore_id3v2_bytes`] reads an ID3v2
/// chunk: behind silent MPEG frames, as an MP3. Should that fail, the tag is
/// answered as it was.
fn id3v1_as_written(tag: Id3v1Tag) -> Id3v1Tag {
    let mut synthetic = Vec::new();
    let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
    silence.resize(SILENT_MPEG_FRAME_LEN, 0);
    for _ in 0..SILENT_MPEG_FRAMES {
        synthetic.extend_from_slice(&silence);
    }
    if tag.dump_to(&mut synthetic, write_options()).is_err() {
        return tag;
    }
    let mut written = MpegFile::read_from(&mut Cursor::new(synthetic), tag_only_options())
        .ok()
        .and_then(|file| file.id3v1().cloned())
        .unwrap_or(tag);
    // And what they say is what a read would make of them (#698).
    if let Some(page) = legacy_code_page() {
        for text in [
            &mut written.title,
            &mut written.artist,
            &mut written.album,
            &mut written.comment,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(decoded) = in_code_page(text, page) {
                *text = decoded;
            }
        }
    }
    written
}

/// A generic tag as Vorbis Comments, with its items in their order (#616).
///
/// The backend's conversion moves the encoder into the vendor string by taking
/// it out with a swap, which puts the tag's first item where the encoder was —
/// reversing the first two values of a multi-value field. It is taken out here
/// instead, in order, and set as the vendor the same way.
fn vorbis_comments_from(mut tag: Tag) -> VorbisComments {
    let vendor = tag.get_string(ItemKey::EncoderSoftware).map(str::to_string);
    tag.retain(|item| item.key() != ItemKey::EncoderSoftware);
    let mut vorbis = VorbisComments::from(tag);
    if let Some(vendor) = vendor {
        vorbis.set_vendor(vendor);
    }
    vorbis
}

/// The comment a tag's comment items are read as (#644), by its language and
/// description. ID3v2 tells its `COMM` frames apart by description, and iTunes
/// adds machine ones (`iTunSMPB` for gapless playback, `iTunNORM` for Sound
/// Check) that the backend hands over as comments too: the comment is the last
/// one without a description, or else the last that is not a machine one.
/// [`owned_comment_frame`] is the same rule on the concrete tag.
fn owned_comment(tag: &Tag) -> Option<(Lang, &str)> {
    let comments = || tag.items().filter(|item| item.key() == ItemKey::Comment);
    comments()
        .filter(|item| item.description().is_empty())
        .last()
        .or_else(|| {
            comments()
                .filter(|item| !is_machine_comment(item.description()))
                .last()
        })
        .map(|item| (*item.lang(), item.description()))
}

/// Whether `item` is a comment other than the one [`owned_comment`] chose.
fn is_unowned_comment(item: &TagItem, owned: Option<(Lang, &str)>) -> bool {
    item.key() == ItemKey::Comment && owned != Some((*item.lang(), item.description()))
}

/// [`owned_comment`] on a concrete ID3v2 tag: the `COMM` frame the model's
/// comment is.
/// (`Id3v2Tag::comments` only lists the ones without a description.)
fn owned_comment_frame<'a>(tag: &'a Id3v2Tag) -> Option<&'a CommentFrame<'a>> {
    let comments = || {
        tag.into_iter().filter_map(|frame| match frame {
            Frame::Comment(comment) => Some(comment),
            _ => None,
        })
    };
    comments()
        .rfind(|comment| comment.description.is_empty())
        .or_else(|| comments().rfind(|comment| !is_machine_comment(&comment.description)))
}

/// A comment description a program writes for itself rather than for the
/// reader: iTunes' `iTunSMPB`, `iTunNORM`, `iTunPGAP`, `iTunes_CDDB_IDs`.
fn is_machine_comment(description: &str) -> bool {
    description.starts_with("iTun")
}

/// A generic tag's text items in the model's field vocabulary. Shared by
/// [`TagEngine::read_block`] and the conversion-loss check so the two agree on
/// what "the block holds this" means.
fn tag_to_map(tag: &Tag) -> TagMap {
    let tag_type = tag.tag_type();
    let mut tags = TagMap::new();
    let comment = owned_comment(tag);
    for item in tag.items() {
        if is_unowned_comment(item, comment) {
            continue;
        }
        let value = match item.value() {
            ItemValue::Text(text) | ItemValue::Locator(text) => text.clone(),
            _ => continue,
        };
        insert_read_value(
            &mut tags,
            item_key_to_tag_field(item.key(), tag_type),
            false,
            unpadded(tag_type, value),
        );
    }
    tags
}

/// A value as read, without the padding an ID3v1 field carries (#664). Its
/// fields are fixed-width, and many encoders fill them with spaces where the
/// standard has NULs; the backend keeps the spaces, which then showed in the
/// table, rendered into file names and were copied into ID3v2.
fn unpadded(tag_type: TagType, value: String) -> String {
    if tag_type == TagType::Id3v1 {
        value.trim_end_matches(' ').to_string()
    } else {
        value
    }
}

/// One read of a file: its tags, its technical properties, and the tag blocks it
/// carries (#40, #172, #47).
///
/// All three from a single probe. The listing needs every one of them per file,
/// and parsing three times over would triple the cost of opening a library.
#[derive(Debug, Clone)]
pub struct TrackRead {
    pub file: TrackFile,
    pub props: AudioProps,
    pub blocks: Vec<TagBlock>,
    /// Whether any tag block carries a picture (#447). Read off the parse the
    /// tags come from, where the pictures are already decoded, so it costs
    /// nothing; a folder image next to the file does not count.
    pub has_cover: bool,
}

impl TrackRead {
    /// The existing native field for the compilation flag. The UI edits this
    /// through the ordinary preview/Apply path, without guessing tag names.
    pub fn compilation_field(&self) -> Option<TagField> {
        // Matroska has no compilation flag (#1023).
        let primary = self.file.format.primary_tag_type()?;
        // Writes can add the primary block when the read block cannot hold the
        // flag (for example ID3v1-only MP3, RIFF INFO WAV or text-only AIFF).
        // A capable read block still wins, including Vorbis tags in an MP3.
        let kind = self
            .blocks
            .iter()
            .find(|block| block.read_from)
            .and_then(|block| block.kind.to_tag_type())
            .filter(|kind| ItemKey::FlagCompilation.map_key(*kind).is_some())
            .unwrap_or(primary);
        ItemKey::FlagCompilation.map_key(kind)?;
        Some(item_key_to_tag_field(ItemKey::FlagCompilation, kind))
    }
}

/// A single audio file as seen by the table model.
#[derive(Debug, Clone)]
pub struct TrackFile {
    pub path: PathBuf,
    pub format: AudioFormat,
    pub tags: TagMap,
}

/// Every read of a file goes through here (#183).
///
/// The backend's default parsing mode rejects a whole file over one frame it
/// cannot make sense of — a year of three digits is enough — and a tag editor
/// refusing to open exactly the files that need fixing is the wrong way round.
/// Relaxed mode skips the frame it cannot read and hands over the rest, so the
/// title, the artist, the key and the tempo are there to see and to repair. The
/// malformed frame is simply absent from the model, and any ordinary save
/// rewrites the tag's text frames from the model — which fixes the file.
///
/// It has to be ONE place: tags, properties, covers, the concrete ID3v2 tag and
/// the container check all parse the same file, and if they disagreed a file
/// would read but then fail to save.
fn parse_options() -> ParseOptions {
    ParseOptions::new().parsing_mode(ParsingMode::Relaxed)
}

/// The same parsing rules without scanning the audio for its properties. The
/// concrete-tag reads below only ever want the tag block, and finding the
/// bitrate of an MP3 means walking its frames — the expensive half of a parse,
/// paid for nothing.
fn tag_only_options() -> ParseOptions {
    parse_options().read_properties(false)
}

/// Run a concrete read the way [`probe_file`] reads the whole file: with
/// `options`, then best-attempt, then with the wide junk window, then with no
/// junk window. The ladder can have read the file on a later rung, and a
/// concrete read that tried only the first one then failed on a file the
/// listing had just read, making the whole read fail (#770). Every attempt
/// after the first costs nothing on a file that reads, since it is reached
/// only on an error.
fn read_like_the_ladder<T>(
    options: ParseOptions,
    read: impl Fn(ParseOptions) -> Result<T, TagIoError>,
) -> Result<T, TagIoError> {
    let first = match read(options) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };
    let (mut best_attempt, mut wide_junk, mut no_junk) = (options, options, options);
    if let Ok(value) = read(best_attempt.parsing_mode(ParsingMode::BestAttempt)) {
        return Ok(value);
    }
    if let Ok(value) = read(wide_junk.max_junk_bytes(STUBBORN_JUNK_BYTES)) {
        return Ok(value);
    }
    if let Ok(value) = read(no_junk.max_junk_bytes(0)) {
        return Ok(value);
    }
    Err(first)
}

/// Tag-only, and without the embedded artwork either. The custom-field read
/// wants nothing but the item names, and decoding a cover it will not look at
/// is the single most expensive thing a second parse could do — the listing
/// reads every file in a library, so this is the difference between a second
/// parse that costs nothing and one that doubles the scan.
fn custom_item_options() -> ParseOptions {
    tag_only_options().read_cover_art(false)
}

/// Parse a file, falling back through the ways a stubborn one can still be read
/// (#204).
///
/// Four attempts, each reached only when the one before it failed — so the file
/// that reads first time, which is very nearly every file, costs exactly what it
/// cost before:
///
/// 1. **What the backend sniffs, relaxed.** The #183 choice, unchanged.
/// 2. **The same container, best-attempt.** The two parsing modes are *not* a
///    hierarchy, which is the trap: relaxed discards an item it cannot decode,
///    best-attempt fills the hole in, and a `UFID` frame with an empty owner is
///    a hard error in relaxed and an empty string in best-attempt. Neither
///    forgives everything the other does, so a file only one of them can read is
///    read by that one.
/// 3. **The container the extension names, with a wide junk window.** Sniffing
///    looks a bounded distance past the tag for a frame sync; a file whose audio
///    starts beyond that can be sniffed as another format entirely — one real
///    example carries 1035 bytes of junk with a stray ADTS sync inside it and
///    was read as AAC. The writer already takes the container from the path, so
///    this is also the reader agreeing with the writer.
/// 4. **The container the extension names, with no junk window.** Since 0.26
///    the backend looks for an ID3v2 tag behind junk in every format, and one
///    it finds there that states more bytes than the file holds fails the
///    whole read. Before, only an MP3 was searched, so such a file of another
///    format read with the tag left out (#1029). This rung reads it that way
///    again: the ID3v2 tag counts only at the start of the file.
///
/// After them, a copy of the file in memory is read: with the ID3v2 frames
/// the backend cannot decode repaired ([`repaired_id3v2_source`]), then
/// without the end marker of a Lyrics3 block the backend cannot read
/// ([`without_lyrics3_marker`], #1029).
///
/// The error reported when all of them fail is the **first** one: it describes the
/// file as it actually presents itself, which is what someone looking at the
/// message needs.
///
/// An Ogg stream of a codec the backend cannot read is refused before any of
/// them (#762), see [`refuse_unsupported_ogg`].
fn probe_file(path: &Path) -> Result<lofty::file::TaggedFile, TagIoError> {
    refuse_unsupported_ogg(path)?;
    refuse_rf64(path)?;
    let first = match probe_source(path)?
        .guess_file_type()?
        .options(parse_options())
        .read()
    {
        Ok(file) => return Ok(file),
        Err(error) => error,
    };

    if let Ok(file) = probe_source(path)?
        .guess_file_type()?
        .options(parse_options().parsing_mode(ParsingMode::BestAttempt))
        .read()
    {
        return Ok(file);
    }

    if let Some(by_extension) = FileType::from_path(path) {
        if let Ok(file) = probe_source(path)?
            .set_file_type(by_extension)
            .options(parse_options().max_junk_bytes(STUBBORN_JUNK_BYTES))
            .read()
        {
            return Ok(file);
        }
        if let Ok(file) = probe_source(path)?
            .set_file_type(by_extension)
            .options(parse_options().max_junk_bytes(0))
            .read()
        {
            return Ok(file);
        }
    }

    // Each copy is made only when the one before it did not read.
    type Copy = fn(&Path) -> Result<Option<TagSource>, TagIoError>;
    let copies: [Copy; 3] = [
        repaired_id3v2_source,
        without_lyrics3_marker,
        repaired_without_lyrics3_marker,
    ];
    for copy in copies {
        let Some(source) = copy(path)? else {
            continue;
        };
        let probe = match FileType::from_path(path) {
            Some(file_type) => Probe::with_file_type(source, file_type),
            None => Probe::new(source).guess_file_type()?,
        };
        if let Ok(file) = probe.options(parse_options()).read() {
            return Ok(file);
        }
    }

    Err(first.into())
}

/// The first packet of each Ogg codec the backend reads: Vorbis, Opus, Speex.
const OGG_CODEC_MAGICS: [&[u8]; 3] = [b"\x01vorbis", b"OpusHead", b"Speex   "];

/// Refuse an Ogg stream of a codec the backend has no reader for (#762).
///
/// The backend knows an Ogg file only by the codecs it reads. One holding FLAC
/// fell through its sniff to the frame-sync search, which found an ADTS-looking
/// pair of bytes in the FLAC data and read the file as AAC: no tags shown, and
/// a write put an ID3v2 tag in front of the first Ogg page. So the first
/// packet is looked at here, and anything but a codec the backend reads is
/// unsupported, named when it is FLAC. A leading ID3v2 tag is stepped over
/// first, so a file such a write already damaged is refused too instead of
/// being read as AAC again.
fn refuse_unsupported_ogg(path: &Path) -> Result<(), TagIoError> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path)?;
    let mut head = [0u8; 10];
    if file.read_exact(&mut head).is_err() {
        return Ok(());
    }
    let start = if &head[..3] == b"ID3" {
        let size = head[6..10]
            .iter()
            .fold(0u64, |size, byte| (size << 7) | u64::from(byte & 0x7f));
        let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
        10 + size + footer
    } else {
        0
    };
    file.seek(SeekFrom::Start(start))?;
    // The page header is 27 bytes and its segment table at most 255; the
    // longest magic follows right after.
    let mut page = Vec::new();
    file.take(27 + 255 + 8).read_to_end(&mut page)?;
    if !page.starts_with(b"OggS") {
        return Ok(());
    }
    let packet = page
        .get(26)
        .and_then(|&segments| page.get(27 + usize::from(segments)..))
        .unwrap_or_default();
    if OGG_CODEC_MAGICS
        .iter()
        .any(|magic| packet.starts_with(magic))
    {
        return Ok(());
    }
    let codec = if packet.starts_with(b"\x7fFLAC") {
        "Ogg FLAC"
    } else {
        "Ogg (unknown codec)"
    };
    Err(TagIoError::UnsupportedFormat(codec.to_string()))
}

/// Refuse an RF64 WAV, the 64-bit WAV a file over 4 GB must be (#1009), by
/// name. The backend has no reader for it and fell through to its MPEG frame
/// search, so the file was listed as a damaged MP3 ("failed to parse Mpeg
/// file") rather than as a format TagRex does not read.
fn refuse_rf64(path: &Path) -> Result<(), TagIoError> {
    use std::io::Read;
    let mut head = [0u8; 12];
    let mut file = std::fs::File::open(path)?;
    if file.read_exact(&mut head).is_ok() && &head[..4] == b"RF64" && &head[8..12] == b"WAVE" {
        return Err(TagIoError::UnsupportedFormat("RF64 WAV".to_string()));
    }
    Ok(())
}

/// The file at `path`, in memory, with the frames of its leading ID3v2 tag that
/// the backend cannot decode repaired, or `None` when there are none (#686).
///
/// The relaxed parse (#183) skips a frame whose header it cannot read, but text
/// it cannot decode (UTF-16 with no byte-order mark or an odd length, cp1251
/// bytes labelled UTF-8) fails the whole tag, so the file could not be opened
/// at all: exactly the files that need their tags fixed. See
/// [`repair_undecodable_id3v2_frames`] for how each such frame is read. The
/// repaired text is what the model shows, and the next save writes it in a
/// valid encoding; the file itself is not touched by the read.
///
/// Only reached once every ordinary read has failed, so a file that reads costs
/// nothing more.
fn repaired_id3v2_source(path: &Path) -> Result<Option<TagSource>, TagIoError> {
    let raw = std::fs::read(path)?;
    Ok(repair_undecodable_id3v2_frames(&raw).map(TagSource::memory))
}

/// Read the MP3 at `path` from `file`, and when that fails, read it again
/// with the ID3v2 frames the backend cannot decode repaired
/// ([`repaired_id3v2_source`]), else without the end marker of a Lyrics3
/// block it cannot read ([`without_lyrics3_marker`]): a save starts from this read,
/// so a file that now opens can also be saved, which writes the tag afresh.
fn read_mpeg_past_undecodable_frames(
    path: &Path,
    file: &mut TagSource,
    options: ParseOptions,
) -> Result<MpegFile, TagIoError> {
    match MpegFile::read_from(file, options) {
        Ok(mpeg) => Ok(mpeg),
        Err(error) => {
            if let Some(mut repaired) = repaired_id3v2_source(path)? {
                return match MpegFile::read_from(&mut repaired, options) {
                    Ok(mpeg) => Ok(mpeg),
                    Err(repaired_error) => match repaired_without_lyrics3_marker(path)? {
                        Some(mut source) => MpegFile::read_from(&mut source, options)
                            .map_err(|_| repaired_error.into()),
                        None => Err(repaired_error.into()),
                    },
                };
            }
            match without_lyrics3_marker(path)? {
                Some(mut source) => Ok(MpegFile::read_from(&mut source, options)?),
                None => Err(error.into()),
            }
        }
    }
}

/// The file at `path`, in memory, with the end marker of its Lyrics3 block
/// (`LYRICSEND` or `LYRICS200`, right before the ID3v1 tag or the end of the
/// file) blanked, or `None` when it has none (#1029).
///
/// Since 0.26 the backend reads a Lyrics3 block, and one it cannot read (no
/// start marker, a field size that is not a number or runs past the block, a
/// v1 block longer than the standard allows) fails the whole read of the MP3,
/// in every parsing mode. Up to 0.25 it never read the block, so such a file
/// opened with its other tags. Without the marker the backend sees no Lyrics3
/// block and reads the rest as before. The file itself is not touched.
///
/// Only reached once every ordinary read has failed.
fn without_lyrics3_marker(path: &Path) -> Result<Option<TagSource>, TagIoError> {
    let raw = std::fs::read(path)?;
    Ok(blank_lyrics3_marker(raw, has_id3v1(path)?).map(TagSource::memory))
}

/// [`repaired_id3v2_source`] and [`without_lyrics3_marker`] both: a file can
/// have both faults, and on 0.25 it opened with the repair alone. The repair
/// changes only the leading tag, so the end of the file stays as it is.
fn repaired_without_lyrics3_marker(path: &Path) -> Result<Option<TagSource>, TagIoError> {
    let raw = std::fs::read(path)?;
    let Some(repaired) = repair_undecodable_id3v2_frames(&raw) else {
        return Ok(None);
    };
    Ok(blank_lyrics3_marker(repaired, has_id3v1(path)?).map(TagSource::memory))
}

/// `raw` with the 9-byte end marker of a Lyrics3 block zeroed, the marker
/// right before the ID3v1 tag (`has_id3v1`) or the end, or `None` when no
/// marker is there.
fn blank_lyrics3_marker(mut raw: Vec<u8>, has_id3v1: bool) -> Option<Vec<u8>> {
    let end = if has_id3v1 {
        raw.len().checked_sub(128)?
    } else {
        raw.len()
    };
    let start = end.checked_sub(9)?;
    if !matches!(&raw[start..end], b"LYRICSEND" | b"LYRICS200") {
        return None;
    }
    raw[start..end].fill(0);
    Some(raw)
}

/// [`repaired_id3v2_source`]'s work on the file's bytes. Each frame of the
/// leading tag is tried on its own behind silent MPEG frames, the way the
/// backend itself reads it. A text frame it refuses (`T***`, `TXXX`, `COMM`,
/// `USLT`) has its text read the way the writer most likely meant it
/// ([`decode_legacy_text`]) and is written again as UTF-16 with a byte-order
/// mark, which both ID3v2.3 and 2.4 take; only a frame that cannot be repaired
/// that way (another kind, a compressed or encrypted one) is left out. The tag
/// grows when the repaired text needs more room than its padding gives.
fn repair_undecodable_id3v2_frames(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 10 || &raw[..3] != b"ID3" || !matches!(raw[3], 3 | 4) {
        return None;
    }
    let version = raw[3];
    // An unsynchronised tag or one with an extended header is not walked here:
    // its frames do not sit where their headers say.
    if raw[5] & 0xC0 != 0 {
        return None;
    }
    let end = 10 + syncsafe_u32(&raw[6..10]) as usize;
    if end > raw.len() {
        return None;
    }
    let mut spans = Vec::new();
    let mut pos = 10;
    while pos + 10 <= end {
        let id = &raw[pos..pos + 4];
        if id[0] == 0 {
            break; // padding
        }
        if !id
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return None;
        }
        let size = if version == 4 {
            syncsafe_u32(&raw[pos + 4..pos + 8])
        } else {
            u32::from_be_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]])
        } as usize;
        let next = pos + 10 + size;
        if next > end {
            return None;
        }
        spans.push((pos, next));
        pos = next;
    }

    let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
    silence.resize(SILENT_MPEG_FRAME_LEN, 0);
    let decodes = |frame: &[u8]| {
        let mut probe = raw[..5].to_vec();
        probe.push(0);
        probe.extend_from_slice(&syncsafe_bytes(frame.len() as u32));
        probe.extend_from_slice(frame);
        for _ in 0..SILENT_MPEG_FRAMES {
            probe.extend_from_slice(&silence);
        }
        MpegFile::read_from(&mut Cursor::new(probe), tag_only_options()).is_ok()
    };
    let mut refused = false;
    let mut frames = Vec::new();
    for (start, stop) in spans {
        let frame = &raw[start..stop];
        if decodes(frame) {
            frames.extend_from_slice(frame);
            continue;
        }
        refused = true;
        if let Some(repaired) =
            repair_text_frame(frame, version).filter(|repaired| decodes(repaired))
        {
            frames.extend_from_slice(&repaired);
        }
    }
    if !refused {
        return None;
    }
    // The frames in their order, then padding up to the tag's own end, or no
    // padding when the repaired text needs more room than the tag had.
    let size = frames.len().max(end - 10);
    let mut fixed = raw[..6].to_vec();
    fixed.extend_from_slice(&syncsafe_bytes(size as u32));
    fixed.extend_from_slice(&frames);
    fixed.resize(10 + size, 0);
    fixed.extend_from_slice(&raw[end..]);
    Some(fixed)
}

/// `frame` (header included) with its text read by [`decode_legacy_text`] and
/// written again as UTF-16 with a byte-order mark, or `None` when it is not a
/// text frame this knows the layout of, or its format flags (compression,
/// encryption, unsynchronisation) put its body out of reach.
fn repair_text_frame(frame: &[u8], version: u8) -> Option<Vec<u8>> {
    let (header, body) = frame.split_at(10);
    let id = &header[..4];
    let format_flags = header[9];
    if format_flags != 0 || body.is_empty() {
        return None;
    }
    let encoding = body[0];
    let rest = &body[1..];
    // How many leading text strings end in a terminator before the last one,
    // and a fixed field (the language) ahead of them.
    let (prefix, leading) = match id {
        b"TXXX" => (0, 1),
        b"COMM" | b"USLT" => (3, 1),
        [b'T', ..] => (0, 0),
        _ => return None,
    };
    let fixed_field = rest.get(..prefix)?;
    let mut texts = split_terminated(&rest[prefix..], encoding, leading);
    if texts.len() <= leading {
        texts.resize(leading + 1, &[]);
    }

    let mut out_body = vec![1u8];
    out_body.extend_from_slice(fixed_field);
    for (index, text) in texts.iter().enumerate() {
        if index > 0 {
            out_body.extend_from_slice(&[0, 0]);
        }
        out_body.extend_from_slice(&[0xFF, 0xFE]);
        let decoded = decode_legacy_text(text, encoding);
        out_body.extend(decoded.encode_utf16().flat_map(u16::to_le_bytes));
    }
    let mut out = id.to_vec();
    let size = out_body.len() as u32;
    if version == 4 {
        out.extend_from_slice(&syncsafe_bytes(size));
    } else {
        out.extend_from_slice(&size.to_be_bytes());
    }
    out.extend_from_slice(&header[8..10]);
    out.extend_from_slice(&out_body);
    Some(out)
}

/// `bytes` cut at the terminators of `encoding` (one zero byte, or two on a
/// two-byte boundary for UTF-16): the first `leading` strings each end at one,
/// and the rest is split the same way, since an ID3v2.4 text frame holds its
/// several values so. A trailing terminator adds no empty value.
fn split_terminated(bytes: &[u8], encoding: u8, leading: usize) -> Vec<&[u8]> {
    let wide = matches!(encoding, 1 | 2);
    let mut parts = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        let terminator = if wide {
            at + 1 < bytes.len() && bytes[at] == 0 && bytes[at + 1] == 0
        } else {
            bytes[at] == 0
        };
        if terminator {
            parts.push(&bytes[start..at]);
            at += if wide { 2 } else { 1 };
            start = at;
        } else {
            at += if wide { 2 } else { 1 };
        }
    }
    if start < bytes.len() || parts.len() <= leading {
        parts.push(&bytes[start.min(bytes.len())..]);
    }
    parts
}

/// The text of `bytes`, in a frame that says it is in `encoding`, read the way
/// the file's writer most likely meant it when the backend cannot read it as
/// labelled (#686):
/// - UTF-16 with a byte-order mark is read in that order; without one, in the
///   order its zero bytes point to (Latin text in UTF-16LE has them on the odd
///   positions); a last odd byte, half a character, is dropped;
/// - UTF-16BE is read big-endian, a last odd byte dropped the same way;
/// - UTF-8 that is valid is read as such; bytes that are not are a legacy code
///   page, cp1251 when its letters come in runs (Cyrillic words), cp1252
///   otherwise (an accented letter here and there). Neither loses a byte;
/// - Latin-1 is Latin-1.
fn decode_legacy_text(bytes: &[u8], encoding: u8) -> String {
    match encoding {
        1 | 2 => {
            let (big_endian, body) = match bytes {
                [0xFF, 0xFE, rest @ ..] => (false, rest),
                [0xFE, 0xFF, rest @ ..] => (true, rest),
                _ if encoding == 2 => (true, bytes),
                _ => {
                    let zeros_even = bytes.iter().step_by(2).filter(|&&b| b == 0).count();
                    let zeros_odd = bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
                    (zeros_even > zeros_odd, bytes)
                }
            };
            // A last odd byte is left over by `as_chunks`, so it is dropped.
            let units = body.as_chunks::<2>().0.iter().map(|&pair| {
                if big_endian {
                    u16::from_be_bytes(pair)
                } else {
                    u16::from_le_bytes(pair)
                }
            });
            char::decode_utf16(units)
                .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        3 => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => {
                let code_page = if looks_like_cp1251(bytes) {
                    encoding_rs::WINDOWS_1251
                } else {
                    encoding_rs::WINDOWS_1252
                };
                code_page.decode_without_bom_handling(bytes).0.into_owned()
            }
        },
        _ => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// Whether the bytes past ASCII in `bytes` are mostly next to one another, as
/// the letters of a Cyrillic word in cp1251 are, rather than one at a time
/// between ASCII letters, as accented letters in cp1252 are.
fn looks_like_cp1251(bytes: &[u8]) -> bool {
    let high = |at: usize| bytes.get(at).is_some_and(|&b| b >= 0x80);
    let total = (0..bytes.len()).filter(|&at| high(at)).count();
    let paired = (0..bytes.len())
        .filter(|&at| high(at) && ((at > 0 && high(at - 1)) || high(at + 1)))
        .count();
    total > 0 && paired * 2 >= total
}

/// The text of a file next to the audio, lyrics for one (#1036). A byte order
/// mark says what it is; without one it is UTF-8, and bytes that are not UTF-8
/// are in the chosen legacy code page (#698), or Western when none is chosen.
pub fn decode_text_file(bytes: &[u8]) -> String {
    if let Some((encoding, mark)) = Encoding::for_bom(bytes) {
        return encoding
            .decode_without_bom_handling(&bytes[mark..])
            .0
            .into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => legacy_code_page()
            .unwrap_or(encoding_rs::WINDOWS_1252)
            .decode_without_bom_handling(bytes)
            .0
            .into_owned(),
    }
}

/// `text`, read from a block that spells it in Latin-1, as `page` reads the same
/// bytes (#698). `None` when that changes nothing: text in plain ASCII, or bytes
/// that are no text in that code page, which stay what the standard says they
/// are rather than turn into replacement characters.
fn in_code_page(text: &str, page: &'static Encoding) -> Option<String> {
    if text.is_ascii() {
        return None;
    }
    let bytes = text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect::<Option<Vec<u8>>>()?;
    page.decode_without_bom_handling_and_without_replacement(&bytes)
        .map(std::borrow::Cow::into_owned)
}

/// `value` as an ID3v1 field holds it in the chosen code page (#698), as the
/// Latin-1 text that stands for those bytes, cut to `width` bytes without
/// splitting a character. `None` when no code page is chosen or it has no spelling
/// for the text, and the value goes to the backend as it is.
fn id3v1_spelling(value: &str, width: usize) -> Option<String> {
    let page = legacy_code_page()?;
    let (bytes, _, unmappable) = page.encode(value);
    if unmappable {
        return None;
    }
    let mut end = bytes.len().min(width);
    while end > 0
        && page
            .decode_without_bom_handling_and_without_replacement(&bytes[..end])
            .is_none()
    {
        end -= 1;
    }
    Some(bytes[..end].iter().map(|&byte| char::from(byte)).collect())
}

/// The text a frame holds in Latin-1, by the fields it has for it.
fn latin1_frame_texts<'frame>(
    frame: &'frame mut Frame<'static>,
) -> Option<(
    &'frame mut TextEncoding,
    [Option<&'frame mut std::borrow::Cow<'static, str>>; 2],
)> {
    let (encoding, texts) = match frame {
        Frame::Text(text) => (&mut text.encoding, [Some(&mut text.value), None]),
        Frame::UserText(text) => (
            &mut text.encoding,
            [Some(&mut text.description), Some(&mut text.content)],
        ),
        Frame::Comment(comment) => (
            &mut comment.encoding,
            [Some(&mut comment.description), Some(&mut comment.content)],
        ),
        Frame::UnsynchronizedText(lyrics) => (
            &mut lyrics.encoding,
            [Some(&mut lyrics.description), Some(&mut lyrics.content)],
        ),
        _ => return None,
    };
    (*encoding == TextEncoding::Latin1).then_some((encoding, texts))
}

/// Read the Latin-1 text of `tag` in `page` (#698), and answer what each decoded
/// text was as the file spells it, for [`restore_latin1_spellings`]. Frames in any
/// other encoding are real Unicode and stay as they are. The frames that changed
/// still say Latin-1, so a save knows which ones have bytes to give back, unless
/// `to_unicode` is set: then they go out in Unicode.
fn decode_latin1_frames(
    tag: &mut Id3v2Tag,
    page: &'static Encoding,
    to_unicode: bool,
) -> HashMap<String, String> {
    let mut spellings = HashMap::new();
    tag.retain_mut(|frame| {
        if let Some((encoding, texts)) = latin1_frame_texts(frame) {
            let mut decoded_any = false;
            for text in texts.into_iter().flatten() {
                if let Some(decoded) = in_code_page(text, page) {
                    spellings.insert(decoded.clone(), text.to_string());
                    *text = decoded.into();
                    decoded_any = true;
                }
            }
            if decoded_any && to_unicode {
                *encoding = TextEncoding::UTF8;
            }
        }
        true
    });
    spellings
}

/// Give every frame of `tag` that is to go out in Latin-1 the text the file
/// spells it with (#698): [`keep_unedited_encodings`] kept the encoding of a frame
/// nobody edited, and only these spellings are the same bytes again.
fn restore_latin1_spellings(tag: &mut Id3v2Tag, spellings: &HashMap<String, String>) {
    if spellings.is_empty() {
        return;
    }
    tag.retain_mut(|frame| {
        if let Some((_, texts)) = latin1_frame_texts(frame) {
            for text in texts.into_iter().flatten() {
                if let Some(spelling) = spellings.get(text.as_ref()) {
                    *text = spelling.clone().into();
                }
            }
        }
        true
    });
}

/// `tag`, as the probe of the file at `path` gave it, with its Latin-1 text read
/// in the chosen code page (#698). The generic tag no longer says which encoding a
/// value came in, so the frames are parsed once more, only with a code page chosen
/// and for an ID3v2 tag, and a tag that turns out to hold no such text is handed
/// back as it came. A parse that fails here changes nothing: the probe read the
/// file, so the file still reads.
///
/// An ID3v1 tag has no encoding to ask about: see [`decode_id3v1_values`].
fn tag_in_code_page(path: &Path, container: FileType, tag: Tag, options: ParseOptions) -> Tag {
    let Some(page) = legacy_code_page() else {
        return tag;
    };
    if tag.tag_type() != TagType::Id3v2 {
        return tag;
    }
    let Ok(Some(mut parsed)) = parse_id3v2(path, container, options) else {
        return tag;
    };
    if decode_latin1_frames(&mut parsed, page, false).is_empty() {
        tag
    } else {
        Tag::from(parsed)
    }
}

/// The values read from an ID3v1 tag, all of them Latin-1, in the chosen code page
/// (#698).
fn decode_id3v1_values(tags: &mut TagMap) {
    let Some(page) = legacy_code_page() else {
        return;
    };
    for value in tags.values_mut() {
        if let Some(decoded) = in_code_page(value, page) {
            *value = decoded;
        }
    }
}

/// How far past the tag the last-ditch attempt will look for the audio (#204).
/// The backend's own limit is 1024, and the file that prompted this has 1035
/// bytes of junk; 64 KiB is far enough to cover a padded or badly spliced file
/// without being a licence to scan the whole thing.
const STUBBORN_JUNK_BYTES: usize = 64 * 1024;

/// Whether the file at `path` is a Matroska file, which this crate reads
/// itself (#1023). Reads the first bytes only.
pub(crate) fn is_matroska(path: &Path) -> Result<bool, TagIoError> {
    Ok(crate::matroska::is_matroska(path)?)
}

/// [`TagEngine::read_with_props`] for a Matroska file (#1023): the fields,
/// the properties, the one tag block and whether it has a cover, from one
/// walk of the file.
fn read_matroska(path: &Path) -> Result<TrackRead, TagIoError> {
    let file = crate::matroska::read(path)?;
    let tags = matroska_tag_map(&file);
    let props = matroska_props(&file);
    let blocks = if file.has_tag_block() {
        vec![TagBlock {
            kind: TagBlockKind::Matroska,
            read_from: true,
        }]
    } else {
        Vec::new()
    };
    Ok(TrackRead {
        file: TrackFile {
            path: path.to_path_buf(),
            format: AudioFormat::Matroska,
            tags,
        },
        props,
        blocks,
        has_cover: file.has_cover(),
    })
}

/// The fields of a Matroska file, as the app holds them (#1023).
pub(crate) fn matroska_tag_map(file: &crate::matroska::Matroska) -> TagMap {
    let mut tags = TagMap::new();
    for (field, value) in file.fields() {
        insert_read_value(&mut tags, field, false, value);
    }
    tags
}

/// The audio properties a read of a Matroska file found (#1023).
fn matroska_props(file: &crate::matroska::Matroska) -> AudioProps {
    let audio = file.audio.as_ref();
    AudioProps {
        duration_secs: file.duration_secs.map_or(0, |secs| secs as u64),
        bitrate_kbps: file.bitrate_kbps(),
        sample_rate_hz: audio
            .and_then(|a| a.sample_rate)
            .filter(|rate| rate.is_finite() && *rate > 0.0 && *rate < f64::from(u32::MAX))
            .map(|rate| rate.round() as u32),
        channels: audio
            .and_then(|a| a.channels)
            .and_then(|count| u8::try_from(count).ok()),
    }
}

/// The error of a change a Matroska file cannot take: a block of another
/// kind, or covers, which this build cannot write yet (#1023, #1025). Every
/// such entry point answers with it before it touches the file.
fn matroska_not_writable(path: &Path) -> TagIoError {
    TagIoError::UnsupportedFormat(format!(
        "this change is not supported for MKA files yet ({})",
        path.display()
    ))
}

/// The backend's tag type for a block kind it handles. The Matroska kind
/// never gets here: the entry points answer for it first (#1023).
fn backend_tag_type(kind: TagBlockKind) -> Result<TagType, TagIoError> {
    kind.to_tag_type()
        .ok_or_else(|| TagIoError::UnsupportedFormat(format!("{} tags", kind.name())))
}

/// The backend's container for a format it handles; see [`backend_tag_type`].
fn backend_file_type(format: AudioFormat) -> Result<FileType, TagIoError> {
    format
        .to_lofty()
        .ok_or_else(|| TagIoError::UnsupportedFormat(format.name().to_string()))
}

/// The container a path holds, for a caller that has no parse to take it from.
///
/// This is the *resolved* container — what the file actually parses as, ladder
/// and all — not merely what a sniff of its first bytes suggests, because the
/// concrete reads have to agree with the parse the values came from. Callers on
/// the read path pass the type down from their own probe instead; this is for
/// the ones that only ever hold a path.
fn container_of(path: &Path) -> Result<Option<FileType>, TagIoError> {
    // The type from the file's first bytes, as the probe guesses it, without
    // parsing the whole file: a full read here cost a second pass over every
    // file (cover art included) on each block, revision and undo step (#690).
    // Only when the guess agrees with the extension: a stubborn file the guess
    // places wrong is read by its extension (#204), so the full probe answers.
    let guessed = probe_source(path)?.guess_file_type()?.file_type();
    if guessed.is_some() && guessed == FileType::from_path(path) {
        return Ok(guessed);
    }
    Ok(Some(probe_file(path)?.file_type()))
}

/// A buffered handle for the concrete readers. Parsing a tag is thousands of
/// small reads, and handing the backend a bare `File` makes every one of them a
/// syscall — enough to cost more than the whole first parse, which the probe
/// buffers for itself.
///
/// A file whose ID3v2 block, leading or an AIFF's or a WAV's `ID3 ` chunk, has
/// an extended header is handed over from memory instead, as a copy without
/// that header (#648): the backend reads a 2.3 extended header with the 2.4
/// layout and then takes every frame for padding.
///
/// So is a file ending in an APE tag the backend would take for an ID3v1 tag
/// (#710), as a copy with that tag padded: it then finds the real one.
///
/// And a WAV whose audio is not PCM and that has no `fact` chunk (#953), as a
/// copy with one: see [`wav_fact_chunk_to_add`].
///
/// And a WAV or an AIFF whose text beside the ID3v2 tag is not UTF-8 (#1089, #1090), with
/// that text in UTF-8: see [`old_text`].
fn buffered(path: &Path) -> Result<TagSource, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    let read = file.read_exact(&mut head).is_ok();
    let leading = read && starts_with_id3v2_extended_header(&head[..10]);
    let chunk = if read && !leading {
        iff_id3_chunk_with_extended_header(&mut file, &head)?
    } else {
        None
    };
    let misread = tail_is_ape_tag_misread_as_id3v1(&mut file)?;
    let len = file.metadata()?.len();
    let no_fact = read && !leading && wav_fact_chunk_to_add(&mut file, len)?.is_some();
    let comment_blocks = read && &head[..4] == b"fLaC" && flac_comment_blocks(&mut file, len)? > 1;
    let text_kind = match (&head[..4], &head[8..]) {
        (b"RIFF", b"WAVE") => Some(TagBlockKind::RiffInfo),
        (b"FORM", b"AIFF" | b"AIFC") => Some(TagBlockKind::AiffText),
        _ => None,
    };
    let read_text = |bytes: &[u8]| old_text(bytes).map(|(text, _)| text);
    let changes = match text_kind {
        Some(kind) => second_tag::readable(&mut file, kind, &read_text)?,
        None => Vec::new(),
    };
    file.seek(SeekFrom::Start(0))?;
    if leading || chunk.is_some() || misread || no_fact || comment_blocks {
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        let fixed = match chunk {
            Some((at, len)) => without_iff_id3_extended_header(&raw, at, len),
            None if leading => without_id3v2_extended_header(&raw),
            None => None,
        };
        let fixed = fixed.unwrap_or(raw);
        let fixed = if no_fact {
            with_wav_fact_chunk(fixed)?
        } else {
            fixed
        };
        let fixed = if comment_blocks {
            with_flac_comment_blocks_merged(fixed)
        } else {
            fixed
        };
        let fixed = match text_kind.filter(|_| !changes.is_empty()) {
            Some(kind) => {
                let mut fixed = Cursor::new(fixed);
                let changes = second_tag::readable(&mut fixed, kind, &read_text)?;
                let mut fixed = fixed.into_inner();
                for (place, bytes) in changes.into_iter().rev() {
                    fixed.splice(place.start as usize..place.end as usize, bytes);
                }
                fixed
            }
            None => fixed,
        };
        return Ok(TagSource::memory(if misread {
            with_ape_tag_padded(fixed)
        } else {
            fixed
        }));
    }
    if !changes.is_empty() {
        let file = ChangedFile::new(file, changes)?;
        let len = file.len;
        let file = SourceBytes::Changed(std::io::BufReader::new(file));
        return Ok(TagSource::with_budget(file, len));
    }
    TagSource::file(file)
}

/// The text of `bytes`, an item of a RIFF INFO list or a text chunk of an AIFF, when they
/// are not UTF-8, and `None` when they are (#1089, #1090). Old programs write such text in
/// the code page of the system: it is read in the chosen one, and then it is sure. With
/// none chosen, or bytes that are no text in it, it is read as [`decode_legacy_text`]
/// reads an ID3v2 frame.
fn old_text(bytes: &[u8]) -> Option<(String, bool)> {
    if std::str::from_utf8(bytes).is_ok() {
        return None;
    }
    // What stands after a zero byte is not text.
    let text = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    let read = |page: &'static Encoding| {
        page.decode_without_bom_handling_and_without_replacement(text)
            .map(std::borrow::Cow::into_owned)
    };
    let known = match std::str::from_utf8(text) {
        Ok(text) => Some(text.to_string()),
        Err(_) => legacy_code_page().and_then(read),
    };
    let is_sure = known.is_some();
    Some((
        known.unwrap_or_else(|| decode_legacy_text(text, 3)),
        is_sure,
    ))
}

/// The FLAC metadata block type of a `VORBIS_COMMENT` block.
const FLAC_VORBIS_COMMENT: u8 = 4;

/// How many `VORBIS_COMMENT` blocks the FLAC at `source` holds (#1008), its
/// `fLaC` marker at the start. Walked by seeking, so only the block headers
/// are read.
fn flac_comment_blocks<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    len: u64,
) -> Result<usize, TagIoError> {
    use std::io::SeekFrom;
    let mut pos = 4u64;
    let mut count = 0;
    let mut header = [0u8; 4];
    while pos + 4 <= len {
        source.seek(SeekFrom::Start(pos))?;
        source.read_exact(&mut header)?;
        if header[0] & 0x7F == FLAC_VORBIS_COMMENT {
            count += 1;
        }
        pos += 4 + u64::from(u32::from_be_bytes([0, header[1], header[2], header[3]]));
        if header[0] & 0x80 != 0 {
            break;
        }
    }
    Ok(count)
}

/// `raw`, a FLAC with more than one `VORBIS_COMMENT` block, with those blocks
/// as one (#1008): the vendor of the first, then the comments of every block
/// in file order, a comment two blocks repeat word for word given once. The
/// one block takes the first one's place.
///
/// The format allows one such block, and the tag library reads only the last
/// one, so the others were out of sight, and a save dropped them: an artist in
/// the first block of two was gone after the first edit. Read this way, every
/// comment is in view; a field two blocks both state reads as a field with two
/// values in one block does, and a save that leaves it alone keeps both. The
/// next save writes the one block the file should have had. `raw` comes back
/// as it was when a block cannot be parsed, or the one block would be too long.
fn with_flac_comment_blocks_merged(raw: Vec<u8>) -> Vec<u8> {
    let mut blocks: Vec<(u8, &[u8])> = Vec::new();
    let mut pos = 4usize;
    loop {
        let Some(header) = raw.get(pos..pos + 4) else {
            return raw;
        };
        let size = u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
        let Some(body) = raw.get(pos + 4..pos + 4 + size) else {
            return raw;
        };
        blocks.push((header[0], body));
        pos += 4 + size;
        if header[0] & 0x80 != 0 {
            break;
        }
    }
    let parse = |body: &[u8]| -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
        let field = |at: usize| -> Option<(Vec<u8>, usize)> {
            let size = u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?) as usize;
            Some((body.get(at + 4..at + 4 + size)?.to_vec(), at + 4 + size))
        };
        let (vendor, mut at) = field(0)?;
        let count = u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        let mut comments = Vec::new();
        for _ in 0..count {
            let (comment, next) = field(at)?;
            comments.push(comment);
            at = next;
        }
        Some((vendor, comments))
    };
    let mut vendor = None;
    let mut comments: Vec<Vec<u8>> = Vec::new();
    for (header, body) in &blocks {
        if header & 0x7F != FLAC_VORBIS_COMMENT {
            continue;
        }
        let Some((own_vendor, own_comments)) = parse(body) else {
            return raw;
        };
        vendor.get_or_insert(own_vendor);
        for comment in own_comments {
            let key = |c: &[u8]| {
                let split = c.iter().position(|&b| b == b'=').unwrap_or(c.len());
                (c[..split].to_ascii_uppercase(), c[split..].to_vec())
            };
            if !comments.iter().any(|seen| key(seen) == key(&comment)) {
                comments.push(comment);
            }
        }
    }
    let vendor = vendor.unwrap_or_default();
    let mut merged = Vec::new();
    merged.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    merged.extend_from_slice(&vendor);
    merged.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for comment in &comments {
        merged.extend_from_slice(&(comment.len() as u32).to_le_bytes());
        merged.extend_from_slice(comment);
    }
    if merged.len() >= 1 << 24 {
        return raw;
    }
    let mut kept: Vec<(u8, &[u8])> = Vec::new();
    let mut placed = false;
    for (header, body) in &blocks {
        if header & 0x7F != FLAC_VORBIS_COMMENT {
            kept.push((header & 0x7F, body));
        } else if !placed {
            kept.push((FLAC_VORBIS_COMMENT, &merged));
            placed = true;
        }
    }
    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(b"fLaC");
    let last = kept.len() - 1;
    for (index, (kind, body)) in kept.iter().enumerate() {
        let flag = if index == last { 0x80 } else { 0 };
        out.push(flag | kind);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(body);
    }
    out.extend_from_slice(&raw[pos..]);
    out
}

/// Where a WAV needs a `fact` chunk the tag library insists on, and that chunk
/// (#953): `None` for any other file.
///
/// The library refuses a WAV whose audio is not PCM and that has no `fact`
/// chunk, which the format asks for but some writers leave out: a WAV holding
/// MP3 audio was read by its `.mp3` name instead, with none of its tags, and
/// took no write, while under a `.wav` name it did not read at all. The chunk
/// states the audio's length in samples; the file does not, so it is reckoned
/// from the audio's size and its average byte rate, which is what the library
/// would have done for the duration without one. It goes right after the
/// `fmt ` chunk. Walked by seeking, so the audio is never read.
fn wav_fact_chunk_to_add<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    len: u64,
) -> Result<Option<(u64, [u8; 12])>, TagIoError> {
    use std::io::SeekFrom;
    const PCM: u16 = 1;
    const IEEE_FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xFFFE;
    let mut head = [0u8; 12];
    source.seek(SeekFrom::Start(0))?;
    if source.read_exact(&mut head).is_err() || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Ok(None);
    }
    // After the `fmt ` chunk: (where it ends, format, sample rate, byte rate).
    let mut fmt: Option<(u64, u16, u32, u32)> = None;
    let mut audio_len = None;
    let mut pos = 12u64;
    while pos + 8 <= len {
        let mut chunk = [0u8; 24];
        source.seek(SeekFrom::Start(pos))?;
        let got = source.read(&mut chunk)?;
        if got < 8 {
            break;
        }
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let end = pos + 8 + size + (size & 1);
        match &chunk[..4] {
            b"fact" => return Ok(None),
            b"fmt " if size >= 16 && got >= 24 => {
                let format = u16::from_le_bytes([chunk[8], chunk[9]]);
                let rate = u32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]);
                let bytes = u32::from_le_bytes([chunk[16], chunk[17], chunk[18], chunk[19]]);
                fmt = Some((end, format, rate, bytes));
            }
            b"data" => audio_len = Some(size.min(len.saturating_sub(pos + 8))),
            _ => {}
        }
        pos = end;
    }
    let (Some((at, format, rate, bytes)), Some(audio_len)) = (fmt, audio_len) else {
        return Ok(None);
    };
    if matches!(format, PCM | IEEE_FLOAT | EXTENSIBLE) || rate == 0 || bytes == 0 || audio_len == 0
    {
        return Ok(None);
    }
    let samples = (u128::from(audio_len) * u128::from(rate) / u128::from(bytes))
        .clamp(1, u128::from(u32::MAX)) as u32;
    let mut fact = [0u8; 12];
    fact[..4].copy_from_slice(b"fact");
    fact[4..8].copy_from_slice(&4u32.to_le_bytes());
    fact[8..].copy_from_slice(&samples.to_le_bytes());
    Ok(Some((at, fact)))
}

/// `raw`, a WAV [`wav_fact_chunk_to_add`] finds wanting, with that chunk in
/// and the container's size kept in step (#953).
fn with_wav_fact_chunk(raw: Vec<u8>) -> Result<Vec<u8>, TagIoError> {
    let len = raw.len() as u64;
    let Some((at, fact)) = wav_fact_chunk_to_add(&mut Cursor::new(&raw), len)? else {
        return Ok(raw);
    };
    let Ok(at) = usize::try_from(at) else {
        return Ok(raw);
    };
    if at > raw.len() {
        return Ok(raw);
    }
    let mut out = Vec::with_capacity(raw.len() + fact.len());
    out.extend_from_slice(&raw[..at]);
    out.extend_from_slice(&fact);
    out.extend_from_slice(&raw[at..]);
    let size = u32::from_le_bytes([out[4], out[5], out[6], out[7]]).saturating_add(12);
    out[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(out)
}

/// Where an AIFF's or a WAV's `ID3 ` chunk payload sits, as offset and length,
/// when that payload opens with an extended header (#648). Walked by seeking,
/// so the audio is never read; `head` is the file's first twelve bytes.
fn iff_id3_chunk_with_extended_header(
    file: &mut std::fs::File,
    head: &[u8; 12],
) -> Result<Option<(usize, usize)>, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let big_endian = match (&head[0..4], &head[8..12]) {
        (b"FORM", b"AIFF" | b"AIFC") => true,
        (b"RIFF", b"WAVE") => false,
        _ => return Ok(None),
    };
    let len = file.metadata()?.len();
    let mut pos = 12u64;
    while pos + 8 <= len {
        let mut chunk = [0u8; 18];
        file.seek(SeekFrom::Start(pos))?;
        let got = file.read(&mut chunk)?;
        if got < 8 {
            break;
        }
        let size_bytes = [chunk[4], chunk[5], chunk[6], chunk[7]];
        let size = u64::from(if big_endian {
            u32::from_be_bytes(size_bytes)
        } else {
            u32::from_le_bytes(size_bytes)
        });
        if chunk[..4].eq_ignore_ascii_case(b"ID3 ") {
            let payload = (pos + 8, size);
            let found = got == 18 && starts_with_id3v2_extended_header(&chunk[8..]);
            return Ok((found && payload.0 + payload.1 <= len)
                .then_some((payload.0 as usize, payload.1 as usize)));
        }
        pos += 8 + size + (size & 1);
    }
    Ok(None)
}

/// `raw`, an AIFF or a WAV whose `ID3 ` chunk payload is `len` bytes at `at`,
/// with that payload's extended header taken out (#648) and the chunk's and the
/// container's sizes kept in step.
fn without_iff_id3_extended_header(raw: &[u8], at: usize, len: usize) -> Option<Vec<u8>> {
    let fixed = without_id3v2_extended_header(raw.get(at..at + len)?)?;
    let big_endian = &raw[0..4] == b"FORM";
    let size = |value: usize| {
        if big_endian {
            (value as u32).to_be_bytes()
        } else {
            (value as u32).to_le_bytes()
        }
    };
    let mut out = raw[..at - 4].to_vec();
    out.extend_from_slice(&size(fixed.len()));
    out.extend_from_slice(&fixed);
    if fixed.len() % 2 == 1 {
        out.push(0);
    }
    out.extend_from_slice(raw.get(at + len + (len & 1)..).unwrap_or_default());
    let container = size(out.len() - 8);
    out[4..8].copy_from_slice(&container);
    Some(out)
}

/// What [`buffered`] hands the backend: the file itself, or the copy of it that
/// lost its ID3v2 extended header (#648), behind a read budget (#724).
///
/// The tag library can loop on a damaged file: its AAC reader finds a frame
/// sync that is not a valid header, stays where it was, and finds the same one
/// again, for ever. A read of the file never returned, and every probe of a
/// listing runs under the app's one lock, so the whole app waited on it. Any
/// such loop reads, so the source stops serving bytes after a generous multiple
/// of the file's length and the read ends as an error about a damaged file. A
/// real read goes over a file a few times at most.
struct TagSource {
    bytes: SourceBytes,
    /// How many more bytes the backend may read before reads fail.
    budget: u64,
}

enum SourceBytes {
    File(std::io::BufReader<std::fs::File>),
    Memory(Cursor<Vec<u8>>),
    Changed(std::io::BufReader<ChangedFile>),
}

/// A file with other bytes in some places, read without a copy of the rest: the audio of
/// a WAV or an AIFF is most of the file.
struct ChangedFile {
    file: std::fs::File,
    /// Where each part starts, and what it is.
    parts: Vec<(u64, FilePart)>,
    len: u64,
    at: u64,
}

enum FilePart {
    /// The bytes of the file from here on.
    Own(u64),
    New(Vec<u8>),
}

impl ChangedFile {
    /// `changes` are in the order of the file: the place, and what stands there instead.
    fn new(
        file: std::fs::File,
        changes: Vec<(std::ops::Range<u64>, Vec<u8>)>,
    ) -> std::io::Result<Self> {
        let end = file.metadata()?.len();
        let (mut parts, mut len, mut from) = (Vec::new(), 0, 0);
        for (place, bytes) in changes {
            parts.push((len, FilePart::Own(from)));
            len += place.start - from;
            let grown = bytes.len() as u64;
            parts.push((len, FilePart::New(bytes)));
            len += grown;
            from = place.end;
        }
        parts.push((len, FilePart::Own(from)));
        len += end.saturating_sub(from);
        Ok(Self {
            file,
            parts,
            len,
            at: 0,
        })
    }
}

impl std::io::Read for ChangedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Seek, SeekFrom};
        let next = self.parts.partition_point(|(start, _)| *start <= self.at);
        let end = self.parts.get(next).map_or(self.len, |(start, _)| *start);
        let left = usize::try_from(end.saturating_sub(self.at)).unwrap_or(usize::MAX);
        let room = buf.len().min(left);
        // The last of the parts that start here: the ones before it are empty.
        let (start, part) = &self.parts[next - 1];
        let from = self.at - start;
        let read = match part {
            _ if room == 0 => 0,
            FilePart::Own(place) => {
                self.file.seek(SeekFrom::Start(place + from))?;
                self.file.read(&mut buf[..room])?
            }
            FilePart::New(bytes) => {
                let from = from as usize;
                buf[..room].copy_from_slice(&bytes[from..from + room]);
                room
            }
        };
        self.at += read as u64;
        Ok(read)
    }
}

impl std::io::Seek for ChangedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let at = match pos {
            std::io::SeekFrom::Start(at) => Some(at),
            std::io::SeekFrom::End(by) => self.len.checked_add_signed(by),
            std::io::SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// How many times over the backend may read a file, plus a fixed allowance so a
/// tiny file is not cut short by a header or two read twice.
const READ_BUDGET_PASSES: u64 = 16;
const READ_BUDGET_SLACK: u64 = 1024 * 1024;

impl TagSource {
    fn file(file: std::fs::File) -> Result<Self, TagIoError> {
        let len = file.metadata()?.len();
        Ok(Self::with_budget(
            SourceBytes::File(std::io::BufReader::new(file)),
            len,
        ))
    }

    fn memory(bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self::with_budget(SourceBytes::Memory(Cursor::new(bytes)), len)
    }

    fn with_budget(bytes: SourceBytes, len: u64) -> Self {
        Self {
            bytes,
            budget: len
                .saturating_mul(READ_BUDGET_PASSES)
                .saturating_add(READ_BUDGET_SLACK),
        }
    }
}

impl std::io::Read for TagSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.budget == 0 {
            return Err(std::io::Error::other(
                "the file is damaged: reading it does not come to an end",
            ));
        }
        let read = match &mut self.bytes {
            SourceBytes::File(file) => file.read(buf),
            SourceBytes::Memory(bytes) => bytes.read(buf),
            SourceBytes::Changed(file) => file.read(buf),
        }?;
        self.budget = self.budget.saturating_sub(read as u64);
        Ok(read)
    }
}

impl std::io::Seek for TagSource {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        match &mut self.bytes {
            SourceBytes::File(file) => file.seek(pos),
            SourceBytes::Memory(bytes) => bytes.seek(pos),
            SourceBytes::Changed(file) => file.seek(pos),
        }
    }
}

/// A probe over [`buffered`], with the container the extension names as its
/// fallback, as the backend's own `Probe::open` sets it.
fn probe_source(path: &Path) -> Result<Probe<TagSource>, TagIoError> {
    let source = buffered(path)?;
    Ok(match FileType::from_path(path) {
        Some(file_type) => Probe::with_file_type(source, file_type),
        None => Probe::new(source),
    })
}

/// Whether these first ten bytes open an ID3v2.3 or 2.4 tag with an extended
/// header (#648).
fn starts_with_id3v2_extended_header(head: &[u8]) -> bool {
    head.len() >= 10 && &head[..3] == b"ID3" && matches!(head[3], 3 | 4) && head[5] & 0x40 != 0
}

/// `bytes`, a file or an ID3v2 block that starts with the tag, without the
/// tag's extended header (#648); `None` when there is none, or none this can
/// take out safely.
///
/// The header flag is cleared and the tag size shrunk by the extended header's
/// length, and a 2.4 footer is kept in step; every byte after the extended
/// header, the frames and the audio alike, is kept as it is. All an extended
/// header holds is a CRC, tag restrictions or a padding size, none of which the
/// app shows or writes, and the backend miscounts the tag's end around one.
fn without_id3v2_extended_header(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 14 || !starts_with_id3v2_extended_header(bytes) {
        return None;
    }
    let version = bytes[3];
    let flags = bytes[5];
    let size = syncsafe_u32(&bytes[6..10]) as usize;
    let end = 10 + size;
    if end > bytes.len() {
        return None;
    }
    // 2.4 counts the size field in the extended header's size, 2.3 does not;
    // a 2.3 tag that is unsynchronised has its extended header unsynchronised
    // too, so its length on disk has to be walked.
    let extended_len = match (version, flags & 0x80 != 0) {
        (4, _) => syncsafe_u32(&bytes[10..14]) as usize,
        (_, false) => 4 + u32::from_be_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize,
        (_, true) => unsynchronised_extended_header_len(&bytes[10..end])?,
    };
    if extended_len < 6 || 10 + extended_len > end {
        return None;
    }

    let new_size = syncsafe_bytes((size - extended_len) as u32);
    let mut out = Vec::with_capacity(bytes.len() - extended_len);
    out.extend_from_slice(&bytes[..5]);
    out.push(flags & !0x40);
    out.extend_from_slice(&new_size);
    out.extend_from_slice(&bytes[10 + extended_len..end]);
    let mut rest = &bytes[end..];
    if version == 4 && flags & 0x10 != 0 && rest.len() >= 10 && &rest[..3] == b"3DI" {
        out.extend_from_slice(&rest[..5]);
        out.push(flags & !0x40);
        out.extend_from_slice(&new_size);
        rest = &rest[10..];
    }
    out.extend_from_slice(rest);
    Some(out)
}

/// The length on disk of an unsynchronised ID3v2.3 extended header that starts
/// `raw` (#648): its size field, then as many bytes as that field counts, with
/// each `00` that unsynchronisation put after an `FF` counted in.
fn unsynchronised_extended_header_len(raw: &[u8]) -> Option<usize> {
    let mut decoded = Vec::new();
    let mut want = 4;
    let mut pos = 0;
    while decoded.len() < want {
        let byte = *raw.get(pos)?;
        pos += 1;
        if byte == 0xFF && raw.get(pos) == Some(&0) {
            pos += 1;
        }
        decoded.push(byte);
        if decoded.len() == 4 {
            want =
                4 + u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]) as usize;
        }
    }
    Some(pos)
}

/// Take the extended header out of the file's leading ID3v2 block before a
/// write (#648). The backend finds the end of the tag it replaces by skipping
/// the tag's size from the end of the extended header, so with one in place the
/// write also replaces as many bytes of the audio. Only the header bytes change;
/// a file without an extended header is not touched.
fn drop_id3v2_extended_header(path: &Path) -> Result<(), TagIoError> {
    use std::io::Read;
    let mut head = [0u8; 10];
    if std::fs::File::open(path)?.read_exact(&mut head).is_err()
        || !starts_with_id3v2_extended_header(&head)
    {
        return Ok(());
    }
    let raw = std::fs::read(path)?;
    if let Some(fixed) = without_id3v2_extended_header(&raw) {
        rewrite_in_place(path, &raw, &fixed)?;
    }
    Ok(())
}

/// The file's concrete Vorbis Comments block, if it has one. Dispatches on the
/// container the same way [`read_id3v2`] does, for every format that keeps its
/// tags in Vorbis Comments.
fn read_vorbis(
    path: &Path,
    container: FileType,
    options: ParseOptions,
) -> Result<Option<VorbisComments>, TagIoError> {
    read_like_the_ladder(options, |options| {
        let mut file = buffered(path)?;
        Ok(match Some(container) {
            Some(FileType::Flac) => FlacFile::read_from(&mut file, options)?
                .vorbis_comments()
                .cloned(),
            Some(FileType::Vorbis) => Some(
                VorbisFile::read_from(&mut file, options)?
                    .vorbis_comments()
                    .clone(),
            ),
            Some(FileType::Opus) => Some(
                OpusFile::read_from(&mut file, options)?
                    .vorbis_comments()
                    .clone(),
            ),
            Some(FileType::Speex) => Some(
                SpeexFile::read_from(&mut file, options)?
                    .vorbis_comments()
                    .clone(),
            ),
            _ => None,
        })
    })
}

/// `tag`'s vendor and comments as a Vorbis comment packet, without the framing
/// bit (#669): lengths are little-endian `u32`, each comment is `NAME=value`.
fn vorbis_comment_packet(tag: &VorbisComments) -> Vec<u8> {
    fn put(packet: &mut Vec<u8>, bytes: &[u8]) {
        packet.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        packet.extend_from_slice(bytes);
    }
    let mut packet = Vec::new();
    put(&mut packet, tag.vendor().as_bytes());
    packet.extend_from_slice(&(tag.items().len() as u32).to_le_bytes());
    for (name, value) in tag.items() {
        put(&mut packet, format!("{name}={value}").as_bytes());
    }
    packet
}

/// The inverse of [`vorbis_comment_packet`]; `None` for bytes it did not make.
fn vorbis_comments_from_packet(bytes: &[u8]) -> Option<VorbisComments> {
    let mut rest = bytes;
    let mut take = |len: usize| -> Option<&[u8]> {
        let (head, tail) = rest.split_at_checked(len)?;
        rest = tail;
        Some(head)
    };
    let vendor_len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let vendor = std::str::from_utf8(take(vendor_len)?).ok()?.to_string();
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
    let mut tag = VorbisComments::default();
    tag.set_vendor(vendor);
    for _ in 0..count {
        let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let comment = std::str::from_utf8(take(len)?).ok()?;
        let (name, value) = comment.split_once('=')?;
        tag.push(name.to_string(), value.to_string());
    }
    Some(tag)
}

/// `tag`, an AIFF's text chunks as a generic tag, with the texts of its
/// comments (`COMT`) added as comment items after its annotations (`ANNO`).
/// The 0.25 backend's conversion did that and the 0.26 one leaves them out
/// (#1029), so a file whose only comment is a `COMT` chunk showed none. The
/// chunk is read again, concretely, only for a file whose text chunks are read.
fn with_aiff_comments(path: &Path, container: FileType, mut tag: Tag) -> Tag {
    if tag.tag_type() != TagType::AiffText || container != FileType::Aiff {
        return tag;
    }
    let chunks = read_like_the_ladder(tag_only_options(), |options| {
        Ok(AiffFile::read_from(&mut buffered(path)?, options)?
            .text_chunks()
            .cloned())
    });
    if let Ok(Some(AiffTextChunks {
        comments: Some(comments),
        ..
    })) = chunks
    {
        for comment in comments {
            tag.push_unchecked(TagItem::new(
                ItemKey::Comment,
                ItemValue::Text(comment.text),
            ));
        }
    }
    tag
}

/// The file's concrete APE tag, if it has one.
fn read_ape(
    path: &Path,
    container: FileType,
    options: ParseOptions,
) -> Result<Option<ApeTag>, TagIoError> {
    // An MP3 that surely has no APE block is not parsed to find that out.
    if container == FileType::Mpeg && mp3_surely_without_ape(path)? {
        return Ok(None);
    }
    read_like_the_ladder(options, |options| {
        let mut file = buffered(path)?;
        Ok(match Some(container) {
            Some(FileType::Ape) => ApeFile::read_from(&mut file, options)?.ape().cloned(),
            Some(FileType::Mpc) => MpcFile::read_from(&mut file, options)?.ape().cloned(),
            Some(FileType::WavPack) => WavPackFile::read_from(&mut file, options)?.ape().cloned(),
            // An MP3 can carry an APE block beside its ID3v2 one (#608).
            Some(FileType::Mpeg) => read_mpeg_past_undecodable_frames(path, &mut file, options)?
                .ape()
                .cloned(),
            _ => None,
        })
    })
}

/// The pictures of the file's APE tag (#608). APE keeps each one as a binary
/// item named after its picture type (`Cover Art (Front)`, …), and the backend
/// never turns those items into pictures, so they are read off the concrete
/// tag. An item whose bytes are not an image format the backend knows is
/// skipped.
fn read_ape_pictures(path: &Path, container: FileType) -> Result<Vec<Picture>, TagIoError> {
    let Some(tag) = read_ape(path, container, tag_only_options())? else {
        return Ok(Vec::new());
    };
    Ok(APE_PICTURE_TYPES
        .iter()
        .filter_map(|key| match tag.get(key)?.value() {
            ItemValue::Binary(bytes) => Picture::from_ape_bytes(key, bytes).ok(),
            _ => None,
        })
        .collect())
}

/// Replace the pictures of the file's APE tag with `covers` (#608), leaving
/// every other item as it is. APE has one item per picture type, so of two
/// images of the same type only the last is kept.
fn write_ape_pictures(
    path: &Path,
    container: FileType,
    covers: &[CoverArt],
) -> Result<(), TagIoError> {
    let existing = read_ape(path, container, tag_only_options())?;
    // No block and nothing to put in one: writing would create an empty block.
    if existing.is_none() && covers.is_empty() {
        return Ok(());
    }
    let mut tag = existing.unwrap_or_default();
    for key in APE_PICTURE_TYPES {
        tag.remove(key);
    }
    for cover in covers {
        let picture = picture_from_cover(cover);
        let Some(key) = picture.pic_type().as_ape_key().map(str::to_string) else {
            continue;
        };
        if let Ok(item) = ApeItem::new(key, ItemValue::Binary(picture.as_ape_bytes())) {
            tag.insert(item);
        }
    }
    tag.save_to_path(path, write_options())?;
    Ok(())
}

/// One format-specific item: its name as the file spells it (a `TXXX`
/// description, a Vorbis comment name, an APE item key, an MP4 freeform atom
/// name) and its value.
type CustomItem = (String, String);

/// Whether the backend's generic [`Tag`] has a key of its own for this
/// format-specific name.
///
/// It is the dividing line the whole custom-field system now rests on (#201).
/// An item whose name maps is carried by the generic tag, is read as an ordinary
/// item, and is written back under the backend's own per-format spelling. One
/// whose name does not map is invisible to the generic tag, and is the app's
/// [`TagField::Custom`]: read from and written to the concrete tag by name.
fn maps_to_item_key(tag_type: TagType, name: &str) -> bool {
    ItemKey::from_key(tag_type, name).is_some()
}

/// The reverse-DNS mean an MP4 freeform atom is written under — what every
/// tagger uses, and what the backend's own MP4 mappings are spelled with.
const FREEFORM_MEAN: &str = "com.apple.iTunes";

/// The generic key a *field name* has for `tag_type`, if any.
///
/// [`maps_to_item_key`] answers the same question about a key as the file
/// spells it; this one asks it about the name the field carries, and the two
/// differ on MP4: the file's key is the whole `----:mean:name`, the field is
/// named after the `name` half alone — because that is what a person sees, and
/// what every other format would have called it.
fn item_key_for_custom_name(tag_type: TagType, name: &str) -> Option<ItemKey> {
    // The release country is one field under every format's own name for it
    // (#612): `RELEASECOUNTRY` is that name only on Vorbis and APE, and written
    // by name it went into ID3v2 and MP4 as an item nothing reads as the country.
    if name.eq_ignore_ascii_case(RELEASE_COUNTRY)
        && ItemKey::ReleaseCountry.map_key(tag_type).is_some()
    {
        return Some(ItemKey::ReleaseCountry);
    }
    // The lyricist and the remixer the same way (#965): `TEXT` and `TPE4` in
    // ID3v2, `Lyricist` and `MixArtist` in APE, one portable name for each.
    if let Some(key) = portable_credit_key(name).filter(|key| key.map_key(tag_type).is_some()) {
        return Some(key);
    }
    // The unsynchronised lyrics the same way (#1034): `USLT` in ID3v2,
    // `©lyr` in MP4, `Lyrics` in APE, one portable name. The backend knows
    // `USLT` only as the lyrics that are sure to have no timestamps.
    if name.eq_ignore_ascii_case(LYRICS) {
        if let Some(key) = lyrics_key(tag_type) {
            return Some(key);
        }
    }
    // And the release fields (#1003): `TDOR`, `TXXX:MusicBrainz Album Type`,
    // `TCMP` and `TSST` in ID3v2, under one portable name each.
    if let Some(key) = portable_release_key(name).filter(|key| key.map_key(tag_type).is_some()) {
        return Some(key);
    }
    if tag_type == TagType::Mp4Ilst {
        if let Some(key) = ItemKey::from_key(tag_type, &format!("----:{FREEFORM_MEAN}:{name}")) {
            return Some(key);
        }
    }
    ItemKey::from_key(tag_type, name)
}

/// The field name a generic key takes on `tag_type` — the inverse of
/// [`item_key_for_custom_name`], and the same `name` half on MP4.
fn custom_name_for_item_key(key: ItemKey, tag_type: TagType) -> Option<&'static str> {
    let mapped = key.map_key(tag_type)?;
    if tag_type == TagType::Mp4Ilst {
        if let Some(name) = mapped.strip_prefix("----:") {
            return name.split_once(':').map(|(_, name)| name).or(Some(name));
        }
    }
    Some(mapped)
}

/// A `TXXX` frame the generic tag has no key for, as a custom item.
fn user_text_item(frame: &Frame<'_>) -> Option<CustomItem> {
    let Frame::UserText(user) = frame else {
        return None;
    };
    if user.description.is_empty() || maps_to_item_key(TagType::Id3v2, &user.description) {
        return None;
    }
    Some((user.description.to_string(), user.content.to_string()))
}

/// A freeform MP4 atom the generic tag has no key for, as custom items: one per
/// text value, because an atom can carry several and every one of them is the
/// file's (#609). An atom with no text in it gives none.
fn freeform_items(atom: &Atom<'_>) -> Vec<CustomItem> {
    let AtomIdent::Freeform { mean, name } = atom.ident() else {
        return Vec::new();
    };
    if maps_to_item_key(TagType::Mp4Ilst, &format!("----:{mean}:{name}")) {
        return Vec::new();
    }
    atom.data()
        .filter_map(|data| match data {
            AtomData::UTF8(text) | AtomData::UTF16(text) => Some((name.to_string(), text.clone())),
            _ => None,
        })
        .collect()
}

/// Every custom item of an MP4 `ilst`, in the order the file has them.
fn ilst_custom_items(ilst: &Ilst) -> Vec<CustomItem> {
    ilst.into_iter()
        .flat_map(|atom| freeform_items(atom))
        .collect()
}

/// The MP4 tempo atom.
const MP4_TEMPO: AtomIdent<'static> = AtomIdent::Fourcc(*b"tmpo");

/// The tempo an MP4 `tmpo` atom states as an integer, which is how the format
/// defines it (#610). The backend only turns a *text* `tmpo` into a generic
/// item; the integer one every other tagger writes is left on the concrete tag,
/// so this is where it is picked up.
fn ilst_integer_tempo(ilst: &Ilst) -> Option<String> {
    ilst.get(&MP4_TEMPO)
        .and_then(atom_integer_tempo)
        .map(|n| n.to_string())
}

/// The tempo one `tmpo` atom states as an integer. A tempo of 0 is how many
/// taggers say there is none, and is read as none (#611).
fn atom_integer_tempo(atom: &Atom<'_>) -> Option<i64> {
    atom.data()
        .find_map(|data| match data {
            AtomData::SignedInteger(n) => Some(i64::from(*n)),
            AtomData::UnsignedInteger(n) => Some(i64::from(*n)),
            AtomData::Unknown { data, .. } if (1..=4).contains(&data.len()) => {
                Some(data.iter().fold(0i64, |n, byte| n << 8 | i64::from(*byte)))
            }
            _ => None,
        })
        .filter(|n| *n > 0)
}

/// The `tmpo` atom a BPM string is written as: a 2-byte big-endian integer,
/// the size the format defines and the only one some readers look at (#610).
/// A value that is not a tempo in that range is written as text, which is
/// what the backend did with every value before.
fn mp4_tempo_atom(bpm: &str) -> Atom<'static> {
    let tempo = bpm
        .trim()
        .parse::<f64>()
        .ok()
        .map(f64::round)
        .filter(|n| (0.0..=f64::from(i16::MAX)).contains(n));
    let data = match tempo {
        Some(n) => AtomData::Unknown {
            code: DataType::BeSignedInteger,
            data: (n as i16).to_be_bytes().to_vec(),
        },
        None => AtomData::UTF8(bpm.to_string()),
    };
    Atom::new(MP4_TEMPO, data)
}

/// The values a custom field is written back as: the file's own, when it had
/// several and the model still says what they read as joined together (#609),
/// or else the model's one value. An untouched field therefore goes back the
/// way it came instead of collapsing into a single joined string.
fn custom_values_to_write(own: Vec<String>, value: &str) -> Vec<String> {
    if own.len() > 1 && own.join(&multi_value_separator()) == value {
        own
    } else {
        vec![value.to_string()]
    }
}

/// Every format-specific item of the file's `tag_type` block — what
/// [`TagField::Custom`] is made of (#201).
///
/// The 0.22 backend handed these over as `ItemKey::Unknown(name)` items of the
/// generic tag, so one read of that tag saw everything. 0.23 removed that
/// variant: an item the generic tag has no key for now stays on the concrete
/// tag, where the generic representation cannot see it at all — and for Vorbis
/// Comments and APE it is not even carried across the conversion. So the custom
/// fields are read from the concrete tag, by their own name.
///
/// ID3v2 and MP4 are the cheap half: the backend keeps their format-specific
/// items beside the generic tag, so converting the tag back to its concrete form
/// recovers them from the parse already done. Vorbis Comments and APE have no
/// such companion — the conversion drops the items on the floor — so those pay
/// for a second read of the file. It is a tag-only, artwork-free one
/// ([`custom_item_options`]), which is the cheapest parse the backend offers.
fn custom_items(path: &Path, container: FileType, tag: Tag) -> Result<Vec<CustomItem>, TagIoError> {
    Ok(match tag.tag_type() {
        TagType::Id3v2 => {
            let concrete = Id3v2Tag::from(tag);
            concrete.iter().filter_map(user_text_item).collect()
        }
        TagType::Mp4Ilst => ilst_custom_items(&Ilst::from(tag)),
        // Without the backend's implicit conversion, which parses a track or
        // disc number into an integer: the comment comes through as the file
        // spells it, for `insert_concrete_items` to put the digits back (#638).
        TagType::VorbisComments => read_vorbis(
            path,
            container,
            custom_item_options().implicit_conversions(false),
        )?
        .map(|tag| {
            tag.items()
                .filter(|(name, _)| {
                    !maps_to_item_key(TagType::VorbisComments, name)
                        || number_pair_fields(name).is_some()
                })
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect()
        })
        .unwrap_or_default(),
        TagType::Ape => read_ape(path, container, custom_item_options())?
            .map(|tag| {
                tag.into_iter()
                    .filter(|item| !maps_to_item_key(TagType::Ape, item.key()))
                    .filter_map(|item| {
                        // Binary items (APE keeps cover art in one) are not text
                        // and have no place in the text-only `TagMap`; the write
                        // path carries them over untouched.
                        match item.value() {
                            ItemValue::Text(text) | ItemValue::Locator(text) => {
                                Some((item.key().to_string(), text.clone()))
                            }
                            _ => None,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    })
}

/// The custom fields that have no generic key for `tag_type`, and so have to be
/// put onto the concrete tag by name. A custom field whose name *does* map is
/// left to the generic tag, which spells it the way the format wants.
///
/// A model field the generic tag cannot carry on `tag_type` at all goes the same
/// way, under its name from [`field_name_on_tag`].
fn raw_custom_fields(tags: &TagMap, tag_type: TagType) -> impl Iterator<Item = (&str, &str)> {
    tags.iter().filter_map(move |(field, value)| match field {
        TagField::Custom(name) => item_key_for_custom_name(tag_type, name)
            .is_none()
            .then_some((stored_custom_name(name, tag_type), value.as_str())),
        other => field_name_on_tag(other, tag_type).map(|name| (name, value.as_str())),
    })
}

/// Put into `tags` the fields only the concrete form of `tag` holds.
///
/// The rest of the fields are the format-specific items the generic tag has no
/// key for, which it therefore cannot hand over at all (#201) — they come off
/// the concrete tag, under their own names. Shared by the read of a file and
/// the read of one block, so a block's content is everything the file shows
/// from it (#616).
fn insert_concrete_items(
    path: &Path,
    container: FileType,
    tag: Tag,
    tags: &mut TagMap,
) -> Result<(), TagIoError> {
    let tag_type = tag.tag_type();
    let custom = if tag_type == TagType::Mp4Ilst {
        // One conversion serves both the custom fields and the integer
        // tempo the generic tag left behind (#610).
        let ilst = Ilst::from(tag);
        if let Some(bpm) = ilst_integer_tempo(&ilst) {
            tags.entry(TagField::Bpm).or_insert(bpm);
        }
        ilst_custom_items(&ilst)
    } else {
        custom_items(path, container, tag)?
    };
    // A name the block repeats — a comment stated twice, an atom with
    // several values — is the file stating several values, and they
    // are joined the way a multi-value field is (#609). Keeping only
    // the last showed one of them and let any edit drop the rest.
    if tag_type == TagType::Id3v2 {
        split_unparsed_number_pair(tags, &TagField::TrackNumber, &TagField::TrackTotal);
        split_unparsed_number_pair(tags, &TagField::DiscNumber, &TagField::DiscTotal);
    }
    let mut repeated = std::collections::BTreeSet::new();
    for (name, value) in custom {
        // A Vorbis track or disc number as the file spells it (#638): it only
        // puts the digits back on the number the generic read already holds.
        if tag_type == TagType::VorbisComments {
            if let Some((number, total)) = number_pair_fields(&name) {
                keep_spelled_number_pair(tags, &number, &total, &value);
                continue;
            }
        }
        let (field, from_alias) = if let Some(own) = text_item_lyrics_name(&name, tag_type) {
            (TagField::Custom(own), false)
        } else {
            match field_for_name_on_tag(&name, tag_type) {
                Some(field) => (field, false),
                None => field_for_custom_name(&name),
            }
        };
        // A date that is no year stays the field it was (#705): as the year it
        // would refuse every later write of the file.
        let (field, from_alias) =
            if from_alias && field == TagField::Year && !is_writable_year(&value) {
                (TagField::Custom(name), false)
            } else {
                (field, from_alias)
            };
        if !from_alias && !repeated.insert(field.clone()) {
            if let Some(joined) = tags.get_mut(&field) {
                joined.push_str(&multi_value_separator());
                joined.push_str(&value);
                continue;
            }
        }
        insert_read_value(tags, field, from_alias, value);
    }
    fold_description_into_comment(tags);
    Ok(())
}

/// A `DESCRIPTION` as the comment of a file that states no comment (#705), which
/// is where some encoders put the comment. Only then, unlike the names in
/// [`legacy_alias_field`], which go away on the next write: a file can hold a
/// comment and a separate description, and that description stays a field of its
/// own. For the same reason the name is not refused as a custom field.
fn fold_description_into_comment(tags: &mut TagMap) {
    if tags.contains_key(&TagField::Comment) {
        return;
    }
    let description = description_field(tags).cloned();
    if let Some(value) = description.and_then(|field| tags.remove(&field)) {
        tags.insert(TagField::Comment, value);
    }
}

/// The field that holds a file's separate description, which is what its comment
/// reads as once the comment is gone (#705).
pub fn description_field(tags: &TagMap) -> Option<&TagField> {
    tags.keys().find(
        |field| matches!(field, TagField::Custom(name) if name.eq_ignore_ascii_case("DESCRIPTION")),
    )
}

/// Whether a block's values say what the track is: a title, an artist or an
/// album that is not blank. What decides whether a block the read would not
/// have chosen is read instead of an empty one (#615). Any field at all is not
/// enough: in a real library nearly every ID3v1 tag behind an empty ID3v2 one
/// was zero-filled, holding only the genre its zero byte decodes to ("Blues"),
/// a comment of spaces, or a lone year — and reading that would show it and let
/// the next write copy it into ID3v2.
fn names_the_track(tags: &TagMap) -> bool {
    [TagField::Title, TagField::Artist, TagField::Album]
        .iter()
        .any(|field| {
            tags.get(field)
                .is_some_and(|value| !value.trim().is_empty())
        })
}

/// The name the URL is stored under where the format has no frame for it.
const URL_ITEM_NAME: &str = "WWW";

/// The name a model field is written under, by hand, on a tag type whose
/// generic tag has no key for it (#613). The backend maps the URL to ID3v2's
/// `WOAF` and nothing else, and drops the item from every other tag type on
/// save; `WWW` is what most taggers write there instead.
///
/// The BPM and the musical key the same way on APE (#663): the backend maps
/// neither there, so both were dropped on save. They go under the names Vorbis
/// gives them, which is what taggers write into APE as well.
fn field_name_on_tag(field: &TagField, tag_type: TagType) -> Option<&'static str> {
    match field {
        TagField::Url
            if matches!(
                tag_type,
                TagType::VorbisComments | TagType::Ape | TagType::Mp4Ilst
            ) =>
        {
            Some(URL_ITEM_NAME)
        }
        TagField::Bpm if tag_type == TagType::Ape => Some("BPM"),
        TagField::InitialKey if tag_type == TagType::Ape => Some("INITIALKEY"),
        _ => None,
    }
}

/// The model field a format-specific item name is, on `tag_type` — the inverse
/// of [`field_name_on_tag`].
fn field_for_name_on_tag(name: &str, tag_type: TagType) -> Option<TagField> {
    [TagField::Url, TagField::Bpm, TagField::InitialKey]
        .into_iter()
        .find(|field| {
            field_name_on_tag(field, tag_type).is_some_and(|own| own.eq_ignore_ascii_case(name))
        })
}

/// Facade over the tag I/O backend (lofty). The rest of the codebase must
/// never touch the backend directly — this is the only place format-specific
/// knowledge is allowed to live.
pub struct TagEngine;

/// Run `body`, one public [`TagEngine`] operation on the file at `path`, and
/// turn a panic inside it into an error about that file.
///
/// The tag library panics on some damaged files instead of returning an error
/// (an Opus header cut short fails an `expect`, a Speex one divides by zero).
/// Every tag read of a library listing runs under the app's one lock, so one
/// such file in a folder poisoned that lock and every later command failed
/// until a restart. As an error, the file is listed as unreadable like any
/// other damaged file (#83) and everything else goes on.
///
/// A stack overflow is not a panic and cannot be caught, so the one shape of
/// file known to cause it is refused before `body` runs (#859).
fn guarded<T>(path: &Path, body: impl FnOnce() -> Result<T, TagIoError>) -> Result<T, TagIoError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ensure_no_nested_chapter_frames(path)?;
        body()
    }))
    .unwrap_or_else(|_| {
        Err(TagIoError::Malformed(format!(
            "{} is damaged: the tag library failed on it",
            path.display()
        )))
    })
}

/// Run the steps of one write and put the file's bytes back if any of them
/// fails (#955), so a failed write leaves the file as it was.
///
/// A write changes the file before it reaches the writer (it drops an ID3v2
/// extended header the backend cannot write over and pads an APE tag that
/// would be misread as ID3v1), and an ID3v2 write saves the ID3v2 tag before
/// it keeps the ID3v1 and APE blocks in step (#951) or repairs an AIFF (#722).
/// The writers read a file whole for most formats, so one more read of it
/// costs little.
///
/// Refused when the disk has too little room, and done only when the system stored it
/// (#1093).
fn put_back_on_error<T>(
    path: &Path,
    body: impl FnOnce() -> Result<T, TagIoError>,
) -> Result<T, TagIoError> {
    room::ensure(path, 0)?;
    let original = std::fs::read(path)?;
    // A panic of the writer also leaves the file half written (#1084).
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let done = body()?;
        room::store(path)?;
        Ok(done)
    }));
    if !matches!(result, Ok(Ok(_))) {
        room::put_back(path, &original)?;
    }
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The size of the images among `covers` that are not among `there` already, for the
/// room that a write of them needs (#1093).
pub(crate) fn new_image_bytes<'a>(
    covers: impl IntoIterator<Item = &'a CoverArt>,
    there: &[&CoverArt],
) -> u64 {
    let is_new = |cover: &&CoverArt| !there.iter().any(|it| it.data == cover.data);
    let new = covers.into_iter().filter(is_new);
    new.map(|cover| cover.data.len() as u64).sum()
}

/// Refuse a write of `covers` into the file at `path` when its disk has too little room.
/// Only then `there`, a read of the images it has now, tells which ones are new.
fn ensure_room_for(
    path: &Path,
    covers: &[CoverArt],
    there: impl FnOnce() -> Result<Vec<CoverArt>, TagIoError>,
) -> Result<(), TagIoError> {
    if room::ensure(path, new_image_bytes(covers, &[])).is_ok() {
        return Ok(());
    }
    let there = there()?;
    let there: Vec<&CoverArt> = there.iter().collect();
    room::ensure(path, new_image_bytes(covers, &there))
}

/// Run `body`, a write to the file at `path`, with both guards: a failure puts the
/// bytes back (#1084), and so does an Ogg write that would cut the audio.
fn safe_write<T>(
    path: &Path,
    body: impl FnOnce() -> Result<T, TagIoError>,
) -> Result<T, TagIoError> {
    put_back_on_error(path, || ogg_safe_write(path, body))
}

/// [`TagEngine::put_lyrics_frame`] once it knows the frame is missing (#1034):
/// the file's own ID3v2 tag with the frame added, saved in the revision the
/// file is in, so a 2.3 file is not a 2.4 one until the undo step that puts
/// the revision back.
fn add_lyrics_frame(
    path: &Path,
    container: FileType,
    language: Lang,
    description: &str,
    text: &str,
) -> Result<(), TagIoError> {
    ensure_audio_after_tags(path)?;
    ensure_mp4_layout_the_writer_keeps(path)?;
    ensure_nothing_before_id3v2(path)?;
    ensure_ape_tag_header_where_the_write_expects_it(path)?;
    ensure_ape_tag_clear_of_wavpack_blocks(path)?;
    ensure_no_id3v1_inside_an_ape_marker(path)?;
    pad_ape_tag_misread_as_id3v1(path)?;
    drop_id3v2_extended_header(path)?;
    // With the pictures, as for a revision switch (#607).
    let read = read_id3v2(path, container, tag_only_options())?;
    let options = match &read {
        Some(tag) => write_options().use_id3v23(tag.original_version() == Id3v2Version::V3),
        None => write_options(),
    };
    let mut tag = read.unwrap_or_default();
    tag.insert(Frame::UnsynchronizedText(UnsynchronizedTextFrame::new(
        TextEncoding::UTF8,
        language,
        description.to_string(),
        text.to_string(),
    )));
    save_id3v2_tag_with(path, container, &tag, options)
}

/// Run `body`, a write to the file at `path`, and when that file is Ogg
/// (Vorbis, Opus, Speex) put its bytes back if the write left it unreadable or
/// cut its audio short, returning an error instead.
///
/// The tag library's Ogg writer drops pages when the stream holds bytes between
/// two pages, which a damaged file can: a Speex file that read and played came
/// back 7 KB shorter, its audio gone, from a write that reported success. The
/// last page's granule position is how far the audio runs, so a write that
/// keeps the file readable and that position has kept the audio. Ogg files are
/// small and the writer reads them whole anyway, so holding a copy costs little.
fn ogg_safe_write<T>(
    path: &Path,
    body: impl FnOnce() -> Result<T, TagIoError>,
) -> Result<T, TagIoError> {
    if !holds_ogg(path)? {
        let result = body()?;
        pad_ape_tag_misread_as_id3v1(path)?;
        return Ok(result);
    }
    let before = std::fs::read(path)?;
    // A writer that panics part-way may already have changed the file, and the
    // panic would otherwise unwind past the restore below (#900).
    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)) {
        Ok(result) => result,
        Err(panic) => {
            room::put_back(path, &before)?;
            std::panic::resume_unwind(panic);
        }
    };
    let after = std::fs::read(path)?;
    if after == before {
        return result;
    }
    let readable =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| probe_file(path).is_ok()))
            .unwrap_or(false);
    let intact = readable && last_ogg_granule(&after) == last_ogg_granule(&before);
    if result.is_ok() && intact {
        return result;
    }
    room::put_back(path, &before)?;
    match result {
        Err(error) => Err(error),
        Ok(_) => Err(TagIoError::Malformed(format!(
            "could not write tags to {}: its Ogg stream is damaged, and the write would have cut its audio",
            path.display()
        ))),
    }
}

/// Whether the file at `path` is an Ogg stream (Vorbis, Opus, Speex), for
/// [`ogg_safe_write`]: by its extension, or by the `OggS` page it starts with.
/// The reader goes by content, so a misnamed Ogg file is written by the tag
/// library's Ogg writer all the same, and it skipped the guard (#723).
fn holds_ogg(path: &Path) -> Result<bool, TagIoError> {
    use std::io::Read;
    if matches!(
        FileType::from_path(path),
        Some(FileType::Vorbis | FileType::Opus | FileType::Speex)
    ) {
        return Ok(true);
    }
    let mut magic = [0u8; 4];
    let read = std::fs::File::open(path)?.read_exact(&mut magic);
    Ok(read.is_ok() && &magic == b"OggS")
}

/// The granule position of the last Ogg page in `bytes`, found from the end,
/// or `None` when no page header is there.
fn last_ogg_granule(bytes: &[u8]) -> Option<i64> {
    let at = bytes.windows(4).rposition(|window| window == b"OggS")?;
    let header = bytes.get(at..at + 14)?;
    if header[4] != 0 {
        return None;
    }
    Some(i64::from_le_bytes(header[6..14].try_into().ok()?))
}

/// The revision an MP3 or AAC file's ID3v2 tag is written in, read from the
/// tag's own 10-byte header, or `None` when this file is not that simple case
/// (another container, no leading tag, a revision the header cannot be) and
/// the full read has to answer.
///
/// The journal asks for it before every in-place write (#666), and the full
/// read parsed the whole file twice to learn one byte: with the 1 MB cover a
/// real library carries, that was 2 MB of reading per file in every batch.
fn leading_id3v2_revision(path: &Path) -> Result<Option<Id3v2Revision>, TagIoError> {
    use std::io::Read;
    if !matches!(
        FileType::from_path(path),
        Some(FileType::Mpeg | FileType::Aac)
    ) {
        return Ok(None);
    }
    let mut head = [0u8; 10];
    if std::fs::File::open(path)?.read_exact(&mut head).is_err() || &head[..3] != b"ID3" {
        return Ok(None);
    }
    Ok(match head[3] {
        2 => Some(Id3v2Revision::V2),
        3 => Some(Id3v2Revision::V3),
        4 => Some(Id3v2Revision::V4),
        _ => None,
    })
}

/// Whether the MP3 at `path` surely carries no APE block, judged from the
/// places the tag library looks for one: right after a leading ID3v2 tag, and
/// at the end, before an ID3v1 tag. Anything it cannot rule out cheaply (an
/// `APETAGEX` in either place, a Lyrics3 block that would move the footer)
/// answers `false`, and the full parse decides as before.
///
/// Every MP3 write asked twice whether the file carries an APE block (#655),
/// each time by parsing the whole file, cover art included: with the 1 MB cover
/// a real library carries, 2 MB of reading per file in every batch, for a block
/// almost no MP3 has.
fn mp3_surely_without_ape(path: &Path) -> Result<bool, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = [0u8; 10];
    let mut after_leading_tag = 0u64;
    if file.read_exact(&mut head).is_ok() && &head[..3] == b"ID3" {
        let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
        after_leading_tag = 10 + u64::from(syncsafe_u32(&head[6..10])) + footer;
    }
    let mut probe = [0u8; 10];
    file.seek(SeekFrom::Start(after_leading_tag))?;
    if file.read_exact(&mut probe).is_ok() && (&probe[..8] == b"APETAGEX" || &probe[..3] == b"ID3")
    {
        return Ok(false);
    }
    let tail_len = len.min(256);
    let mut tail = vec![0u8; tail_len as usize];
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    file.read_exact(&mut tail)?;
    let holds = |needle: &[u8]| tail.windows(needle.len()).any(|window| window == needle);
    Ok(!holds(b"APETAGEX") && !holds(b"LYRICS200") && !holds(b"LYRICSEND"))
}

impl TagEngine {
    /// The free bytes that the system states for the disk of `path`, and `None` when it
    /// states none (#1093).
    pub fn free_room(path: &Path) -> Option<u64> {
        room::free(path)
    }

    /// Read tags from a file on disk.
    pub fn read(path: &Path) -> Result<TrackFile, TagIoError> {
        guarded(path, || Ok(Self::read_with_props(path)?.file))
    }

    /// Read the tags, the technical properties **and** the tag blocks from one
    /// probe (#172, #47).
    ///
    /// The file listing needs all three — the tags for the columns, the duration
    /// for the Length column, the blocks for the Tags column — and parsing the
    /// file once per answer would multiply the cost of opening a library of
    /// thousands of files by the number of questions asked of it.
    /// [`read`](Self::read) is this keeping only the first.
    pub fn read_with_props(path: &Path) -> Result<TrackRead, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return read_matroska(path);
            }
            let mut tagged_file = probe_file(path)?;
            // The container the file actually parsed as — which after #204 is not
            // always what a sniff of its first bytes says. Passed down so the
            // concrete reads look at the same file the values came from.
            let container = tagged_file.file_type();
            let format = AudioFormat::from_lofty(container)?;
            let properties = tagged_file.properties();
            let props = AudioProps {
                duration_secs: properties.duration().as_secs(),
                bitrate_kbps: properties.audio_bitrate(),
                sample_rate_hz: properties.sample_rate(),
                channels: properties.channels(),
            };

            // Honor the user's read priority (#84) when the file carries more than
            // one tag block: pick the first prioritized block that is present, then
            // fall back to lofty's primary/first tag. Resolve to a `TagType` while
            // the lock is held, then re-fetch the borrow so no guard outlives it.
            // Only the kinds of block TagRex knows (#1029): since 0.26 the backend
            // lists a Lyrics3 block too, whose fields did not show before and
            // which TagRex does not write.
            let present: Vec<TagType> = tagged_file
                .tags()
                .iter()
                .map(|t| t.tag_type())
                .filter(|t| TagBlockKind::from_tag_type(*t).is_some())
                .collect();
            // An APE tag's pictures never reach the generic tag, so a file with one
            // is asked again, concretely (#608). Only those files pay for it.
            let has_cover = tagged_file
                .tags()
                .iter()
                .any(|tag| !tag.pictures().is_empty())
                || (present.contains(&TagType::Ape)
                    && read_ape_pictures(path, container)
                        .is_ok_and(|pictures| !pictures.is_empty()));
            let priority_type = READ_PRIORITY
                .read()
                .ok()
                .and_then(|order| choose_priority_type(&present, &order));

            // The block is taken out of the file rather than borrowed from it: the
            // custom fields are read off its *concrete* form, and for ID3v2 and MP4
            // that conversion recovers them from the parse already done — but it
            // consumes the tag to do it (#201). The choice itself is unchanged: the
            // prioritized block, else the primary one, else the first present.
            let primary = tagged_file.primary_tag_type();
            let first_choice = priority_type
                .or_else(|| present.contains(&primary).then_some(primary))
                .or_else(|| present.first().copied());
            // A block that holds no field at all is not where the values are while
            // another block holds some (#615): an ID3v2 tag made only to carry a
            // picture hid the ID3v1 tag beside it, and the next write, keeping the
            // two in step, rewrote ID3v1 with the nothing it had read. So the others
            // are tried in turn, and the first one that names the track is read
            // instead — see [`names_the_track`] for why a field alone is not enough.
            // The same goes for a block that holds fields but no names (#960): an
            // APE block a gain tool wrote with only ReplayGain items hid the
            // artist and title of the ID3v1 tag beside it. The block that names
            // the track fills in only what the chosen block does not state: the
            // gain values stay in view, and where both state a field the chosen
            // block still wins, so a free-text genre is not replaced by the
            // nearest one of ID3v1's fixed list.
            let candidates: Vec<TagType> = first_choice
                .into_iter()
                .chain(present.iter().copied().filter(|t| Some(*t) != first_choice))
                .collect();
            let mut chosen = first_choice;
            let mut first_fields = TagMap::new();

            let mut tags = TagMap::new();
            for candidate in candidates {
                let Some(tag) = tagged_file.remove(candidate) else {
                    continue;
                };
                let tag = tag_in_code_page(path, container, tag, custom_item_options());
                let tag = with_aiff_comments(path, container, tag);
                let tag_type = tag.tag_type();
                let comment = owned_comment(&tag);
                for item in tag.items() {
                    // What made the file is not what the file is about (#197).
                    if is_provenance_key(item.key()) {
                        continue;
                    }
                    if is_unowned_comment(item, comment) {
                        continue;
                    }
                    // Text items (most fields), plus the release URL — its value is a
                    // URL *locator*, not text. Only the one URL frame the model owns
                    // (WOAF / AudioFileUrl) is read; other URL frames are left alone
                    // so they survive as non-model frames instead of becoming text.
                    let value = match item.value() {
                        ItemValue::Text(text) => Some(text.clone()),
                        ItemValue::Locator(url) if matches!(item.key(), ItemKey::AudioFileUrl) => {
                            Some(url.clone())
                        }
                        _ => None,
                    };
                    if let Some(value) = value {
                        let field = item_key_to_tag_field(item.key(), tag_type);
                        insert_read_value(&mut tags, field, false, unpadded(tag_type, value));
                    }
                }
                insert_concrete_items(path, container, tag, &mut tags)?;
                if tag_type == TagType::Id3v1 {
                    decode_id3v1_values(&mut tags);
                }
                if Some(candidate) == first_choice {
                    if names_the_track(&tags) {
                        break;
                    }
                    first_fields = std::mem::take(&mut tags);
                } else if names_the_track(&tags) {
                    chosen = Some(candidate);
                    for (field, value) in std::mem::take(&mut first_fields) {
                        if !value.trim().is_empty() {
                            tags.insert(field, value);
                        }
                    }
                    break;
                } else {
                    tags.clear();
                }
            }
            if !first_fields.is_empty() {
                tags = first_fields;
            }

            // Which blocks the file carries, in the order it carries them, with the
            // one being read marked (#47).
            let blocks = present
                .iter()
                .filter_map(|tag_type| {
                    let kind = TagBlockKind::from_tag_type(*tag_type)?;
                    let read_from = chosen == Some(*tag_type);
                    Some(TagBlock { kind, read_from })
                })
                .collect();

            Ok(TrackRead {
                file: TrackFile {
                    path: path.to_path_buf(),
                    format,
                    tags,
                },
                props,
                blocks,
                has_cover,
            })
        })
    }

    /// Write the tags of `file` back to disk.
    ///
    /// [`TagMap`] is text-only, so a naive "rebuild the tag from the map" write
    /// destroys everything it cannot express: embedded artwork, DJ cue points
    /// and loops, ratings, ReplayGain. Both paths below are written to preserve
    /// that data.
    ///
    /// ID3v2-carrying formats (MP3, AAC, AIFF, WAV) get special handling because
    /// lofty's *generic* [`Tag`] does not even surface frames like `PRIV`/`GEOB`
    /// when reading, so round-tripping through it silently drops them — and
    /// AIFF/WAV are exactly where Serato writes DJ cue points. For those we edit
    /// the concrete tag; other formats round-trip through the generic one.
    ///
    /// Only [`plan::Executor`](crate::plan::Executor) is allowed to call this —
    /// see the crate-level invariant.
    pub fn write(file: &TrackFile) -> Result<(), TagIoError> {
        guarded(&file.path, || {
            if is_matroska(&file.path)? {
                return crate::matroska::write::write_fields(&file.path, &file.tags);
            }
            // A failed write leaves the file as it was, the steps that prepare
            // it for the writer included (#955).
            put_back_on_error(&file.path, || {
                ogg_safe_write(&file.path, || {
                    ensure_audio_after_tags(&file.path)?;
                    ensure_mp4_layout_the_writer_keeps(&file.path)?;
                    ensure_nothing_before_id3v2(&file.path)?;
                    ensure_ape_tag_header_where_the_write_expects_it(&file.path)?;
                    ensure_ape_tag_clear_of_wavpack_blocks(&file.path)?;
                    ensure_no_id3v1_inside_an_ape_marker(&file.path)?;
                    pad_ape_tag_misread_as_id3v1(&file.path)?;
                    // Guard the year before touching the file. It is written as a timestamp
                    // (ID3v2.4 TDRC / Vorbis DATE / MP4 ©day) whose year MUST be exactly 4
                    // digits; lofty accepts a shorter one like "222" on write but then
                    // rejects it on the next READ — poisoning the file so it can no longer
                    // be listed or edited. Reject it here, leaving the file untouched, so no
                    // plan source (edits, transforms, import) can ever corrupt a file.
                    //
                    // That is about a new value (#709). One the file already states, free
                    // text like `May 1999` where the format allows it, stays as it is: a
                    // write that does not touch it has no business refusing the file.
                    if let Some(year) = file.tags.get(&TagField::Year) {
                        if !is_writable_year(year)
                            && TagEngine::read(&file.path)?.tags.get(&TagField::Year) != Some(year)
                        {
                            return Err(TagIoError::Malformed(format!(
                                "invalid year {year:?}: a year must be 4 digits (e.g. 1996)"
                            )));
                        }
                    }
                    // The rating the same way (#654): the backend drops a rating it cannot
                    // parse instead of reporting it, so a `5` typed into the field deleted
                    // the file's rating.
                    let tag_type = file
                        .format
                        .primary_tag_type()
                        .ok_or_else(|| matroska_not_writable(&file.path))?;
                    for (field, value) in &file.tags {
                        if item_key_for(field, tag_type) == Some(ItemKey::Popularimeter)
                            && !is_writable_rating(value)
                        {
                            return Err(TagIoError::Malformed(format!(
                    "invalid rating {value:?}: a rating is written as email|stars|plays, with 1 to 5 stars (e.g. rater@example.com|4|0)"
                )));
                        }
                    }
                    drop_id3v2_extended_header(&file.path)?;
                    if file.format.uses_id3v2() {
                        write_id3v2(&file.path, backend_file_type(file.format)?, &file.tags)?;
                    } else {
                        write_generic(file)?;
                    }
                    // A write the writer reports as done must leave a file the
                    // app reads again (#957): an MP3 found past junk at its
                    // start can stop reading once a tag goes in front. The
                    // error puts the bytes back.
                    if let Err(error) = TagEngine::read(&file.path) {
                        return Err(TagIoError::Malformed(format!(
                            "{} was not written: the write would have left it unreadable ({error})",
                            file.path.display()
                        )));
                    }
                    Ok(())
                })
            })
        })
    }

    /// Read the track's playback duration from its audio properties. Returns
    /// `Duration::ZERO` when the backend can't determine it. Used by the preview
    /// player for the seek bar / total time.
    pub fn read_duration(path: &Path) -> Result<std::time::Duration, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                let secs = crate::matroska::read_without_fields(path)?
                    .duration_secs
                    .unwrap_or(0.0);
                return Ok(std::time::Duration::from_secs_f64(secs));
            }
            let tagged = probe_file(path)?;
            Ok(tagged.properties().duration())
        })
    }

    /// Read the technical audio properties from one probe (#40): duration and
    /// bitrate, the two the duplicate view needs beyond file size, plus sample
    /// rate and channel count for the `%_samplerate%` / `%_channels%` mask
    /// placeholders (#147). One probe, so a mask asking for several of them
    /// costs no more than asking for one.
    pub fn read_audio_props(path: &Path) -> Result<AudioProps, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(matroska_props(&crate::matroska::read_without_fields(path)?));
            }
            let tagged = probe_file(path)?;
            let props = tagged.properties();
            Ok(AudioProps {
                duration_secs: props.duration().as_secs(),
                bitrate_kbps: props.audio_bitrate(),
                sample_rate_hz: props.sample_rate(),
                channels: props.channels(),
            })
        })
    }

    /// Which ID3v2 revision this file's ID3v2 block is written in (#47), or
    /// `None` when it has no ID3v2 block.
    ///
    /// A deliberate second read of one file, not part of the listing: see
    /// [`Id3v2Revision`] for the measurement that put it here. Ask for it where
    /// it is actionable — a file in front of you, a conversion about to run —
    /// never per row of a library.
    pub fn id3v2_revision(path: &Path) -> Result<Option<Id3v2Revision>, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(None);
            }
            // An MP3's or an AAC's leading tag states its revision in its header.
            if let Some(revision) = leading_id3v2_revision(path)? {
                return Ok(Some(revision));
            }
            let Some(container) = container_of(path)? else {
                return Ok(None);
            };
            Ok(read_id3v2(path, container, custom_item_options())?
                .map(|tag| Id3v2Revision::from_lofty(tag.original_version())))
        })
    }

    /// The file's ID3v2 block as bytes, so undo can put it back frame for
    /// frame (#206). `None` for a file with no ID3v2 block, and for every other
    /// kind of block.
    ///
    /// A rebuild from [`TagBlockContent`] cannot carry a frame the model has no
    /// field for — a cue point, a rating — and a removal or a conversion
    /// destroys the block before anything can re-read it, so the bytes are the
    /// only way back. ID3v2 alone because that is where those frames live on the
    /// containers people tag, and it is the block #52 is about.
    ///
    /// Pictures are stripped: they already travel beside this as
    /// [`TagBlockContent::covers`], and leaving them in would make an
    /// artwork-heavy selection pay for its covers twice — once here and once
    /// there. [`restore_id3v2_bytes`](Self::restore_id3v2_bytes) puts them back.
    ///
    /// Where the backend only reads an ID3v2 block (FLAC, Musepack, Monkey's Audio),
    /// these are the bytes of the file, pictures included: nothing else can write the
    /// block there (#1086).
    pub fn dump_id3v2(path: &Path) -> Result<Option<Vec<u8>>, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(None);
            }
            let Some(container) = container_of(path)? else {
                return Ok(None);
            };
            if has_read_only_id3v2(container) {
                return raw_id3v2_block(path, container);
            }
            let Some(mut tag) = read_id3v2(path, container, custom_item_options())? else {
                return Ok(None);
            };
            // The backend skips the pictures inside a chapter frame too when it
            // skips pictures, and those stay in the block (#1022). Only a tag
            // with chapter frames pays for reading the pictures.
            if (&tag)
                .into_iter()
                .any(|frame| matches!(frame, Frame::Chapter(_) | Frame::TableOfContents(_)))
            {
                let Some(full) = read_id3v2(path, container, tag_only_options())? else {
                    return Ok(None);
                };
                tag = full;
            }
            tag.retain(|frame| !matches!(frame, Frame::Picture(_)));
            let mut bytes = Vec::new();
            flagged_as_written(&tag).dump_to(&mut bytes, write_options())?;
            Ok(Some(bytes))
        })
    }

    /// Put back a block [`dump_id3v2`](Self::dump_id3v2) took, with `covers` as
    /// its pictures (#206).
    ///
    /// The backend can write an ID3v2 chunk out but has no public way to read
    /// one back, so the bytes are handed to it as what they already are: an
    /// ID3v2 chunk followed by MPEG frames IS an MP3, and reading that back
    /// gives every frame — binary ones included — without this module having to
    /// understand any of them. The silent frames exist only to make the parse
    /// succeed and are never written anywhere.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn restore_id3v2_bytes(
        path: &Path,
        bytes: &[u8],
        covers: &[CoverArt],
        revision: Option<Id3v2Revision>,
    ) -> Result<(), TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Err(matroska_not_writable(path));
            }
            if let Some(container) = container_of(path)?.filter(|it| has_read_only_id3v2(*it)) {
                return safe_write(path, || {
                    // Before the removal the file can have been one of another kind: a
                    // Musepack stream without a signature reads as MP3 after a tag. The
                    // block then has no pictures (#1086).
                    let block = parse_id3v2_block(bytes).filter(|tag| {
                        let mut frames = tag.into_iter();
                        !covers.is_empty() && !frames.any(|it| matches!(it, Frame::Picture(_)))
                    });
                    let Some(mut tag) = block else {
                        return put_id3v2_in_front(path, container, bytes);
                    };
                    keep_timestamp_text(&mut tag, bytes);
                    keep_links(&mut tag, bytes);
                    for cover in covers {
                        tag.insert_picture(picture_from_cover(cover));
                    }
                    let options = match revision {
                        Some(revision) => write_options().use_id3v23(revision == Id3v2Revision::V3),
                        None => id3_write_options(),
                    };
                    put_id3v2_in_front(path, container, &id3v2_bytes(&tag, options)?)
                });
            }
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                // The tag's own pictures are `covers`, whatever the block holds.
                let mut tag = parse_id3v2_block(bytes).ok_or_else(|| {
                    TagIoError::UnsupportedFormat(
                        "the journaled ID3v2 block did not parse".to_string(),
                    )
                })?;
                tag.retain(|frame| !matches!(frame, Frame::Picture(_)));
                // The parse just now trims a timestamp the same way a file read does;
                // the bytes still hold its text (#504).
                keep_timestamp_text(&mut tag, bytes);
                // So are its links (#1010).
                keep_links(&mut tag, bytes);
                for cover in covers {
                    tag.insert_picture(picture_from_cover(cover));
                }
                let options = match revision {
                    Some(revision) => write_options().use_id3v23(revision == Id3v2Revision::V3),
                    None => id3_write_options(),
                };
                match container_of(path)? {
                    Some(container) => save_id3v2_tag_with(path, container, &tag, options)?,
                    None => tag.save_to_path(path, options)?,
                }
                Ok(())
            })
        })
    }

    /// The file's Vorbis comment block as bytes, so undo can put it back
    /// comment for comment (#669): the vendor string and every comment in the
    /// order the file holds them, provenance included, laid out as a Vorbis
    /// comment packet. `None` for a file with no such block.
    ///
    /// Pictures are left out, as in [`dump_id3v2`](Self::dump_id3v2): they
    /// travel beside this as [`TagBlockContent::covers`].
    pub fn dump_vorbis(path: &Path) -> Result<Option<Vec<u8>>, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(None);
            }
            let Some(container) = container_of(path)? else {
                return Ok(None);
            };
            // As the file spells them: no number parsed, no name folded.
            let options = custom_item_options().implicit_conversions(false);
            Ok(read_vorbis(path, container, options)?.map(|tag| vorbis_comment_packet(&tag)))
        })
    }

    /// The Matroska tag block of the file as bytes (#1024): its `Info`
    /// `Title` and its `Tags` element, as the file holds them, for an undo to
    /// put back with [`TagEngine::restore_matroska_bytes`]. `None` for a file
    /// that is not a Matroska file or has neither.
    pub fn dump_matroska(path: &Path) -> Result<Option<Vec<u8>>, TagIoError> {
        guarded(path, || {
            if !is_matroska(path)? {
                return Ok(None);
            }
            crate::matroska::write::dump(path)
        })
    }

    /// Put back a Matroska tag block that [`TagEngine::dump_matroska`] took.
    pub fn restore_matroska_bytes(path: &Path, bytes: &[u8]) -> Result<(), TagIoError> {
        guarded(path, || {
            if !is_matroska(path)? {
                return Err(TagIoError::UnsupportedFormat(format!(
                    "{} is not an MKA file",
                    path.display()
                )));
            }
            crate::matroska::write::restore(path, bytes)
        })
    }

    /// Put back a block [`dump_vorbis`](Self::dump_vorbis) took, with `covers`
    /// as its pictures (#669).
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn restore_vorbis_bytes(
        path: &Path,
        bytes: &[u8],
        covers: &[CoverArt],
    ) -> Result<(), TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Err(matroska_not_writable(path));
            }
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                let mut tag = vorbis_comments_from_packet(bytes).ok_or_else(|| {
                    TagIoError::UnsupportedFormat(
                        "the journaled Vorbis comment block did not parse".to_string(),
                    )
                })?;
                for cover in covers {
                    let picture = picture_from_cover(cover);
                    let information =
                        PictureInformation::from_picture(&picture).unwrap_or_default();
                    tag.insert_picture(picture, Some(information)).ok();
                }
                tag.save_to_path(path, write_options())?;
                Ok(())
            })
        })
    }

    /// Rewrite the file's ID3v2 block at `revision`, keeping every frame it
    /// holds (#205). `false` when the file carries no ID3v2 block.
    ///
    /// Deliberately not a rebuild from the model's own view of the block, which
    /// is what [`write_block`](Self::write_block) does: that view does not
    /// surface a binary frame at all, so rebuilding would drop the cue points,
    /// ratings and ReplayGain data that #52 exists to protect. Changing 2.3 to
    /// 2.4 is meant to change the header, not to empty the tag — so this is the
    /// concrete path, the same one an ordinary write uses.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    /// The items `field` is stored as when they read as `value` but a write of
    /// `value` would not give them back (#853): one item holding the
    /// multi-value separator, which a write splits into several. `None` in every
    /// ordinary case, where writing `value` puts back what is there, and for a
    /// file whose tag is written as ID3v2.
    pub fn stored_items_lost_on_write(
        path: &Path,
        field: &TagField,
        value: &str,
    ) -> Result<Option<Vec<String>>, TagIoError> {
        let separator = multi_value_separator();
        if !field.is_multi_value() || !value.contains(separator.as_str()) {
            return Ok(None);
        }
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(None);
            }
            let tagged = probe_file(path)?;
            if AudioFormat::from_lofty(tagged.file_type())?.uses_id3v2() {
                return Ok(None);
            }
            let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
                return Ok(None);
            };
            let Some(key) = item_key_for(field, tag.tag_type()) else {
                return Ok(None);
            };
            let items: Vec<String> = tag
                .items()
                .filter(|item| item.key() == key)
                .filter_map(|item| item.value().text().map(str::to_string))
                .collect();
            if items.is_empty()
                || items.join(&separator) != value
                || split_multi_value(value) == items
            {
                return Ok(None);
            }
            Ok(Some(items))
        })
    }

    /// Write `field` as exactly `items`, one stored value each, leaving the rest
    /// of the tag as an ordinary write would (#853). What
    /// [`TagEngine::stored_items_lost_on_write`] found is put back with this.
    /// Returns whether it wrote: a file whose tag is written as ID3v2, or that
    /// no longer holds the field, is left alone.
    pub fn write_stored_items(
        path: &Path,
        field: &TagField,
        items: &[String],
    ) -> Result<bool, TagIoError> {
        let file = TagEngine::read(path)?;
        if file.format.uses_id3v2()
            || file.format == AudioFormat::Matroska
            || !file.tags.contains_key(field)
        {
            return Ok(false);
        }
        guarded(path, || {
            safe_write(path, || {
                ensure_mp4_layout_the_writer_keeps(path)?;
                write_generic_with(&file, Some((field, items)))
            })
        })?;
        Ok(true)
    }

    pub fn set_id3v2_revision(path: &Path, revision: Id3v2Revision) -> Result<bool, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Err(matroska_not_writable(path));
            }
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                let Some(container) = container_of(path)? else {
                    return Ok(false);
                };
                // With the pictures: what is read here is what gets written back, and a
                // read without them saved a tag without them (#607).
                let Some(tag) = read_id3v2(path, container, tag_only_options())? else {
                    return Ok(false);
                };
                save_id3v2_tag_with(
                    path,
                    container,
                    &tag,
                    write_options().use_id3v23(revision == Id3v2Revision::V3),
                )?;
                Ok(true)
            })
        })
    }

    /// Whether the file's ID3v2 tag holds Latin-1 text the chosen code page reads
    /// as something else (#698), which
    /// [`id3v2_text_to_unicode`](Self::id3v2_text_to_unicode) would rewrite.
    pub fn has_legacy_id3v2_text(path: &Path) -> Result<bool, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(false);
            }
            let Some(page) = legacy_code_page() else {
                return Ok(false);
            };
            let Some(container) = container_of(path)? else {
                return Ok(false);
            };
            let Some(mut tag) = parse_id3v2(path, container, custom_item_options())? else {
                return Ok(false);
            };
            Ok(!decode_latin1_frames(&mut tag, page, false).is_empty())
        })
    }

    /// Whether the file has an ID3v1 tag but no ID3v2 one, with text in that tag
    /// the chosen code page reads as something else (#698). ID3v1 cannot hold
    /// Unicode, so such a file gets an ID3v2 tag to hold its text.
    pub fn has_legacy_id3v1_text_only(path: &Path) -> Result<bool, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(false);
            }
            let Some(page) = legacy_code_page() else {
                return Ok(false);
            };
            let tagged = probe_file(path)?;
            if tagged.tag(TagType::Id3v2).is_some() {
                return Ok(false);
            }
            let Some(tag) = tagged.tag(TagType::Id3v1) else {
                return Ok(false);
            };
            Ok(tag_to_map(tag)
                .values()
                .any(|value| in_code_page(value, page).is_some()))
        })
    }

    /// Rewrite the Latin-1 text of the file's ID3v2 tag in Unicode, as the chosen
    /// code page reads it (#698). Everything else in the tag, the revision included,
    /// stays as it is. Answers whether the file had such a tag to rewrite.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn id3v2_text_to_unicode(path: &Path) -> Result<bool, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Err(matroska_not_writable(path));
            }
            let Some(page) = legacy_code_page() else {
                return Ok(false);
            };
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                let Some(container) = container_of(path)? else {
                    return Ok(false);
                };
                let Some(mut tag) = read_id3v2(path, container, tag_only_options())? else {
                    return Ok(false);
                };
                decode_latin1_frames(&mut tag, page, true);
                let v23 = Id3v2Revision::from_lofty(tag.original_version()) == Id3v2Revision::V3;
                save_id3v2_tag_with(path, container, &tag, write_options().use_id3v23(v23))?;
                Ok(true)
            })
        })
    }

    /// What one of the file's tag blocks holds, as a snapshot undo can rebuild
    /// it from (#47). `None` when the file carries no block of that kind.
    ///
    /// Taken from the generic representation of that block, which is where the
    /// backend surfaces every item it has a key for, plus the pictures. What it
    /// does *not* surface — a format-specific item, a binary frame — is the
    /// difference [`TagBlockContent::exact`] warns about.
    pub fn read_block(
        path: &Path,
        kind: TagBlockKind,
    ) -> Result<Option<TagBlockContent>, TagIoError> {
        guarded(path, || {
            // The Matroska kind is in Matroska files only, and those hold no
            // other kind (#1023).
            if is_matroska(path)? {
                if kind != TagBlockKind::Matroska {
                    return Ok(None);
                }
                let file = crate::matroska::read(path)?;
                if !file.has_tag_block() {
                    return Ok(None);
                }
                let mut tags = TagMap::new();
                for (field, value) in file.fields() {
                    insert_read_value(&mut tags, field, false, value);
                }
                let covers = file.covers(path)?;
                return Ok(Some(TagBlockContent { tags, covers }));
            }
            let Some(tag_type) = kind.to_tag_type() else {
                return Ok(None);
            };
            let tagged = probe_file(path)?;
            let Some(tag) = tagged.tag(tag_type) else {
                return Ok(None);
            };
            // An APE tag's pictures never reach the generic tag (#608).
            let covers = if tag_type == TagType::Ape {
                read_ape_pictures(path, tagged.file_type())?
                    .iter()
                    .map(cover_from_picture)
                    .collect()
            } else {
                tag.pictures().iter().map(cover_from_picture).collect()
            };
            // The custom fields too (#616): without them a conversion wrote a
            // block without them and removed the one that had them.
            let tag =
                tag_in_code_page(path, tagged.file_type(), tag.clone(), custom_item_options());
            // The comments of an AIFF's COMT chunks, which the read shows (#1029).
            let tag = with_aiff_comments(path, tagged.file_type(), tag);
            let mut tags = tag_to_map(&tag);
            insert_concrete_items(path, tagged.file_type(), tag, &mut tags)?;
            if tag_type == TagType::Id3v1 {
                decode_id3v1_values(&mut tags);
            }
            Ok(Some(TagBlockContent { tags, covers }))
        })
    }

    /// Remove one tag block, leaving every other block in the file alone (#47).
    ///
    /// Not `remove_from_path`: on this backend that opens the file for reading
    /// only and then cannot shorten it, so the block survives — the same trap
    /// #194's ID3v1 removal hit. A handle we open for writing is the same code
    /// path with a file it can actually write.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn remove_block(path: &Path, kind: TagBlockKind) -> Result<(), TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                if kind != TagBlockKind::Matroska {
                    return Err(matroska_not_writable(path));
                }
                return crate::matroska::write::remove(path);
            }
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                // An AIFF's or a WAV's ID3v2 is a chunk this module writes itself
                // (#358, #505); taking it out goes the same way.
                if kind == TagBlockKind::Id3v2
                    && matches!(container_of(path)?, Some(FileType::Aiff | FileType::Wav))
                    && write_iff_id3(path, None)?
                {
                    return Ok(());
                }
                // An ID3v1 tag goes without the Lyrics3 block in front of it
                // (#1029), see [`remove_id3v1`].
                if kind == TagBlockKind::Id3v1 {
                    return remove_id3v1(path);
                }
                let mut handle = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)?;
                backend_tag_type(kind)?.remove_from(&mut handle, write_options())?;
                Ok(())
            })
        })
    }

    /// The language and description of the `USLT` frame the file's lyrics
    /// field shows (#1034), or `None` when the file has no such frame or no
    /// ID3v2 tag. The model holds the text alone, so a batch that changes the
    /// lyrics takes these before its write, and undo puts the text back in
    /// that frame with [`put_lyrics_frame`](Self::put_lyrics_frame).
    pub fn lyrics_frame(path: &Path) -> Result<Option<(Lang, String)>, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(None);
            }
            let Some(container) = container_of(path)? else {
                return Ok(None);
            };
            let Some(mut tag) = parse_id3v2(path, container, custom_item_options())? else {
                return Ok(None);
            };
            // A Latin-1 description as the model reads it, in the chosen code
            // page (#698): undo writes it back in Unicode.
            if let Some(page) = legacy_code_page() {
                decode_latin1_frames(&mut tag, page, false);
            }
            Ok(tag
                .unsync_text()
                .last()
                .map(|lyrics| (lyrics.language, lyrics.description.to_string())))
        })
    }

    /// Put `text` back in a `USLT` frame of `language` and `description`, as
    /// [`lyrics_frame`](Self::lyrics_frame) gave them, when the file has no
    /// such frame now (#1034). Undo of a write that cleared the lyrics calls
    /// this before it restores the old value: the restoring write puts the
    /// text in the frame the field shows, which is this one again, and not in
    /// the frame of another language that the clear left. Nothing is written
    /// when the frame is there, which the restoring write then fills.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn put_lyrics_frame(
        path: &Path,
        language: Lang,
        description: &str,
        text: &str,
    ) -> Result<bool, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                return Ok(false);
            }
            let Some(container) = container_of(path)? else {
                return Ok(false);
            };
            // Three zero bytes and the like are read but not written (#952):
            // every write states them as `XXX`, and so does this one.
            let language = if language.iter().all(u8::is_ascii_alphabetic) {
                language
            } else {
                *b"XXX"
            };
            if let Some(mut tag) = parse_id3v2(path, container, custom_item_options())? {
                if let Some(page) = legacy_code_page() {
                    decode_latin1_frames(&mut tag, page, false);
                }
                if tag
                    .unsync_text()
                    .any(|lyrics| lyrics.language == language && lyrics.description == description)
                {
                    return Ok(false);
                }
            }
            put_back_on_error(path, || {
                add_lyrics_frame(path, container, language, description, text)
            })?;
            Ok(true)
        })
    }

    /// The ID3v1 tag at the end of `path`, its 128 bytes, or `None` when the
    /// file has none (#1030). Taken before a write that changes the fields
    /// ID3v1 holds, so undo can put the tag back with
    /// [`put_back_id3v1`](Self::put_back_id3v1). Not through the tag library,
    /// so not [`guarded`]: a batch takes it for every file it writes.
    pub fn id3v1_tag(path: &Path) -> Result<Option<Vec<u8>>, TagIoError> {
        use std::io::{Read, Seek, SeekFrom};
        if !has_id3v1(path)? {
            return Ok(None);
        }
        let mut file = std::fs::File::open(path)?;
        let mut tag = vec![0u8; 128];
        file.seek(SeekFrom::End(-128))?;
        file.read_exact(&mut tag)?;
        Ok(Some(tag))
    }

    /// Add `tag`, an ID3v1 tag as [`id3v1_tag`](Self::id3v1_tag) gave it, to
    /// the end of `path` when the file has no ID3v1 tag now (#1030). A write
    /// that leaves ID3v1 no field removes the tag, and the writes that restore
    /// the old values keep an ID3v1 tag in step but never add one, so the undo
    /// of such a write lost the tag. Nothing is added when the file has an
    /// ID3v1 tag or `tag` is not one. A failure in any step leaves the file as it
    /// was (#1084).
    ///
    /// The tag goes back after those writes, as it was: before them, a file
    /// whose ID3v2 tag the write left with no names was read from it, so a
    /// value only ID3v1 held went into the ID3v2 tag, and each of them kept it
    /// in step with how the model spells a value. `kept` are the fields the
    /// undo left as they are now; those take their current value, the way a
    /// write keeps ID3v1 in step. That is done also when an earlier attempt
    /// already put the tag back, so a retry after a failure finishes it.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn put_back_id3v1(path: &Path, tag: &[u8], kept: &[TagField]) -> Result<(), TagIoError> {
        if tag.len() != 128 || &tag[..3] != b"TAG" {
            return Ok(());
        }
        // No write keeps the tag in step in the other formats.
        let container = guarded(path, || container_of(path))?;
        let kept = match container {
            Some(FileType::Mpeg | FileType::Aac) => kept,
            _ => &[],
        };
        if has_id3v1(path)? && kept.is_empty() {
            return Ok(());
        }
        put_back_on_error(path, || Self::add_id3v1(path, tag, kept))
    }

    /// Put `tag` back as the ID3v1 tag of `path`, once the fields that a batch wrote have
    /// their old values again (#1087). Each write of a field gives the ID3v1 tag the
    /// values of the ID3v2 tag, in every field, so the tag lost its own. A write also
    /// removes one that has no value left. Nothing in the formats where no write keeps
    /// the tag in step.
    ///
    /// `known` is what [`id3v1_fields_of_id3v2`](Self::id3v1_fields_of_id3v2) gave before
    /// the batch and after it. Where the ID3v2 tag says something else now in a field that
    /// is not one of `restored`, that field was edited later, and its value goes into the
    /// ID3v1 tag the way a write puts it there. Any other one of `kept`, the fields of the
    /// batch that the undo left, stays as it is in the ID3v1 tag now.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn put_back_changed_id3v1<'a>(
        path: &Path,
        tag: &[u8],
        known: &[Option<&TagMap>],
        restored: impl Iterator<Item = &'a TagField>,
        kept: &[TagField],
    ) -> Result<(), TagIoError> {
        let container = guarded(path, || container_of(path))?;
        let Some(container @ (FileType::Mpeg | FileType::Aac)) = container else {
            return Ok(());
        };
        if tag.len() != 128 || !tag.starts_with(b"TAG") {
            return Ok(());
        }
        let restored: Vec<&TagField> = restored.collect();
        let current = Self::id3v1_fields_of_id3v2(path, false)?;
        let (mut newer, mut as_it_is) = (Vec::new(), Vec::new());
        for (field, _) in &ID3V1_FIELDS {
            if restored.contains(&field) {
                continue;
            }
            let mut known = known.iter().flatten();
            if !known.any(|known| known.get(field) == current.get(field)) {
                newer.push(field.clone());
            } else if kept.contains(field) {
                as_it_is.push(field.clone());
            }
        }
        let now = Self::id3v1_tag(path)?;
        let tag = match &now {
            Some(now) => with_id3v1_fields(tag, now, &as_it_is),
            None => tag.to_vec(),
        };
        if let Some(now) = now.as_ref().filter(|_| newer.is_empty()) {
            if *now == tag {
                return Ok(());
            }
            return replace_id3v1(path, &tag).inspect_err(|_| {
                let _ = replace_id3v1(path, now);
            });
        }
        // These come from the ID3v2 tag and not from a read of the file, which can take
        // them from the ID3v1 tag that goes back here. A field that is empty now is one
        // the model cleared, which `sync_id3v1` reads off `before`.
        let mut tags = Self::id3v1_fields_of_id3v2(path, true)?;
        tags.retain(|field, value| newer.contains(field) && !value.is_empty());
        let before: TagMap = newer
            .iter()
            .filter(|field| !tags.contains_key(field))
            .map(|field| (field.clone(), "cleared".to_string()))
            .collect();
        put_back_on_error(path, || {
            match now {
                Some(_) => replace_id3v1(path, &tag)?,
                None => Self::add_id3v1(path, &tag, &[])?,
            }
            if newer.is_empty() {
                return Ok(());
            }
            guarded(path, || sync_id3v1(path, container, &tags, &before))?;
            // The backend writes the whole tag, and spells the other fields its own way.
            match Self::id3v1_tag(path)? {
                Some(synced) => replace_id3v1(path, &with_id3v1_fields(&tag, &synced, &newer)),
                None => Ok(()),
            }
        })
    }

    /// What the ID3v2 tag of `path` says in the fields that ID3v1 has (#1087). Its Latin-1
    /// text is read in the chosen code page only when `in_code_page` asks for it: to
    /// compare two of these, another choice must not make a difference. Nothing for a
    /// file with no ID3v2 tag.
    pub fn id3v1_fields_of_id3v2(path: &Path, in_code_page: bool) -> Result<TagMap, TagIoError> {
        guarded(path, || {
            let Some(container) = container_of(path)? else {
                return Ok(TagMap::new());
            };
            let Some(mut tag) = read_id3v2(path, container, custom_item_options())? else {
                return Ok(TagMap::new());
            };
            if let Some(page) = legacy_code_page().filter(|_| in_code_page) {
                decode_latin1_frames(&mut tag, page, false);
            }
            let mut fields = tag_to_map(&Tag::from(tag));
            split_unparsed_number_pair(&mut fields, &TagField::TrackNumber, &TagField::TrackTotal);
            fields.retain(|field, _| ID3V1_FIELDS.iter().any(|(own, _)| own == field));
            Ok(fields)
        })
    }

    /// The older tags of `path` that a write of its fields keeps in step with the ID3v2
    /// tag, each as its bytes: the ID3v1 tag ([`id3v1_tag`](Self::id3v1_tag)), and one of
    /// the tags of [`second_tag`] (#1088).
    pub fn older_tags(path: &Path) -> Result<Vec<(TagBlockKind, Vec<u8>)>, TagIoError> {
        let mut tags = Vec::new();
        for kind in OLDER_KINDS {
            // One that cannot be read must not hide the others.
            if let Ok(Some(tag)) = Self::older_tag(path, kind) {
                tags.push((kind, tag));
            }
        }
        // An APE tag is a second one only in an MP3.
        let is_ape = |(kind, _): &(TagBlockKind, Vec<u8>)| *kind == TagBlockKind::Ape;
        if tags.iter().any(is_ape) && guarded(path, || container_of(path))? != Some(FileType::Mpeg)
        {
            tags.retain(|tag| !is_ape(tag));
        }
        Ok(tags)
    }

    /// The bytes of the older tag of `kind` in `path`, see
    /// [`older_tags`](Self::older_tags).
    pub fn older_tag(path: &Path, kind: TagBlockKind) -> Result<Option<Vec<u8>>, TagIoError> {
        if kind == TagBlockKind::Id3v1 {
            return Self::id3v1_tag(path);
        }
        Ok(second_tag::read(&mut std::fs::File::open(path)?, kind)?)
    }

    /// The older tag `tag` without its pictures, which stay in the file when a write changes
    /// only fields: a history of a whole library must not hold a copy of each.
    /// [`put_back_older_tag`](Self::put_back_older_tag) takes them from the file.
    pub fn older_tag_without_pictures(kind: TagBlockKind, tag: &[u8]) -> Vec<u8> {
        second_tag::without_pictures(tag, kind)
    }

    /// Whether the older tag of `kind` in `path` is `tag`, with or without its pictures.
    /// `None` when the file has no such tag.
    pub fn is_older_tag(
        path: &Path,
        kind: TagBlockKind,
        tag: &[u8],
    ) -> Result<Option<bool>, TagIoError> {
        let now = Self::older_tag(path, kind)?;
        let short = |tag: &[u8]| second_tag::without_pictures(tag, kind);
        Ok(now.map(|now| now == tag || short(&now) == short(tag)))
    }

    /// What the ID3v2 tag of `path` says, to compare it with a later state: in the fields
    /// that ID3v1 has ([`id3v1_fields_of_id3v2`](Self::id3v1_fields_of_id3v2)), and in all
    /// for the other kinds, because another program can add an item to these (#1088). Of a
    /// long value there is only a digest.
    pub fn id3v2_fields_beside(path: &Path, kind: TagBlockKind) -> Result<TagMap, TagIoError> {
        if kind == TagBlockKind::Id3v1 {
            return Self::id3v1_fields_of_id3v2(path, false);
        }
        let mut fields = guarded(path, || id3v2_fields(path, false))?;
        for value in fields.values_mut() {
            *value = to_compare(value);
        }
        Ok(fields)
    }

    /// Take out of `tags`, read from `path`, what neither its ID3v2 tag says nor `known`,
    /// when the file reads from its tag of `kind`: the fields that are there only for that.
    pub fn retain_id3v2_fields(
        path: &Path,
        kind: TagBlockKind,
        tags: &mut TagMap,
        known: &TagMap,
    ) -> Result<(), TagIoError> {
        let blocks = Self::read_with_props(path)?.blocks;
        if !blocks
            .iter()
            .any(|block| block.kind == kind && block.read_from)
        {
            return Ok(());
        }
        // In the chosen code page, as `tags` are read.
        let own = guarded(path, || id3v2_fields(path, true))?;
        tags.retain(|field, _| {
            [&own, known]
                .iter()
                .any(|map| value_in(map, field).is_some())
        });
        Ok(())
    }

    /// The older tag `tag` with what was changed in it after a batch, in the fields that
    /// are not `written` by the batch (#1087, #1088). `left` is the tag as the batch left
    /// it, with the fields of the ID3v2 tag beside it, and `now` is the tag as it is in the
    /// file at `path`.
    pub fn with_later_values(
        path: &Path,
        kind: TagBlockKind,
        tag: &[u8],
        left: (&[u8], &TagMap),
        now: &[u8],
        written: &[&TagField],
    ) -> Vec<u8> {
        let (left, left_fields) = left;
        let now = &second_tag::without_pictures(now, kind)[..];
        if now == left {
            return tag.to_vec();
        }
        if kind == TagBlockKind::Id3v1 {
            let stated = Self::id3v1_fields_of_id3v2(path, false).unwrap_or_default();
            let mut later = later_id3v1_fields(left, now, &stated);
            later.retain(|field| !written.contains(&field));
            return with_id3v1_fields(tag, now, &later);
        }
        let fields = Self::id3v2_fields_beside(path, kind).unwrap_or_default();
        let is_edited = |field: &TagField| value_in(&fields, field) != value_in(left_fields, field);
        // The words, as the items are read too.
        let stated = guarded(path, || id3v2_fields(path, true)).unwrap_or_default();
        with_later_items(kind, tag, left, now, (&stated, &is_edited), written)
            .unwrap_or_else(|| tag.to_vec())
    }

    /// Put `tag` back as the older tag of `path`, once the fields that a batch wrote have
    /// their old values again (#1088). For ID3v1 this is
    /// [`put_back_changed_id3v1`](Self::put_back_changed_id3v1), and the same is done for
    /// the other kinds: a field of the ID3v2 tag that is not one of `known`, nor of
    /// `restored`, was edited later, and its value goes into the tag.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn put_back_older_tag(
        path: &Path,
        kind: TagBlockKind,
        tag: &[u8],
        known: &[Option<&TagMap>],
        restored: &[&TagField],
        kept: &[TagField],
    ) -> Result<(), TagIoError> {
        if kind == TagBlockKind::Id3v1 {
            let restored = restored.iter().copied();
            return Self::put_back_changed_id3v1(path, tag, known, restored, kept);
        }
        let now = Self::older_tag(path, kind)?;
        let tag = second_tag::with_pictures(tag, now.as_deref().unwrap_or_default(), kind);
        let Some(tag) = &tag else {
            return Ok(());
        };
        let current = Self::id3v2_fields_beside(path, kind)?;
        let (mut newer, mut as_it_is) = (Vec::new(), Vec::new());
        for field in second_tag_fields(tag, kind) {
            if restored.iter().any(|own| is_same_field(own, &field)) {
                continue;
            }
            let is_kept = kept.iter().any(|own| is_same_field(own, &field));
            let value = value_in(&current, &field);
            let mut known = known.iter().flatten().peekable();
            // With nothing to compare to, the kept ones of the batch are the newer ones.
            let is_known = match known.peek() {
                Some(_) => known.any(|known| value_in(known, &field) == value),
                None => !is_kept,
            };
            if !is_known {
                newer.push(field);
            } else if is_kept {
                as_it_is.push(field);
            }
        }
        let tag = match &now {
            Some(now) => with_items_of(kind, tag, now, &as_it_is),
            None => Some(tag.to_vec()),
        };
        if newer.is_empty() && now == tag {
            return Ok(());
        }
        let decoded = guarded(path, || id3v2_fields(path, true))?;
        put_back_on_error(path, || {
            let Some(tag) = tag.as_ref().filter(|_| !newer.is_empty()) else {
                return replace_second_tag(path, kind, tag.as_deref());
            };
            // The backend writes one RIFF INFO list, and leaves a second one as it is.
            let items = second_tag::items(tag, kind).unwrap_or_default();
            let one = second_tag::build(tag, kind, &items.iter().collect::<Vec<_>>());
            replace_second_tag(path, kind, Some(&one.unwrap_or_else(|| tag.clone())))?;
            let (tags, before) = newer_values(kind, tag, &decoded, &newer);
            guarded(path, || match kind {
                TagBlockKind::Ape => sync_ape(path, FileType::Mpeg, &tags, &before),
                TagBlockKind::RiffInfo => sync_iff_text(path, FileType::Wav, &tags, &before),
                _ => sync_iff_text(path, FileType::Aiff, &tags, &before),
            })?;
            // The backend writes the whole tag, and spells the other items its own way.
            let synced = Self::older_tag(path, kind)?.unwrap_or_default();
            let tag = with_items_of(kind, tag, &synced, &newer);
            replace_second_tag(path, kind, tag.as_deref())
        })
    }

    /// Put the older tag `tag` back as it was, whatever the file has in its place (#1088).
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn restore_older_tag(
        path: &Path,
        kind: TagBlockKind,
        tag: &[u8],
    ) -> Result<(), TagIoError> {
        let now = Self::older_tag(path, kind)?;
        let tag = second_tag::with_pictures(tag, now.as_deref().unwrap_or_default(), kind);
        if tag.is_none() || now == tag {
            return Ok(());
        }
        put_back_on_error(path, || replace_second_tag(path, kind, tag.as_deref()))
    }

    /// The write of [`put_back_id3v1`](Self::put_back_id3v1).
    fn add_id3v1(path: &Path, tag: &[u8], kept: &[TagField]) -> Result<(), TagIoError> {
        use std::io::{Seek, SeekFrom, Write};
        if !has_id3v1(path)? {
            let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
            file.seek(SeekFrom::End(0))?;
            file.write_all(tag)?;
            file.sync_all()?;
        }
        if kept.is_empty() {
            return Ok(());
        }
        let current = Self::read(path)?;
        // A kept value is stated; a kept field that is empty now is one the
        // model cleared, which `sync_id3v1` reads off `before`.
        let (mut tags, mut before) = (TagMap::new(), TagMap::new());
        for field in kept {
            match current.tags.get(field).filter(|value| !value.is_empty()) {
                Some(value) => {
                    tags.insert(field.clone(), value.clone());
                }
                None => {
                    before.insert(field.clone(), "cleared".to_string());
                }
            }
        }
        guarded(path, || {
            let Some(container) = container_of(path)? else {
                return Ok(());
            };
            sync_id3v1(path, container, &tags, &before)
        })
    }

    /// Put an ID3v1 or APE block of an MP3 or AAC back as it was, after the writes that
    /// restore the fields (#1085). Each of them keeps these blocks in step with the
    /// ID3v2 tag, so a block with values of its own lost them. `tag` is the ID3v1 tag
    /// as [`id3v1_tag`](Self::id3v1_tag) gave it, where it was kept: it goes back byte
    /// for byte, in every format. In the other formats, and for the other kinds, no
    /// write does this, and nothing is written.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn put_back_older_block(
        path: &Path,
        kind: TagBlockKind,
        content: &TagBlockContent,
        tag: Option<&[u8]>,
    ) -> Result<(), TagIoError> {
        if !matches!(kind, TagBlockKind::Id3v1 | TagBlockKind::Ape) {
            return Ok(());
        }
        let tag = tag.filter(|tag| kind == TagBlockKind::Id3v1 && tag.len() == 128);
        let container = guarded(path, || container_of(path))?;
        if tag.is_none() && !matches!(container, Some(FileType::Mpeg | FileType::Aac)) {
            return Ok(());
        }
        let is_back = match tag {
            Some(tag) => Self::id3v1_tag(path)?.as_deref() == Some(tag),
            None => Self::read_block(path, kind)?.as_ref() == Some(content),
        };
        if is_back {
            return Ok(());
        }
        put_back_on_error(path, || {
            Self::remove_block(path, kind)?;
            let Some(tag) = tag else {
                return Self::write_block(path, kind, None, content);
            };
            Self::add_id3v1(path, tag, &[])
        })
    }

    /// Put a removed tag block back from its snapshot (#47) — the undo of
    /// [`remove_block`](Self::remove_block).
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn restore_block(
        path: &Path,
        kind: TagBlockKind,
        content: &TagBlockContent,
    ) -> Result<(), TagIoError> {
        guarded(path, || Self::write_block(path, kind, None, content))
    }

    /// Write one tag block of `kind`, replacing whatever block of that kind the
    /// file carries and leaving every other block alone (#205).
    ///
    /// `revision` chooses the ID3v2 revision for this write and is ignored for
    /// every other kind; `None` means the app-wide preference (#79), which is
    /// what an ordinary write and a restore both want. A conversion passes the
    /// revision the user picked, because "make this file's ID3v2 a 2.3" is the
    /// single most-asked-for case of #205 and the app-wide default is the wrong
    /// lever for one file.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn write_block(
        path: &Path,
        kind: TagBlockKind,
        revision: Option<Id3v2Revision>,
        content: &TagBlockContent,
    ) -> Result<(), TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                // The block's fields; its covers are #1025.
                if kind != TagBlockKind::Matroska {
                    return Err(matroska_not_writable(path));
                }
                return crate::matroska::write::write_fields(path, &content.tags);
            }
            ensure_room_for(path, &content.covers, || {
                let block = Self::read_block(path, kind)?;
                Ok(block.map(|it| it.covers).unwrap_or_default())
            })?;
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                let options = match (kind, revision) {
                    (TagBlockKind::Id3v2, Some(revision)) => {
                        write_options().use_id3v23(revision == Id3v2Revision::V3)
                    }
                    (TagBlockKind::Id3v2, None) => id3_write_options(),
                    _ => write_options(),
                };
                let tag_type = backend_tag_type(kind)?;
                let mut tag = tag_for_block(kind, tag_type, content);
                if kind == TagBlockKind::Id3v1 && Id3v1Tag::from(tag.clone()).is_empty() {
                    return write_empty_id3v1(path);
                }
                // The fields the generic tag cannot carry go onto the concrete one by
                // name (#616), the way an ordinary write puts them there.
                let named: Vec<(String, String)> = raw_custom_fields(&content.tags, tag_type)
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect();
                match kind {
                    TagBlockKind::Id3v2 => {
                        let mut id3 = Id3v2Tag::from(tag);
                        spell_id3v2_number_pairs(&mut id3, &content.tags);
                        for (name, value) in named {
                            id3.insert(Frame::UserText(ExtendedTextFrame::new(
                                TextEncoding::UTF8,
                                name,
                                value,
                            )));
                        }
                        order_frames(&mut id3, None);
                        order_pictures(&mut id3, &content.covers);
                        match container_of(path)? {
                            // Only the undo of a batch that has no bytes of the block.
                            Some(container) if has_read_only_id3v2(container) => {
                                let bytes = id3v2_bytes(&id3, options)?;
                                put_id3v2_in_front(path, container, &bytes)?;
                            }
                            Some(container) => save_id3v2_tag_with(path, container, &id3, options)?,
                            None => id3.save_to_path(path, options)?,
                        }
                    }
                    TagBlockKind::VorbisComments => {
                        // Carried by hand, as in [`save_with_custom_items`]: the
                        // conversion drops an image it cannot measure.
                        let pictures: Vec<Picture> = tag.pictures().to_vec();
                        while !tag.pictures().is_empty() {
                            tag.remove_picture(0);
                        }
                        let mut vorbis = vorbis_comments_from(tag);
                        for picture in pictures {
                            let information =
                                PictureInformation::from_picture(&picture).unwrap_or_default();
                            vorbis.insert_picture(picture, Some(information)).ok();
                        }
                        for (name, value) in named {
                            vorbis.push(name, value);
                        }
                        vorbis.save_to_path(path, options)?;
                    }
                    TagBlockKind::Ape => {
                        let mut ape = ApeTag::from(tag);
                        spell_ape_number_pairs(&mut ape, &content.tags);
                        for (name, value) in named {
                            if let Ok(item) = ApeItem::new(name, ItemValue::Text(value)) {
                                ape.insert(item);
                            }
                        }
                        ape.save_to_path(path, options)?;
                        // The APE tag carries its pictures as items of its own (#608).
                        if let Some(container) = container_of(path)? {
                            write_ape_pictures(path, container, &content.covers)?;
                        }
                    }
                    TagBlockKind::Mp4Ilst => {
                        let mut ilst = Ilst::from(tag);
                        for (name, value) in named {
                            ilst.insert(Atom::new(
                                AtomIdent::Freeform {
                                    mean: FREEFORM_MEAN.into(),
                                    name: name.into(),
                                },
                                AtomData::UTF8(value),
                            ));
                        }
                        // One integer tempo, as an ordinary write leaves it (#610),
                        // taken out in order (#618).
                        ilst.retain(|atom| atom.ident() != &MP4_TEMPO);
                        if let Some(bpm) = content.tags.get(&TagField::Bpm) {
                            ilst.insert(mp4_tempo_atom(bpm));
                        }
                        keep_unread_ilst_atoms(path, &mut ilst)?;
                        ilst.save_to_path(path, options)?;
                    }
                    // The backend reads an ID3v1 tag there, but does not write one, or not
                    // when an ID3v2 block is at the start of a WavPack file (#1086).
                    TagBlockKind::Id3v1
                        if matches!(
                            container_of(path)?,
                            Some(FileType::Mpc | FileType::WavPack)
                        ) =>
                    {
                        let mut bytes = Vec::new();
                        Id3v1Tag::from(tag).dump_to(&mut bytes, options)?;
                        remove_id3v1(path)?;
                        Self::add_id3v1(path, &bytes, &[])?;
                    }
                    _ => tag.save_to_path(path, options)?,
                }
                Ok(())
            })
        })
    }

    /// Every image the file carries (#56), in the order the tag holds them.
    pub fn read_covers(path: &Path) -> Result<Vec<CoverArt>, TagIoError> {
        guarded(path, || {
            if is_matroska(path)? {
                let file = crate::matroska::read_without_fields(path)?;
                return Ok(file.covers(path)?);
            }
            let tagged = probe_file(path)?;
            let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
                return Ok(Vec::new());
            };
            // An APE tag's pictures never reach the generic tag (#608).
            if tag.tag_type() == TagType::Ape {
                return Ok(read_ape_pictures(path, tagged.file_type())?
                    .iter()
                    .map(cover_from_picture)
                    .collect());
            }
            Ok(tag.pictures().iter().map(cover_from_picture).collect())
        })
    }

    /// The file's front cover (or the first embedded image if there's no
    /// explicit front cover), if any — "the cover" as the rest of the app means
    /// it, over the set [`read_covers`](Self::read_covers) returns.
    pub fn read_cover(path: &Path) -> Result<Option<CoverArt>, TagIoError> {
        guarded(path, || {
            let covers = Self::read_covers(path)?;
            Ok(covers
                .iter()
                .find(|cover| cover.kind == CoverKind::Front)
                .or_else(|| covers.first())
                .cloned())
        })
    }

    /// Give the file at `path` back the covers `covers` it had before a cover
    /// write, for an undo. The same as [`TagEngine::write_covers`], except
    /// for MKA files: their cover write already made sure that the undo
    /// fits, so it is not checked again (#1025).
    pub fn restore_covers(path: &Path, covers: &[CoverArt]) -> Result<(), TagIoError> {
        if guarded(path, || is_matroska(path))? {
            return guarded(path, || {
                ensure_room_for(path, covers, || Self::read_covers(path))?;
                crate::matroska::write::restore_covers(path, covers)
            });
        }
        Self::write_covers(path, covers)
    }

    /// Replace the file's images with `covers`, preserving all text tags (#56).
    ///
    /// The whole set at once, rather than per-image operations: there is no
    /// stable identity for an embedded picture to address, and writing the set
    /// makes add / replace / remove / reorder / retype one operation whose undo
    /// is simply the previous set. An empty slice removes every image.
    ///
    /// Only [`Executor`](crate::plan::Executor) should call this.
    pub fn write_covers(path: &Path, covers: &[CoverArt]) -> Result<(), TagIoError> {
        guarded(path, || {
            ensure_room_for(path, covers, || Self::read_covers(path))?;
            if is_matroska(path)? {
                return crate::matroska::write::write_covers(path, covers);
            }
            safe_write(path, || {
                ensure_audio_after_tags(path)?;
                ensure_mp4_layout_the_writer_keeps(path)?;
                ensure_nothing_before_id3v2(path)?;
                ensure_ape_tag_header_where_the_write_expects_it(path)?;
                ensure_ape_tag_clear_of_wavpack_blocks(path)?;
                ensure_no_id3v1_inside_an_ape_marker(path)?;
                pad_ape_tag_misread_as_id3v1(path)?;
                drop_id3v2_extended_header(path)?;
                // Same reason as `write`: going through the generic tag would drop an
                // MP3's non-representable frames, so edit the concrete tag instead.
                if is_id3v2_container(path) {
                    let container = container_of(path)?.ok_or(TagIoError::UnsupportedFormat(
                        path.to_string_lossy().into_owned(),
                    ))?;
                    let mut tag =
                        read_id3v2(path, container, tag_only_options())?.unwrap_or_default();
                    // `remove_picture_type` takes one type at a time and the file may
                    // hold types the model maps onto one of ours, so clear by rebuilding
                    // from the frames that are not pictures at all.
                    tag.retain(|frame| !matches!(frame, Frame::Picture(_)));
                    for cover in covers {
                        tag.insert_picture(picture_from_cover(cover));
                    }
                    // AIFF and WAV get the hand-written `ID3 ` chunk (#358, #505), same
                    // as the text write, so lofty's IFF writers can't drop the cover or
                    // break the container on a later edit.
                    save_id3v2_tag(path, container, &tag)?;
                    return Ok(());
                }
                let mut tag = load_or_new_tag(path)?;
                // An APE tag's pictures are items of the concrete tag, which is edited
                // in place: nothing else in it is touched (#608).
                if tag.tag_type() == TagType::Ape {
                    if let Some(container) = container_of(path)? {
                        return write_ape_pictures(path, container, covers);
                    }
                }
                while !tag.pictures().is_empty() {
                    tag.remove_picture(0);
                }
                for cover in covers {
                    tag.push_picture(picture_from_cover(cover));
                }
                // A plain save of the generic tag drops every custom field a Vorbis
                // Comments or APE tag holds (#201), so those go out the way a text write
                // does, with the file's own fields (#606).
                match tag.tag_type() {
                    TagType::VorbisComments | TagType::Ape => {
                        let file = Self::read(path)?;
                        save_with_custom_items(
                            path,
                            backend_file_type(file.format)?,
                            tag,
                            &file.tags,
                        )?;
                    }
                    TagType::Mp4Ilst => {
                        let mut ilst = Ilst::from(tag);
                        keep_unread_ilst_atoms(path, &mut ilst)?;
                        ilst.save_to_path(path, write_options())?;
                    }
                    _ => tag.save_to_path(path, write_options())?,
                }
                Ok(())
            })
        })
    }
}

fn cover_from_picture(picture: &Picture) -> CoverArt {
    CoverArt {
        mime: picture
            .mime_type()
            .map(|mime| mime.as_str().to_string())
            .unwrap_or_default(),
        data: picture.data().to_vec(),
        kind: CoverKind::from_picture_type(picture.pic_type()),
        description: picture.description().unwrap_or_default().to_string(),
    }
}

fn picture_from_cover(cover: &CoverArt) -> Picture {
    let mut builder = Picture::unchecked(cover.data.clone())
        .pic_type(cover.kind.to_picture_type())
        .mime_type(MimeType::from_str(&cover.mime));
    if !cover.description.is_empty() {
        builder = builder.description(cover.description.clone());
    }
    builder.build()
}

/// Write text tags into an MP3's ID3v2 tag, preserving every frame the model
/// cannot express.
///
/// The text frames are produced by converting a generic [`Tag`] built from the
/// map, so the field -> frame mapping stays identical to every other format.
/// Everything else — pictures, `PRIV`/`GEOB` blobs (where DJ software keeps cue
/// points and loops), popularimeter ratings, unsynchronised lyrics — is copied
/// over from the file's existing tag. Text frames are deliberately *not* copied
/// over, so clearing a field still clears it.
/// Whether the file ends in an ID3v1 tag block. Read by hand — the block is
/// always the last 128 bytes and starts with `TAG` — rather than by probing the
/// file again, which a write has already done once.
fn has_id3v1(path: &Path) -> Result<bool, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    if length < 128 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(length - 128))?;
    let mut magic = [0u8; 3];
    file.read_exact(&mut magic)?;
    Ok(&magic == b"TAG" && !tail_is_ape_tag_misread_as_id3v1(&mut file)?)
}

/// Keep an ID3v1 tag the file already carries in step with what was just
/// written (#194).
///
/// A file with both tags has two answers to every question, and only the ID3v2
/// one was ever updated: the app showed the new value while anything reading
/// ID3v1 — older DJ hardware, other software — still read the old one. Clearing
/// the tags made it visible, because the stale ID3v1 was then the only tag left
/// and read back as if nothing had been cleared, with every value cut to the 30
/// bytes ID3v1 allows.
///
/// So a file that has one gets it rewritten from the model, and loses it when
/// the model has nothing it can hold. One is never created where there wasn't
/// one — nobody asked for a legacy tag — and neither cover art nor DJ cue
/// points are involved, since ID3v1 cannot hold either.
///
/// A field the model has no value for keeps the file's own, unless the file
/// read with a value for it (`before`) and the model cleared it (#653). A file
/// with an ID3v2 tag is read from that alone, so an album or a genre only the
/// ID3v1 tag states never reached the model, and rewriting the tag from the
/// model deleted it on a save that changed nothing.
fn sync_id3v1(
    path: &Path,
    container: FileType,
    tags: &TagMap,
    before: &TagMap,
) -> Result<(), TagIoError> {
    if !has_id3v1(path)? {
        return Ok(());
    }
    let old = {
        let mut file = buffered(path)?;
        match container {
            FileType::Mpeg => {
                read_mpeg_past_undecodable_frames(path, &mut file, tag_only_options())?
                    .id3v1()
                    .cloned()
            }
            FileType::Aac => AacFile::read_from(&mut file, tag_only_options())?
                .id3v1()
                .cloned(),
            _ => None,
        }
        .unwrap_or_default()
    };
    let stated = |map: &TagMap, field: &TagField| map.get(field).is_some_and(|v| !v.is_empty());
    let untouched = |field: &TagField| !stated(tags, field) && !stated(before, field);
    // The seven fields ID3v1 has room for; lofty truncates the text on write.
    let mut legacy = Id3v1Tag {
        title: tags.get(&TagField::Title).cloned(),
        artist: tags.get(&TagField::Artist).cloned(),
        album: tags.get(&TagField::Album).cloned(),
        // Four digits, so a full date (ID3v2.4 allows one) contributes its year.
        year: tags
            .get(&TagField::Year)
            .and_then(|year| year.get(..4).unwrap_or(year).parse::<u16>().ok()),
        comment: tags.get(&TagField::Comment).cloned(),
        // One byte: a track number that doesn't fit is left out rather than
        // wrapped around.
        track_number: tags
            .get(&TagField::TrackNumber)
            .and_then(|track| track.parse::<u8>().ok())
            .filter(|track| *track > 0),
        ..Default::default()
    };
    // A genre is an index into ID3v1's fixed list, so anything outside it has
    // nowhere to go; `set_genre` leaves the field alone in that case.
    if let Some(genre) = tags.get(&TagField::Genre) {
        legacy.set_genre(genre.clone());
    }
    if untouched(&TagField::Title) {
        legacy.title.clone_from(&old.title);
    }
    if untouched(&TagField::Artist) {
        legacy.artist.clone_from(&old.artist);
    }
    if untouched(&TagField::Album) {
        legacy.album.clone_from(&old.album);
    }
    if untouched(&TagField::Year) {
        legacy.year = old.year;
    }
    if untouched(&TagField::Comment) {
        legacy.comment.clone_from(&old.comment);
    }
    if untouched(&TagField::TrackNumber) {
        legacy.track_number = old.track_number;
    }
    if untouched(&TagField::Genre) {
        legacy.genre = old.genre;
    }
    // A genre the save left as it was, with no index in ID3v1's list, keeps
    // the file's own byte (#670): "none" over it would lose what the tag said
    // although nobody changed the genre. An edit to such a genre still writes
    // "none", since the old byte no longer describes the track.
    if legacy.genre.is_none() && tags.get(&TagField::Genre) == before.get(&TagField::Genre) {
        legacy.genre = old.genre;
    }
    // A value the save leaves as it was keeps the file's own spelling of it,
    // padding and all (#664): the read drops an ID3v1 field's trailing spaces
    // and the backend writes NULs in their place. What the field has room for
    // is all it can hold, so a longer value cut to the same text is the same.
    // A tag nothing changed in is then not written at all.
    let comment_width = if legacy.track_number.is_some() {
        28
    } else {
        30
    };
    for (new, own, width) in [
        (&mut legacy.title, &old.title, 30),
        (&mut legacy.artist, &old.artist, 30),
        (&mut legacy.album, &old.album, 30),
        (&mut legacy.comment, &old.comment, comment_width),
    ] {
        // In the chosen code page, each character of the text this holds is a
        // byte of the field (#698).
        if let Some(spelled) = new
            .as_deref()
            .and_then(|value| id3v1_spelling(value, width))
        {
            *new = Some(spelled);
        }
        let same = match (new.as_deref(), own.as_deref()) {
            (Some(value), Some(own)) => {
                let held: String = value.chars().take(width).collect();
                held.trim_end_matches(' ') == own.trim_end_matches(' ')
            }
            _ => false,
        };
        if same {
            new.clone_from(own);
        }
    }
    if legacy == old {
        return Ok(());
    }
    if legacy.is_empty() {
        remove_id3v1(path)?;
    } else {
        legacy.save_to_path(path, write_options())?;
    }
    Ok(())
}

/// Write `tag` over the ID3v1 tag at the end of `path`. The file has one.
fn replace_id3v1(path: &Path, tag: &[u8]) -> Result<(), TagIoError> {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    file.seek(SeekFrom::End(-128))?;
    file.write_all(tag)?;
    drop(file);
    room::store(path)?;
    Ok(())
}

/// The fields of an ID3v1 tag, and where each one is. A comment has 28 bytes beside a
/// track number, and 30 without one.
const ID3V1_FIELDS: [(TagField, std::ops::Range<usize>); 7] = [
    (TagField::Title, 3..33),
    (TagField::Artist, 33..63),
    (TagField::Album, 63..93),
    (TagField::Year, 93..97),
    (TagField::Comment, 97..125),
    (TagField::TrackNumber, 125..127),
    (TagField::Genre, 127..128),
];

/// The ID3v1 tag `own` with the `fields` of `other`, 128 bytes each.
fn with_id3v1_fields(own: &[u8], other: &[u8], fields: &[TagField]) -> Vec<u8> {
    let mut tag = own.to_vec();
    for (field, place) in ID3V1_FIELDS {
        if fields.contains(&field) {
            tag[place.clone()].copy_from_slice(&other[place]);
        }
    }
    // The last two bytes of a long comment are where a track number goes.
    let is_long = |tag: &[u8]| tag[125] != 0;
    if fields.contains(&TagField::Comment) && (is_long(own) || (is_long(other) && own[126] == 0)) {
        tag[125..127].copy_from_slice(&other[125..127]);
    }
    tag
}

/// The fields in which the ID3v1 tag `now` says something else than `left`, 128 bytes
/// each. How a value is padded, and what stands after its end, is not a difference. Nor is
/// another spelling of what the ID3v2 tag says in `stated`: each program puts a value that
/// ID3v1 cannot hold into it in its own way.
fn later_id3v1_fields(left: &[u8], now: &[u8], stated: &TagMap) -> Vec<TagField> {
    fn value<'a>(tag: &'a [u8], field: &TagField, place: std::ops::Range<usize>) -> &'a [u8] {
        let has_long_comment = tag[125] != 0;
        match field {
            TagField::Genre => return &tag[place],
            TagField::TrackNumber if has_long_comment => return &[0],
            TagField::TrackNumber => return &tag[126..127],
            _ => {}
        }
        let long = *field == TagField::Comment && has_long_comment;
        let text = &tag[place.start..if long { 127 } else { place.end }];
        let end = text.iter().position(|byte| *byte == 0);
        text[..end.unwrap_or(text.len())].trim_ascii_end()
    }
    let fields = ID3V1_FIELDS.into_iter();
    fields
        .filter(|(field, place)| {
            let now = value(now, field, place.clone());
            let spells = |stated: &String| is_spelling_in_id3v1(field, stated, now);
            now != value(left, field, place.clone()) && !stated.get(field).is_some_and(spells)
        })
        .map(|(field, _)| field)
        .collect()
}

/// Whether `bytes`, the value of `field` in an ID3v1 tag, can be what a program makes of
/// `stated`, the value in the ID3v2 tag. Letters that are not ASCII can be in any code
/// page, and several values can have any separator, so these count as one.
fn is_spelling_in_id3v1(field: &TagField, stated: &str, bytes: &[u8]) -> bool {
    if !stated.is_ascii() || stated.contains(';') {
        return true;
    }
    match field {
        // A number over 255 is left out, or cut to its last byte.
        TagField::TrackNumber => {
            let number = stated.trim().parse::<u32>();
            bytes == [0] || number.map_or(true, |number| bytes == [number as u8])
        }
        TagField::Genre => {
            let mut names = lofty::id3::v1::GENRES.iter();
            let index = names.position(|name| name.eq_ignore_ascii_case(stated.trim()));
            bytes == [255] || index.is_none_or(|index| bytes == [index as u8])
        }
        _ => stated.as_bytes().starts_with(bytes),
    }
}

/// Remove the ID3v1 tag at the end of `path`, the last 128 bytes, and nothing
/// else. Does nothing when there is none.
///
/// Not the backend's removal: since 0.26 it removes a Lyrics3 block in front
/// of the tag with it (#1029). TagRex does not show a Lyrics3 block, so it was
/// lost without a word, and the undo, which puts back the ID3v1 tag, did not
/// bring it back. Not `remove_from_path` either: on the 0.25 backend that
/// opened the file for reading only and then failed to shorten it (#194).
fn remove_id3v1(path: &Path) -> Result<(), TagIoError> {
    if !has_id3v1(path)? {
        return Ok(());
    }
    let file = std::fs::OpenOptions::new().write(true).open(path)?;
    let length = file.metadata()?.len();
    file.set_len(length - 128)?;
    file.sync_all()?;
    Ok(())
}

/// Write an ID3v1 block with no field in it the way the 0.25 backend did: a
/// tag the file has is removed, and a file with none gets a blank one, so the
/// undo of the removal of a blank tag puts it back.
///
/// Not the backend's write: since 0.26 it removes a Lyrics3 block in front of
/// the tag too, and adds nothing to a file with no tag (#1029), see
/// [`remove_id3v1`].
fn write_empty_id3v1(path: &Path) -> Result<(), TagIoError> {
    use std::io::Write;
    if has_id3v1(path)? {
        return remove_id3v1(path);
    }
    // `TAG`, empty fields, track 0 and genre 255 ("none").
    let mut blank = [0u8; 128];
    blank[..3].copy_from_slice(b"TAG");
    blank[127] = 0xFF;
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    file.write_all(&blank)?;
    file.sync_all()?;
    Ok(())
}

/// Whether an MP3 carries an APE block (#655). Only an MP3 is asked: it is the
/// one container written as ID3v2 that can also hold APE.
fn has_ape(path: &Path, container: FileType) -> Result<bool, TagIoError> {
    Ok(container == FileType::Mpeg && read_ape(path, container, tag_only_options())?.is_some())
}

/// The model field an APE item states, as a read of the block names it.
fn ape_item_field(key: &str) -> TagField {
    match ItemKey::from_key(TagType::Ape, key) {
        // One item holds the number and the total, and the backend names it by the total.
        Some(ItemKey::TrackTotal) => TagField::TrackNumber,
        Some(ItemKey::DiscTotal) => TagField::DiscNumber,
        Some(item_key) => item_key_to_tag_field(item_key, TagType::Ape),
        None => {
            field_for_name_on_tag(key, TagType::Ape).unwrap_or_else(|| field_for_custom_name(key).0)
        }
    }
}

/// Keep an MP3's APE block in step with the ID3v2 tag just written (#655), the
/// way [`sync_id3v1`] keeps an ID3v1 tag.
///
/// A file whose only tag was an APE block was read from it and then written as
/// ID3v2 alone: a clear left the block, so the file read back as if nothing had
/// been cleared, and an edit left it stating the old values beside the new tag.
///
/// So an item of a field the write changed takes the model's value, and one of
/// a field it cleared is taken out. A field the write did not touch keeps what
/// the block says, which on a file with an ID3v2 tag too is a field the model
/// never read. Nothing is added, since a field the block never stated is not
/// stale; pictures and the other binary items stay; a block left with nothing
/// is removed; and a save that changed nothing does not write the block.
fn sync_ape(
    path: &Path,
    container: FileType,
    tags: &TagMap,
    before: &TagMap,
) -> Result<(), TagIoError> {
    if container != FileType::Mpeg {
        return Ok(());
    }
    let Some(old) = read_ape(path, container, tag_only_options())? else {
        return Ok(());
    };
    let stated = |map: &TagMap, field: &TagField| map.get(field).filter(|v| !v.is_empty()).cloned();
    let edited = |field: &TagField| stated(tags, field) != stated(before, field);
    // A number pair is one APE item holding two fields.
    let item_edited = |field: &TagField| match field {
        TagField::TrackNumber => edited(field) || edited(&TagField::TrackTotal),
        TagField::DiscNumber => edited(field) || edited(&TagField::DiscTotal),
        other => edited(other),
    };

    // The half of a pair that the model does not state, and the write did not clear, stays
    // as the item has it (#1088).
    let mut halves = tags.clone();
    for item in &old {
        let number = ape_item_field(item.key());
        let (Some(total), Some(text)) = (total_of(&number), item.value().text()) else {
            continue;
        };
        let (own_number, own_total) = text.split_once('/').unwrap_or((text, ""));
        for (half, own, other) in [(&number, own_number, &total), (&total, own_total, &number)] {
            let is_missing = stated(tags, half).is_none() && !edited(half);
            if is_missing && !own.is_empty() && stated(tags, other).is_some() {
                halves.insert(half.clone(), own.to_string());
            }
        }
    }
    let tags = &halves;

    // What the model's values are as APE items, spelled as a write of an APE
    // file spells them.
    let mut generic = Tag::new(TagType::Ape);
    for (field, value) in tags {
        if !value.is_empty() {
            push_field_items(&mut generic, field, value);
        }
    }
    let mut fresh = ApeTag::from(generic);
    spell_ape_number_pairs(&mut fresh, tags);
    for (name, value) in raw_custom_fields(tags, TagType::Ape) {
        if value.is_empty() {
            continue;
        }
        if let Ok(item) = ApeItem::new(name.to_string(), ItemValue::Text(value.to_string())) {
            fresh.insert(item);
        }
    }

    let mut synced = old.clone();
    let mut changed = false;
    for item in &old {
        if item.value().text().is_none() {
            continue;
        }
        if ItemKey::from_key(TagType::Ape, item.key()).is_some_and(is_provenance_key) {
            continue;
        }
        let field = ape_item_field(item.key());
        if !item_edited(&field) {
            continue;
        }
        synced.remove(item.key());
        changed = true;
        if let Some(value) = (&fresh)
            .into_iter()
            .find(|candidate| ape_item_field(candidate.key()) == field)
        {
            synced.insert(value.clone());
        }
    }
    if !changed {
        return Ok(());
    }
    if synced.is_empty() {
        // Not `remove_from_path`, for the reason [`sync_id3v1`] gives.
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)?;
        TagType::Ape.remove_from(&mut handle, write_options())?;
    } else {
        synced.save_to_path(path, write_options())?;
    }
    Ok(())
}

/// Keep the RIFF INFO list of a WAV, or the text chunks of an AIFF, in step
/// with the ID3v2 tag just written (#621), the way [`sync_id3v1`] keeps an
/// ID3v1 tag.
///
/// Both containers are written as ID3v2, so a file that arrived with only the
/// legacy block got the edit in a new ID3v2 chunk beside it, and the old block
/// went on stating the old title to everything that reads it. So what a block
/// the file has states is kept in step with the model: a value the model
/// disagrees with is replaced, one it cleared is taken out. Nothing is added,
/// since a field the block never stated is not stale, and a block is never
/// created. What the model has no field of its own for (the encoder, a
/// copyright, an INFO id it does not know) stays as the file has it, and a
/// block nothing changed in is not written at all.
///
/// "Cleared" means the field read with a value (`before`) and the model now
/// has none (#652). A file that also has an ID3v2 chunk reads from that alone,
/// so a genre or an annotation only the legacy block states never reached the
/// model, and taking it out as cleared deleted data nobody had touched.
fn sync_iff_text(
    path: &Path,
    container: FileType,
    tags: &TagMap,
    before: &TagMap,
) -> Result<(), TagIoError> {
    let kind = match container {
        FileType::Wav => TagBlockKind::RiffInfo,
        _ => TagBlockKind::AiffText,
    };
    if let Some(tag) = second_tag::read(&mut std::fs::File::open(path)?, kind)? {
        let mut has_old_text = false;
        let mut is_repeated = second_tag::has_two_lists(&tag, kind);
        let mut ids = std::collections::HashSet::new();
        second_tag::with_items(&tag, kind, |item| {
            has_old_text |= item
                .texts()
                .into_iter()
                .any(|text| old_text(text).is_some());
            is_repeated |= !ids.insert(item.id.to_ascii_uppercase());
            Some(item)
        });
        if has_old_text || (is_repeated && kind == TagBlockKind::RiffInfo) {
            return sync_items(path, kind, &tag, tags, before);
        }
    }
    let owned = |key: Option<ItemKey>, tag_type: TagType| {
        key.is_some_and(|key| is_iff_text_in_step(key, tag_type))
    };
    match container {
        FileType::Wav => {
            let mut file = buffered(path)?;
            let Some(old) = WavFile::read_from(&mut file, tag_only_options())?
                .riff_info()
                .cloned()
            else {
                return Ok(());
            };
            drop(file);
            let field_of = |id: &str| {
                ItemKey::from_key(TagType::RiffInfo, id)
                    .map(|key| item_key_to_tag_field(key, TagType::RiffInfo))
            };
            let model = |field: &TagField| tags.get(field).filter(|value| !value.is_empty());
            let cleared = |field: &TagField| {
                model(field).is_none() && before.get(field).is_some_and(|value| !value.is_empty())
            };
            let mut synced = RiffInfoList::new();
            let mut written: std::collections::BTreeSet<TagField> = Default::default();
            for (id, value) in &old {
                if !owned(ItemKey::from_key(TagType::RiffInfo, id), TagType::RiffInfo) {
                    synced.insert(id.clone(), value.clone());
                    continue;
                }
                // The file's own id keeps the value: a track number stays in
                // `ITRK` if that is where the file had it.
                let Some(field) = field_of(id) else { continue };
                // A track number that states the total as well, as `1/15`,
                // goes on stating both.
                let wanted = if field == TagField::TrackNumber && value.contains('/') {
                    model(&field).map(|number| match model(&TagField::TrackTotal) {
                        Some(total) => format!("{number}/{total}"),
                        None => number.clone(),
                    })
                } else {
                    model(&field).cloned()
                };
                if let Some(wanted) = wanted {
                    if written.insert(field.clone()) {
                        synced.insert(id.clone(), agreeing_value(&field, value, &wanted));
                    }
                } else if !cleared(&field) {
                    synced.insert(id.clone(), value.clone());
                }
            }
            // In any order: the backend's writer does not keep the list's.
            let sorted = |list: &RiffInfoList| {
                let mut items: Vec<(String, String)> = list.into_iter().cloned().collect();
                items.sort();
                items
            };
            if sorted(&old) == sorted(&synced) {
                return Ok(());
            }
            if synced.is_empty() {
                let mut handle = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)?;
                TagType::RiffInfo.remove_from(&mut handle, write_options())?;
            } else {
                synced.save_to_path(path, write_options())?;
            }
        }
        FileType::Aiff => {
            let mut file = buffered(path)?;
            let Some(old) = AiffFile::read_from(&mut file, tag_only_options())?
                .text_chunks()
                .cloned()
            else {
                return Ok(());
            };
            drop(file);
            let model = |field: &TagField| tags.get(field).filter(|value| !value.is_empty());
            let cleared = |field: &TagField| {
                model(field).is_none() && before.get(field).is_some_and(|value| !value.is_empty())
            };
            let mut synced = old.clone();
            if old.name.is_some()
                && (model(&TagField::Title).is_some() || cleared(&TagField::Title))
            {
                synced.name = model(&TagField::Title).cloned();
            }
            if old.author.is_some()
                && (model(&TagField::Artist).is_some() || cleared(&TagField::Artist))
            {
                synced.author = model(&TagField::Artist).cloned();
            }
            // Annotations and comments both read as the comment. One that
            // still says what the model says leaves both as they were, since a
            // comment carries a timestamp and a marker the model has no room
            // for; otherwise the model's comment becomes the one annotation.
            let comment = model(&TagField::Comment);
            let stated: Vec<&str> = old
                .annotations
                .iter()
                .flatten()
                .map(String::as_str)
                .chain(old.comments.iter().flatten().map(|note| note.text.as_str()))
                .collect();
            let kept = stated.is_empty()
                || (comment.is_none() && !cleared(&TagField::Comment))
                || comment.is_some_and(|comment| stated.contains(&comment.as_str()));
            if !kept {
                synced.annotations = comment.map(|comment| vec![comment.clone()]);
                synced.comments = None;
            }
            if synced == old {
                return Ok(());
            }
            if synced.is_empty() {
                let mut handle = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(path)?;
                TagType::AiffText.remove_from(&mut handle, write_options())?;
            } else {
                synced.save_to_path(path, write_options())?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// [`sync_iff_text`] for a `tag` that the backend cannot write as it is: with text that is
/// not UTF-8 (#1089, #1090), which it would write again in UTF-8, or a RIFF INFO with an id
/// or a list that is there twice (#1092), of which it keeps one. Only the items that change
/// get new bytes. Text that is not sure ([`old_text`]) cannot tell whether it agrees with
/// the model: its item changes only when this write edits the field.
fn sync_items(
    path: &Path,
    kind: TagBlockKind,
    tag: &[u8],
    tags: &TagMap,
    before: &TagMap,
) -> Result<(), TagIoError> {
    fn value<'a>(tags: &'a TagMap, field: &TagField) -> Option<&'a String> {
        tags.get(field).filter(|value| !value.is_empty())
    }
    let is_edited = |field: &TagField| value(tags, field) != value(before, field);
    let is_cleared =
        |field: &TagField| value(tags, field).is_none() && value(before, field).is_some();
    let read = |item: &second_tag::Item| -> (Vec<String>, bool) {
        let texts = item.texts().into_iter().map(|bytes| {
            let text = String::from_utf8_lossy(bytes);
            old_text(bytes).unwrap_or_else(|| (text.trim_end_matches('\0').to_string(), true))
        });
        let (texts, sure): (Vec<String>, Vec<bool>) = texts.unzip();
        (texts, sure.into_iter().all(|is_sure| is_sure))
    };

    // The annotations and the comments of an AIFF are one field, as in `sync_iff_text`.
    let is_note = |item: &second_tag::Item| matches!(item.id.as_str(), "ANNO" | "COMT");
    let (mut notes, mut notes_are_sure) = (Vec::new(), true);
    let mut stated: Vec<(TagField, String)> = Vec::new();
    second_tag::with_items(tag, kind, |item| {
        let (texts, is_sure) = read(&item);
        if is_note(&item) {
            notes.extend(texts);
            notes_are_sure &= is_sure;
        } else if let Some(field) = second_tag_field(kind, &item) {
            stated.push((field, texts.concat()));
        }
        Some(item)
    });
    let comment = value(tags, &TagField::Comment);
    let keeps_notes = (!notes_are_sure && !is_edited(&TagField::Comment))
        || match comment {
            Some(comment) => notes.contains(comment),
            None => !is_cleared(&TagField::Comment),
        };
    let mut new_note = comment.map(|text| second_tag::Item::of_text("ANNO", text, kind));

    let new = second_tag::with_items(tag, kind, |item| {
        if is_note(&item) {
            return match keeps_notes {
                true => Some(item),
                false => new_note.take(),
            };
        }
        let Some(field) = second_tag_field(kind, &item) else {
            return Some(item);
        };
        let (texts, is_sure) = read(&item);
        let text = texts.concat();
        let total = total_of(&field);
        let has_total = text.contains('/');
        let is_edited = is_edited(&field) || (has_total && total.as_ref().is_some_and(is_edited));
        if !is_sure && !is_edited {
            return Some(item);
        }
        let Some(number) = value(tags, &field) else {
            return (!is_cleared(&field)).then_some(item);
        };
        let total = total.and_then(|total| value(tags, &total));
        let wanted = |text: &str| match total.filter(|_| text.contains('/')) {
            Some(total) => format!("{number}/{total}"),
            None => number.clone(),
        };
        let agrees = |text: &str| agreeing_value(&field, text, &wanted(text)) == text;
        // Of several items of one field, one that agrees is enough, as for the comments,
        // or all of them are the values of the field.
        let others = stated.iter().filter(|(other, _)| *other == field);
        let others: Vec<&str> = others.map(|(_, text)| text.as_str()).collect();
        let agree = || {
            let mut read = TagMap::new();
            for text in &others {
                insert_read_value(&mut read, field.clone(), false, text.to_string());
            }
            others.iter().any(|text| agrees(text)) || read.get(&field) == Some(number)
        };
        if agrees(&text) || (!is_edited && agree()) {
            return Some(item);
        }
        Some(second_tag::Item::of_text(&item.id, &wanted(&text), kind))
    });
    if new.as_deref() == Some(tag) {
        return Ok(());
    }
    replace_second_tag(path, kind, new.as_deref())
}

/// The older tags that a write keeps in step with the ID3v2 tag. ID3v1 is the last thing
/// in a file, so it is the last one that goes back.
const OLDER_KINDS: [TagBlockKind; 4] = [
    TagBlockKind::Ape,
    TagBlockKind::RiffInfo,
    TagBlockKind::AiffText,
    TagBlockKind::Id3v1,
];

/// What the ID3v2 tag of `path` says, whatever tag the file is read from. Its Latin-1 text
/// is read in the chosen code page only when `in_code_page` asks for it.
fn id3v2_fields(path: &Path, in_code_page: bool) -> Result<TagMap, TagIoError> {
    let mut fields = TagMap::new();
    let Some(container) = container_of(path)? else {
        return Ok(fields);
    };
    let Some(mut tag) = read_id3v2(path, container, custom_item_options())? else {
        return Ok(fields);
    };
    if let Some(page) = legacy_code_page().filter(|_| in_code_page) {
        decode_latin1_frames(&mut tag, page, false);
    }
    let tag = Tag::from(tag);
    fields.extend(tag_to_map(&tag));
    insert_concrete_items(path, container, tag, &mut fields)?;
    Ok(fields)
}

/// The field that an item of a second tag states and that a write keeps in step with the
/// ID3v2 tag, as [`sync_ape`] and [`sync_iff_text`] decide it. An item with no such field
/// is left alone by them.
fn second_tag_field(kind: TagBlockKind, item: &second_tag::Item) -> Option<TagField> {
    match kind {
        TagBlockKind::Ape => {
            let key = ItemKey::from_key(TagType::Ape, &item.id);
            let is_own = item.is_binary || key.is_some_and(is_provenance_key);
            (!is_own).then(|| ape_item_field(&item.id))
        }
        TagBlockKind::RiffInfo => {
            let key = ItemKey::from_key(TagType::RiffInfo, &item.id)?;
            is_iff_text_in_step(key, TagType::RiffInfo)
                .then(|| item_key_to_tag_field(key, TagType::RiffInfo))
        }
        _ => match item.id.as_str() {
            "NAME" => Some(TagField::Title),
            "AUTH" => Some(TagField::Artist),
            "ANNO" | "COMT" => Some(TagField::Comment),
            _ => None,
        },
    }
}

/// Whether two fields are the same one. A custom field can have its name in other case in
/// each tag.
fn is_same_field(one: &TagField, other: &TagField) -> bool {
    match (one, other) {
        (TagField::Custom(one), TagField::Custom(other)) => one.eq_ignore_ascii_case(other),
        _ => one == other,
    }
}

/// The value of `field` in `tags`, by [`is_same_field`].
fn value_in<'a>(tags: &'a TagMap, field: &TagField) -> Option<&'a String> {
    tags.get(field).or_else(|| {
        let mut fields = tags.iter().filter(|_| matches!(field, TagField::Custom(_)));
        let found = fields.find(|(own, _)| is_same_field(own, field));
        found.map(|(_, value)| value)
    })
}

/// The total that goes with a number, where one item can state both.
fn total_of(field: &TagField) -> Option<TagField> {
    match field {
        TagField::TrackNumber => Some(TagField::TrackTotal),
        TagField::DiscNumber => Some(TagField::DiscTotal),
        _ => None,
    }
}

/// All fields that `tag` can state.
fn second_tag_fields(tag: &[u8], kind: TagBlockKind) -> std::collections::BTreeSet<TagField> {
    let items = second_tag::items(tag, kind).unwrap_or_default();
    let fields = items.iter().filter_map(|item| second_tag_field(kind, item));
    fields
        .flat_map(|field| [total_of(&field), Some(field)])
        .flatten()
        .collect()
}

/// What an item of a second tag belongs to: all items of one field go together, since a
/// write can put one in the place of several. The others go by their name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ItemGroup {
    Field(TagField),
    Name(String),
}

impl ItemGroup {
    fn of(kind: TagBlockKind, item: &second_tag::Item) -> Self {
        match second_tag_field(kind, item) {
            Some(TagField::Custom(name)) => {
                Self::Field(TagField::Custom(name.to_ascii_uppercase()))
            }
            Some(field) => Self::Field(field),
            None => Self::Name(item.id.to_ascii_uppercase()),
        }
    }

    /// Whether it states one of `fields`.
    fn is_in(&self, fields: &[&TagField]) -> bool {
        match self {
            Self::Field(own) => fields.iter().any(|field| {
                is_same_field(own, field) || total_of(own).is_some_and(|total| total == **field)
            }),
            Self::Name(_) => false,
        }
    }
}

/// `own` with the items of `other` in the groups that `from_other` names, or `None` when
/// no item is left. A tag that is damaged gives nothing to the other one.
fn with_groups_of(
    kind: TagBlockKind,
    own: &[u8],
    other: &[u8],
    from_other: impl Fn(&ItemGroup) -> bool,
) -> Option<Vec<u8>> {
    let other_items = match other {
        [] => Some(Vec::new()),
        _ => second_tag::items(other, kind),
    };
    let (Some(own_items), Some(other_items)) = (second_tag::items(own, kind), other_items) else {
        return Some(own.to_vec());
    };
    let group = |item: &second_tag::Item| ItemGroup::of(kind, item);
    let mut done = std::collections::BTreeSet::new();
    let mut items = Vec::new();
    for item in &own_items {
        let own_group = group(item);
        if !from_other(&own_group) {
            items.push(item);
            continue;
        }
        // Where the first item of its group was.
        if done.insert(group(item)) {
            items.extend(other_items.iter().filter(|other| group(other) == own_group));
        }
    }
    items.extend(other_items.iter().filter(|item| {
        let group = group(item);
        from_other(&group) && !done.contains(&group)
    }));
    second_tag::build(own, kind, &items)
}

fn with_items_of(
    kind: TagBlockKind,
    own: &[u8],
    other: &[u8],
    fields: &[TagField],
) -> Option<Vec<u8>> {
    if fields.is_empty() {
        return Some(own.to_vec());
    }
    let fields: Vec<&TagField> = fields.iter().collect();
    with_groups_of(kind, own, other, |group| group.is_in(&fields))
}

/// [`TagEngine::with_later_values`] for a second tag. `fields` are those of the ID3v2 tag
/// now, and whether one of them was edited after the batch: a program that writes both tags
/// can spell the same value another way, and that is not a change.
fn with_later_items(
    kind: TagBlockKind,
    tag: &[u8],
    left: &[u8],
    now: &[u8],
    fields: (&TagMap, &dyn Fn(&TagField) -> bool),
    written: &[&TagField],
) -> Option<Vec<u8>> {
    let left = second_tag::items(left, kind)?;
    let items = second_tag::items(now, kind)?;
    let (stated, is_edited) = fields;
    let is_later = |group: &ItemGroup| {
        let of_group = |items: &[second_tag::Item]| -> Vec<second_tag::Item> {
            let items = items.iter().filter(|it| ItemGroup::of(kind, it) == *group);
            items.cloned().collect()
        };
        let values = |items: &[second_tag::Item]| -> Vec<Vec<u8>> {
            let values = items.iter().map(|item| unpadded_bytes(item.value()));
            values.map(<[u8]>::to_vec).collect()
        };
        let (left, now) = (of_group(&left), of_group(&items));
        if values(&left) == values(&now) || group.is_in(written) {
            return false;
        }
        let ItemGroup::Field(field) = group else {
            return true;
        };
        if !is_spelling_of(field, stated, &now, &left) {
            return true;
        }
        // Edited in both tags: what the ID3v2 tag says after the undo decides.
        let is_edited = is_edited(field) || total_of(field).as_ref().is_some_and(is_edited);
        !is_edited && !was_spelling_of(field, stated, &left)
    };
    with_groups_of(kind, tag, now, is_later)
}

fn unpadded_bytes(bytes: &[u8]) -> &[u8] {
    let end = bytes.iter().rposition(|byte| !matches!(byte, 0 | b' '));
    &bytes[..end.map_or(0, |end| end + 1)]
}

/// `value`, or its digest when it is long, such as lyrics.
fn to_compare(value: &str) -> String {
    use sha2::{Digest, Sha256};
    if value.len() <= 256 {
        return value.to_string();
    }
    let digest = Sha256::digest(value.as_bytes());
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{} bytes, {digest}", value.len())
}

/// The texts in `items` of a second tag, or `None` when one cannot be read: it is not
/// UTF-8, and no code page is chosen.
fn item_texts(items: &[second_tag::Item]) -> Option<Vec<String>> {
    let mut texts = Vec::new();
    for item in items {
        for value in item.texts() {
            let value = unpadded_bytes(value);
            let text = match std::str::from_utf8(value) {
                Ok(text) => text.to_string(),
                Err(_) => legacy_code_page()?.decode(value).0.into_owned(),
            };
            texts.push(text);
        }
    }
    Some(texts)
}

/// Whether `text` is `stated`, or what a program writes that has no other letters than
/// ASCII: a `?` for each one.
fn is_same_text(stated: &str, text: &str) -> bool {
    let is_same = |(one, other): (char, char)| one == other || (other == '?' && !one.is_ascii());
    stated.chars().count() == text.chars().count() && stated.chars().zip(text.chars()).all(is_same)
}

/// Whether `items`, which state `field` in a second tag, say the same as the ID3v2 tag,
/// whose values are `stated`. `left` is what the batch left there.
fn is_spelling_of(
    field: &TagField,
    stated: &TagMap,
    items: &[second_tag::Item],
    left: &[second_tag::Item],
) -> bool {
    let (Some(value), Some(texts)) = (value_in(stated, field), item_texts(items)) else {
        return false;
    };
    let value = value.trim_end_matches([' ', '\0']);
    let Some(first) = texts.first() else {
        return false;
    };
    let is_whole = texts.iter().all(|text| is_same_text(value, text));
    match field {
        TagField::TrackNumber | TagField::DiscNumber => {
            let halves = |text: &str| {
                let (number, total) = text.split_once('/').unwrap_or((text, ""));
                (number.trim().to_string(), total.trim().to_string())
            };
            let same = |one: &str, other: &str| one == other || same_number(one, other);
            let (number, total) = halves(first);
            let (value, value_total) = halves(value);
            let stated_total = total_of(field).and_then(|field| value_in(stated, &field));
            let left_total = item_texts(left).and_then(|texts| Some(halves(texts.first()?).1));
            let totals = [Some(value_total), stated_total.cloned(), left_total];
            let mut totals = totals.iter().flatten();
            same(&number, &value)
                && (total.is_empty() || totals.any(|own| same(own.trim(), &total)))
        }
        TagField::Year => is_whole || (!first.is_empty() && value.starts_with(first.as_str())),
        TagField::Title | TagField::Album | TagField::Comment => is_whole,
        // Several values can have any separator.
        _ => {
            let parts = |text: &str| -> Vec<String> {
                let parts = text.split([';', '/', ',', '\0']).map(str::trim);
                let parts = parts.filter(|part| !part.is_empty());
                parts.map(str::to_string).collect()
            };
            let (own, parts) = (parts(value), parts(&texts.join(";")));
            let mut pairs = own.iter().zip(&parts);
            is_whole
                || (own.len() == parts.len() && pairs.all(|(one, other)| is_same_text(one, other)))
        }
    }
}

/// Whether `left`, what a batch left of `field` in a second tag, agrees with the ID3v2 tag.
/// A write can leave a longer date there, or other comments beside the one it wrote.
fn was_spelling_of(field: &TagField, stated: &TagMap, left: &[second_tag::Item]) -> bool {
    if is_spelling_of(field, stated, left, left) {
        return true;
    }
    let (Some(value), Some(texts)) = (value_in(stated, field), item_texts(left)) else {
        return false;
    };
    let value = value.trim_end_matches([' ', '\0']);
    match field {
        TagField::Year => texts.iter().any(|text| text.starts_with(value)),
        TagField::Comment => texts.iter().any(|text| is_same_text(value, text)),
        _ => false,
    }
}

/// The values for [`sync_ape`] and [`sync_iff_text`] that put `newer` fields into `tag`,
/// and what these take as the values before. A number and its total are one item, so the
/// one that is not newer goes with the other, as `tag` has it.
fn newer_values(
    kind: TagBlockKind,
    tag: &[u8],
    current: &TagMap,
    newer: &[TagField],
) -> (TagMap, TagMap) {
    let (mut tags, mut before) = (TagMap::new(), TagMap::new());
    for field in newer {
        before.insert(field.clone(), "another value".to_string());
        if let Some(value) = value_in(current, field) {
            tags.insert(field.clone(), value.clone());
        }
    }
    for item in second_tag::items(tag, kind).unwrap_or_default() {
        let Some(number) = second_tag_field(kind, &item) else {
            continue;
        };
        let Some(total) = total_of(&number) else {
            continue;
        };
        if newer.contains(&number) == newer.contains(&total) {
            continue;
        }
        let text = String::from_utf8_lossy(unpadded_bytes(item.value())).into_owned();
        let (own_number, own_total) = text.split_once('/').unwrap_or((&text, ""));
        let (field, own) = match newer.contains(&number) {
            true => (total, own_total),
            false => (number, own_number),
        };
        if !own.is_empty() {
            tags.insert(field.clone(), own.to_string());
            before.insert(field, own.to_string());
        }
    }
    (tags, before)
}

/// Write `tag` into the file at `path` in the place of its second tag of `kind`.
fn replace_second_tag(
    path: &Path,
    kind: TagBlockKind,
    tag: Option<&[u8]>,
) -> Result<(), TagIoError> {
    let raw = std::fs::read(path)?;
    let new = second_tag::replaced(&raw, kind, tag)?;
    if new != raw {
        rewrite_in_place(path, &raw, &new)?;
    }
    Ok(())
}

/// Whether a write keeps the item of `key` in step with the ID3v2 tag, in a RIFF INFO list
/// or the text chunks of an AIFF. The release country is a custom field with a standard
/// item on each format (#612), so a RIFF INFO `ICNT` is the model's like the title is.
fn is_iff_text_in_step(key: ItemKey, tag_type: TagType) -> bool {
    !is_provenance_key(key)
        && (key == ItemKey::ReleaseCountry
            || !matches!(item_key_to_tag_field(key, tag_type), TagField::Custom(_)))
}

/// The value a legacy block gets for `field`: its own `old` one where that
/// already agrees with the model, so a full date the model shows as a year is
/// not cut down to it (#621); the model's otherwise.
fn agreeing_value(field: &TagField, old: &str, model: &str) -> String {
    let stated = old.trim_end_matches('\0');
    let agrees = match field {
        TagField::Year => stated.get(..4) == Some(model) || stated == model,
        _ => stated == model,
    };
    if agrees { old } else { model }.to_string()
}

/// The number and total fields a format's number-pair item states: ID3v2's
/// `TRCK`/`TPOS`, APE's `Track`/`Disc`, Vorbis's `TRACKNUMBER`/`DISCNUMBER`.
fn number_pair_fields(name: &str) -> Option<(TagField, TagField)> {
    match name.to_ascii_uppercase().as_str() {
        "TRCK" | "TRACK" | "TRACKNUMBER" => Some((TagField::TrackNumber, TagField::TrackTotal)),
        "TPOS" | "DISC" | "DISCNUMBER" => Some((TagField::DiscNumber, TagField::DiscTotal)),
        _ => None,
    }
}

/// Whether two spellings state the same number, as `01` and `1` do.
fn same_number(a: &str, b: &str) -> bool {
    matches!(
        (a.trim().parse::<u32>(), b.trim().parse::<u32>()),
        (Ok(a), Ok(b)) if a == b
    )
}

/// A number pair the backend built from integers, as `1/3`, with each part
/// spelled the way the model spells that number (#638). Only the digits come
/// from the model; what the pair states is the backend's.
fn number_pair_as_spelled(
    text: &str,
    number: &TagField,
    total: &TagField,
    tags: &TagMap,
) -> String {
    let spelled = |part: &str, field: &TagField| match tags.get(field) {
        Some(model) if same_number(part, model) => model.trim().to_string(),
        _ => part.to_string(),
    };
    match text.split_once('/') {
        Some((first, second)) => format!("{}/{}", spelled(first, number), spelled(second, total)),
        None => spelled(text, number),
    }
}

/// The conversion to ID3v2 builds `TRCK` and `TPOS` from the numbers as
/// integers, so a model's `01` went out as `1` (#638); this spells them the
/// model's way again. A pair that is not numbers at all, as a vinyl position
/// `B1/04`, the conversion drops, so it goes on as the model states it (#640).
fn spell_id3v2_number_pairs(tag: &mut Id3v2Tag, tags: &TagMap) {
    tag.retain_mut(|frame| {
        if let Frame::Text(text) = frame {
            if let Some((number, total)) = number_pair_fields(text.id().as_str()) {
                text.value = number_pair_as_spelled(&text.value, &number, &total, tags).into();
            }
        }
        true
    });
    for id in ["TRCK", "TPOS"] {
        let Some((number, total)) = number_pair_fields(id) else {
            continue;
        };
        if let Some(text) = verbatim_number_pair(&number, &total, tags) {
            tag.insert(Frame::Text(TextInformationFrame::new(
                FrameId::Valid(id.into()),
                TextEncoding::UTF8,
                text,
            )));
        }
    }
}

/// APE's `Track` and `Disc`, built from the numbers as integers the way ID3v2's
/// `TRCK` is, spelled the model's way again (#638), and a pair that is not
/// numbers put back as the model states it (#640).
fn spell_ape_number_pairs(tag: &mut ApeTag, tags: &TagMap) {
    for name in ["Track", "Disc"] {
        let Some((number, total)) = number_pair_fields(name) else {
            continue;
        };
        let spelled = verbatim_number_pair(&number, &total, tags).or_else(|| {
            let text = tag.get(name)?.value().text()?;
            Some(number_pair_as_spelled(text, &number, &total, tags))
        });
        if let Some(Ok(item)) =
            spelled.map(|text| ApeItem::new(name.to_string(), ItemValue::Text(text)))
        {
            tag.insert(item);
        }
    }
}

/// The text of a number pair the model states with something other than
/// digits, as a vinyl position `B1` of `04` (#640), or `None` when both parts
/// are numbers and the backend's own conversion writes the pair.
fn verbatim_number_pair(number: &TagField, total: &TagField, tags: &TagMap) -> Option<String> {
    let part = |field: &TagField| {
        tags.get(field)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let (number, total) = (part(number), part(total));
    let numeric = |value: Option<&str>| value.is_none_or(|value| value.parse::<u32>().is_ok());
    if numeric(number) && numeric(total) {
        return None;
    }
    Some(match (number, total) {
        (Some(number), Some(total)) => format!("{number}/{total}"),
        (Some(number), None) => number.to_string(),
        // How the backend states a total without a number.
        (None, Some(total)) => format!("0/{total}"),
        (None, None) => return None,
    })
}

/// A number pair the backend could not split into integers, which an ID3v2
/// read hands over whole as the total (#640): a vinyl position `B1/04` showed
/// as a track total of `B1/04` and no track number. It is split here the way a
/// pair of numbers is.
fn split_unparsed_number_pair(tags: &mut TagMap, number: &TagField, total: &TagField) {
    if tags.contains_key(number) {
        return;
    }
    let Some(text) = tags
        .get(total)
        .filter(|text| text.trim().parse::<u32>().is_err())
    else {
        return;
    };
    let (first, second) = match text.split_once('/') {
        Some((first, second)) => (first.trim().to_string(), Some(second.trim().to_string())),
        None => (text.trim().to_string(), None),
    };
    tags.insert(number.clone(), first);
    match second.filter(|second| !second.is_empty()) {
        Some(second) => tags.insert(total.clone(), second),
        None => tags.remove(total),
    };
}

/// Put a number pair's own digits back on the fields a read parsed it into
/// (#638): where the field holds the same number, it takes the file's spelling.
fn keep_spelled_number_pair(tags: &mut TagMap, number: &TagField, total: &TagField, text: &str) {
    let (first, second) = match text.split_once('/') {
        Some((first, second)) => (first, Some(second)),
        None => (text, None),
    };
    for (field, part) in [(number, Some(first)), (total, second)] {
        let Some(part) = part.map(str::trim) else {
            continue;
        };
        if let Some(value) = tags.get_mut(field) {
            if same_number(value, part) {
                *value = part.to_string();
            }
        }
    }
}

/// Write text tags into an MP3's ID3v2 tag, then confirm they actually landed.
///
/// A structurally broken container — most often an AIFF whose chunk chain is
/// severed after the audio by junk another encoder appended (Bandcamp's AIFF
/// export does this) — lets lofty read what it can but silently swallows the
/// write: `save_to_path` returns `Ok` while adding nothing readable, so an edit
/// would look applied and then vanish on the next read. This verifies the write
/// took; for an AIFF it first tries to repair the container and write again, and
/// only then gives up with an honest error rather than a false success.
fn write_id3v2(path: &Path, container: FileType, tags: &TagMap) -> Result<(), TagIoError> {
    // What the file read as before this write, so the legacy text blocks of a
    // WAV or an AIFF, an ID3v1 tag and an MP3's APE block lose only what the
    // model cleared (#652, #653, #655).
    let mut before = if matches!(container, FileType::Wav | FileType::Aiff)
        || has_id3v1(path)?
        || has_ape(path, container)?
    {
        TagEngine::read(path)?.tags
    } else {
        TagMap::new()
    };
    // A write that takes away the title, the artist and the album leaves an
    // ID3v2 tag the next read passes over for a legacy block that still names
    // the track (#615), so a field only that block stated would come back
    // (#656). Then every field a legacy block states counts as read, and so as
    // cleared where the model has none. While the ID3v2 tag has other fields, a
    // block that does not name the track either is not read, so only the names
    // go out of it (#1091).
    let has_fields = tags.iter().any(|(field, value)| {
        !value.trim().is_empty() && (*field != TagField::Year || is_writable_year(value))
    });
    let is_emptied = !has_fields && !before.is_empty();
    if (names_the_track(&before) || is_emptied) && !names_the_track(tags) {
        let is_name = |field: &TagField| {
            matches!(field, TagField::Title | TagField::Artist | TagField::Album)
        };
        for kind in [
            TagBlockKind::Id3v1,
            TagBlockKind::Ape,
            TagBlockKind::RiffInfo,
            TagBlockKind::AiffText,
        ] {
            if let Some(content) = TagEngine::read_block(path, kind)? {
                for (field, value) in content.tags {
                    if !has_fields || is_name(&field) {
                        before.entry(field).or_insert(value);
                    }
                }
            }
        }
    }
    // A year no ID3v2 timestamp can hold is only here because a legacy block
    // states it (#709). It stays out of the ID3v2 tag, which could not be read
    // back, and counts as untouched, so that block keeps it.
    let without_year;
    let tags = if tags
        .get(&TagField::Year)
        .is_some_and(|year| !is_writable_year(year))
    {
        before.remove(&TagField::Year);
        without_year = tags
            .iter()
            .filter(|(field, _)| **field != TagField::Year)
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect::<TagMap>();
        &without_year
    } else {
        tags
    };
    // A WAV or AIFF write that does not land has still rewritten the file, and
    // the repair below rewrites it again (#722); an ID3v2 tag goes in before
    // the ID3v1 and APE blocks are kept in step, and that can fail (#951). On
    // any error the caller, `TagEngine::write`, puts the file's bytes back
    // (#955).
    let written = (|| {
        save_id3v2(path, container, tags, &before)?;
        if id3v2_write_landed(path, container, tags)? {
            return sync_iff_text(path, container, tags, &before);
        }
        // The write was a silent no-op. Repair a broken AIFF once and retry.
        if container == FileType::Aiff && repair_aiff_container(path)? {
            save_id3v2(path, container, tags, &before)?;
            if id3v2_write_landed(path, container, tags)? {
                return sync_iff_text(path, container, tags, &before);
            }
        }
        Err(TagIoError::Malformed(format!(
            "could not write tags to {}: its container is malformed and could not be repaired",
            path.display()
        )))
    })();
    written
}

/// Whether an ID3v2 write actually persisted. When the write set any non-empty
/// text field, the file must read back an ID3v2 block that holds something;
/// clearing everything has nothing to confirm. This is what catches a container
/// that accepts the write and keeps none of it.
fn id3v2_write_landed(path: &Path, container: FileType, tags: &TagMap) -> Result<bool, TagIoError> {
    let wrote_something = tags.values().any(|value| !value.trim().is_empty());
    if !wrote_something {
        return Ok(true);
    }
    let readback = read_id3v2(path, container, tag_only_options())?;
    Ok(readback.is_some_and(|tag| !tag.is_empty()))
}

fn save_id3v2(
    path: &Path,
    container: FileType,
    tags: &TagMap,
    before: &TagMap,
) -> Result<(), TagIoError> {
    let mut generic = Tag::new(TagType::Id3v2);
    for (field, value) in tags {
        push_field_items(&mut generic, field, value);
    }
    // `Id3v2Tag::from` joins repeated items of one key into a single
    // multi-value frame with ID3v2.4's own separator, so the several items
    // pushed above become one well-formed TPE1/TCON rather than duplicate
    // frames (#46).
    let mut updated = Id3v2Tag::from(generic);
    spell_id3v2_number_pairs(&mut updated, tags);

    // The custom fields ID3v2 has no frame of its own for go on as `TXXX` frames
    // named the way the file spells them; the ones it does have a frame for went
    // through the generic tag above, under that frame (#201).
    for (name, value) in raw_custom_fields(tags, TagType::Id3v2) {
        updated.insert(Frame::UserText(ExtendedTextFrame::new(
            TextEncoding::UTF8,
            name.to_string(),
            value.to_string(),
        )));
    }
    // An original date no ID3v2 timestamp can hold (#1003), another tagger's
    // free text under `TXXX:ORIGINALDATE`, goes back as that text frame. As
    // `TDOR` the backend drops it, and the value would be lost on any write.
    let free_text_date = tags.iter().find_map(|(field, value)| match field {
        TagField::Custom(name)
            if name.eq_ignore_ascii_case(ORIGINAL_DATE)
                && !value.is_empty()
                && !is_id3v2_timestamp(value) =>
        {
            Some((name.clone(), value.clone()))
        }
        _ => None,
    });
    if let Some((name, value)) = free_text_date {
        updated.retain(|frame| frame.id().as_str() != "TDOR");
        updated.insert(Frame::UserText(ExtendedTextFrame::new(
            TextEncoding::UTF8,
            name,
            value,
        )));
    }

    if let Some(mut original) = read_id3v2(path, container, tag_only_options())? {
        // The model read the file's Latin-1 text in the chosen code page, so
        // that is what everything below has to compare it with (#698).
        let spellings = legacy_code_page()
            .map(|page| decode_latin1_frames(&mut original, page, false))
            .unwrap_or_default();
        // Lyrics reach the model through the custom-field catch-all, under the
        // frame's own name — so the model holds the text and nothing else, while
        // `USLT` is identified by a language and a description it has no room
        // for. Written from the model alone the frame goes out as `XXX`,
        // "undefined", *beside* the one the file already had, and a file that
        // said `eng` ends up stating its lyrics twice, one of them stale (#264).
        // The two descriptors come off the file's own frame, so the value the
        // model carries lands in it instead of next to it.
        let owned_lyrics = original
            .unsync_text()
            .last()
            .map(|lyrics| (lyrics.language, lyrics.description.to_string()));
        if let Some((language, description)) = &owned_lyrics {
            // Here, before the carry loop, what the model wrote is still the
            // only lyrics frame in `updated` — after it, the file's other
            // languages are in here too and must keep their own descriptors.
            updated.retain_mut(|frame| {
                if let Frame::UnsynchronizedText(lyrics) = frame {
                    lyrics.language = *language;
                    lyrics.description = description.clone().into();
                }
                true
            });
        }
        // The comment (#644), the same way: the model holds its text, and the
        // file's own frame says which language and description it goes under.
        // Every other `COMM`, iTunes' gapless and Sound Check data among them,
        // is carried over below.
        let owned_comment = owned_comment_frame(&original)
            .map(|comment| (comment.language, comment.description.to_string()));
        if let Some((language, description)) = &owned_comment {
            updated.retain_mut(|frame| {
                if let Frame::Comment(comment) = frame {
                    comment.language = *language;
                    comment.description = description.clone().into();
                }
                true
            });
        }
        // A `TXXX` the backend knows by a name of its own (ReplayGain is the
        // usual one) is written under the backend's spelling of it, in capitals,
        // whatever case the file used (#645). It is the same frame either way,
        // so it goes back under the description the file gave it.
        let own_descriptions: Vec<String> = (&original)
            .into_iter()
            .filter_map(|frame| match frame {
                Frame::UserText(text) => Some(text.description.to_string()),
                _ => None,
            })
            .collect();
        updated.retain_mut(|frame| {
            if let Frame::UserText(text) = frame {
                let own = own_descriptions.iter().find(|own| {
                    own.eq_ignore_ascii_case(&text.description) && **own != text.description
                });
                if let Some(own) = own {
                    text.description = own.clone().into();
                }
            }
            true
        });
        // A text frame holding several values (#649): the read gives the field
        // the last of them, or all of them joined for a `TXXX` the backend has
        // no key for (#609), and the model's one value was written over all of
        // them. Where the model still holds what the read gave, nobody edited
        // the field, so the file's values go back.
        let several: Vec<(String, String, String)> = (&original)
            .into_iter()
            .filter_map(|frame| match frame {
                Frame::Text(text) if text.value.contains('\0') => Some((
                    frame.id().as_str().to_string(),
                    String::new(),
                    text.value.to_string(),
                )),
                Frame::UserText(text) if text.content.contains('\0') => Some((
                    frame.id().as_str().to_string(),
                    text.description.to_string(),
                    text.content.to_string(),
                )),
                _ => None,
            })
            .collect();
        let as_read = |own: &str, value: &str| {
            own.rsplit('\0').next() == Some(value)
                || own
                    .split('\0')
                    .collect::<Vec<_>>()
                    .join(&multi_value_separator())
                    == value
        };
        updated.retain_mut(|frame| {
            let id = frame.id().as_str().to_string();
            match frame {
                Frame::Text(text) => {
                    if let Some((_, _, own)) = several
                        .iter()
                        .find(|(own_id, _, own)| *own_id == id && as_read(own, &text.value))
                    {
                        text.value = own.clone().into();
                    }
                }
                Frame::UserText(text) => {
                    if let Some((_, _, own)) = several.iter().find(|(own_id, description, own)| {
                        *own_id == id
                            && *description == text.description
                            && as_read(own, &text.content)
                    }) {
                        text.content = own.clone().into();
                    }
                }
                _ => {}
            }
            true
        });
        // A multi-value field the file holds as one value that has the
        // separator in it reads the way several values do, and writing it from
        // the model split the frame (#854). Where the model still holds what
        // the frame reads as, nobody edited the field, so its text goes back.
        let separator = multi_value_separator();
        let multi_values: Vec<(&str, &String)> = tags
            .iter()
            .filter(|(field, _)| field.is_multi_value())
            .filter_map(|(field, value)| {
                Some((
                    item_key_for(field, TagType::Id3v2)?.map_key(TagType::Id3v2)?,
                    value,
                ))
            })
            .collect();
        let unedited: Vec<(String, String)> = (&original)
            .into_iter()
            .filter_map(|frame| match frame {
                Frame::Text(text) => {
                    let id = frame.id().as_str();
                    let joined = text.value.split('\0').collect::<Vec<_>>().join(&separator);
                    multi_values
                        .iter()
                        .any(|(own_id, value)| *own_id == id && **value == joined)
                        .then(|| (id.to_string(), text.value.to_string()))
                }
                _ => None,
            })
            .collect();
        updated.retain_mut(|frame| {
            let id = frame.id().as_str().to_string();
            if let Frame::Text(text) = frame {
                if let Some((_, own)) = unedited.iter().find(|(own_id, _)| *own_id == id) {
                    text.value = own.clone().into();
                }
            }
            true
        });
        // Dates (#504). The model holds every timestamp frame and has just
        // written each one from what it read — for a timestamp lofty cannot
        // parse whole, the trimmed date. Where the model still holds that date,
        // nobody edited it, so the file's own text goes back instead; where it
        // holds something else the edit stands, and where it holds nothing the
        // field was cleared and stays cleared.
        let verbatim: Vec<(String, String)> = (&original)
            .into_iter()
            .filter(|frame| {
                matches!(frame, Frame::Binary(_)) && is_timestamp_frame_id(frame.id().as_str())
            })
            .filter_map(|frame| {
                Some((
                    frame.id().as_str().to_string(),
                    timestamp_frame_value(frame)?,
                ))
            })
            .collect();
        for (id, text) in &verbatim {
            let trimmed = text
                .parse::<Timestamp>()
                .ok()
                .map(|stamp| stamp.to_string());
            let modelled = (&updated)
                .into_iter()
                .find(|frame| frame.id().as_str() == id)
                .and_then(timestamp_frame_value);
            if modelled.is_some() && modelled == trimmed {
                updated.retain(|frame| frame.id().as_str() != id);
                if let Some(frame) = verbatim_timestamp_frame(id, text) {
                    updated.insert(frame);
                }
            }
        }
        // The rating (#619). The read keeps the file's last `POPM` frame, as the
        // custom field `POPM`, so that frame is the model's: the carry loop below
        // put it back over the one just written from the model, and an edit or a
        // clear never reached the file. A rating nobody edited goes back as the
        // file's own frame instead, since its 0-255 value does not survive the
        // round trip through stars; frames for other emails are not the model's
        // and carry over as they are.
        let owned_rating = (&original).into_iter().rev().find_map(|frame| match frame {
            Frame::Popularimeter(rating) => Some(rating.clone()),
            _ => None,
        });
        let owned_email = owned_rating.and_then(|rating| {
            let mut alone = Id3v2Tag::new();
            alone.insert(Frame::Popularimeter(rating.clone()));
            let as_read = Tag::from(alone)
                .get_string(ItemKey::Popularimeter)
                .map(str::to_string);
            let field = item_key_to_tag_field(ItemKey::Popularimeter, TagType::Id3v2);
            if tags.get(&field) == as_read.as_ref() {
                updated.retain(|frame| !matches!(frame, Frame::Popularimeter(_)));
                None
            } else {
                Some(rating.email.to_string())
            }
        });
        // The edited frame has to stay the file's last one, or the next read
        // keeps another email's frame carried in after it.
        let edited_rating: Vec<Frame<'static>> = if owned_email.is_some() {
            let taken = (&updated)
                .into_iter()
                .filter(|frame| matches!(frame, Frame::Popularimeter(_)))
                .cloned()
                .collect();
            updated.retain(|frame| !matches!(frame, Frame::Popularimeter(_)));
            taken
        } else {
            Vec::new()
        };
        for frame in &original {
            let foreign_comment = matches!(frame, Frame::Comment(comment)
            if !owned_comment.as_ref().is_some_and(|(language, description)| {
                *language == comment.language && *description == comment.description
            }));
            if is_model_text_frame(frame) && !foreign_comment {
                continue;
            }
            // With no comment in the model, a `COMM` under a description of its
            // own is what the next read would take for the comment (#644), so
            // carrying it brought a cleared comment back (#657). Only the
            // machine ones stay.
            if let Frame::Comment(comment) = frame {
                let has_comment = tags
                    .get(&TagField::Comment)
                    .is_some_and(|value| !value.is_empty());
                if !has_comment && !is_machine_comment(&comment.description) {
                    continue;
                }
            }
            if let (Frame::Popularimeter(rating), Some(email)) = (frame, &owned_email) {
                if rating.email == email.as_str() {
                    continue;
                }
            }
            // Lyrics in any other language are lyrics the model never saw —
            // `unsync_text().last()` is the one the read kept, since a second
            // value for one field overwrites the first. Those carry over
            // untouched, like everything else the model has no room for; the
            // one it did read has just been written from the model.
            if let Frame::UnsynchronizedText(lyrics) = frame {
                let owned = owned_lyrics
                    .as_ref()
                    .is_some_and(|(language, description)| {
                        *language == lyrics.language && *description == lyrics.description
                    });
                if owned {
                    continue;
                }
            }
            // Carry the frame over with its per-frame unsynchronisation cleared
            // (#348). lofty does NOT re-apply unsynchronisation when it writes —
            // it keeps whatever flag the frame arrived with but emits plain,
            // synchronised data (its own source flags this as a footgun). A frame
            // the file already carried unsynchronised (a cover is the usual one)
            // would then go out flag-set but plain, and the next read rejects it
            // as `InvalidUnsynchronisation` — poisoning the whole file so lofty
            // can neither read nor rewrite it. Write it plainly instead, clearing
            // the data-length indicator that the unsynchronisation flag pairs with.
            // Compression goes the same way (#726): lofty inflates a compressed
            // frame on read and writes it back plain, so a kept flag would claim
            // zlib data that is not there. An encrypted frame is left as it is:
            // lofty holds its raw bytes and cannot tell what is inside.
            let mut carried = frame.clone();
            let mut flags = carried.flags();
            flags.unsynchronisation = false;
            flags.data_length_indicator = None;
            if flags.encryption.is_none() {
                flags.compression = false;
            }
            carried.set_flags(flags);
            updated.insert(carried);
        }
        for frame in edited_rating {
            updated.insert(frame);
        }
        keep_unedited_encodings(&mut updated, &original);
        restore_latin1_spellings(&mut updated, &spellings);
        order_frames(&mut updated, Some(&original));
        write_languages_the_writer_accepts(&mut updated);
    } else {
        order_frames(&mut updated, None);
    }
    save_id3v2_tag(path, container, &updated)?;
    // Whatever the file also carries in an ID3v1 block has to say the same
    // thing (#194).
    sync_id3v1(path, container, tags, before)?;
    // And so does an APE block beside it (#655).
    sync_ape(path, container, tags, before)?;
    Ok(())
}

/// Give every comment and lyrics frame of `updated` a language the backend
/// will write (#952).
///
/// Those frames go back under the language the file's own frame states (#264,
/// #644), and the rest are carried over as they are. Some taggers state the
/// language as three zero bytes, which the backend reads but refuses to write,
/// so no edit of any field could be saved to such a file. Anything but three
/// ASCII letters goes out as `XXX`, ID3v2's "unknown"; text and description
/// stay as they are.
fn write_languages_the_writer_accepts(updated: &mut Id3v2Tag) {
    let writable = |language: &[u8; 3]| language.iter().all(u8::is_ascii_alphabetic);
    updated.retain_mut(|frame| {
        match frame {
            Frame::Comment(comment) if !writable(&comment.language) => {
                comment.language = *b"XXX";
            }
            Frame::UnsynchronizedText(lyrics) if !writable(&lyrics.language) => {
                lyrics.language = *b"XXX";
            }
            _ => {}
        }
        true
    });
}

/// Give every text, user-text, comment, lyrics and timestamp frame of `updated` whose
/// value is the one `original` holds the encoding `original` wrote it in.
///
/// Every frame is rebuilt from the model on a save, in the backend's own
/// encoding. A Latin-1 frame holding cp1251 bytes (what Russian and Ukrainian
/// files from older rippers carry, read here as `Êèíî` for `Кино`) came back as
/// that mojibake spelled in UTF-16, so an edit of the genre alone destroyed the
/// title for every player and tagger that read those bytes as cp1251. Written
/// again in Latin-1, the same value is the same bytes. An edited value has no
/// such frame to match and is written as before.
fn keep_unedited_encodings(updated: &mut Id3v2Tag, original: &Id3v2Tag) {
    updated.retain_mut(|frame| {
        let id = frame.id().as_str().to_string();
        match frame {
            Frame::Text(text) => {
                if let Some(encoding) = original.into_iter().find_map(|own| match own {
                    Frame::Text(own_text)
                        if own.id().as_str() == id && own_text.value == text.value =>
                    {
                        Some(own_text.encoding)
                    }
                    _ => None,
                }) {
                    text.encoding = encoding;
                }
            }
            Frame::UserText(text) => {
                if let Some(encoding) = original.into_iter().find_map(|own| match own {
                    Frame::UserText(own_text)
                        if own_text.description == text.description
                            && own_text.content == text.content =>
                    {
                        Some(own_text.encoding)
                    }
                    _ => None,
                }) {
                    text.encoding = encoding;
                }
            }
            Frame::Comment(comment) => {
                if let Some(encoding) = original.into_iter().find_map(|own| match own {
                    Frame::Comment(own_comment)
                        if own_comment.language == comment.language
                            && own_comment.description == comment.description
                            && own_comment.content == comment.content =>
                    {
                        Some(own_comment.encoding)
                    }
                    _ => None,
                }) {
                    comment.encoding = encoding;
                }
            }
            // The lyrics the same way (#1034): a `USLT` frame is a comment
            // frame under another id.
            Frame::UnsynchronizedText(lyrics) => {
                if let Some(encoding) = original.into_iter().find_map(|own| match own {
                    Frame::UnsynchronizedText(own_lyrics)
                        if own_lyrics.language == lyrics.language
                            && own_lyrics.description == lyrics.description
                            && own_lyrics.content == lyrics.content =>
                    {
                        Some(own_lyrics.encoding)
                    }
                    _ => None,
                }) {
                    lyrics.encoding = encoding;
                }
            }
            // A date (TDRC and the like) too: in another encoding it no longer
            // equals the file's own frame, so it also lost its place.
            Frame::Timestamp(stamp) => {
                if let Some(encoding) = original.into_iter().find_map(|own| match own {
                    Frame::Timestamp(own_stamp)
                        if own.id().as_str() == id && own_stamp.timestamp == stamp.timestamp =>
                    {
                        Some(own_stamp.encoding)
                    }
                    _ => None,
                }) {
                    stamp.encoding = encoding;
                }
            }
            _ => {}
        }
        true
    });
}

/// Put a tag's frames in a stable order before it is written (#623).
///
/// The backend's conversion from a generic tag collects the frames in a hash
/// set with a random seed, so the same tags came out in a different order on
/// every save: the file's frames moved around on each edit and a save that
/// changed nothing still rewrote the tag. A frame the file already has (the
/// same frame by the backend's own reckoning, which is what replaces it on
/// insert) keeps its place in `original`; a new one goes after those, by its id
/// and then its description.
fn order_frames(tag: &mut Id3v2Tag, original: Option<&Id3v2Tag>) {
    let place = |frame: &Frame<'static>| {
        let known = original.and_then(|original| original.into_iter().position(|old| old == frame));
        (
            known.unwrap_or(usize::MAX),
            frame.id_str().to_string(),
            frame_description(frame),
        )
    };
    let mut frames: Vec<Frame<'static>> = (&*tag).into_iter().cloned().collect();
    frames.sort_by_cached_key(place);
    tag.retain(|_| false);
    for frame in frames {
        tag.insert(frame);
    }
}

/// Put a tag's pictures in the order of `covers`, at the place of the first one.
/// [`order_frames`] sorts them, and the undo of an older batch then gave the images
/// back in another order, which the redo took for a change of the file (#1086).
fn order_pictures(tag: &mut Id3v2Tag, covers: &[CoverArt]) {
    let mut pictures = Id3v2Tag::new();
    for cover in covers {
        pictures.insert_picture(picture_from_cover(cover));
    }
    let mut pictures = Some(pictures);
    let frames: Vec<Frame<'static>> = (&*tag).into_iter().cloned().collect();
    tag.retain(|_| false);
    for frame in frames {
        if !matches!(frame, Frame::Picture(_)) {
            tag.insert(frame);
        } else if let Some(pictures) = pictures.take() {
            for picture in pictures {
                tag.insert(picture);
            }
        }
    }
}

/// Put an `ilst`'s atoms in a stable order before it is written (#665), the
/// way [`order_frames`] does for ID3v2: the backend's conversion hands them
/// over in no fixed order, so every save moved them around and one that
/// changed nothing still rewrote the tag. An atom the file already had keeps
/// the file's place for it; a new one follows, ordered by its identifier.
fn order_atoms(ilst: &mut Ilst, original: Option<&Ilst>) {
    let place = |atom: &Atom<'static>| {
        let known = original.and_then(|original| {
            original
                .into_iter()
                .position(|old| old.ident() == atom.ident())
        });
        (known.unwrap_or(usize::MAX), format!("{:?}", atom.ident()))
    };
    let mut atoms: Vec<Atom<'static>> = (&*ilst).into_iter().cloned().collect();
    atoms.sort_by_cached_key(place);
    ilst.retain(|_| false);
    for atom in atoms {
        ilst.insert(atom);
    }
}

/// What tells two frames with one id apart, for [`order_frames`].
fn frame_description(frame: &Frame<'_>) -> String {
    match frame {
        Frame::UserText(text) => text.description.to_string(),
        Frame::UserUrl(url) => url.description.to_string(),
        Frame::Comment(comment) => format!("{:?}{}", comment.language, comment.description),
        Frame::UnsynchronizedText(lyrics) => {
            format!("{:?}{}", lyrics.language, lyrics.description)
        }
        Frame::Popularimeter(rating) => rating.email.to_string(),
        Frame::Picture(picture) => format!(
            "{:?}{}",
            picture.picture.pic_type(),
            picture.picture.description().unwrap_or_default()
        ),
        _ => String::new(),
    }
}

/// Persist an [`Id3v2Tag`] to a file, choosing the writer by container.
///
/// AIFF and WAV go through [`write_iff_id3`] rather than lofty's `save_to_path`.
/// The backend's AIFF writer leaves a run of zero-length chunks after the tag on
/// a rewrite, which strict decoders reject and which, on the *next* write, makes
/// it drop the embedded cover (#358); its WAV writer leaves the RIFF size short
/// of the file, and the next write then appends a fresh tag past what it takes
/// for junk, until the file ends in a chunk that claims gigabytes (#505).
/// Writing the `ID3 ` chunk into the container directly sidesteps both — the
/// audio is preserved byte for byte and the container is clean every time.
/// Every other ID3v2 container keeps lofty's container-aware save, which is
/// well-behaved for them.
fn save_id3v2_tag(path: &Path, container: FileType, tag: &Id3v2Tag) -> Result<(), TagIoError> {
    save_id3v2_tag_with(path, container, tag, id3_write_options())
}

/// [`save_id3v2_tag`] at an explicit revision — the restore of a journaled
/// block and a revision switch choose theirs (#205, #206); they go through the
/// same writers so that neither can undo what #358 and #505 fixed.
fn save_id3v2_tag_with(
    path: &Path,
    container: FileType,
    tag: &Id3v2Tag,
    options: WriteOptions,
) -> Result<(), TagIoError> {
    if matches!(container, FileType::Aiff | FileType::Wav)
        && write_iff_id3(path, Some(&id3v2_bytes(tag, options)?))?
    {
        return Ok(());
    }
    let tag = &flagged_as_written(tag);
    let dropped = dropped_by(options, tag);
    tag.save_to_path(path, options)?;
    if !dropped.is_empty() && matches!(container, FileType::Mpeg | FileType::Aac) {
        let raw = std::fs::read(path)?;
        if raw.len() >= 10 && &raw[..3] == b"ID3" {
            let block_len = 10 + syncsafe_u32(&raw[6..10]) as usize;
            if let Some(mut spliced) = raw
                .get(..block_len)
                .and_then(|block| splice_v23_frames(block, &dropped))
            {
                spliced.extend_from_slice(&raw[block_len..]);
                rewrite_in_place(path, &raw, &spliced)?;
            }
        }
    }
    Ok(())
}

/// What a write of `tag` with `options` would drop, for the caller to put back into
/// the block it produces (#667).
fn dropped_by(options: WriteOptions, tag: &Id3v2Tag) -> Vec<([u8; 4], Vec<u8>)> {
    // The options say which revision only through equality: no getter.
    if options == { options }.use_id3v23(true) {
        frames_dropped_from_v23(tag, options)
    } else {
        Vec::new()
    }
}

/// The ID3v2 block that a write of `tag` produces.
fn id3v2_bytes(tag: &Id3v2Tag, options: WriteOptions) -> Result<Vec<u8>, TagIoError> {
    let tag = flagged_as_written(tag);
    let mut bytes = Vec::new();
    tag.dump_to(&mut bytes, options)?;
    let dropped = dropped_by(options, &tag);
    Ok(splice_v23_frames(&bytes, &dropped).unwrap_or(bytes))
}

/// The journaled ID3v2 block `bytes` as a tag, with the pictures, so those of a chapter
/// frame come back (#1022).
fn parse_id3v2_block(bytes: &[u8]) -> Option<Id3v2Tag> {
    // A block journaled before #648 can still carry its extended header.
    let mut synthetic = without_id3v2_extended_header(bytes).unwrap_or_else(|| bytes.to_vec());
    let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
    silence.resize(SILENT_MPEG_FRAME_LEN, 0);
    for _ in 0..SILENT_MPEG_FRAMES {
        synthetic.extend_from_slice(&silence);
    }
    let file = MpegFile::read_from(&mut Cursor::new(synthetic), tag_only_options()).ok()?;
    file.id3v2().cloned()
}

/// Whether the backend reads an ID3v2 block in this container, but does not write one
/// (#1086). Other programs put them there, at the start of the file.
fn has_read_only_id3v2(container: FileType) -> bool {
    matches!(container, FileType::Flac | FileType::Ape | FileType::Mpc)
}

/// Put `block` at the start of the file at `path`, in the place of an ID3v2 block that is
/// there: a file with two of them is not read any more. Nothing is written when it is
/// there already.
fn put_id3v2_in_front(path: &Path, container: FileType, block: &[u8]) -> Result<(), TagIoError> {
    let there = raw_id3v2_block(path, container)?.map_or(0, |there| there.len());
    let now = std::fs::read(path)?;
    if now[..there] == *block {
        return Ok(());
    }
    rewrite_in_place(path, &now, &[block, &now[there..]].concat())
}

/// `tag` with flags that say what the backend is about to write: plain data
/// (#1020). It reads an unsynchronised or compressed frame into plain data and
/// writes it back that way, but keeps the flags the frame and the tag came with,
/// and a reader that follows them then fails on the frame or takes the zero out
/// of every `FF 00` in it. An encrypted frame is raw bytes that still are what
/// its flags say, and stays as it is. The frames inside a chapter or a table of
/// contents are written the same way, so theirs go too.
fn flagged_as_written(tag: &Id3v2Tag) -> Id3v2Tag {
    let mut tag = tag.clone();
    let mut flags = *tag.flags();
    flags.unsynchronisation = false;
    tag.set_flags(flags);
    tag.retain_mut(flag_as_written);
    tag
}

/// [`flagged_as_written`] for one frame and the frames it holds.
fn flag_as_written(frame: &mut Frame<'static>) -> bool {
    let mut flags = frame.flags();
    if flags.encryption.is_none() {
        flags.unsynchronisation = false;
        flags.data_length_indicator = None;
        flags.compression = false;
        frame.set_flags(flags);
    }
    match frame {
        Frame::Chapter(chapter) => chapter.children.retain_mut(flag_as_written),
        Frame::TableOfContents(contents) => contents.children.retain_mut(flag_as_written),
        _ => {}
    }
    true
}

/// The frames the backend discards from an ID3v2.3 write as 2.4-only (#667).
/// The sort-order ones among them are a de-facto standard in 2.3 tags, and the
/// rest are worth keeping as much as any frame a file carries.
const FRAMES_A_V23_WRITE_DROPS: [&str; 14] = [
    "ASPI", "EQU2", "RVA2", "SEEK", "SIGN", "TDEN", "TDRL", "TDTG", "TMOO", "TPRO", "TSOA", "TSOP",
    "TSOT", "TSST",
];

/// Each frame of `tag` a 2.3 write would drop, as its id and its body encoded
/// for 2.3 by the backend's own frame encoders (#667). A frame of a kind none of
/// them covers is left to the drop, as before.
fn frames_dropped_from_v23(tag: &Id3v2Tag, options: WriteOptions) -> Vec<([u8; 4], Vec<u8>)> {
    tag.into_iter()
        .filter(|frame| FRAMES_A_V23_WRITE_DROPS.contains(&frame.id().as_str()))
        .filter_map(|frame| {
            let body = match frame {
                Frame::Text(text) => text.as_bytes(options).ok()?,
                Frame::Timestamp(timestamp) => timestamp.as_bytes(options).ok()?,
                Frame::RelativeVolumeAdjustment(volume) => volume.as_bytes(options).ok()?,
                Frame::Binary(binary) => binary.data.to_vec(),
                _ => return None,
            };
            let id = <[u8; 4]>::try_from(frame.id().as_str().as_bytes()).ok()?;
            Some((id, body))
        })
        .collect()
}

/// `block`, an ID3v2.3 block, with `frames` added after its last frame (#667).
/// `None`, leaving the block as it is, when there is nothing to add or the block
/// is not a plain 2.3 one this can walk: unsynchronised, with an extended
/// header, or with a frame running past its end.
fn splice_v23_frames(block: &[u8], frames: &[([u8; 4], Vec<u8>)]) -> Option<Vec<u8>> {
    if frames.is_empty()
        || block.len() < 10
        || &block[..3] != b"ID3"
        || block[3] != 3
        || block[5] & 0xC0 != 0
    {
        return None;
    }
    let size = syncsafe_u32(&block[6..10]) as usize;
    let end = (10 + size).min(block.len());
    let mut pos = 10;
    while pos + 10 <= end && block[pos] != 0 {
        let frame_size = u32::from_be_bytes(block[pos + 4..pos + 8].try_into().ok()?) as usize;
        pos += 10 + frame_size;
    }
    if pos > end {
        return None;
    }
    let mut added = Vec::new();
    for (id, body) in frames {
        added.extend_from_slice(id);
        added.extend_from_slice(&u32::try_from(body.len()).ok()?.to_be_bytes());
        added.extend_from_slice(&[0, 0]);
        added.extend_from_slice(body);
    }
    let new_size = u32::try_from(size + added.len())
        .ok()
        .filter(|size| *size < 1 << 28)?;
    let mut spliced = Vec::with_capacity(block.len() + added.len());
    spliced.extend_from_slice(&block[..6]);
    spliced.extend_from_slice(&syncsafe_bytes(new_size));
    spliced.extend_from_slice(&block[10..pos]);
    spliced.extend_from_slice(&added);
    spliced.extend_from_slice(&block[pos..]);
    Some(spliced)
}

/// Put `id3_bytes` into an AIFF or a WAV as its `ID3 ` chunk — or, given
/// `None`, take the chunk out — rebuilding the container by hand (#358, #505).
///
/// Every other chunk — `COMM`/`SSND` or `fmt `/`data` (the audio), `COMT`,
/// `LIST`, `JUNK` and the rest — is kept byte for byte; any existing ID3 chunk
/// (`ID3 ` or `id3 `) is replaced, and anything past the first unreadable chunk
/// (junk another encoder appended, #357, or a broken write left, #505) is
/// dropped. The fresh `ID3 ` chunk goes last, with no reserved padding. The
/// size in the header is recomputed, never trusted: a WAV whose RIFF size falls
/// short of the file is walked to its real end, so the chunks past the stated
/// size are kept and the stale size corrected.
///
/// Returns `false`, touching nothing, for a file that is not a FORM/AIFF or a
/// RIFF/WAVE — or one whose audio this walk cannot reach, so that a rebuild
/// could never lose it. Written in place, by [`rewrite_in_place`].
fn write_iff_id3(path: &Path, id3_bytes: Option<&[u8]>) -> Result<bool, TagIoError> {
    let raw = std::fs::read(path)?;
    if raw.len() < 12 {
        return Ok(false);
    }
    let (big_endian, audio_id): (bool, &[u8; 4]) = match (&raw[0..4], &raw[8..12]) {
        (b"FORM", _) => (true, b"SSND"),
        (b"RIFF", b"WAVE") => (false, b"data"),
        _ => return Ok(false),
    };
    let read_size = |bytes: [u8; 4]| {
        if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    let write_size = |size: u32| {
        if big_endian {
            size.to_be_bytes()
        } else {
            size.to_le_bytes()
        }
    };

    // Keep every valid chunk except an existing ID3 one; stop at the first
    // chunk that isn't well-formed, which is where a broken container's junk
    // begins.
    let mut body: Vec<u8> = Vec::new();
    let mut saw_audio = false;
    let mut pos = 12usize;
    while pos + 8 <= raw.len() {
        let id = &raw[pos..pos + 4];
        let size = read_size([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
        let payload_end = pos + 8 + size;
        let id_ok = id.iter().all(|b| b.is_ascii_graphic() || *b == b' ');
        if !id_ok || payload_end > raw.len() {
            break;
        }
        if id == audio_id {
            saw_audio = true;
        }
        let chunk_end = (payload_end + (size & 1)).min(raw.len());
        if !id.eq_ignore_ascii_case(b"ID3 ") {
            body.extend_from_slice(&raw[pos..chunk_end]);
        }
        pos = chunk_end;
    }
    if !saw_audio {
        return Ok(false);
    }

    // The fresh ID3 chunk, word-aligned.
    if let Some(id3_bytes) = id3_bytes {
        body.extend_from_slice(b"ID3 ");
        body.extend_from_slice(&write_size(id3_bytes.len() as u32));
        body.extend_from_slice(id3_bytes);
        if id3_bytes.len() % 2 == 1 {
            body.push(0);
        }
    }

    let container_size = (4 + body.len()) as u32; // the form type plus the chunks
    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(&raw[0..4]);
    out.extend_from_slice(&write_size(container_size));
    out.extend_from_slice(&raw[8..12]);
    out.extend_from_slice(&body);

    rewrite_in_place(path, &raw, &out)?;
    Ok(true)
}

/// Turn the file at `path`, whose bytes are `old`, into `new` (#620): through a
/// handle on the file itself, so it keeps its mode, owner, hard links and
/// extended attributes, and a read-only file is refused as every other format's
/// write refuses it. A temp file renamed over the original lost all of that.
/// Only the 12-byte container header and what follows the first changed byte
/// are written; the `ID3 ` chunk sits after the audio, which then stays put.
fn rewrite_in_place(path: &Path, old: &[u8], new: &[u8]) -> Result<(), TagIoError> {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    let header = new.len().min(12);
    let from = header
        + old
            .get(header..)
            .unwrap_or_default()
            .iter()
            .zip(&new[header..])
            .take_while(|(was, now)| was == now)
            .count();
    file.seek(SeekFrom::Start(from as u64))?;
    file.write_all(&new[from..])?;
    file.set_len(new.len() as u64)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&new[..header])?;
    file.flush()?;
    Ok(())
}

/// Rebuild a malformed AIFF whose chunk chain is severed after the audio.
///
/// The trigger is real: an AIFF export that appends its own metadata as junk
/// past the standard chunks (a bogus chunk with a length larger than the file,
/// a dangling ID3 tag) leaves a file every parser reads — the audio and the
/// leading chunks are intact — but none can rewrite, because the walk hits the
/// break. This keeps the leading chunks that parse cleanly (through `SSND`, the
/// audio) and drops everything from the break onward, then rewrites a clean
/// `FORM`. The audio and the standard metadata chunks are preserved byte for
/// byte; only the unreadable trailing junk is lost, which is exactly what a tag
/// write is about to replace.
///
/// Returns `true` when it rebuilt the file, `false` when there was nothing to
/// repair (a well-formed AIFF, or one this can't safely rewrite). Never touches
/// a file whose chunks all parse to its end, so a healthy AIFF is left alone.
/// Written in place, by [`rewrite_in_place`].
fn repair_aiff_container(path: &Path) -> Result<bool, TagIoError> {
    let bytes = std::fs::read(path)?;
    // A FORM/AIFF (or AIFF-C) header, or there is nothing here to repair.
    if bytes.len() < 12 || &bytes[0..4] != b"FORM" {
        return Ok(false);
    }
    let form_type = &bytes[8..12];
    if form_type != b"AIFF" && form_type != b"AIFC" {
        return Ok(false);
    }

    // Walk the chunks, keeping the valid leading run. A chunk is valid when its
    // four-byte id is printable and its payload fits inside the file; the first
    // one that isn't is the break.
    let mut pos = 12usize;
    let mut kept_end = 12usize;
    let mut saw_ssnd = false;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let payload_end = pos + 8 + size;
        let id_ok = id.iter().all(|b| b.is_ascii_graphic() || *b == b' ');
        if !id_ok || payload_end > bytes.len() {
            break;
        }
        if id == b"SSND" {
            saw_ssnd = true;
        }
        // Chunks are word-aligned: an odd length carries a pad byte.
        kept_end = (payload_end + (size & 1)).min(bytes.len());
        pos = kept_end;
    }

    // Repair only a file that actually broke *after* its audio: no audio means
    // this isn't a file we can safely shorten, and a chain that reached the end
    // is well-formed and must be left untouched.
    if !saw_ssnd || kept_end >= bytes.len() {
        return Ok(false);
    }

    let body = &bytes[12..kept_end];
    let form_size = (4 + body.len()) as u32; // the form-type plus the kept chunks
    let mut rebuilt = Vec::with_capacity(12 + body.len());
    rebuilt.extend_from_slice(b"FORM");
    rebuilt.extend_from_slice(&form_size.to_be_bytes());
    rebuilt.extend_from_slice(form_type);
    rebuilt.extend_from_slice(body);

    rewrite_in_place(path, &bytes, &rebuilt)?;
    Ok(true)
}

/// Tags that describe how the file was MADE, not what it holds (#197): the
/// encoder and its settings (`TSSE`/`TENC`), and the two technical statements
/// about the audio itself (`TLEN` length in milliseconds, `TFLT` file type).
/// They are provenance, in the same class as the LAME header and the DJ cue
/// points the write pipeline already leaves alone — so the model neither offers
/// them for editing nor destroys them: they are skipped on read and carried
/// over on write, by both writers.
///
/// Stated twice because the two sides work on different things: the reader and
/// the generic writer hold lofty [`ItemKey`]s, the ID3v2 carry loop holds
/// concrete frames. The four ids are spelled the same in ID3v2.3 and 2.4.
///
/// `TSSE` reads back as `EncoderSoftware` on the 0.25 backend where it used to
/// be `EncoderSettings` — the same frame under a second name, so both belong
/// here. `ItemKey::FileType` is gone with that backend and `TFLT` no longer maps
/// to any key at all, which leaves it a frame the model never sees; the frame-id
/// half below is what keeps it (#201).
fn is_provenance_key(key: ItemKey) -> bool {
    matches!(
        key,
        ItemKey::EncoderSettings | ItemKey::EncoderSoftware | ItemKey::EncodedBy | ItemKey::Length
    )
}

fn is_provenance_frame_id(id: &str) -> bool {
    matches!(id, "TSSE" | "TENC" | "TLEN" | "TFLT")
}

/// Whether a frame is one the text-only [`TagMap`] already represents, and so
/// must come from the model rather than being carried over from the old tag.
fn is_model_text_frame(frame: &Frame<'_>) -> bool {
    // Not represented, and not to be dropped either (#197) — the carry loop is
    // what keeps these, since every other text frame the model doesn't hold is
    // deliberately left behind.
    if is_provenance_frame_id(frame.id().as_str()) {
        return false;
    }
    // TDRC (recording time) is a `Timestamp` frame, not `Text`, but the model
    // round-trips it as `Year`. Without excluding the original, a file left with
    // a stale/duplicate TDRC (e.g. two TDRC frames from another tagger) leaks the
    // old year back on write and overwrites the value we just set. The other
    // timestamp frames come back through the model too, as fields of their
    // own, so carrying them as well left two of each on every write (#504).
    matches!(
        frame,
        Frame::Text(_) | Frame::UserText(_) | Frame::Comment(_)
    ) || is_timestamp_frame_id(frame.id().as_str())
        || frame.id().as_str() == "WOAF"
}

/// The file's concrete ID3v2 tag, if it has one. Dispatches on the container so
/// it works for every ID3v2-carrying format (MP3, AAC, AIFF, WAV), reading the
/// concrete tag lofty's generic representation can't fully reproduce.
fn read_id3v2(
    path: &Path,
    container: FileType,
    options: ParseOptions,
) -> Result<Option<Id3v2Tag>, TagIoError> {
    let mut tag = parse_id3v2(path, container, options)?;
    // Every write, undo snapshot and revision switch starts here, so this is
    // where a timestamp lofty would trim gets its text back (#504). Only a tag
    // that has timestamp frames pays for reading the block a second time.
    if let Some(tag) = tag.as_mut() {
        if (&*tag)
            .into_iter()
            .any(|frame| is_timestamp_frame_id(frame.id().as_str()))
        {
            if let Some(block) = raw_id3v2_block(path, container)? {
                keep_timestamp_text(tag, &block);
            }
        }
        // The links too: the parse keeps one per description (#1010).
        if has_links(tag) {
            if let Some(block) = raw_id3v2_block(path, container)? {
                keep_links(tag, &block);
            }
        }
    }
    Ok(tag)
}

/// The file's ID3v2 tag as the backend parses it, nothing put back yet.
fn parse_id3v2(
    path: &Path,
    container: FileType,
    options: ParseOptions,
) -> Result<Option<Id3v2Tag>, TagIoError> {
    read_like_the_ladder(options, |options| {
        let mut file = buffered(path)?;
        Ok(match Some(container) {
            Some(FileType::Mpeg) => read_mpeg_past_undecodable_frames(path, &mut file, options)?
                .id3v2()
                .cloned(),
            Some(FileType::Aac) => AacFile::read_from(&mut file, options)?.id3v2().cloned(),
            Some(FileType::Aiff) => AiffFile::read_from(&mut file, options)?.id3v2().cloned(),
            Some(FileType::Wav) => WavFile::read_from(&mut file, options)?.id3v2().cloned(),
            _ => None,
        })
    })
}

/// The ID3v2 frames lofty reads as dates (#504).
const TIMESTAMP_FRAME_IDS: [&str; 5] = ["TDEN", "TDOR", "TDRC", "TDRL", "TDTG"];

fn is_timestamp_frame_id(id: &str) -> bool {
    TIMESTAMP_FRAME_IDS.contains(&id)
}

/// The file's ID3v2 block as it sits on disk, header included: at the start of
/// an MP3 or AAC stream, or of a file the backend only reads one in
/// ([`has_read_only_id3v2`]), or the `ID3 ` chunk of an AIFF or a WAV. Read by
/// seeking, so the audio is never loaded.
fn raw_id3v2_block(path: &Path, container: FileType) -> Result<Option<Vec<u8>>, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 12];
    match container {
        FileType::Mpeg | FileType::Aac | FileType::Flac | FileType::Ape | FileType::Mpc => {
            if file.read_exact(&mut header[..10]).is_err() || &header[..3] != b"ID3" {
                return Ok(None);
            }
            let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
            let len = 10 + syncsafe_u32(&header[6..10]) as usize + footer;
            let mut block = vec![0u8; len];
            file.seek(SeekFrom::Start(0))?;
            if file.read_exact(&mut block).is_err() {
                return Ok(None);
            }
            Ok(Some(block))
        }
        FileType::Aiff | FileType::Wav => {
            let big_endian = container == FileType::Aiff;
            if file.read_exact(&mut header).is_err() {
                return Ok(None);
            }
            let mut pos = 12u64;
            let mut chunk = [0u8; 8];
            loop {
                file.seek(SeekFrom::Start(pos))?;
                if file.read_exact(&mut chunk).is_err() {
                    return Ok(None);
                }
                let size_bytes = [chunk[4], chunk[5], chunk[6], chunk[7]];
                let size = if big_endian {
                    u32::from_be_bytes(size_bytes)
                } else {
                    u32::from_le_bytes(size_bytes)
                } as u64;
                if chunk[..4].eq_ignore_ascii_case(b"ID3 ") {
                    let mut block = vec![0u8; size as usize];
                    if file.read_exact(&mut block).is_err() {
                        return Ok(None);
                    }
                    return Ok(Some(block));
                }
                pos += 8 + size + (size & 1);
            }
        }
        _ => Ok(None),
    }
}

/// Refuse to write a file whose tags run to its very end — a FLAC with no
/// audio frame after its metadata, an MP3 or AAC that is nothing but an ID3v2
/// block (#416). The tag library's writer cuts such a file to the wrong
/// length when its tags get shorter (lofty-rs#731), destroying what is left
/// of it. A real track always has audio after its tags, so this costs one
/// nothing; the only shape that could be damaged gets an honest error instead,
/// before anything is touched.
fn ensure_audio_after_tags(path: &Path) -> Result<(), TagIoError> {
    if tags_reach_eof(path)? {
        return Err(TagIoError::Malformed(format!(
            "{} holds tags but no audio after them; writing to it could cut it short",
            path.display()
        )));
    }
    Ok(())
}

/// One box of an MP4 file, as [`mp4_boxes`] finds it.
#[derive(Debug, Clone, Copy)]
struct Mp4Box {
    /// Where the box starts, its header included.
    start: u64,
    kind: [u8; 4],
    /// The size of its header: 8, or 16 with a 64-bit size.
    header: u64,
    /// Its whole size, its header included.
    size: u64,
}

impl Mp4Box {
    fn end(&self) -> u64 {
        self.start + self.size
    }

    /// Where its children start. A `meta` box is a full box (four bytes of
    /// version and flags before its children) in MP4, but not in the older
    /// QuickTime layout, where a child's size comes right after the header.
    fn body<R: std::io::Read + std::io::Seek>(&self, source: &mut R) -> std::io::Result<u64> {
        use std::io::SeekFrom;
        let body = self.start + self.header;
        if &self.kind != b"meta" {
            return Ok(body);
        }
        let mut probe = [0u8; 8];
        source.seek(SeekFrom::Start(body))?;
        if source.read_exact(&mut probe).is_ok() && probe[4..8].iter().all(u8::is_ascii_graphic) {
            return Ok(body);
        }
        Ok(body + 4)
    }
}

/// The boxes of the MP4 at `source` from `start` to `end`, one level deep,
/// read by seeking. A box whose size does not fit ends the list.
fn mp4_boxes<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    start: u64,
    end: u64,
) -> std::io::Result<Vec<Mp4Box>> {
    use std::io::SeekFrom;
    let mut boxes = Vec::new();
    let mut pos = start;
    while pos + 8 <= end && boxes.len() < IFF_CHUNK_WALK_LIMIT {
        let mut head = [0u8; 16];
        source.seek(SeekFrom::Start(pos))?;
        source.read_exact(&mut head[..8])?;
        let kind = [head[4], head[5], head[6], head[7]];
        let (header, size) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            0 => (8, end - pos),
            1 => {
                if pos + 16 > end {
                    break;
                }
                source.read_exact(&mut head[8..16])?;
                let mut wide = [0u8; 8];
                wide.copy_from_slice(&head[8..16]);
                (16, u64::from_be_bytes(wide))
            }
            size => (8, u64::from(size)),
        };
        if size < header || pos + size > end {
            break;
        }
        boxes.push(Mp4Box {
            start: pos,
            kind,
            header,
            size,
        });
        pos += size;
    }
    Ok(boxes)
}

/// The first child of `parent` of the given kind.
fn mp4_child<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    parent: &Mp4Box,
    kind: &[u8; 4],
) -> std::io::Result<Option<Mp4Box>> {
    let body = parent.body(source)?;
    Ok(mp4_boxes(source, body, parent.end())?
        .into_iter()
        .find(|child| &child.kind == kind))
}

/// The `moov.udta.meta` box of an MP4 file, the one the tag library writes
/// its `ilst` into, and the top-level boxes; `None` when the file does not
/// open with an `ftyp` box.
fn mp4_tag_meta<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    len: u64,
) -> std::io::Result<Option<(Vec<Mp4Box>, Option<Mp4Box>)>> {
    let top = mp4_boxes(source, 0, len)?;
    if top.first().map(|first| &first.kind) != Some(b"ftyp") {
        return Ok(None);
    }
    let Some(moov) = top.iter().find(|b| &b.kind == b"moov").copied() else {
        return Ok(Some((top, None)));
    };
    let Some(udta) = mp4_child(source, &moov, b"udta")? else {
        return Ok(Some((top, None)));
    };
    let meta = mp4_child(source, &udta, b"meta")?;
    Ok(Some((top, meta)))
}

/// The atoms of the MP4 file's own `ilst` as they are on disk, each with its
/// `data` children as raw values, for [`keep_unread_ilst_atoms`]. Freeform
/// (`----`) atoms are left out: the tag library reads every one of them.
fn raw_ilst_atoms(path: &Path) -> Result<Vec<Atom<'static>>, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let Some((_, Some(meta))) = mp4_tag_meta(&mut file, len)? else {
        return Ok(Vec::new());
    };
    let Some(ilst) = mp4_child(&mut file, &meta, b"ilst")? else {
        return Ok(Vec::new());
    };
    let mut atoms = Vec::new();
    for atom in mp4_boxes(&mut file, ilst.start + ilst.header, ilst.end())? {
        if &atom.kind == b"----" {
            continue;
        }
        let mut values = Vec::new();
        for data in mp4_boxes(&mut file, atom.start + atom.header, atom.end())? {
            // Type (4: a version byte and a 24-bit type code), locale (4),
            // then the value.
            if &data.kind != b"data" || data.size < data.header + 8 {
                continue;
            }
            let mut head = [0u8; 8];
            file.seek(SeekFrom::Start(data.start + data.header))?;
            file.read_exact(&mut head)?;
            let code = u32::from_be_bytes([0, head[1], head[2], head[3]]);
            let mut value = vec![0u8; (data.size - data.header - 8) as usize];
            file.read_exact(&mut value)?;
            values.push(AtomData::Unknown {
                code: DataType::from(code),
                data: value,
            });
        }
        if let Some(raw) = Atom::from_collection(AtomIdent::Fourcc(atom.kind), values) {
            atoms.push(raw);
        }
    }
    Ok(atoms)
}

/// Put back into `ilst`, the tag about to be written over the MP4 at `path`,
/// every atom of the file's own `ilst` that the tag library could not read
/// (#1007), exactly as the file has it.
///
/// The library reads a 64-bit integer under the 32-bit signed integer type
/// code only for `plID`. A store catalog id (`cnID`) above 2^31 stored the same
/// way fails to parse, is skipped, and a save left it out. The model never
/// held such an atom, so it was never the model's to drop. An atom the model
/// states (a broken `trkn` the user has since filled in) is the model's, and
/// stays as the model has it.
fn keep_unread_ilst_atoms(path: &Path, ilst: &mut Ilst) -> Result<(), TagIoError> {
    let raw = raw_ilst_atoms(path)?;
    if raw.is_empty() {
        return Ok(());
    }
    let read = Mp4File::read_from(&mut buffered(path)?, tag_only_options())?
        .ilst()
        .cloned();
    for atom in raw {
        let was_read = read
            .as_ref()
            .is_some_and(|read| read.get(atom.ident()).is_some());
        if !was_read && ilst.get(atom.ident()).is_none() {
            ilst.insert(atom);
        }
    }
    Ok(())
}

/// Refuse to write an MP4 whose layout the tag library's writer damages, before
/// anything is touched:
///
/// - A fragmented MP4 (#1005), with `moof` boxes after `moov`. A write grows
///   `moov` and moves every fragment, but the library leaves the absolute
///   offset in each fragment's `tfhd` as it was, so the audio stops decoding.
/// - An MP4 whose tag `meta` uses the QuickTime `mdta` handler (#1006), where
///   a `keys` box names the `ilst` items by number. The library does not read
///   those items and writes its own atoms over them, so every keyed value is
///   lost and the `keys` box no longer matches.
fn ensure_mp4_layout_the_writer_keeps(path: &Path) -> Result<(), TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let Some((top, meta)) = mp4_tag_meta(&mut file, len)? else {
        return Ok(());
    };
    if top.iter().any(|b| &b.kind == b"moof") {
        return Err(TagIoError::UnsupportedFormat(format!(
            "{} is a fragmented MP4; writing tags to it would break its audio",
            path.display()
        )));
    }
    let Some(meta) = meta else {
        return Ok(());
    };
    let Some(hdlr) = mp4_child(&mut file, &meta, b"hdlr")? else {
        return Ok(());
    };
    // Version and flags (4), pre-defined (4), then the handler type.
    let mut handler = [0u8; 4];
    file.seek(SeekFrom::Start(hdlr.start + hdlr.header + 8))?;
    if file.read_exact(&mut handler).is_ok() && &handler == b"mdta" {
        return Err(TagIoError::UnsupportedFormat(format!(
            "{} keeps its tags as QuickTime keys; writing tags to it would lose them",
            path.display()
        )));
    }
    Ok(())
}

/// Refuse to write an MP3 or an AAC whose ID3v2 tag sits after other data
/// (#720). The tag library looks for the old tag within the junk window it is
/// given and replaces everything from the start of the file to that tag's end
/// with the new one, the junk included. When the first bytes are a damaged
/// header (an `ID3` with a broken magic, a WAV whose `RIFF` went wrong, read as
/// MP3 because of the tag further in), that junk is the file itself, and a
/// write cut away the audio before the tag. Zero bytes are refused as well:
/// dropping them loses nothing, but a file that reads only by way of skipping
/// junk to a tag reads differently once the tag starts it, and the fuzzer found
/// one that a write past zero bytes left unreadable.
fn ensure_nothing_before_id3v2(path: &Path) -> Result<(), TagIoError> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path)?
        .take(STUBBORN_JUNK_BYTES as u64 + 10)
        .read_to_end(&mut head)?;
    if head.starts_with(b"ID3") {
        return Ok(());
    }
    if buried_id3v2_header(&head).is_none()
        || !matches!(container_of(path), Ok(Some(FileType::Mpeg | FileType::Aac)))
    {
        return Ok(());
    }
    Err(TagIoError::Malformed(format!(
        "{} has data before its ID3v2 tag, which a write would cut off; the start of the file looks damaged",
        path.display()
    )))
}

/// The biggest chapter frame body [`ensure_no_nested_chapter_frames`] reads to
/// look inside. Real chapters hold a title and perhaps a picture.
const CHAPTER_BODY_LIMIT: u64 = 32 * 1024 * 1024;

/// How many chunks of a WAV or AIFF the check below walks looking for the ID3
/// chunk before it gives up.
const IFF_CHUNK_WALK_LIMIT: usize = 100_000;

/// Refuse a file whose ID3v2 tag holds a chapter frame inside another chapter
/// frame (#859, lofty-rs#784). The tag library parses the inner frame by
/// recursing, once per level, so a few hundred levels of a 30 KB file overflow
/// the stack and abort the whole process. A stack overflow is not a panic, so
/// [`guarded`] cannot turn it into an error as it does the rest. The spec has
/// chapters point at each other by element id and never nest, so a file that
/// does is damaged and is refused before the library sees it, on a read and on a
/// write. Only frame headers are walked, so a tag full of artwork is not read.
fn ensure_no_nested_chapter_frames(path: &Path) -> Result<(), TagIoError> {
    if has_nested_chapter_frames(path).unwrap_or(false) {
        return Err(TagIoError::Malformed(format!(
            "{} is damaged: its ID3v2 tag has chapter frames inside chapter frames, which overflow the tag library's stack",
            path.display()
        )));
    }
    Ok(())
}

/// Whether the ID3v2 tag the tag library would read from `path` (the leading
/// one, one after junk, or the `ID3 ` chunk of a WAV or AIFF) nests chapter
/// frames. Anything this cannot walk counts as not nesting.
fn has_nested_chapter_frames(path: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut head = Vec::new();
    (&mut file)
        .take(STUBBORN_JUNK_BYTES as u64 + 10)
        .read_to_end(&mut head)?;
    if head.starts_with(b"ID3") {
        return id3v2_nests_chapter_frames(&mut file, 0, len);
    }
    if head.len() >= 12 && matches!(&head[..4], b"RIFF" | b"RF64" | b"FORM") {
        let little_endian = &head[..4] != b"FORM";
        let mut pos = 12u64;
        let mut chunk = [0u8; 8];
        for _ in 0..IFF_CHUNK_WALK_LIMIT {
            if pos + 8 > len {
                break;
            }
            file.seek(SeekFrom::Start(pos))?;
            file.read_exact(&mut chunk)?;
            let word = [chunk[4], chunk[5], chunk[6], chunk[7]];
            let size = u64::from(if little_endian {
                u32::from_le_bytes(word)
            } else {
                u32::from_be_bytes(word)
            });
            if matches!(&chunk[..4], b"ID3 " | b"id3 ")
                && id3v2_nests_chapter_frames(&mut file, pos + 8, len)?
            {
                return Ok(true);
            }
            pos += 8 + size + (size & 1);
        }
        return Ok(false);
    }
    match buried_id3v2_header(&head) {
        Some(at) if may_read_a_buried_id3v2(path) => {
            id3v2_nests_chapter_frames(&mut file, at as u64, len)
        }
        _ => Ok(false),
    }
}

/// Whether the tag library could read an ID3v2 tag that sits after other data
/// in `path` (#947). Only its MP3 reader looks past junk for one and only its
/// AAC reader picks one up between frames; an Ogg file's reader never reads
/// ID3v2 at all, so `ID3` bytes inside its pages are just data. The file is
/// read by the type its bytes suggest or, failing that, by its extension, so
/// both have to rule MP3 and AAC out. A type nothing names counts as either.
fn may_read_a_buried_id3v2(path: &Path) -> bool {
    let junk_searching = |file_type: Option<FileType>| {
        matches!(file_type, None | Some(FileType::Mpeg | FileType::Aac))
    };
    let guessed = buffered(path)
        .ok()
        .and_then(|source| Probe::new(source).guess_file_type().ok())
        .and_then(|probe| probe.file_type());
    junk_searching(guessed) || junk_searching(FileType::from_path(path))
}

/// [`has_nested_chapter_frames`] for the ID3v2 tag that starts at `start`.
fn id3v2_nests_chapter_frames(
    file: &mut std::fs::File,
    start: u64,
    len: u64,
) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut header = [0u8; 10];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut header)?;
    if &header[..3] != b"ID3" || !matches!(header[3], 3 | 4) {
        return Ok(false);
    }
    let version = header[3];
    let flags = header[5];
    let end = (start + 10 + u64::from(syncsafe_u32(&header[6..10]))).min(len);
    let tag_unsync = flags & 0x80 != 0;
    let mut pos = start + 10;
    // An extended header sits ahead of the frames: its size counts the bytes
    // after the size field in 2.3 and the whole header in 2.4.
    if flags & 0x40 != 0 {
        let mut size = [0u8; 4];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut size)?;
        pos += if version == 3 {
            4 + u64::from(u32::from_be_bytes(size))
        } else {
            u64::from(syncsafe_u32(&size))
        };
    }
    if version == 3 && tag_unsync {
        // The frame sizes of a 2.3 tag are those of its bytes before the extra
        // zero bytes went in, so the tag is walked from a copy without them.
        if end.saturating_sub(pos) > CHAPTER_BODY_LIMIT {
            return Ok(false);
        }
        let mut raw = vec![0u8; (end.saturating_sub(pos)) as usize];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut raw)?;
        let frames = without_unsynchronisation(&raw);
        let mut at = 0;
        while let Some(frame) = id3v2_frame_at(&frames, at, version) {
            if matches!(&frame.id, b"CHAP" | b"CTOC")
                && chapter_frame_nests(
                    &frames[frame.body.clone()],
                    &frame.id,
                    frame.flags,
                    version,
                    false,
                )
            {
                return Ok(true);
            }
            at = frame.next;
        }
        return Ok(false);
    }
    let mut frame_header = [0u8; 10];
    while pos + 10 <= end {
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut frame_header)?;
        let Some((id, flags, size)) = id3v2_frame_header(&frame_header, version) else {
            return Ok(false);
        };
        let next = pos + 10 + size as u64;
        // A frame whose size runs past the end of the tag is read by the tag
        // library up to that end (#889): a chapter frame there still holds
        // whatever frames follow it, so its clipped body is what is looked at.
        let overruns = next > end;
        if overruns && !matches!(&id, b"CHAP" | b"CTOC") {
            return Ok(false);
        }
        let size = if overruns {
            (end - pos - 10) as usize
        } else {
            size
        };
        if matches!(&id, b"CHAP" | b"CTOC") {
            if size as u64 > CHAPTER_BODY_LIMIT {
                // No real chapter is this big, and reading it is the cost the
                // header-only walk avoids: refuse it as one that nests.
                return Ok(true);
            }
            let mut body = vec![0u8; size];
            file.read_exact(&mut body)?;
            if chapter_frame_nests(&body, &id, flags, version, tag_unsync) {
                return Ok(true);
            }
        }
        if overruns {
            return Ok(false);
        }
        pos = next;
    }
    Ok(false)
}

/// One ID3v2.3 or 2.4 frame as [`id3v2_frame_at`] finds it.
struct Id3v2Frame {
    id: [u8; 4],
    flags: [u8; 2],
    /// Where the body sits in the data the frame was found in.
    body: std::ops::Range<usize>,
    /// Where the next frame starts.
    next: usize,
}

/// The id, the flags and the body size in the ten bytes of a frame header, or
/// `None` at padding. A header whose id is not a valid one still gives its size:
/// the tag library steps over such a frame and reads on (#905), so the walk
/// has to as well, or chapters behind it go unseen.
fn id3v2_frame_header(header: &[u8], version: u8) -> Option<([u8; 4], [u8; 2], usize)> {
    if header.len() < 10 || header[0] == 0 {
        return None;
    }
    let size = if version == 4 {
        syncsafe_u32(&header[4..8])
    } else {
        u32::from_be_bytes([header[4], header[5], header[6], header[7]])
    } as usize;
    Some((
        [header[0], header[1], header[2], header[3]],
        [header[8], header[9]],
        size,
    ))
}

/// The frame whose header starts at `pos` in `data`, or `None` at padding and
/// past the end of `data`. A frame whose size runs past the end of `data`
/// ends there, the way the tag library reads it (#889).
fn id3v2_frame_at(data: &[u8], pos: usize, version: u8) -> Option<Id3v2Frame> {
    let (id, flags, size) = id3v2_frame_header(data.get(pos..pos.checked_add(10)?)?, version)?;
    let body_start = pos + 10;
    let next = body_start.saturating_add(size).min(data.len());
    Some(Id3v2Frame {
        id,
        flags,
        body: body_start..next,
        next,
    })
}

/// Whether the body of a CHAP or CTOC frame, `id` and `flags` from its header,
/// holds another CHAP or CTOC.
/// A body this cannot make sense of (compressed, encrypted) counts as not
/// nesting.
fn chapter_frame_nests(
    body: &[u8],
    id: &[u8; 4],
    flags: [u8; 2],
    version: u8,
    tag_unsync: bool,
) -> bool {
    let Some(chapter) = chapter_frame_parts(body, id, flags, version, tag_unsync) else {
        return false;
    };
    let mut at = chapter.frames_start;
    while let Some(inner) = id3v2_frame_at(&chapter.body, at, version) {
        if matches!(&inner.id, b"CHAP" | b"CTOC") {
            return true;
        }
        at = inner.next;
    }
    false
}

/// A CHAP or CTOC frame body taken apart by [`chapter_frame_parts`].
struct ChapterParts {
    /// The element id, which names the chapter in the tag.
    element_id: String,
    /// The body without its grouping byte, data length and unsynchronisation.
    body: Vec<u8>,
    /// Where in `body` the frames the chapter holds start.
    frames_start: usize,
}

/// The body of a CHAP or CTOC frame, `id` and `flags` from its header, as
/// plain bytes, with its element id and where its own frames start. `None`
/// for a body this cannot make sense of (compressed, encrypted, cut short).
fn chapter_frame_parts(
    body: &[u8],
    id: &[u8; 4],
    flags: [u8; 2],
    version: u8,
    tag_unsync: bool,
) -> Option<ChapterParts> {
    let (compressed, encrypted, grouped, length_indicator, unsync) = if version == 4 {
        (
            flags[1] & 0x08 != 0,
            flags[1] & 0x04 != 0,
            flags[1] & 0x40 != 0,
            flags[1] & 0x01 != 0,
            flags[1] & 0x02 != 0 || tag_unsync,
        )
    } else {
        (
            flags[1] & 0x80 != 0,
            flags[1] & 0x40 != 0,
            flags[1] & 0x20 != 0,
            false,
            false,
        )
    };
    if compressed || encrypted {
        return None;
    }
    let prefix = usize::from(grouped) + 4 * usize::from(length_indicator);
    let body = body.get(prefix..)?;
    let body = if unsync {
        without_unsynchronisation(body)
    } else {
        body.to_vec()
    };
    // The element id ends at its first zero byte. A chapter then has 16 bytes
    // of times and offsets; a table of contents has its flags, the number of
    // entries and the entries, each ending in a zero byte.
    let nul = body.iter().position(|b| *b == 0)?;
    let element_id = body[..nul].iter().map(|&b| char::from(b)).collect();
    let mut pos = nul + 1;
    if id == b"CHAP" {
        pos += 16;
    } else {
        let &count = body.get(pos + 1)?;
        pos += 2;
        for _ in 0..count {
            let end = body
                .get(pos..)
                .and_then(|rest| rest.iter().position(|b| *b == 0))?;
            pos += end + 1;
        }
    }
    Some(ChapterParts {
        element_id,
        body,
        frames_start: pos,
    })
}

/// `data` with the zero byte after every `0xFF` taken out, the way a tag or a
/// frame written with unsynchronisation is read back.
fn without_unsynchronisation(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut bytes = data.iter().peekable();
    while let Some(&byte) = bytes.next() {
        out.push(byte);
        if byte == 0xFF && bytes.peek() == Some(&&0) {
            bytes.next();
        }
    }
    out
}

/// Refuse to write a WavPack file whose APE tag, by its own footer, starts
/// inside the last audio block (#768). The tag library's write takes the size
/// in the footer at its word and replaces that many bytes before the footer
/// with the new tag, without checking they hold a tag. When the size is damaged
/// and reaches back into the audio, the write cuts the end of the last block
/// away and the file no longer reads. A sound file's blocks always end where
/// its tag begins, so walking them costs a real file nothing.
fn ensure_ape_tag_clear_of_wavpack_blocks(path: &Path) -> Result<(), TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() || &magic != b"wvpk" {
        return Ok(());
    }
    let Some(tag_start) = ape_tag_start(&mut file, len)? else {
        return Ok(());
    };
    let mut pos = 0u64;
    let mut header = [0u8; 8];
    while pos < tag_start {
        file.seek(SeekFrom::Start(pos))?;
        if file.read_exact(&mut header).is_err() || &header[..4] != b"wvpk" {
            return Ok(());
        }
        let end = pos
            + 8
            + u64::from(u32::from_le_bytes([
                header[4], header[5], header[6], header[7],
            ]));
        if end > tag_start {
            return Err(TagIoError::Malformed(format!(
                "{} has an APE tag whose size reaches into the audio; writing to it would cut the audio short",
                path.display()
            )));
        }
        pos = end;
    }
    Ok(())
}

/// Refuse to write a file whose APE tag the tag library would cut wrongly
/// (#769). For a version 2000 tag its write always takes 32 bytes more than the
/// footer's size, for a header, and replaces them along with the tag. A tag
/// without a header (the format allows one) thus lost the 32 bytes of audio in
/// front of it on every write, and a tag whose size is damaged lost whatever
/// that size reached into. Only a header sitting where the library expects one
/// shows the bytes it is about to replace are the tag.
fn ensure_ape_tag_header_where_the_write_expects_it(path: &Path) -> Result<(), TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let Some((footer_end, footer)) = ape_footer(&mut file, len)? else {
        return Ok(());
    };
    let word = |at: usize| {
        u32::from_le_bytes([footer[at], footer[at + 1], footer[at + 2], footer[at + 3]])
    };
    if word(8) != 2000
        || !matches!(
            container_of(path),
            Ok(Some(
                FileType::Mpeg | FileType::Ape | FileType::Mpc | FileType::WavPack
            ))
        )
    {
        return Ok(());
    }
    if word(20) & (1 << 31) == 0 {
        return Err(TagIoError::Malformed(format!(
            "{} has an APE tag without a header; writing to it would cut 32 bytes of audio before the tag",
            path.display()
        )));
    }
    // A start before the file's beginning is refused by the library itself.
    let Some(header_at) = footer_end.checked_sub(u64::from(word(12)) + 32) else {
        return Ok(());
    };
    let mut header = [0u8; 8];
    file.seek(SeekFrom::Start(header_at))?;
    if file.read_exact(&mut header).is_err() || &header != b"APETAGEX" {
        return Err(TagIoError::Malformed(format!(
            "{} has an APE tag whose size reaches into the audio; writing to it would cut the audio short",
            path.display()
        )));
    }
    Ok(())
}

/// The APE footer at the end of `file`, and where it ends, looked for where the
/// tag library looks: at the very end, or just before an ID3v1 tag.
fn ape_footer(file: &mut std::fs::File, len: u64) -> Result<Option<(u64, [u8; 32])>, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut read_at = |at: u64, buf: &mut [u8]| -> Result<bool, TagIoError> {
        file.seek(SeekFrom::Start(at))?;
        Ok(file.read_exact(buf).is_ok())
    };
    let mut footer = [0u8; 32];
    if len >= 32 && read_at(len - 32, &mut footer)? && &footer[..8] == b"APETAGEX" {
        return Ok(Some((len, footer)));
    }
    let mut id3v1 = [0u8; 3];
    if len < 160 || !read_at(len - 128, &mut id3v1)? || &id3v1 != b"TAG" {
        return Ok(None);
    }
    let footer_end = len - 128;
    if !read_at(footer_end - 32, &mut footer)? || &footer[..8] != b"APETAGEX" {
        return Ok(None);
    }
    Ok(Some((footer_end, footer)))
}

/// Where the tag library's write takes the APE tag at the end of `file` to
/// start: the footer's size, plus the 32-byte header a version 2000 tag has,
/// counted back from the footer's end.
fn ape_tag_start(file: &mut std::fs::File, len: u64) -> Result<Option<u64>, TagIoError> {
    let Some((footer_end, footer)) = ape_footer(file, len)? else {
        return Ok(None);
    };
    let word = |at: usize| {
        u32::from_le_bytes([footer[at], footer[at + 1], footer[at + 2], footer[at + 3]])
    };
    let mut size = u64::from(word(12));
    if word(8) == 2000 {
        size += 32;
    }
    Ok(footer_end.checked_sub(size))
}

/// Where the tag library's write would find the old ID3v2 tag in `head`, the
/// file's first bytes: the first `ID3` inside its junk window, when a header it
/// accepts follows (a version from 2 to 4, and no 2.2 compression flag).
fn buried_id3v2_header(head: &[u8]) -> Option<usize> {
    let window = &head[..head.len().min(STUBBORN_JUNK_BYTES)];
    let at = window.windows(3).position(|bytes| bytes == b"ID3")?;
    let header = head.get(at..at + 10)?;
    let accepted = match header[3] {
        2 => header[5] & 0x40 == 0,
        3 | 4 => true,
        _ => false,
    };
    accepted.then_some(at)
}

/// Whether the file holds what the tag library mistakes for an ID3v1 tag (#614).
/// It takes `TAG` at 128 bytes from the end as one without checking, so an APE tag
/// that ends the file with those bytes at that offset (a 131-byte one always does:
/// the `TAG` of its own header lands there) is read as ID3v1, its real items are
/// not read at all, and the writer then writes over them. An APE footer in the last
/// 32 bytes says the file ends in an APE tag, so there is no ID3v1 tag after it.
fn tail_is_ape_tag_misread_as_id3v1(file: &mut std::fs::File) -> Result<bool, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() < 128 {
        return Ok(false);
    }
    let mut tail = [0u8; 128];
    file.seek(SeekFrom::End(-128))?;
    file.read_exact(&mut tail)?;
    Ok(is_ape_tag_misread_as_id3v1(&tail))
}

/// Refuse to write a file whose last 128 bytes start with the `TAG` of an
/// `APETAGEX` marker that does not end the file (#948). The tag library takes
/// `TAG` at that offset for an ID3v1 tag without checking, and a write puts the
/// new ID3v1 fields over the 128 bytes; a fuzzed MP3 with an APE header in its
/// audio 131 bytes from the end lost its last frames that way. When the file
/// ends in that APE tag (its footer in the last 32 bytes) the tag is padded
/// instead ([`pad_ape_tag_misread_as_id3v1`]). A real ID3v1 tag never starts
/// this way: one after an APE tag follows its footer, which ends in zeros.
fn ensure_no_id3v1_inside_an_ape_marker(path: &Path) -> Result<(), TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    if file.metadata()?.len() < 131 {
        return Ok(());
    }
    let mut tail = [0u8; 131];
    file.seek(SeekFrom::End(-131))?;
    file.read_exact(&mut tail)?;
    if &tail[..8] != b"APETAGEX" || is_ape_tag_misread_as_id3v1(&tail[3..]) {
        return Ok(());
    }
    Err(TagIoError::Malformed(format!(
        "{} is damaged: an APE tag marker sits where an ID3v1 tag is looked for, with more data behind it, which a write would overwrite",
        path.display()
    )))
}

/// The shape of [`tail_is_ape_tag_misread_as_id3v1`], in the last 128 bytes.
fn is_ape_tag_misread_as_id3v1(tail: &[u8]) -> bool {
    &tail[..3] == b"TAG" && &tail[96..104] == b"APETAGEX"
}

/// `bytes`, a file ending in an APE tag misread as ID3v1, with the `TAG` moved off
/// that offset. A zero byte after the last item does it: the tag states how many
/// items it holds, so what follows them is not read, and the size in its header and
/// footer counts it.
fn with_ape_tag_padded(mut bytes: Vec<u8>) -> Vec<u8> {
    const FOOTER: usize = 32;
    const SIZE_AT: usize = 12;
    // A value's own text can hold `TAG` again one byte on, hence more than once.
    for _ in 0..FOOTER {
        if bytes.len() < 128 || !is_ape_tag_misread_as_id3v1(&bytes[bytes.len() - 128..]) {
            break;
        }
        let footer = bytes.len() - FOOTER;
        let at = footer + SIZE_AT;
        let size = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let grown = size.wrapping_add(1).to_le_bytes();
        // The size leaves out the header, which sits right before what it counts.
        let header = bytes.len().checked_sub(size as usize + FOOTER);
        if let Some(header) = header.filter(|start| bytes[*start..].starts_with(b"APETAGEX")) {
            bytes[header + SIZE_AT..header + SIZE_AT + 4].copy_from_slice(&grown);
        }
        bytes[at..at + 4].copy_from_slice(&grown);
        bytes.insert(footer, 0);
    }
    bytes
}

/// Bring the file out of the shape [`tail_is_ape_tag_misread_as_id3v1`] finds. Before
/// a write, so that the writer finds the real tag and not one to write over (#710);
/// after one, because a tag that comes out at 131 bytes has that shape (#708) and
/// other software that trusts `TAG` would misread it too. Nothing in the tag changes.
fn pad_ape_tag_misread_as_id3v1(path: &Path) -> Result<(), TagIoError> {
    if !tail_is_ape_tag_misread_as_id3v1(&mut std::fs::File::open(path)?)? {
        return Ok(());
    }
    let before = std::fs::read(path)?;
    let after = with_ape_tag_padded(before.clone());
    rewrite_in_place(path, &before, &after)?;
    Ok(())
}

/// Whether the file ends where its tags do: an ID3v2 block at the start that
/// runs to the end, or a FLAC's metadata blocks that do. Every other shape —
/// a container with its own structure, a file with audio after its tags —
/// answers `false`.
fn tags_reach_eof(path: &Path) -> Result<bool, TagIoError> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut pos = 0u64;
    // An ID3v2 block first: where MP3 and AAC keep their tag, and one a FLAC
    // can carry ahead of its `fLaC` marker.
    let mut head = [0u8; 10];
    if file.read_exact(&mut head).is_ok() && &head[..3] == b"ID3" {
        let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
        pos = 10 + u64::from(syncsafe_u32(&head[6..10])) + footer;
        if pos >= len {
            return Ok(true);
        }
    }
    file.seek(SeekFrom::Start(pos))?;
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() || &magic != b"fLaC" {
        return Ok(false);
    }
    pos += 4;
    loop {
        let mut header = [0u8; 4];
        file.seek(SeekFrom::Start(pos))?;
        if file.read_exact(&mut header).is_err() {
            return Ok(true);
        }
        pos += 4 + u64::from(u32::from_be_bytes([0, header[1], header[2], header[3]]));
        if header[0] & 0x80 != 0 {
            return Ok(pos >= len);
        }
    }
}

fn syncsafe_u32(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |acc, byte| (acc << 7) | u32::from(byte & 0x7F))
}

fn syncsafe_bytes(value: u32) -> [u8; 4] {
    [
        ((value >> 21) & 0x7F) as u8,
        ((value >> 14) & 0x7F) as u8,
        ((value >> 7) & 0x7F) as u8,
        (value & 0x7F) as u8,
    ]
}

/// The timestamp frames of a raw ID3v2 block whose text lofty would not write
/// back as it found it (#504). lofty parses `TDEN`/`TDRC`/… into a date, and a
/// timestamp written with a space where ID3v2.4 wants a `T` —
/// `2010-05-27 14:43:18`, as ffmpeg writes it — parses as `2010-05-27`, so a
/// plain re-save drops the time. A frame whose text survives the round trip is
/// not listed; nor is anything this walk cannot read safely — a tag or frame
/// that is unsynchronised, compressed or encrypted, a non-ASCII value.
fn lossy_timestamps(block: &[u8]) -> Vec<(String, String)> {
    let mut lossy = Vec::new();
    if block.len() < 10 || &block[..3] != b"ID3" {
        return lossy;
    }
    let version = block[3];
    let flags = block[5];
    if !(version == 3 || version == 4) || flags & 0x80 != 0 {
        return lossy;
    }
    let end = (10 + syncsafe_u32(&block[6..10]) as usize).min(block.len());
    let mut pos = 10;
    if flags & 0x40 != 0 && block.len() >= 14 {
        pos += if version == 4 {
            syncsafe_u32(&block[10..14]) as usize
        } else {
            4 + u32::from_be_bytes([block[10], block[11], block[12], block[13]]) as usize
        };
    }
    while pos + 10 <= end && block[pos] != 0 {
        let id = &block[pos..pos + 4];
        let size = if version == 4 {
            syncsafe_u32(&block[pos + 4..pos + 8])
        } else {
            u32::from_be_bytes([
                block[pos + 4],
                block[pos + 5],
                block[pos + 6],
                block[pos + 7],
            ])
        } as usize;
        let format_flags = block[pos + 9];
        let start = pos + 10;
        pos = start + size;
        if pos > end {
            break;
        }
        let encoded = if version == 4 {
            format_flags & 0x0F != 0
        } else {
            format_flags & 0xE0 != 0
        };
        let Ok(id) = std::str::from_utf8(id) else {
            continue;
        };
        if encoded || !is_timestamp_frame_id(id) || size < 2 {
            continue;
        }
        let Some(text) = timestamp_text(&block[start..pos]) else {
            continue;
        };
        let reread = text
            .parse::<Timestamp>()
            .ok()
            .map(|stamp| stamp.to_string());
        if reread.as_deref() != Some(text.as_str()) {
            lossy.push((id.to_string(), text));
        }
    }
    lossy
}

/// The text of a timestamp frame's content (an encoding byte, then the text),
/// without its terminator. `None` unless it is plain ASCII — which every
/// timestamp is — in any of the four ID3v2 encodings.
fn timestamp_text(content: &[u8]) -> Option<String> {
    let (encoding, data) = content.split_first()?;
    let text = match encoding {
        0 | 3 => String::from_utf8(data.to_vec()).ok()?,
        1 | 2 => {
            let mut units: Vec<u16> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    if *encoding == 2 {
                        u16::from_be_bytes(*pair)
                    } else {
                        u16::from_le_bytes(*pair)
                    }
                })
                .collect();
            if *encoding == 1 {
                match units.first() {
                    Some(0xFEFF) => {
                        units.remove(0);
                    }
                    Some(0xFFFE) => {
                        units.remove(0);
                        for unit in &mut units {
                            *unit = unit.swap_bytes();
                        }
                    }
                    _ => {}
                }
            }
            String::from_utf16(&units).ok()?
        }
        _ => return None,
    };
    let text = text.trim_end_matches('\0');
    (text.is_ascii() && !text.is_empty()).then(|| text.to_string())
}

/// Swap each timestamp frame lofty trimmed for one that carries the text as it
/// was on disk (#504). The frame is kept verbatim — lofty writes a binary frame
/// as it gets it — in ISO-8859-1, which holds any timestamp and is valid in both
/// ID3v2.3 and 2.4.
fn keep_timestamp_text(tag: &mut Id3v2Tag, block: &[u8]) {
    let lossy = lossy_timestamps(block);
    if lossy.is_empty() {
        return;
    }
    tag.retain(|frame| !lossy.iter().any(|(id, _)| frame.id().as_str() == id));
    for (id, text) in lossy {
        if let Some(frame) = verbatim_timestamp_frame(&id, &text) {
            tag.insert(frame);
        }
    }
}

fn verbatim_timestamp_frame(id: &str, text: &str) -> Option<Frame<'static>> {
    let id = FrameId::new(id.to_string()).ok()?;
    let mut data = vec![0u8];
    data.extend_from_slice(text.as_bytes());
    Some(Frame::Binary(BinaryFrame::new(id, data)))
}

/// Whether `tag` holds a user-defined link (`WXXX`), at the top or inside a
/// chapter frame.
fn has_links(tag: &Id3v2Tag) -> bool {
    tag.into_iter().any(|frame| match frame {
        Frame::UserUrl(_) => true,
        Frame::Chapter(chapter) => chapter
            .children
            .iter()
            .any(|child| matches!(child, Frame::UserUrl(_))),
        Frame::TableOfContents(contents) => contents
            .children
            .iter()
            .any(|child| matches!(child, Frame::UserUrl(_))),
        _ => false,
    })
}

/// Swap the links (`WXXX`) the backend cannot write back as they are for
/// verbatim frames, the way [`keep_timestamp_text`] does for dates. The parse
/// keeps the last of several links under one description, so the others come
/// back from `block`, the tag as it is on disk (#1010). Any other link stays
/// the frame it is: since 0.26 the backend writes its URL in ISO-8859-1 as the
/// standard says, also under a UTF-16 description (#1019, #1029). The links a
/// chapter frame holds get the same, inside that frame (#1021).
fn keep_links(tag: &mut Id3v2Tag, block: &[u8]) {
    if !has_links(tag) {
        return;
    }
    let mut links = links_in_block(block);
    for frame in &*tag {
        if let Frame::UserUrl(link) = frame {
            let known = links
                .iter()
                .any(|own| own.description == link.description && own.content == link.content);
            if !known {
                links.push(link.clone());
            }
        }
    }
    let verbatim = verbatim_links(&links);
    let chapters = chapter_links_in_block(block);
    tag.retain_mut(|frame| {
        let (kind, element_id, children) = match frame {
            Frame::Chapter(chapter) => (b"CHAP", &chapter.id, &mut chapter.children),
            Frame::TableOfContents(contents) => (b"CTOC", &contents.id, &mut contents.children),
            _ => return true,
        };
        // Of two frames of one kind with one element id the parse keeps the
        // last, so that is the one on disk this frame is.
        let on_disk = chapters
            .iter()
            .rfind(|(own_kind, id, _)| own_kind == kind && id == element_id)
            .map_or(&[][..], |(_, _, links)| &links[..]);
        keep_chapter_links(children, on_disk);
        true
    });
    tag.retain(|frame| {
        let Frame::UserUrl(link) = frame else {
            return true;
        };
        !verbatim
            .iter()
            .any(|own| own.description == link.description && own.content == link.content)
    });
    for link in verbatim {
        tag.insert(verbatim_link_frame(&link));
    }
}

/// Those of `links` the backend cannot write back as they are: those whose
/// description more than one URL shares (#1010).
fn verbatim_links(links: &[ExtendedUrlFrame<'static>]) -> Vec<ExtendedUrlFrame<'static>> {
    links
        .iter()
        .filter(|link| {
            links
                .iter()
                .any(|own| own.description == link.description && own.content != link.content)
        })
        .cloned()
        .collect()
}

/// [`keep_links`] for the frames a chapter frame holds, `on_disk` the links
/// the chapter holds on disk. Each link that needs it becomes a verbatim frame
/// where the parse left the link of its description, so the other frames of
/// the chapter keep their order (#1021).
fn keep_chapter_links(children: &mut FrameList<'static>, on_disk: &[ExtendedUrlFrame<'static>]) {
    let mut links = on_disk.to_vec();
    for child in children.iter() {
        if let Frame::UserUrl(link) = child {
            let known = links
                .iter()
                .any(|own| own.description == link.description && own.content == link.content);
            if !known {
                links.push(link.clone());
            }
        }
    }
    let verbatim = verbatim_links(&links);
    if verbatim.is_empty() {
        return;
    }
    let mut placed: Vec<&str> = Vec::new();
    let mut kept = FrameList::new();
    for child in std::mem::take(children) {
        let description = match &child {
            Frame::UserUrl(link)
                if verbatim
                    .iter()
                    .any(|own| own.description == link.description) =>
            {
                link.description.to_string()
            }
            _ => {
                kept.insert(child);
                continue;
            }
        };
        if placed.contains(&description.as_str()) {
            continue;
        }
        for link in verbatim.iter().filter(|own| own.description == description) {
            kept.insert(verbatim_link_frame(link));
        }
        if let Some(own) = verbatim.iter().find(|own| own.description == description) {
            placed.push(&own.description);
        }
    }
    for link in &verbatim {
        if !placed.contains(&&*link.description) {
            kept.insert(verbatim_link_frame(link));
        }
    }
    *children = kept;
}

/// `link` as a frame the backend writes byte for byte: the description in
/// ISO-8859-1 where the file has it so and in UTF-16 with a byte-order mark
/// otherwise, both of which ID3v2.3 and 2.4 take, and the URL in ISO-8859-1.
fn verbatim_link_frame(link: &ExtendedUrlFrame<'_>) -> Frame<'static> {
    let mut data = Vec::new();
    if link.encoding == TextEncoding::Latin1 {
        data.push(0);
        data.extend(link.description.chars().map(|c| c as u8));
        data.push(0);
    } else {
        data.extend_from_slice(&[1, 0xFF, 0xFE]);
        for unit in link.description.encode_utf16() {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        data.extend_from_slice(&[0, 0]);
    }
    data.extend(link.content.chars().map(|c| c as u8));
    Frame::Binary(BinaryFrame::new(FrameId::Valid("WXXX".into()), data))
}

/// Every link (`WXXX`) an ID3v2.3 or 2.4 block holds, in order. Each frame is
/// parsed by the backend on its own, behind silent MPEG frames, so a link reads
/// here exactly as it does in the whole tag.
fn links_in_block(block: &[u8]) -> Vec<ExtendedUrlFrame<'static>> {
    let plain = without_id3v2_extended_header(block);
    let block = plain.as_deref().unwrap_or(block);
    if block.len() < 10 || &block[..3] != b"ID3" || !matches!(block[3], 3 | 4) {
        return Vec::new();
    }
    let version = block[3];
    let end = (10 + syncsafe_u32(&block[6..10]) as usize).min(block.len());
    let mut flags = block[5] & 0x80;
    // The frame sizes of an unsynchronised 2.3 tag are those of its bytes
    // before the extra zero bytes went in.
    let synchronised;
    let frames = if version == 3 && flags != 0 {
        flags = 0;
        synchronised = without_unsynchronisation(&block[10..end]);
        &synchronised[..]
    } else {
        &block[10..end]
    };

    let mut links = Vec::new();
    let mut pos = 0;
    while let Some(frame) = id3v2_frame_at(frames, pos, version) {
        if &frame.id == b"WXXX" {
            links.extend(probe_link(&block[..5], flags, &frames[pos..frame.next]));
        }
        pos = frame.next;
    }
    links
}

/// The links (`WXXX`) each chapter frame (CHAP, CTOC) of an ID3v2.3 or 2.4
/// block holds, in order, by the frame id and the element id of the chapter
/// (#1021). Every chapter frame is listed, also one without links.
#[allow(clippy::type_complexity)]
fn chapter_links_in_block(block: &[u8]) -> Vec<([u8; 4], String, Vec<ExtendedUrlFrame<'static>>)> {
    let plain = without_id3v2_extended_header(block);
    let block = plain.as_deref().unwrap_or(block);
    if block.len() < 10 || &block[..3] != b"ID3" || !matches!(block[3], 3 | 4) {
        return Vec::new();
    }
    let version = block[3];
    let end = (10 + syncsafe_u32(&block[6..10]) as usize).min(block.len());
    let tag_unsync = block[5] & 0x80 != 0;
    let synchronised;
    let frames = if version == 3 && tag_unsync {
        synchronised = without_unsynchronisation(&block[10..end]);
        &synchronised[..]
    } else {
        &block[10..end]
    };

    let mut chapters = Vec::new();
    let mut pos = 0;
    while let Some(frame) = id3v2_frame_at(frames, pos, version) {
        if matches!(&frame.id, b"CHAP" | b"CTOC") {
            // A 2.3 tag is free of unsynchronisation here already, and so are
            // the frames inside a chapter once its body is.
            let chapter = chapter_frame_parts(
                &frames[frame.body.clone()],
                &frame.id,
                frame.flags,
                version,
                version == 4 && tag_unsync,
            );
            if let Some(chapter) = chapter {
                let mut links = Vec::new();
                let mut at = chapter.frames_start;
                while let Some(inner) = id3v2_frame_at(&chapter.body, at, version) {
                    if &inner.id == b"WXXX" {
                        links.extend(probe_link(&block[..5], 0, &chapter.body[at..inner.next]));
                    }
                    at = inner.next;
                }
                chapters.push((frame.id, chapter.element_id, links));
            }
        }
        pos = frame.next;
    }
    chapters
}

/// The link `frame`, one whole `WXXX` frame, holds, parsed by the backend on
/// its own in a tag with the first five bytes `head` and the flags `flags`,
/// behind silent MPEG frames, so it reads exactly as it does in the whole tag.
fn probe_link(head: &[u8], flags: u8, frame: &[u8]) -> Vec<ExtendedUrlFrame<'static>> {
    let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
    silence.resize(SILENT_MPEG_FRAME_LEN, 0);
    let mut probe = head.to_vec();
    probe.push(flags);
    probe.extend_from_slice(&syncsafe_bytes(frame.len() as u32));
    probe.extend_from_slice(frame);
    for _ in 0..SILENT_MPEG_FRAMES {
        probe.extend_from_slice(&silence);
    }
    let mut links = Vec::new();
    if let Ok(parsed) = MpegFile::read_from(&mut Cursor::new(probe), tag_only_options()) {
        for frame in parsed.id3v2().into_iter().flatten() {
            if let Frame::UserUrl(link) = frame {
                links.push(link.clone());
            }
        }
    }
    links
}

/// What a timestamp frame says, whichever form it is in: lofty's date, a text
/// frame, or the verbatim frame [`keep_timestamp_text`] puts in place (#504).
fn timestamp_frame_value(frame: &Frame<'_>) -> Option<String> {
    match frame {
        Frame::Timestamp(stamp) => Some(stamp.timestamp.to_string()),
        Frame::Text(text) => Some(text.value.to_string()),
        Frame::Binary(binary) => timestamp_text(&binary.data),
        _ => None,
    }
}

/// Whether `path` is an ID3v2-carrying container, for the cover paths that only
/// have a path to work from. `Id3v2Tag::save_to_path` is container-aware, so
/// the same concrete path serves all of them.
fn is_id3v2_container(path: &Path) -> bool {
    let probed = || -> Result<bool, TagIoError> {
        Ok(matches!(
            probe_file(path)?.file_type(),
            FileType::Mpeg | FileType::Aac | FileType::Aiff | FileType::Wav
        ))
    };
    probed().unwrap_or(false)
}

/// Write text tags through the generic tag representation, used by every format
/// other than MP3. Starts from the existing tag so non-text items and pictures
/// survive, and drops only the text items the model no longer carries.
fn write_generic(file: &TrackFile) -> Result<(), TagIoError> {
    write_generic_with(file, None)
}

/// [`write_generic`] that writes one field as the given items instead of
/// splitting the model's value (#853).
fn write_generic_with(
    file: &TrackFile,
    exact: Option<(&TagField, &[String])>,
) -> Result<(), TagIoError> {
    let tagged = probe_file(&file.path)?;
    let mut tag = tagged
        .primary_tag()
        .or_else(|| tagged.first_tag())
        .cloned()
        .unwrap_or_else(|| Tag::new(file.format.primary_tag_type().unwrap_or(TagType::Ape)));
    let tag_type = tag.tag_type();
    // A single-value field the file holds several values of reads as the last
    // of them, and writing that one back cut the rest (#649). Where the model
    // still holds what the read gave, nobody edited the field, so the file's
    // values, under whichever of the field's keys they are, stay as they are.
    // A multi-value field stored as one value that holds the separator reads
    // the way several values do, and writing it from the model split it (#854);
    // unedited, it stays as stored too. The field being restored exactly is
    // the exception, since putting its stored items back is the point.
    let as_read = tag_to_map(&tag);
    let untouched: std::collections::BTreeSet<TagField> = file
        .tags
        .iter()
        .filter(|(field, value)| {
            let mut stored = tag
                .items()
                .filter(|item| item_key_to_tag_field(item.key(), tag_type) == **field);
            as_read.get(*field) == Some(*value)
                && exact.is_none_or(|(exact_field, _)| exact_field != *field)
                && if field.is_multi_value() {
                    let stored: Vec<String> = stored
                        .filter_map(|item| item.value().text().map(str::to_string))
                        .collect();
                    stored != split_multi_value(value)
                } else {
                    stored.nth(1).is_some()
                }
        })
        .map(|(field, _)| field.clone())
        .collect();

    let desired: HashSet<ItemKey> = file
        .tags
        .keys()
        .filter_map(|field| item_key_for(field, tag_type))
        .collect();
    tag.retain(|item| {
        item.value().text().is_none()
            || desired.contains(&item.key())
            // Provenance the model deliberately doesn't carry (#197) — without
            // this the retain reads "not in the model" as "delete".
            || is_provenance_key(item.key())
            || untouched.contains(&item_key_to_tag_field(item.key(), tag_type))
    });

    for (field, value) in &file.tags {
        // Clear first rather than append, so repeated writes can't accumulate
        // duplicate entries for the same field — then push what the model says,
        // which for a multi-value field is more than one item (#46).
        if let Some(key) = item_key_for(field, tag_type) {
            if untouched.contains(field) {
                continue;
            }
            tag.remove_key(key);
            match exact {
                Some((exact_field, items)) if exact_field == field => {
                    for item in items {
                        tag.push_unchecked(TagItem::new(key, item_value_for(field, item)));
                    }
                }
                _ => push_field_items(&mut tag, field, value),
            }
        }
    }
    save_with_custom_items(&file.path, backend_file_type(file.format)?, tag, &file.tags)
}

/// Save a generic tag, putting the custom fields it cannot carry onto the
/// concrete tag on the way out (#201).
///
/// The 0.22 backend let a format-specific item ride along in the generic tag as
/// `ItemKey::Unknown`, so one save wrote everything. It no longer does, and — for
/// Vorbis Comments and APE — the conversion to the generic tag drops those items
/// outright, which would make a plain generic save *delete* every custom field
/// the file had. So the file's own concrete tag is the starting point: the model
/// supplies the text, the concrete tag keeps everything the model has no room
/// for, and the stale custom items are replaced by what the model now says.
fn save_with_custom_items(
    path: &Path,
    container: FileType,
    mut tag: Tag,
    tags: &TagMap,
) -> Result<(), TagIoError> {
    let tag_type = tag.tag_type();
    match tag_type {
        TagType::VorbisComments => {
            let existing = read_vorbis(path, container, tag_only_options())?.unwrap_or_default();
            // The vendor string is put back the way the file had it (#197). An
            // `ENCODER` comment comes through the conversion as it is since the
            // 0.26 backend (#1029), under its own name.
            let vendor = existing.vendor().to_string();
            let own: Vec<(String, String)> = existing
                .items()
                .filter(|(name, _)| !maps_to_item_key(tag_type, name))
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            // Several fields have more than one name here, and the backend
            // writes each under one of them whichever the file used, so a save
            // turned the standard `ORGANIZATION` (or `LABEL`) into `PUBLISHER`
            // (#646), `ALBUM ARTIST` into `ALBUMARTIST` and `TOTALTRACKS` into
            // `TRACKTOTAL` (#647). Each goes back under the name its value was
            // read from.
            let own_names: Vec<(TagField, String)> = existing
                .items()
                .filter_map(|(name, _)| Some((vorbis_field_of(name)?, name.to_string())))
                .collect();
            let own_fields: Vec<(TagField, String, String)> = existing
                .items()
                .filter_map(|(name, value)| {
                    Some((vorbis_field_of(name)?, name.to_string(), value.to_string()))
                })
                .collect();
            let (remainder, _) = existing.split_tag();
            // Carried by hand, because the conversion below measures every image
            // and silently drops one it cannot read — where a plain save wrote it
            // out with a zeroed description instead. An image the app was asked to
            // keep is kept whether or not the backend can make sense of its bytes.
            let pictures: Vec<Picture> = tag.pictures().to_vec();
            while !tag.pictures().is_empty() {
                tag.remove_picture(0);
            }
            let mut merged = remainder.merge_tag(tag);
            rename_to_own_names(&mut merged, &own_names);
            keep_unedited_fields(&mut merged, &own_fields);
            merged.set_vendor(vendor);
            for picture in pictures {
                let information = PictureInformation::from_picture(&picture).unwrap_or_default();
                merged.insert_picture(picture, Some(information)).ok();
            }
            let stale: Vec<String> = merged
                .items()
                .map(|(name, _)| name.to_string())
                .filter(|name| !maps_to_item_key(tag_type, name))
                .collect();
            for name in stale {
                merged.remove(&name).for_each(drop);
            }
            for (name, value) in raw_custom_fields(tags, tag_type) {
                let own_values = own
                    .iter()
                    .filter(|(own_name, _)| own_name.eq_ignore_ascii_case(name))
                    .map(|(_, own_value)| own_value.clone())
                    .collect();
                for value in custom_values_to_write(own_values, value) {
                    merged.push(name.to_string(), value);
                }
            }
            merged.save_to_path(path, write_options())?;
        }
        TagType::Ape => {
            let (remainder, _) = read_ape(path, container, tag_only_options())?
                .unwrap_or_default()
                .split_tag();
            let mut merged = remainder.merge_tag(tag);
            spell_ape_number_pairs(&mut merged, tags);
            let stale: Vec<String> = (&merged)
                .into_iter()
                .filter(|item| {
                    // Only the text items are the model's to replace; a binary
                    // one (APE keeps cover art in one) is left where it is.
                    !maps_to_item_key(tag_type, item.key()) && item.value().text().is_some()
                })
                .map(|item| item.key().to_string())
                .collect();
            for name in &stale {
                merged.remove(name);
            }
            for (name, value) in raw_custom_fields(tags, tag_type) {
                if let Ok(item) = ApeItem::new(name.to_string(), ItemValue::Text(value.to_string()))
                {
                    merged.insert(item);
                }
            }
            merged.save_to_path(path, write_options())?;
        }
        TagType::Mp4Ilst => {
            // The MP4 conversion *does* carry the file's own atoms across, so
            // here the stale ones have to be taken back off before the model's
            // go on.
            let mut merged = Ilst::from(tag);
            let own: Vec<Atom<'static>> = (&merged)
                .into_iter()
                .filter(|atom| !freeform_items(atom).is_empty())
                .cloned()
                .collect();
            merged.retain(|atom| freeform_items(atom).is_empty());
            for (name, value) in raw_custom_fields(tags, tag_type) {
                let own_atoms: Vec<&Atom<'static>> = own
                    .iter()
                    .filter(|atom| {
                        matches!(atom.ident(), AtomIdent::Freeform { name: own_name, .. } if own_name == name)
                    })
                    .collect();
                let own_values = own_atoms
                    .iter()
                    .flat_map(|atom| freeform_items(atom))
                    .map(|(_, own_value)| own_value)
                    .collect();
                // An untouched field goes back as the very atoms it came from;
                // a changed one keeps the namespace the file filed it under
                // (#609), which only a field new to the file lacks.
                if custom_values_to_write(own_values, value).len() > 1 {
                    for atom in own_atoms {
                        merged.insert(atom.clone());
                    }
                    continue;
                }
                let mean = match own_atoms.first().map(|atom| atom.ident()) {
                    Some(AtomIdent::Freeform { mean, .. }) => mean.to_string(),
                    _ => FREEFORM_MEAN.to_string(),
                };
                merged.insert(Atom::new(
                    AtomIdent::Freeform {
                        mean: mean.into(),
                        name: name.to_string().into(),
                    },
                    AtomData::UTF8(value.to_string()),
                ));
            }
            // The tempo is the model's to state, once and as an integer
            // (#610). The conversion above writes it as text and leaves the
            // file's own integer atom beside it; both go.
            match tags.get(&TagField::Bpm) {
                Some(bpm) => {
                    // `retain`, not `remove`: the backend's remove swaps each
                    // match to the front, moving the first atom — one value of
                    // a multi-value field — out of its place (#618).
                    merged.retain(|atom| atom.ident() != &MP4_TEMPO);
                    merged.insert(mp4_tempo_atom(bpm));
                }
                // With no BPM in the model a tempo the file states goes, but
                // an atom stating none (#611) was never the model's to drop.
                None => merged.retain(|atom| {
                    atom.ident() != &MP4_TEMPO || atom_integer_tempo(atom).is_none()
                }),
            }
            keep_unread_ilst_atoms(path, &mut merged)?;
            let original = Mp4File::read_from(&mut buffered(path)?, tag_only_options())?
                .ilst()
                .cloned();
            order_atoms(&mut merged, original.as_ref());
            merged.save_to_path(path, write_options())?;
        }
        _ => tag.save_to_path(path, write_options())?,
    }
    Ok(())
}

/// The model field a Vorbis comment name is read into, if the backend knows the
/// name.
fn vorbis_field_of(name: &str) -> Option<TagField> {
    ItemKey::from_key(TagType::VorbisComments, name)
        .map(|key| item_key_to_tag_field(key, TagType::VorbisComments))
}

/// Move each field `vorbis` states under a name the file did not use for it
/// to the name the file did (#646, #647). `own_names` is the file's comments
/// in order, by field; where it has several names for one field, the last is
/// the one the read kept. A field the file already states under the written
/// name, or does not state at all, is left as written.
fn rename_to_own_names(vorbis: &mut VorbisComments, own_names: &[(TagField, String)]) {
    let mut written: Vec<String> = vorbis.items().map(|(name, _)| name.to_string()).collect();
    written.dedup();
    for name in written {
        let Some(field) = vorbis_field_of(&name) else {
            continue;
        };
        let own: Vec<&String> = own_names
            .iter()
            .filter(|(own_field, _)| *own_field == field)
            .map(|(_, own_name)| own_name)
            .collect();
        if own
            .iter()
            .any(|own_name| own_name.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        let Some(own_name) = own.last() else {
            continue;
        };
        let values: Vec<String> = vorbis.remove(&name).collect();
        for value in values {
            vorbis.push(own_name.to_string(), value);
        }
    }
}

/// Put back, as the file had them, the comments of every field `vorbis` states
/// with exactly the values the file did, in the same order (#650). Nobody
/// edited such a field, yet the backend writes it under one upper-case name:
/// `title` came back as `TITLE`, and a field the file stated under two names
/// (`ORGANIZATION` and `LABEL`, `TRACKTOTAL` and `totaltracks`) lost one of
/// them. `own_fields` is the file's comments in order, by field.
fn keep_unedited_fields(vorbis: &mut VorbisComments, own_fields: &[(TagField, String, String)]) {
    let items: Vec<(String, String)> = vorbis
        .items()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let fields: std::collections::BTreeSet<&TagField> =
        own_fields.iter().map(|(field, _, _)| field).collect();
    let mut unedited: Vec<(&TagField, Vec<(&str, &str)>)> = Vec::new();
    for field in fields {
        let own: Vec<(&str, &str)> = own_fields
            .iter()
            .filter(|(own_field, _, _)| own_field == field)
            .map(|(_, name, value)| (name.as_str(), value.as_str()))
            .collect();
        let mut written_values: Vec<&str> = items
            .iter()
            .filter(|(name, _)| vorbis_field_of(name).as_ref() == Some(field))
            .map(|(_, value)| value.as_str())
            .collect();
        // In order where the file used one name for the field. The backend
        // groups a field's values by name when it reads several names, so
        // across names only the values themselves can be compared.
        let mut own_values: Vec<&str> = own.iter().map(|(_, value)| *value).collect();
        if own.iter().any(|(name, _)| *name != own[0].0) {
            written_values.sort_unstable();
            own_values.sort_unstable();
        }
        if written_values == own_values {
            unedited.push((field, own));
        }
    }

    // The file's comments go where the field's first written one is, and
    // every other comment keeps its place.
    let mut kept: Vec<(String, String)> = Vec::with_capacity(items.len());
    let mut placed: Vec<&TagField> = Vec::new();
    for (name, value) in &items {
        let field = vorbis_field_of(name);
        let own = field.as_ref().and_then(|field| {
            unedited
                .iter()
                .find(|(unedited_field, _)| *unedited_field == field)
        });
        match own {
            Some((field, own)) => {
                if !placed.contains(field) {
                    placed.push(field);
                    kept.extend(
                        own.iter()
                            .map(|(name, value)| (name.to_string(), value.to_string())),
                    );
                }
            }
            None => kept.push((name.clone(), value.clone())),
        }
    }
    if kept == items {
        return;
    }
    // Emptied by name and refilled in order: the backend's removal moves the
    // last comment into the gap, which would reorder another field's values.
    let mut names: Vec<&String> = items.iter().map(|(name, _)| name).collect();
    names.dedup();
    for name in names {
        vorbis.remove(name).for_each(drop);
    }
    for (name, value) in kept {
        vorbis.push(name, value);
    }
}

/// Load the file's primary tag (cloned, owned) or a fresh empty one, so the
/// caller can modify pictures and save it back without disturbing text tags.
fn load_or_new_tag(path: &Path) -> Result<Tag, TagIoError> {
    let tagged = probe_file(path)?;
    let tag_type = tagged.primary_tag_type();
    Ok(tagged
        .primary_tag()
        .or_else(|| tagged.first_tag())
        .cloned()
        .unwrap_or_else(|| Tag::new(tag_type)))
}

/// Push one field's stored string onto `tag` as the items to write: several for
/// a multi-value field carrying several values (#46), one otherwise. The caller
/// is responsible for having cleared any previous items of the key.
///
/// `push_unchecked` rather than `insert_unchecked`, because inserting *replaces*
/// every item of the key and would leave only the last value. The `unchecked`
/// half keeps the checked call from quietly deciding what the tag type can hold
/// — the two known holes are pinned by a test instead.
///
/// A field the tag type has no key for writes nothing here: that is a custom
/// field spelled in the file's own terms, and it goes onto the concrete tag in
/// [`save_with_custom_items`] (#201).
fn push_field_items(tag: &mut Tag, field: &TagField, value: &str) {
    let Some(key) = item_key_for(field, tag.tag_type()) else {
        return;
    };
    if !field.is_multi_value() {
        tag.push_unchecked(TagItem::new(key, item_value_for(field, value)));
        return;
    }
    for part in split_multi_value(value) {
        tag.push_unchecked(TagItem::new(key, item_value_for(field, &part)));
    }
}

/// The `ItemValue` a field's string should be written as. Almost everything is
/// plain `Text`; the URL field is a `Locator` so it lands in a real URL frame
/// (ID3v2 `WOAF`) that players recognise as a link, not a text frame.
fn item_value_for(field: &TagField, value: &str) -> ItemValue {
    match field {
        TagField::Url => ItemValue::Locator(value.to_string()),
        _ => ItemValue::Text(value.to_string()),
    }
}

/// The field a format-specific item name belongs to, and whether it got there
/// through a legacy spelling rather than the standard one (#171) — which decides
/// who wins when a file carries both.
fn field_for_custom_name(name: &str) -> (TagField, bool) {
    match legacy_alias_field(name) {
        Some(field) => (field, true),
        None => (TagField::Custom(name.to_string()), false),
    }
}

/// Put one value the read found into the map.
///
/// A file really can carry several artists or genres, as separate Vorbis
/// comments or as one multi-value ID3v2.4 frame — the backend surfaces both as
/// repeated items. Joining them is what keeps the extras (#46); overwriting, as
/// this once did, kept only the last and any edit then wrote that one value back
/// over all of them. Fields that are not multi-valued keep the last-wins
/// behaviour.
fn insert_read_value(tags: &mut TagMap, field: TagField, from_alias: bool, value: String) {
    // A legacy spelling never overrides the standard frame (#171). Both can be
    // in one file — another tagger's `TXXX:Label` next to the `TPUB` an import
    // just wrote — and the standard one is the current value.
    if from_alias && tags.contains_key(&field) {
        return;
    }
    match tags.entry(field) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(value);
        }
        std::collections::btree_map::Entry::Occupied(mut slot) => {
            // ID3v2.3 states a genre as a numeric reference refined by its
            // name, `(17)Rock`, and the backend reads that as the genre twice
            // (#660). One already read is not read again.
            let repeated = *slot.key() == TagField::Genre
                && slot
                    .get()
                    .split(multi_value_separator().as_str())
                    .any(|genre| genre.eq_ignore_ascii_case(&value));
            if repeated {
                return;
            }
            if slot.key().is_multi_value() {
                let joined = format!("{}{}{}", slot.get(), multi_value_separator(), value);
                slot.insert(joined);
            } else {
                slot.insert(value);
            }
        }
    }
}

/// The release country's field name: the portable spelling, which is what the
/// import, the mask and the import settings know it by (#612).
const RELEASE_COUNTRY: &str = "RELEASECOUNTRY";

/// The lyricist's and the remixer's field names (#965): the portable spellings
/// an import writes them under, whatever each format calls them.
pub const LYRICIST: &str = "LYRICIST";
pub const REMIXER: &str = "REMIXER";

/// The unsynchronised lyrics' field name (#1034): one portable spelling for
/// `USLT`, `LYRICS`, `©lyr` and `Lyrics`.
pub const LYRICS: &str = "LYRICS";

/// What the field name of a `TXXX` or a freeform atom called `LYRICS`
/// starts with (#1034). Such an item is not the standard lyrics (`USLT`,
/// `©lyr`), and its text can differ from them, so it is a field of its own
/// beside the `LYRICS` field instead of a second value for it.
const TEXT_ITEM_LYRICS_PREFIXES: [(TagType, &str); 2] =
    [(TagType::Id3v2, "TXXX:"), (TagType::Mp4Ilst, "----:")];

/// The field name of the custom item `name` of a `tag_type` tag, when it is a
/// `TXXX` or a freeform atom called `LYRICS` in any case (#1034):
/// `TXXX:LYRICS`, `----:Lyrics`.
fn text_item_lyrics_name(name: &str, tag_type: TagType) -> Option<String> {
    if !name.eq_ignore_ascii_case(LYRICS) {
        return None;
    }
    TEXT_ITEM_LYRICS_PREFIXES
        .iter()
        .find(|(own, _)| *own == tag_type)
        .map(|(_, prefix)| format!("{prefix}{name}"))
}

/// The name a custom field is stored under on a `tag_type` tag: its own,
/// but for the field [`text_item_lyrics_name`] made of a `TXXX` or a
/// freeform atom, which goes back under the item's name.
fn stored_custom_name(name: &str, tag_type: TagType) -> &str {
    TEXT_ITEM_LYRICS_PREFIXES
        .iter()
        .find(|(own, _)| *own == tag_type)
        .and_then(|(_, prefix)| name.strip_prefix(prefix))
        .filter(|rest| rest.eq_ignore_ascii_case(LYRICS))
        .unwrap_or(name)
}

/// The field a custom field journaled before #1034 for the file at `path` is
/// now, when it has another name: `USLT` on an MP3, `©lyr` on an M4A,
/// `Lyrics` on an APE file and `lyrics` on an MKA are `LYRICS`; `LYRICS` on
/// an MP3 or an M4A was a `TXXX` or a freeform atom, which is
/// `TXXX:LYRICS` or `----:LYRICS` now. Undo of an older batch has to find
/// its fields under these names, and write them back where they were.
pub fn former_custom_field_at(path: &Path, name: &str) -> Option<String> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if ["mka", "mkv", "webm"]
        .iter()
        .any(|own| own.eq_ignore_ascii_case(extension))
    {
        return (name != LYRICS && name.eq_ignore_ascii_case(LYRICS)).then(|| LYRICS.to_string());
    }
    let tag_type = FileType::from_path(path)?.primary_tag_type();
    if let Some(own) = text_item_lyrics_name(name, tag_type) {
        return Some(own);
    }
    if name == LYRICS {
        return None;
    }
    item_key_for_custom_name(tag_type, name)
        .filter(|key| item_key_to_tag_field(*key, tag_type) == TagField::Custom(LYRICS.to_string()))
        .map(|_| LYRICS.to_string())
}

/// The generic key of the lyrics field on `tag_type` (#1034). ID3v2 has only
/// `USLT`, which the backend calls the unsynchronised lyrics; the other
/// formats call their standard item the lyrics, and keep the unsynchronised
/// one (`UNSYNCEDLYRICS`) as a name of its own.
fn lyrics_key(tag_type: TagType) -> Option<ItemKey> {
    let key = if tag_type == TagType::Id3v2 {
        ItemKey::UnsyncLyrics
    } else {
        ItemKey::Lyrics
    };
    key.map_key(tag_type).is_some().then_some(key)
}

/// The generic key a portable credit name stands for, in any spelling of it.
fn portable_credit_key(name: &str) -> Option<ItemKey> {
    if name.eq_ignore_ascii_case(LYRICIST) {
        Some(ItemKey::Lyricist)
    } else if name.eq_ignore_ascii_case(REMIXER) {
        Some(ItemKey::Remixer)
    } else {
        None
    }
}

/// The release fields an import writes besides the year (#1003): the date the
/// music first came out, the kind of release, whether it is a compilation and
/// the title of its disc. Portable names, like the credits above.
pub const ORIGINAL_DATE: &str = "ORIGINALDATE";
pub const RELEASE_TYPE: &str = "RELEASETYPE";
pub const COMPILATION: &str = "COMPILATION";
pub const DISC_SUBTITLE: &str = "DISCSUBTITLE";

/// The generic key a portable release field name stands for (#1003).
fn portable_release_key(name: &str) -> Option<ItemKey> {
    [
        (ORIGINAL_DATE, ItemKey::OriginalReleaseDate),
        (RELEASE_TYPE, ItemKey::MusicBrainzReleaseType),
        (COMPILATION, ItemKey::FlagCompilation),
        (DISC_SUBTITLE, ItemKey::SetSubtitle),
    ]
    .into_iter()
    .find(|(portable, _)| name.eq_ignore_ascii_case(portable))
    .map(|(_, key)| key)
}

/// Whether a custom field holds a date: an ID3v2 timestamp frame by its own
/// id, or the portable original date, which is the `TDOR` timestamp there
/// (#1003).
fn is_date_field_name(name: &str) -> bool {
    is_timestamp_frame_id(name) || name.eq_ignore_ascii_case(ORIGINAL_DATE)
}

/// User-text (`TXXX`) names other taggers use for fields that have a standard
/// frame of their own (#171). Folding them in means a file stops stating two
/// labels or two media types, and — because a `TXXX` that is not in the model is
/// not carried over — the stale one goes away the next time the file is written.
///
/// `DATE` and `COMMENT` are what some encoders write in place of a format's own
/// year and comment (#705). `DESCRIPTION` can mean something else beside a comment,
/// so it is not here: see [`fold_description_into_comment`].
///
/// Deliberately small, and only for names that mean one unambiguous thing. `KEY`
/// and `BPM` are **not** here on purpose: DJ tools write those in notations that
/// differ from the standard frames (Camelot against musical, decimal against
/// integer), so folding them would silently pick one and drop the other.
/// Anything not listed keeps round-tripping as a `Custom` field.
///
/// `RELEASECOUNTRY` is here too (#612). Where it is the format's own name the
/// generic tag carries it and it never reaches this table; where it arrives by
/// name it is what an older version wrote into ID3v2 or MP4, and the standard
/// item beside it is the current value.
fn legacy_alias_field(name: &str) -> Option<TagField> {
    match name.trim().to_ascii_uppercase().as_str() {
        "LABEL" | "ORGANIZATION" => Some(TagField::Publisher),
        "COUNTRY" | RELEASE_COUNTRY => Some(TagField::Custom(RELEASE_COUNTRY.to_string())),
        // Another tagger's `TXXX:LYRICIST` / `TXXX:REMIXER` beside the standard
        // `TEXT` / `TPE4` (#965), which is the current value.
        LYRICIST => Some(TagField::Custom(LYRICIST.to_string())),
        REMIXER | "MIXARTIST" => Some(TagField::Custom(REMIXER.to_string())),
        "ORIGINALMEDIATYPE" | "MEDIA" | "MEDIATYPE" => Some(TagField::MediaType),
        // The release fields (#1003) as a `TXXX` or a freeform atom of the same
        // name, beside the standard frame that is the current value.
        ORIGINAL_DATE => Some(TagField::Custom(ORIGINAL_DATE.to_string())),
        RELEASE_TYPE | "MUSICBRAINZ_ALBUMTYPE" => Some(TagField::Custom(RELEASE_TYPE.to_string())),
        COMPILATION => Some(TagField::Custom(COMPILATION.to_string())),
        DISC_SUBTITLE | "SETSUBTITLE" => Some(TagField::Custom(DISC_SUBTITLE.to_string())),
        "DATE" => Some(TagField::Year),
        "COMMENT" => Some(TagField::Comment),
        _ => None,
    }
}

/// The item key a field is *written* under, for the tag type receiving it
/// (#165).
///
/// Almost every field maps the same way everywhere, and for those this is
/// exactly [`tag_field_to_item_key`]. BPM is the exception, and the reason this
/// function exists: an `ItemKey` the target tag type has no mapping for is
/// **silently discarded when the tag is saved** — the same trap the `Year`
/// mapping documents above — and `IntegerBpm` (ID3v2's `TBPM`, MP4's `tmpo`) has
/// no Vorbis Comments mapping, so every tempo written to a FLAC or an Ogg
/// vanished. Vorbis spells it plain `BPM`, which is `ItemKey::Bpm`, and read
/// folds both back into [`TagField::Bpm`], so the value round-trips either way.
///
/// Auditing the whole table against lofty's maps (the test below) turned up two
/// more of the same, so they are fixed here too rather than left to be
/// discovered one field at a time:
///
/// - **the label on MP4** — `Publisher` maps only on ID3v2 and Vorbis, so a
///   label written to an M4A was dropped. `Label` is the key that maps
///   everywhere, and both read back as [`TagField::Publisher`], so it is used
///   where `Publisher` doesn't reach.
/// - **the year on APE** — APE spells it `Year`, and has no `RecordingDate`.
///
/// What remains unwritable is BPM and the musical key on APE tags, which map
/// neither spelling. That is lofty's mapping rather than a choice made here, and
/// Musepack / Monkey's Audio / WavPack are the exotic tail;
/// `every_written_field_maps_onto_every_tag_type` pins those two as the known
/// holes so nothing else can join them unnoticed.
/// A custom field is the one case with no answer here: its name is the file's
/// own, and it has a generic key only if the backend happens to know that name
/// for this tag type. When it doesn't, the field is written onto the concrete
/// tag instead — see [`raw_custom_fields`].
fn item_key_for(field: &TagField, tag_type: TagType) -> Option<ItemKey> {
    match field {
        // Written by name instead, onto the concrete tag (#613).
        field if field_name_on_tag(field, tag_type).is_some() => None,
        TagField::Bpm if tag_type == TagType::VorbisComments => Some(ItemKey::Bpm),
        TagField::Publisher if matches!(tag_type, TagType::Mp4Ilst | TagType::Ape) => {
            Some(ItemKey::Label)
        }
        TagField::Year if tag_type == TagType::Ape => Some(ItemKey::Year),
        TagField::Custom(name) => item_key_for_custom_name(tag_type, name),
        other => tag_field_to_item_key(other),
    }
}

fn tag_field_to_item_key(field: &TagField) -> Option<ItemKey> {
    Some(match field {
        TagField::Artist => ItemKey::TrackArtist,
        TagField::Title => ItemKey::TrackTitle,
        TagField::Album => ItemKey::AlbumTitle,
        TagField::AlbumArtist => ItemKey::AlbumArtist,
        TagField::TrackNumber => ItemKey::TrackNumber,
        TagField::TrackTotal => ItemKey::TrackTotal,
        TagField::DiscNumber => ItemKey::DiscNumber,
        TagField::DiscTotal => ItemKey::DiscTotal,
        // Write the year through `RecordingDate` (ID3v2.4 TDRC, Vorbis DATE,
        // MP4 ©day), not `ItemKey::Year`: ID3v2.4 has no plain "year" frame, so
        // lofty silently drops `ItemKey::Year` there — which lost the year on
        // every write. `read` maps both back to `Year`, so this round-trips.
        TagField::Year => ItemKey::RecordingDate,
        TagField::Genre => ItemKey::Genre,
        TagField::Comment => ItemKey::Comment,
        TagField::Composer => ItemKey::Composer,
        TagField::Publisher => ItemKey::Publisher,
        // `IntegerBpm` is ID3v2's TBPM, which is what DJ software reads;
        // `ItemKey::Bpm` would land in a TXXX frame instead. Not every tag type
        // can hold it though — see [`item_key_for`], which is what the write
        // path actually calls.
        TagField::Bpm => ItemKey::IntegerBpm,
        TagField::Isrc => ItemKey::Isrc,
        TagField::InitialKey => ItemKey::InitialKey,
        TagField::CatalogNumber => ItemKey::CatalogNumber,
        // WOAF (Official audio file webpage). Its value is a URL locator, not
        // text — the write path uses `ItemValue::Locator` for this field.
        TagField::Url => ItemKey::AudioFileUrl,
        // Standard media frame: ID3v2 `TMED`, Vorbis `MEDIA`, MP4 `MEDIA`.
        TagField::MediaType => ItemKey::OriginalMediaType,
        // Named by the file, not by the model — resolved against the tag type in
        // [`item_key_for`], which is what the write path actually calls.
        TagField::Custom(_) => return None,
    })
}

/// A key the model has no field of its own for (e.g. `Mood`, `ReplayGainTrackGain`
/// — the backend recognizes far more keys than the twenty modeled here) becomes a
/// custom field named the way the file spells it for this tag type: the same name
/// [`read_custom_items`] would have produced, so the two halves of a read agree and
/// the next write puts the value back where it was.
///
/// Only a key with no per-format spelling at all falls back to its Rust `Debug`
/// name; before #201 every one of them did, and a `REPLAYGAIN_TRACK_GAIN` frame
/// came back as `ReplayGainTrackGain` and was written to a frame of that name.
fn item_key_to_tag_field(key: ItemKey, tag_type: TagType) -> TagField {
    match key {
        ItemKey::TrackArtist => TagField::Artist,
        ItemKey::TrackTitle => TagField::Title,
        ItemKey::AlbumTitle => TagField::Album,
        ItemKey::AlbumArtist => TagField::AlbumArtist,
        ItemKey::TrackNumber => TagField::TrackNumber,
        ItemKey::TrackTotal => TagField::TrackTotal,
        ItemKey::DiscNumber => TagField::DiscNumber,
        ItemKey::DiscTotal => TagField::DiscTotal,
        // `Year` (ID3v2.3 TYER) is legacy; real-world taggers (verified
        // against files tagged by the common Windows ones) overwhelmingly
        // write the year into `RecordingDate` (ID3v2.4 TDRC) instead. Writing
        // still targets `Year` alone — see `tag_field_to_item_key`.
        ItemKey::Year | ItemKey::RecordingDate => TagField::Year,
        ItemKey::Genre => TagField::Genre,
        ItemKey::Comment => TagField::Comment,
        ItemKey::Composer => TagField::Composer,
        // In ID3v2, lofty maps the publisher frame (TPUB) to `ItemKey::Label`,
        // not `ItemKey::Publisher` — so a `Publisher` we wrote reads back as
        // `Label`. Accept both so it round-trips instead of landing in a stray
        // `Custom("Label")` field (and dropping out of the Publisher column).
        ItemKey::Publisher | ItemKey::Label => TagField::Publisher,
        // Accept either BPM spelling on read, the same way Year accepts both
        // the legacy and modern frame; which one a write uses depends on what
        // the tag type can hold (#165, `item_key_for`).
        ItemKey::Bpm | ItemKey::IntegerBpm => TagField::Bpm,
        ItemKey::Isrc => TagField::Isrc,
        ItemKey::InitialKey => TagField::InitialKey,
        ItemKey::CatalogNumber => TagField::CatalogNumber,
        ItemKey::AudioFileUrl => TagField::Url,
        ItemKey::OriginalMediaType => TagField::MediaType,
        // Under its portable name whatever the format calls it (#612), or an
        // ID3v2 file showed it as a field named after its `TXXX` description.
        ItemKey::ReleaseCountry => TagField::Custom(RELEASE_COUNTRY.to_string()),
        // One field each, not `TEXT` on an MP3 and `Lyricist` on an APE (#965).
        ItemKey::Lyricist => TagField::Custom(LYRICIST.to_string()),
        ItemKey::Remixer => TagField::Custom(REMIXER.to_string()),
        // The lyrics too (#1034): `USLT` on an MP3 and `©lyr` on an M4A are
        // one field.
        ItemKey::Lyrics => TagField::Custom(LYRICS.to_string()),
        ItemKey::UnsyncLyrics if tag_type == TagType::Id3v2 => TagField::Custom(LYRICS.to_string()),
        // The release fields the same way (#1003): `TDOR` on an MP3 and
        // `ORIGINALYEAR` on an APE are one original date.
        ItemKey::OriginalReleaseDate => TagField::Custom(ORIGINAL_DATE.to_string()),
        ItemKey::MusicBrainzReleaseType => TagField::Custom(RELEASE_TYPE.to_string()),
        ItemKey::FlagCompilation => TagField::Custom(COMPILATION.to_string()),
        ItemKey::SetSubtitle => TagField::Custom(DISC_SUBTITLE.to_string()),
        other => TagField::Custom(
            custom_name_for_item_key(other, tag_type)
                .map(str::to_string)
                .unwrap_or_else(|| format!("{other:?}")),
        ),
    }
}

/// Whether a rating value is one the backend can write (#654): empty, which
/// clears it, or `email|stars|plays` with 1 to 5 stars. Asked of the backend
/// itself, by converting the value into an ID3v2 frame, so the answer is its
/// own rules and not a copy of them.
fn is_writable_rating(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let mut generic = Tag::new(TagType::Id3v2);
    generic.insert_text(ItemKey::Popularimeter, value.to_string());
    Id3v2Tag::from(generic)
        .into_iter()
        .any(|frame| matches!(frame, Frame::Popularimeter(_)))
}

/// Whether a `year` value is safe to write. Empty clears the field (allowed).
/// Otherwise the year segment (before any `-MM-DD` date suffix) must be exactly
/// 4 ASCII digits — the one timestamp rule lofty enforces as a hard error on
/// read regardless of parsing mode, so violating it makes the file unreadable.
fn is_writable_year(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    let year = value.split('-').next().unwrap_or(value);
    year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit())
}

/// A non-empty run of ASCII digits (a plain non-negative integer).
fn is_ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// A non-negative decimal: digits, with at most one `.` separating more digits
/// (e.g. `128` or `128.5`). Used for BPM, which DJ software often stores
/// fractionally.
fn is_decimal(value: &str) -> bool {
    let mut parts = value.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(int), None, _) => is_ascii_digits(int),
        (Some(int), Some(frac), None) => is_ascii_digits(int) && is_ascii_digits(frac),
        _ => false,
    }
}

/// Whether `value` is a sensible thing to write into `field` — the rule behind
/// the preview's per-field rejection ("don't-be-a-fool" input validation).
///
/// Empty always clears the field. Beyond that only the *typed* fields are
/// constrained, to match what the tag backend does with them:
/// - **year** must be a valid 4-digit timestamp — an invalid one is written as
///   a raw text frame the reader then rejects, corrupting the file (see the
///   hard guard in [`TagEngine::write`]).
/// - **track / disc** are a plain non-negative integer or a vinyl position
///   such as `A1` (#641), which every format but MP4 keeps as text; see
///   [`is_writable_value_at`] for the file-aware rule.
/// - **track-total / disc-total** are a plain non-negative integer.
/// - **bpm** must be numeric (integer or decimal).
/// - **compilation** is the flag `1` or `0` (#1003).
///
/// Every free-text field (artist, title, album, genre, comment, ISRC, key,
/// catalog number, custom …) accepts anything.
pub fn is_writable_value(field: &TagField, value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    match field {
        TagField::Year => is_writable_year(value),
        TagField::TrackNumber | TagField::DiscNumber => {
            is_ascii_digits(value) || is_vinyl_position(value)
        }
        TagField::TrackTotal | TagField::DiscTotal => is_ascii_digits(value),
        TagField::Bpm => is_decimal(value),
        // A flag (#1003): MP4 keeps it as a boolean atom and drops anything
        // but these, so every format takes the same two values.
        TagField::Custom(name) if name.eq_ignore_ascii_case(COMPILATION) => {
            matches!(value, "0" | "1")
        }
        _ => true,
    }
}

/// [`is_writable_value`] for the file at `path`. An MP4 stores the track and
/// disc numbers as integers, so a vinyl position, which the other formats keep
/// as text, has nowhere to go there and would be dropped (#641).
pub fn is_writable_value_at(path: &Path, field: &TagField, value: &str) -> bool {
    let integers_only = matches!(field, TagField::TrackNumber | TagField::DiscNumber)
        && FileType::from_path(path) == Some(FileType::Mp4);
    let unstorable_name = match field {
        TagField::Custom(name) => !value.is_empty() && !is_storable_custom_name_at(path, name),
        _ => false,
    };
    // An ID3v2 date is a timestamp frame, not text (#696). The other tags keep
    // whatever they are given.
    let is_date = match field {
        TagField::Year => true,
        TagField::Custom(name) => is_date_field_name(name),
        _ => false,
    };
    let unholdable_date = is_date
        && !value.is_empty()
        && FileType::from_path(path).is_some_and(|file_type| {
            file_type.primary_tag_type() == TagType::Id3v2 && !is_id3v2_timestamp(value)
        });
    let unholdable_number =
        FileType::from_path(path) == Some(FileType::Mp4) && !fits_mp4_integer_atom(field, value);
    is_writable_value(field, value)
        && !(integers_only && is_vinyl_position(value))
        && !unstorable_name
        && !unholdable_date
        && !unholdable_number
}

/// Whether an MP4's integer atom holds `value` as the number it states (#697).
/// The track, disc and total numbers share a 16-bit `trkn` or `disk` atom in which
/// 0 means none, so a value outside 1..=65535 is dropped. The tempo is a `tmpo`
/// integer: a fraction is rounded, and past [`mp4_tempo_atom`]'s range it goes in
/// as text no other reader understands. A BPM of 0 means none and is meant so
/// (#611), and `07` as 7 is the same number.
fn fits_mp4_integer_atom(field: &TagField, value: &str) -> bool {
    match field {
        TagField::TrackNumber
        | TagField::TrackTotal
        | TagField::DiscNumber
        | TagField::DiscTotal => !is_ascii_digits(value) || matches!(value.parse::<u16>(), Ok(1..)),
        TagField::Bpm => {
            !is_decimal(value)
                || value
                    .parse::<f64>()
                    .is_ok_and(|bpm| bpm.fract() == 0.0 && bpm <= f64::from(i16::MAX))
        }
        _ => true,
    }
}

/// Whether an ID3v2 timestamp frame holds `value` as it is and it is a real date.
///
/// The backend refuses a whole save over a field out of range (`1996-13-45`), and
/// reads as much of a date as fits its zero-padded parts, so `1996-5` was written
/// as `1996` without an error. A strict parse that prints back the same text is
/// what it keeps; the ranges cover what it would keep or refuse without being a
/// date, such as `1996-00` or `1996-02-30`.
fn is_id3v2_timestamp(value: &str) -> bool {
    let Ok(Some(stamp)) = Timestamp::parse(&mut value.as_bytes(), ParsingMode::Strict) else {
        return false;
    };
    let in_range = |part: Option<u8>, range: std::ops::RangeInclusive<u8>| {
        part.is_none_or(|part| range.contains(&part))
    };
    let leap = stamp.year % 4 == 0 && (stamp.year % 100 != 0 || stamp.year % 400 == 0);
    let last_day = match stamp.month {
        Some(4 | 6 | 9 | 11) => 30,
        Some(2) if leap => 29,
        Some(2) => 28,
        _ => 31,
    };
    stamp.to_string() == value
        && in_range(stamp.month, 1..=12)
        && in_range(stamp.day, 1..=last_day)
        && in_range(stamp.hour, 0..=23)
        && in_range(stamp.minute, 0..=59)
        && in_range(stamp.second, 0..=59)
}

/// Whether a custom field called `name` can be stored in the tag the file at
/// `path` is written to. The backend skips a name the tag type forbids without
/// an error, so the value would look applied and then be gone on the next read:
/// - every tag needs a name at all;
/// - Vorbis Comments (FLAC, Ogg, Opus, Speex) allow ASCII 0x20..=0x7D, `=` excluded;
/// - APE (Monkey's Audio, Musepack, WavPack) allows 2..=255 bytes of ASCII
///   0x20..=0x7E and reserves `ID3`, `TAG`, `OggS` and `MP+`.
///
/// ID3v2 (`TXXX`) and MP4 freeform atoms take any non-empty name. A file whose
/// type the extension does not tell is given the benefit of the doubt.
///
/// On every tag a name must also come back as itself (#694): see
/// [`custom_name_reads_as_itself`]. A NUL ends a `TXXX` name, so one inside it
/// never does (#695).
pub fn is_storable_custom_name_at(path: &Path, name: &str) -> bool {
    if name.is_empty() || name.contains('\0') {
        return false;
    }
    if is_matroska(path).unwrap_or(false) {
        return crate::matroska::read(path)
            .is_ok_and(|file| crate::matroska::is_custom_name_in(&file, name));
    }
    let file_type = FileType::from_path(path);
    if let Some(file_type) = &file_type {
        if !custom_name_reads_as_itself(name, file_type.primary_tag_type()) {
            return false;
        }
    }
    match file_type {
        Some(FileType::Flac | FileType::Vorbis | FileType::Opus | FileType::Speex) => name
            .bytes()
            .all(|byte| (0x20..=0x7D).contains(&byte) && byte != b'='),
        Some(FileType::Ape | FileType::Mpc | FileType::WavPack) => {
            const RESERVED: [&str; 4] = ["ID3", "TAG", "OggS", "MP+"];
            (2..=255).contains(&name.len())
                && name.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
                && !RESERVED.iter().any(|key| key.eq_ignore_ascii_case(name))
        }
        _ => true,
    }
}

/// Whether the file at `path` is written to a tag that states a total only after
/// its number. An ID3v2 `TRCK` or `TPOS` and an APE `Track` or `Disc` hold the two
/// as one `number/total` value, so a total alone comes out as `0/12` and reads back
/// as number 0, which nobody entered (#700). Vorbis Comments and MP4 keep it apart.
pub fn total_needs_number_at(path: &Path) -> bool {
    FileType::from_path(path).is_some_and(|file_type| {
        matches!(file_type.primary_tag_type(), TagType::Id3v2 | TagType::Ape)
    })
}

/// Whether a custom field called `name` is read back from `tag_type` as a custom
/// field of that name. A name that is the format's own key for a standard field
/// (`COMM` or `TIT2` in ID3v2, `TITLE` in Vorbis Comments, `trkn` in MP4), or a
/// spelling a read folds into one (`LABEL`, `MEDIATYPE`), is not a field of its
/// own: the value writes over that field, is added to it, or is lost beside it.
///
/// The answer comes from the same maps a read uses, so the two cannot disagree.
/// A difference in case alone is not a different field: APE's `MOOD` comes back
/// as `Mood`, under the spelling the backend has for it.
fn custom_name_reads_as_itself(name: &str, tag_type: TagType) -> bool {
    if tag_type == TagType::VorbisComments && number_pair_fields(name).is_some() {
        return false;
    }
    let field = match item_key_for_custom_name(tag_type, name) {
        Some(key) => item_key_to_tag_field(key, tag_type),
        None => {
            field_for_name_on_tag(name, tag_type).unwrap_or_else(|| field_for_custom_name(name).0)
        }
    };
    matches!(field, TagField::Custom(own) if own.eq_ignore_ascii_case(name))
}

/// A vinyl (or cassette) position as a track or disc number (#641): one or two
/// letters with up to three digits after them (`A`, `B2`, `Aa1`), or digits
/// with one letter after them (`12a`). Plain digits are a number, not this.
pub fn is_vinyl_position(value: &str) -> bool {
    let letters = value.bytes().take_while(u8::is_ascii_alphabetic).count();
    let digits = value[letters..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let rest = &value[letters + digits..];
    if letters > 0 {
        return letters <= 2 && digits <= 3 && rest.is_empty();
    }
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    (1..=3).contains(&digits)
        && value.len() == digits + 1
        && value.as_bytes()[digits].is_ascii_alphabetic()
}

#[derive(Debug, Error)]
pub enum TagIoError {
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("malformed tag data: {0}")]
    Malformed(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    // The backend split its one error type in two (#201): reading a file and
    // writing one now fail with different types.
    #[error("tag backend error: {0}")]
    Backend(#[from] FileParseError),
    #[error("tag backend error: {0}")]
    BackendWrite(#[from] FileEncodingError),
    // Encoding a tag to bytes rather than to a file — the journaled ID3v2
    // snapshot (#206) is the only thing that does this.
    #[error("tag encoding error: {0}")]
    Encoding(#[from] TagEncodingError),
    #[error(transparent)]
    NoRoom(NoRoom),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known_fields() -> Vec<TagField> {
        vec![
            TagField::Artist,
            TagField::Title,
            TagField::Album,
            TagField::AlbumArtist,
            TagField::TrackNumber,
            TagField::TrackTotal,
            TagField::DiscNumber,
            TagField::DiscTotal,
            TagField::Year,
            TagField::Genre,
            TagField::Comment,
            TagField::Composer,
            TagField::Publisher,
            TagField::Bpm,
            TagField::Isrc,
            TagField::InitialKey,
            TagField::CatalogNumber,
            TagField::Url,
            TagField::MediaType,
        ]
    }

    /// The class of bug behind #165: a tag saves without complaint while
    /// dropping any item whose key has no mapping for that tag type, so the
    /// field is simply missing afterwards. `Year` hit it once (ID3v2.4 has no
    /// plain year frame) and BPM hit it again (Vorbis has no `TBPM`), both
    /// silently. This asks lofty directly, for every field and every tag type
    /// the app writes, whether the key it is about to use can be stored at all.
    #[test]
    fn every_written_field_maps_onto_every_tag_type() {
        let tag_types = [
            TagType::Id3v2,
            TagType::VorbisComments,
            TagType::Mp4Ilst,
            TagType::Ape,
        ];
        let mut holes = Vec::new();
        for tag_type in tag_types {
            for field in known_fields() {
                // Either the generic tag can carry it, or it is written onto
                // the concrete tag by name (#613) — the URL was missing from
                // this list, and so was its hole.
                let mapped = item_key_for(&field, tag_type)
                    .and_then(|key| key.map_key(tag_type))
                    .is_some()
                    || field_name_on_tag(&field, tag_type).is_some();
                if !mapped {
                    holes.push(format!("{field:?} on {tag_type:?}"));
                }
            }
        }
        // APE's BPM and key were holes until they were written by name
        // (#663); nothing may join this list without being noticed.
        assert!(holes.is_empty(), "silently unwritable: {holes:?}");
    }

    #[test]
    fn the_tempo_is_written_under_the_key_each_tag_type_can_hold() {
        // ID3v2 and MP4 keep an integer BPM (`TBPM` / `tmpo`); Vorbis spells it
        // plain `BPM`, which is a different `ItemKey` — using the first there
        // was #165.
        assert_eq!(
            item_key_for(&TagField::Bpm, TagType::Id3v2),
            Some(ItemKey::IntegerBpm)
        );
        assert_eq!(
            item_key_for(&TagField::Bpm, TagType::Mp4Ilst),
            Some(ItemKey::IntegerBpm)
        );
        assert_eq!(
            item_key_for(&TagField::Bpm, TagType::VorbisComments),
            Some(ItemKey::Bpm)
        );
        // Both spellings read back as the same field, so the value round-trips
        // whichever one the file carries.
        assert_eq!(
            item_key_to_tag_field(ItemKey::Bpm, TagType::VorbisComments),
            TagField::Bpm
        );
        assert_eq!(
            item_key_to_tag_field(ItemKey::IntegerBpm, TagType::Id3v2),
            TagField::Bpm
        );
        // Every other field on Vorbis is untouched by the tag type, bar the URL,
        // which is written by name (#613).
        for field in known_fields()
            .into_iter()
            .filter(|f| !matches!(f, TagField::Bpm | TagField::Url))
        {
            assert_eq!(
                item_key_for(&field, TagType::VorbisComments),
                tag_field_to_item_key(&field)
            );
        }
    }

    #[test]
    fn legacy_user_text_names_fold_into_the_field_they_mean() {
        let alias = field_for_custom_name;
        assert_eq!(alias("Label"), (TagField::Publisher, true));
        assert_eq!(alias("ORGANIZATION"), (TagField::Publisher, true));
        assert_eq!(alias("OriginalMediaType"), (TagField::MediaType, true));
        assert_eq!(alias("media"), (TagField::MediaType, true));
        assert_eq!(alias("date"), (TagField::Year, true));
        assert_eq!(alias("comment"), (TagField::Comment, true));
        assert_eq!(
            alias("COUNTRY"),
            (TagField::Custom("RELEASECOUNTRY".to_string()), true)
        );
        // Arriving by name, the field's own spelling is what an older version
        // wrote where the format has a standard item for it (#612).
        assert_eq!(
            alias("RELEASECOUNTRY"),
            (TagField::Custom("RELEASECOUNTRY".to_string()), true)
        );
        // Anything else is still an ordinary custom field.
        assert_eq!(
            alias("TAGREX_CUSTOM_TEST"),
            (TagField::Custom("TAGREX_CUSTOM_TEST".to_string()), false)
        );
        // Notation-dependent fields stay out of the table on purpose: a DJ tool's
        // TXXX:KEY may be Camelot where TKEY is musical, and folding them would
        // drop one of the two.
        assert_eq!(alias("KEY"), (TagField::Custom("KEY".to_string()), false));
        assert_eq!(alias("BPM"), (TagField::Custom("BPM".to_string()), false));
        // A standard key is untouched by any of this — it never reaches the
        // alias table, because the generic tag carries it as an item of its own.
        assert_eq!(
            item_key_to_tag_field(ItemKey::Publisher, TagType::Id3v2),
            TagField::Publisher
        );
    }

    /// #612: the release country goes through the backend's own key on every
    /// format that has one, so each spells it its standard way, and reads back
    /// under the one field name whatever the file called it.
    #[test]
    fn the_release_country_is_one_field_under_each_formats_name() {
        let field = TagField::Custom("RELEASECOUNTRY".to_string());
        for (tag_type, standard) in [
            (TagType::Id3v2, "MusicBrainz Album Release Country"),
            (
                TagType::Mp4Ilst,
                "----:com.apple.iTunes:MusicBrainz Album Release Country",
            ),
            (TagType::VorbisComments, "RELEASECOUNTRY"),
            (TagType::Ape, "RELEASECOUNTRY"),
            (TagType::RiffInfo, "ICNT"),
        ] {
            let key = item_key_for(&field, tag_type);
            assert_eq!(key, Some(ItemKey::ReleaseCountry), "{tag_type:?}");
            assert_eq!(ItemKey::ReleaseCountry.map_key(tag_type), Some(standard));
            assert_eq!(
                item_key_to_tag_field(ItemKey::ReleaseCountry, tag_type),
                field
            );
        }
        // Any spelling of the name is the same field.
        assert_eq!(
            item_key_for(
                &TagField::Custom("ReleaseCountry".to_string()),
                TagType::Id3v2
            ),
            Some(ItemKey::ReleaseCountry)
        );
    }

    /// #965: the lyricist and the remixer go through the backend's own key on
    /// every format that has one and read back under one portable name.
    #[test]
    fn the_lyricist_and_the_remixer_are_one_field_under_each_formats_name() {
        for (name, key, spellings) in [
            (
                "LYRICIST",
                ItemKey::Lyricist,
                [
                    (TagType::Id3v2, "TEXT"),
                    (TagType::Mp4Ilst, "----:com.apple.iTunes:LYRICIST"),
                    (TagType::VorbisComments, "LYRICIST"),
                    (TagType::Ape, "Lyricist"),
                ],
            ),
            (
                "REMIXER",
                ItemKey::Remixer,
                [
                    (TagType::Id3v2, "TPE4"),
                    (TagType::Mp4Ilst, "----:com.apple.iTunes:REMIXER"),
                    (TagType::VorbisComments, "REMIXER"),
                    (TagType::Ape, "MixArtist"),
                ],
            ),
        ] {
            let field = TagField::Custom(name.to_string());
            for (tag_type, standard) in spellings {
                assert_eq!(item_key_for(&field, tag_type), Some(key), "{tag_type:?}");
                assert_eq!(key.map_key(tag_type), Some(standard));
                assert_eq!(item_key_to_tag_field(key, tag_type), field);
            }
            let lower = TagField::Custom(name.to_ascii_lowercase());
            assert_eq!(item_key_for(&lower, TagType::Id3v2), Some(key));
        }
        assert_eq!(
            legacy_alias_field("MixArtist"),
            Some(TagField::Custom("REMIXER".to_string()))
        );
    }

    /// #1003: the release fields the same way, and the original date is a date
    /// wherever an ID3v2 timestamp holds it.
    #[test]
    fn the_release_fields_are_one_field_under_each_formats_name() {
        for (name, key, spellings) in [
            (
                ORIGINAL_DATE,
                ItemKey::OriginalReleaseDate,
                [
                    (TagType::Id3v2, "TDOR"),
                    (TagType::Mp4Ilst, "----:com.apple.iTunes:ORIGINALDATE"),
                    (TagType::VorbisComments, "ORIGINALDATE"),
                    (TagType::Ape, "ORIGINALYEAR"),
                ],
            ),
            (
                RELEASE_TYPE,
                ItemKey::MusicBrainzReleaseType,
                [
                    (TagType::Id3v2, "MusicBrainz Album Type"),
                    (
                        TagType::Mp4Ilst,
                        "----:com.apple.iTunes:MusicBrainz Album Type",
                    ),
                    (TagType::VorbisComments, "RELEASETYPE"),
                    (TagType::Ape, "MUSICBRAINZ_ALBUMTYPE"),
                ],
            ),
            (
                COMPILATION,
                ItemKey::FlagCompilation,
                [
                    (TagType::Id3v2, "TCMP"),
                    (TagType::Mp4Ilst, "cpil"),
                    (TagType::VorbisComments, "COMPILATION"),
                    (TagType::Ape, "Compilation"),
                ],
            ),
            (
                DISC_SUBTITLE,
                ItemKey::SetSubtitle,
                [
                    (TagType::Id3v2, "TSST"),
                    (TagType::Mp4Ilst, "----:com.apple.iTunes:DISCSUBTITLE"),
                    (TagType::VorbisComments, "DISCSUBTITLE"),
                    (TagType::Ape, "DiscSubtitle"),
                ],
            ),
        ] {
            let field = TagField::Custom(name.to_string());
            for (tag_type, standard) in spellings {
                assert_eq!(item_key_for(&field, tag_type), Some(key), "{tag_type:?}");
                assert_eq!(key.map_key(tag_type), Some(standard));
                assert_eq!(item_key_to_tag_field(key, tag_type), field);
            }
        }
        let date = TagField::Custom(ORIGINAL_DATE.to_string());
        let at = |path: &str, value: &str| is_writable_value_at(Path::new(path), &date, value);
        assert!(at("a.mp3", "1992-11-01"));
        assert!(!at("a.mp3", "May 1992"));
        assert!(at("a.flac", "May 1992"));
        let flag = TagField::Custom(COMPILATION.to_string());
        for (value, ok) in [("1", true), ("0", true), ("", true), ("yes", false)] {
            assert_eq!(is_writable_value(&flag, value), ok, "{value:?}");
        }
    }

    #[test]
    fn the_label_and_the_year_use_the_spelling_the_tag_type_knows() {
        // `Publisher` has no MP4 mapping, so an M4A silently lost its label
        // (#165); `Label` maps there and reads back as the same field.
        assert_eq!(
            item_key_for(&TagField::Publisher, TagType::Mp4Ilst),
            Some(ItemKey::Label)
        );
        assert_eq!(
            item_key_to_tag_field(ItemKey::Label, TagType::Mp4Ilst),
            TagField::Publisher
        );
        // Where `Publisher` does map, it is left alone — changing the Vorbis
        // spelling would move the value to a different comment name.
        assert_eq!(
            item_key_for(&TagField::Publisher, TagType::VorbisComments),
            Some(ItemKey::Publisher)
        );
        assert_eq!(
            item_key_for(&TagField::Publisher, TagType::Id3v2),
            Some(ItemKey::Publisher)
        );
        // APE spells the year plainly and has no recording date.
        assert_eq!(
            item_key_for(&TagField::Year, TagType::Ape),
            Some(ItemKey::Year)
        );
        assert_eq!(
            item_key_for(&TagField::Year, TagType::Id3v2),
            Some(ItemKey::RecordingDate)
        );
    }

    #[test]
    fn known_fields_round_trip_through_item_key() {
        for field in known_fields() {
            let key = tag_field_to_item_key(&field).expect("a known field has a key");
            assert_eq!(item_key_to_tag_field(key, TagType::Id3v2), field);
        }
    }

    #[test]
    fn is_writable_year_requires_exactly_four_digits() {
        assert!(is_writable_year("1996"));
        assert!(is_writable_year("1996-05-01")); // date suffix allowed
        assert!(is_writable_year("")); // clearing the field
        assert!(!is_writable_year("222")); // too short — poisons the file
        assert!(!is_writable_year("96"));
        assert!(!is_writable_year("12345")); // too long
        assert!(!is_writable_year("19x6")); // non-digit
    }

    #[test]
    fn a_track_or_disc_number_can_be_a_vinyl_position() {
        for position in ["A", "B2", "Aa1", "AA", "C123", "12a", "1B"] {
            assert!(
                is_writable_value(&TagField::TrackNumber, position),
                "{position}"
            );
            assert!(
                is_writable_value(&TagField::DiscNumber, position),
                "{position}"
            );
            // A total is a count.
            assert!(
                !is_writable_value(&TagField::TrackTotal, position),
                "{position}"
            );
            assert!(
                !is_writable_value(&TagField::DiscTotal, position),
                "{position}"
            );
        }
        for not_one in [
            "one", "Bonus", "A1/04", "A 1", "A1b", "A1234", "1234a", "12ab", "-1",
        ] {
            assert!(
                !is_writable_value(&TagField::TrackNumber, not_one),
                "{not_one}"
            );
        }
        // MP4 keeps the numbers as integers, so only there it is refused.
        let field = TagField::TrackNumber;
        assert!(is_writable_value_at(Path::new("a.mp3"), &field, "A1"));
        assert!(is_writable_value_at(Path::new("a.flac"), &field, "A1"));
        assert!(!is_writable_value_at(Path::new("a.m4a"), &field, "A1"));
        assert!(is_writable_value_at(Path::new("a.m4a"), &field, "7"));
        assert!(!is_writable_value_at(Path::new("a.mp3"), &field, "one"));
    }

    #[test]
    fn is_writable_value_constrains_typed_fields_only() {
        // Empty clears any field.
        assert!(is_writable_value(&TagField::Year, ""));
        assert!(is_writable_value(&TagField::TrackNumber, ""));

        // Numeric fields require plain integers; BPM also allows a decimal.
        assert!(is_writable_value(&TagField::TrackNumber, "7"));
        assert!(is_writable_value(&TagField::TrackTotal, "12"));
        assert!(is_writable_value(&TagField::DiscNumber, "1"));
        assert!(!is_writable_value(&TagField::DiscNumber, "one"));
        assert!(is_writable_value(&TagField::Bpm, "128"));
        assert!(is_writable_value(&TagField::Bpm, "128.5"));
        assert!(!is_writable_value(&TagField::Bpm, "128.5.1"));
        assert!(!is_writable_value(&TagField::Bpm, "fast"));

        // Year keeps its 4-digit rule.
        assert!(is_writable_value(&TagField::Year, "1996"));
        assert!(!is_writable_value(&TagField::Year, "222"));

        // Free-text fields accept anything, including things that look numeric
        // or vinyl-ish.
        assert!(is_writable_value(&TagField::Artist, "19x6"));
        assert!(is_writable_value(&TagField::Title, "A1"));
        assert!(is_writable_value(&TagField::Isrc, "GBAYE0601498"));
        assert!(is_writable_value(&TagField::InitialKey, "8A"));
    }

    /// A custom field is named by the file, and the two halves of a read have to
    /// agree on that name or a write puts the value somewhere else (#201).
    ///
    /// A name the backend has no key for is the app's to carry verbatim, onto
    /// the concrete tag. A name it *does* know is carried by the generic tag —
    /// and must come back under the same spelling, which is what the fallback in
    /// [`item_key_to_tag_field`] is for.
    #[test]
    fn a_custom_field_keeps_the_name_the_file_spells_it_with() {
        // Nothing in the backend's maps is called this, on any tag type.
        let mine = TagField::Custom("TAGREX_CUSTOM_TEST".to_string());
        assert_eq!(item_key_for(&mine, TagType::Id3v2), None);
        assert_eq!(item_key_for(&mine, TagType::VorbisComments), None);
        assert_eq!(field_for_custom_name("TAGREX_CUSTOM_TEST").0, mine);

        // One it does know goes through the generic tag, and reads back under
        // the name that tag type spells it with rather than a Rust variant name.
        let gain = ItemKey::ReplayGainTrackGain;
        assert_eq!(
            item_key_to_tag_field(gain, TagType::VorbisComments),
            TagField::Custom("REPLAYGAIN_TRACK_GAIN".to_string())
        );
        assert_eq!(
            item_key_for(
                &TagField::Custom("REPLAYGAIN_TRACK_GAIN".to_string()),
                TagType::VorbisComments
            ),
            Some(gain)
        );
    }

    #[test]
    fn only_the_credit_and_classification_fields_are_multi_value() {
        // Several artists / genres on one track is ordinary; several titles or
        // years is not, and splitting those would corrupt a value that happens
        // to contain the separator.
        assert!(TagField::Artist.is_multi_value());
        assert!(TagField::AlbumArtist.is_multi_value());
        assert!(TagField::Genre.is_multi_value());
        assert!(TagField::Composer.is_multi_value());
        for field in [
            TagField::Title,
            TagField::Album,
            TagField::Comment,
            TagField::Year,
            TagField::TrackNumber,
            TagField::Isrc,
            TagField::Custom("MOOD".to_string()),
        ] {
            assert!(!field.is_multi_value(), "{field:?} must not be split");
        }
    }

    #[test]
    fn splitting_a_stored_value_drops_the_separator_formatting() {
        let sep = DEFAULT_MULTI_VALUE_SEPARATOR;
        assert_eq!(
            split_multi_value_with("Autechre; Gescom", sep),
            vec!["Autechre", "Gescom"]
        );
        // A single value is itself, untouched — the ordinary case.
        assert_eq!(split_multi_value_with("Autechre", sep), vec!["Autechre"]);
        // Whitespace around a part is the separator's, not the value's, and a
        // stray separator contributes no value.
        assert_eq!(
            split_multi_value_with("Rock ;  Pop ; ; Jazz", "; "),
            vec!["Rock", "Pop", "Jazz"]
        );
        assert_eq!(split_multi_value_with("A;B", sep), vec!["A;B"]);
        // Nothing but separators still writes something rather than vanishing.
        assert_eq!(split_multi_value_with("; ", sep), vec!["; "]);
        assert_eq!(split_multi_value_with("", sep), vec![""]);
    }

    #[test]
    fn an_empty_configured_separator_falls_back_to_the_default() {
        // Splitting on "" would explode every value into characters, so a blank
        // setting has to mean "the default", not "no separator".
        assert_eq!(multi_value_separator(), DEFAULT_MULTI_VALUE_SEPARATOR);
    }

    #[test]
    fn read_priority_keys_map_to_tag_types() {
        assert_eq!(tag_type_from_key("id3v2"), Some(TagType::Id3v2));
        assert_eq!(tag_type_from_key("id3v1"), Some(TagType::Id3v1));
        assert_eq!(tag_type_from_key("vorbis"), Some(TagType::VorbisComments));
        assert_eq!(tag_type_from_key("ape"), Some(TagType::Ape));
        assert_eq!(tag_type_from_key("mp4"), Some(TagType::Mp4Ilst));
        // Unknown / stale keys are ignored, never a hard error.
        assert_eq!(tag_type_from_key("flac"), None);
        assert_eq!(tag_type_from_key(""), None);
    }

    #[test]
    fn choose_priority_type_picks_first_present_in_order() {
        let present = [TagType::Id3v2, TagType::Ape];

        // First listed present type wins, regardless of the file's block order.
        assert_eq!(
            choose_priority_type(&present, &[TagType::Ape, TagType::Id3v2]),
            Some(TagType::Ape)
        );
        assert_eq!(
            choose_priority_type(&present, &[TagType::Id3v2, TagType::Ape]),
            Some(TagType::Id3v2)
        );

        // A prioritized-but-absent type is skipped to the next present one.
        assert_eq!(
            choose_priority_type(&present, &[TagType::VorbisComments, TagType::Id3v2]),
            Some(TagType::Id3v2)
        );

        // No overlap, or an empty priority, means "fall back to lofty's default".
        assert_eq!(
            choose_priority_type(&present, &[TagType::VorbisComments]),
            None
        );
        assert_eq!(choose_priority_type(&present, &[]), None);
    }

    /// Build a self-contained MP3 in memory: an ID3v2.4 tag dumped by lofty
    /// followed by the silent MPEG frames [`TagEngine::restore_id3v2_bytes`]
    /// uses, so the backend recognizes the bytes as an MP3 and hands the tag
    /// back.
    fn mp3_with_tag(tag: &Id3v2Tag) -> Vec<u8> {
        let mut bytes = Vec::new();
        tag.dump_to(&mut bytes, WriteOptions::default())
            .expect("dump the tag");
        let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
        silence.resize(SILENT_MPEG_FRAME_LEN, 0);
        for _ in 0..SILENT_MPEG_FRAMES {
            bytes.extend_from_slice(&silence);
        }
        bytes
    }

    /// The unsynchronisation flag of the file's cover frame, or `None` when it
    /// has no cover. Also the readability oracle: a poisoned file fails to parse
    /// as an MP3 here, so a `Some` at all means the whole file still reads.
    fn cover_unsync_flag(path: &Path) -> Option<bool> {
        let tag = read_id3v2(path, FileType::Mpeg, tag_only_options())
            .expect("the file must still parse as an MP3")?;
        tag.into_iter().find_map(|frame| match frame {
            Frame::Picture(_) => Some(frame.flags().unsynchronisation),
            _ => None,
        })
    }

    /// #348: a frame carried over on write must lose ID3v2's per-frame
    /// unsynchronisation flag. lofty reads unsynchronised frame data but never
    /// re-applies the unsynchronisation when it writes (its own source flags
    /// this as a footgun) — so a frame left flagged goes out flag-set but plain,
    /// and the next read rejects the whole file as `InvalidUnsynchronisation`. A
    /// "Clear tags" poisoned three of a user's files exactly this way, through
    /// the cover frame each carried over.
    #[test]
    fn a_write_clears_a_carried_frames_unsynchronisation_flag() {
        use lofty::id3::v2::{AttachedPictureFrame, FrameFlags};

        // A cover whose bytes contain no 0xFF: for such data the plain and the
        // unsynchronised encodings are byte-identical, so a frame flagged
        // unsynchronised is genuinely valid and lofty reads it back — the
        // precondition the bug needs. (A real JPEG is full of 0xFF, which is why
        // the wild files turned unreadable the moment the flag was written
        // without the matching stuffing.)
        let cover = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01, 0x02, 0x03,
        ];
        let picture = Picture::unchecked(cover.clone())
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::Png)
            .build();
        let mut apic = Frame::Picture(AttachedPictureFrame::new(TextEncoding::UTF8, picture));
        apic.set_flags(FrameFlags {
            unsynchronisation: true,
            ..FrameFlags::default()
        });

        let mut tag = Id3v2Tag::new();
        tag.set_title("Before".to_string());
        tag.insert(apic);

        let path = std::env::temp_dir().join(format!(
            "tagrex-unsync-carry-{}-{}.mp3",
            std::process::id(),
            SILENT_MPEG_FRAMES // any stable suffix; the pid already makes it unique
        ));
        std::fs::write(&path, mp3_with_tag(&tag)).expect("write the fixture");

        // The file reads, and its cover frame arrives unsynchronised — the exact
        // state a write must not carry through unchanged.
        assert_eq!(cover_unsync_flag(&path), Some(true), "fixture precondition");

        // A perfectly ordinary edit: change the title, nothing about the cover.
        let mut tags = TagMap::new();
        tags.insert(TagField::Title, "After".to_string());
        write_id3v2(&path, FileType::Mpeg, &tags).expect("the write must succeed");

        // Before the fix this read failed outright (InvalidUnsynchronisation);
        // now the file still parses and the cover frame is written plainly.
        assert_eq!(
            cover_unsync_flag(&path),
            Some(false),
            "the carried cover frame must be written with unsynchronisation cleared"
        );

        // And the write did what it was asked, keeping the cover intact.
        let saved = read_id3v2(&path, FileType::Mpeg, tag_only_options())
            .expect("parse")
            .expect("tag present");
        assert_eq!(saved.title().as_deref(), Some("After"));
        let saved_cover = saved.into_iter().find_map(|frame| match frame {
            Frame::Picture(p) => Some(p.picture.data().to_vec()),
            _ => None,
        });
        assert_eq!(saved_cover.as_deref(), Some(cover.as_slice()));

        std::fs::remove_file(&path).ok();
    }

    /// An MP3 whose ID3v2.4 block is written by hand, frame by frame, so it can
    /// hold what lofty would never write itself (#504). Each frame is a
    /// latin-1 text frame: an encoding byte, the text, a terminator.
    fn mp3_with_raw_frames(name: &str, frames: &[(&str, &str)]) -> PathBuf {
        let syncsafe = |n: usize| {
            [
                ((n >> 21) & 0x7F) as u8,
                ((n >> 14) & 0x7F) as u8,
                ((n >> 7) & 0x7F) as u8,
                (n & 0x7F) as u8,
            ]
        };
        let mut body = Vec::new();
        for (id, text) in frames {
            let mut content = vec![0u8];
            content.extend_from_slice(text.as_bytes());
            content.push(0);
            body.extend_from_slice(id.as_bytes());
            body.extend_from_slice(&syncsafe(content.len()));
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(&content);
        }
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend_from_slice(&syncsafe(body.len()));
        bytes.extend(body);
        let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
        silence.resize(SILENT_MPEG_FRAME_LEN, 0);
        for _ in 0..SILENT_MPEG_FRAMES {
            bytes.extend_from_slice(&silence);
        }
        let path = std::env::temp_dir().join(format!(
            "tagrex-timestamps-{name}-{}.mp3",
            std::process::id()
        ));
        std::fs::write(&path, bytes).expect("write the fixture");
        path
    }

    /// Every timestamp frame in the file's ID3v2 block as `(id, text)`, read
    /// from the bytes on disk rather than through lofty, which would trim them.
    fn timestamps_on_disk(path: &Path) -> Vec<(String, String)> {
        let block = raw_id3v2_block(path, FileType::Mpeg)
            .expect("read the block")
            .expect("an ID3v2 block");
        let version = block[3];
        let end = 10 + syncsafe_u32(&block[6..10]) as usize;
        let mut found = Vec::new();
        let mut pos = 10;
        while pos + 10 <= end && block[pos] != 0 {
            let id = String::from_utf8_lossy(&block[pos..pos + 4]).to_string();
            let size = if version == 4 {
                syncsafe_u32(&block[pos + 4..pos + 8])
            } else {
                u32::from_be_bytes([
                    block[pos + 4],
                    block[pos + 5],
                    block[pos + 6],
                    block[pos + 7],
                ])
            } as usize;
            if is_timestamp_frame_id(&id) {
                let text = timestamp_text(&block[pos + 10..pos + 10 + size]).unwrap_or_default();
                found.push((id, text));
            }
            pos += 10 + size;
        }
        found.sort();
        found
    }

    const FFMPEG_STYLE_FRAMES: [(&str, &str); 5] = [
        ("TIT2", "Before"),
        // A space where ID3v2.4 wants a `T`, as ffmpeg writes it: lofty reads
        // it as the date alone.
        ("TDEN", "2010-05-27 14:43:18"),
        ("TDOR", "1996-03-01"),
        ("TDRC", "1996"),
        ("TDTG", "2011-02-03T04:05:06"),
    ];

    fn expected(changes: &[(&str, Option<&str>)]) -> Vec<(String, String)> {
        let mut want: Vec<(String, String)> = FFMPEG_STYLE_FRAMES[1..]
            .iter()
            .map(|(id, text)| (id.to_string(), text.to_string()))
            .collect();
        for (id, text) in changes {
            want.retain(|(have, _)| have != id);
            if let Some(text) = text {
                want.push((id.to_string(), text.to_string()));
            }
        }
        want.sort();
        want
    }

    /// #504: editing an unrelated field rewrote every timestamp lofty could
    /// not parse whole as its date alone — and wrote it twice, once from the
    /// model and once carried over. Each timestamp now comes back once, as the
    /// file had it.
    #[test]
    fn an_edit_leaves_every_untouched_timestamp_as_it_was() {
        let path = mp3_with_raw_frames("edit", &FFMPEG_STYLE_FRAMES);
        let mut file = TagEngine::read(&path).expect("read");
        file.tags.insert(TagField::Title, "After".to_string());
        TagEngine::write(&file).expect("write");

        assert_eq!(timestamps_on_disk(&path), expected(&[]));
        assert_eq!(
            TagEngine::read(&path)
                .expect("reread")
                .tags
                .get(&TagField::Title)
                .map(String::as_str),
            Some("After")
        );
        std::fs::remove_file(&path).ok();
    }

    /// #504: a timestamp the user did change is written as they typed it, and
    /// one they cleared stays gone — the file's own text only stands in for a
    /// value nobody touched.
    #[test]
    fn an_edited_or_cleared_timestamp_is_not_overridden_by_the_old_text() {
        let path = mp3_with_raw_frames("change", &FFMPEG_STYLE_FRAMES);
        let mut file = TagEngine::read(&path).expect("read");
        file.tags.insert(
            TagField::Custom("TDEN".to_string()),
            "2011-01-01".to_string(),
        );
        TagEngine::write(&file).expect("write");
        assert_eq!(
            timestamps_on_disk(&path),
            expected(&[("TDEN", Some("2011-01-01"))])
        );
        std::fs::remove_file(&path).ok();

        let path = mp3_with_raw_frames("clear", &FFMPEG_STYLE_FRAMES);
        let mut file = TagEngine::read(&path).expect("read");
        file.tags.remove(&TagField::Custom("TDEN".to_string()));
        TagEngine::write(&file).expect("write");
        assert_eq!(timestamps_on_disk(&path), expected(&[("TDEN", None)]));
        std::fs::remove_file(&path).ok();
    }

    /// #504: undoing the removal of an ID3v2 block puts its timestamps back as
    /// they were, through the snapshot taken before the removal and the restore
    /// that parses it again — both of which trimmed them.
    #[test]
    fn a_restored_id3v2_block_keeps_its_timestamps_text() {
        let path = mp3_with_raw_frames("restore", &FFMPEG_STYLE_FRAMES);
        let bytes = TagEngine::dump_id3v2(&path)
            .expect("dump")
            .expect("a block");
        TagEngine::remove_block(&path, TagBlockKind::Id3v2).expect("remove");
        TagEngine::restore_id3v2_bytes(&path, &bytes, &[], Some(Id3v2Revision::V4))
            .expect("restore");
        assert_eq!(timestamps_on_disk(&path), expected(&[]));
        std::fs::remove_file(&path).ok();
    }

    /// Build a RIFF/WAVE from `(chunk-id, payload)` pairs; `riff_size` overrides
    /// the size in the header, for a file whose header lies about it (#505).
    fn wav_bytes(chunks: &[(&[u8; 4], &[u8])], riff_size: Option<u32>) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, payload) in chunks {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            body.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                body.push(0); // word-align
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.unwrap_or((4 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(&body);
        out
    }

    /// A playable mono 16-bit PCM WAV: the `fmt ` chunk lofty needs to read the
    /// file, and a short run of silence as its audio.
    const PCM_FMT: [u8; 16] = [1, 0, 1, 0, 0x40, 0x1F, 0, 0, 0x80, 0x3E, 0, 0, 2, 0, 16, 0];

    fn riff_size_matches(bytes: &[u8]) -> bool {
        u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize == bytes.len() - 8
    }

    /// #506: an MP3 whose audio starts more than 1024 bytes past its tag — an
    /// empty, padded ID3v2.3 block followed by a run of zeros, as an encoder
    /// left five files in a real library — read fine but refused every write:
    /// the backend checks the format again before writing, with a narrower junk
    /// window than the reader allows. It now writes, and the audio, junk and all,
    /// is untouched.
    #[test]
    fn an_mp3_with_junk_before_its_audio_can_be_written() {
        let mut bytes = b"ID3\x03\x00\x00\x00\x00\x00\x64".to_vec(); // 100 bytes of padding
        bytes.resize(10 + 100 + 1100, 0); // and 1100 zeros before the audio
        let audio_at = bytes.len();
        let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
        silence.resize(SILENT_MPEG_FRAME_LEN, 0);
        for _ in 0..SILENT_MPEG_FRAMES {
            bytes.extend_from_slice(&silence);
        }
        let audio = bytes[audio_at..].to_vec();
        let path = std::env::temp_dir().join(format!("tagrex-junk-{}.mp3", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();

        let mut file = TagEngine::read(&path).expect("read");
        file.tags.insert(TagField::Title, "Written".to_string());
        TagEngine::write(&file).expect("the write must succeed");

        let reread = TagEngine::read(&path).expect("reread");
        assert_eq!(
            reread.tags.get(&TagField::Title).map(String::as_str),
            Some("Written")
        );
        let out = std::fs::read(&path).unwrap();
        assert!(out.ends_with(&audio), "the audio is untouched");
        std::fs::remove_file(&path).ok();
    }

    /// #900: an Ogg writer that panics after changing part of the file leaves
    /// the file as it was, and the panic still comes back as an error.
    #[test]
    fn an_ogg_write_that_panics_part_way_leaves_the_file_as_it_was() {
        let path =
            std::env::temp_dir().join(format!("tagrex-ogg-panic-{}.ogg", std::process::id()));
        let bytes = b"OggS\x00\x02 the original pages of the stream".to_vec();
        std::fs::write(&path, &bytes).unwrap();
        let outcome = guarded(&path, || {
            ogg_safe_write(&path, || -> Result<(), TagIoError> {
                std::fs::write(&path, b"OggS half written").unwrap();
                panic!("the writer failed part-way");
            })
        });
        assert!(matches!(outcome, Err(TagIoError::Malformed(_))));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).ok();
    }

    /// #416: a file that is tags and nothing else — no audio frame after a
    /// FLAC's metadata, an MP3 that is only its ID3v2 block — is refused before
    /// anything is written, since the tag library's writer can cut exactly that
    /// shape to the wrong length. The file is left byte for byte as it was.
    #[test]
    fn a_file_with_no_audio_after_its_tags_is_refused_untouched() {
        let mut flac = b"fLaC\x80\x00\x00\x22".to_vec(); // STREAMINFO, last block
        flac.extend_from_slice(&[
            0x10, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0xc4, 0x42, 0xf0,
        ]);
        flac.resize(8 + 34, 0);
        let mut mp3 = b"ID3\x04\x00\x00\x00\x00\x00\x0b".to_vec();
        mp3.extend_from_slice(b"TIT2\x00\x00\x00\x01\x00\x00\x00"); // one empty title
        for (name, bytes) in [("flac", flac), ("mp3", mp3)] {
            let path =
                std::env::temp_dir().join(format!("tagrex-no-audio-{}.{name}", std::process::id()));
            std::fs::write(&path, &bytes).unwrap();
            assert!(
                tags_reach_eof(&path).unwrap(),
                "{name}: tags run to the end"
            );
            let mut tags = TagMap::new();
            tags.insert(TagField::Title, "Anything".to_string());
            let written = TagEngine::write(&TrackFile {
                path: path.clone(),
                format: if name == "flac" {
                    AudioFormat::Flac
                } else {
                    AudioFormat::Mp3
                },
                tags,
            });
            assert!(
                matches!(written, Err(TagIoError::Malformed(_))),
                "{name}: {written:?}"
            );
            assert!(TagEngine::remove_block(&path, TagBlockKind::Id3v2).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}: untouched");
            std::fs::remove_file(&path).ok();
        }
        // A file with audio after its tags answers no, and is written as usual.
        let path = mp3_with_raw_frames("with-audio", &[("TIT2", "Title")]);
        assert!(!tags_reach_eof(&path).unwrap());
        std::fs::remove_file(&path).ok();
    }

    /// #505: the WAV chunk writer keeps the audio and every other chunk, swaps
    /// the ID3 chunk whatever case its id is in, corrects a RIFF size that falls
    /// short of the file, and drops the junk a broken write left at the end.
    #[test]
    fn write_iff_id3_repairs_a_wav_and_replaces_its_tag() {
        let mut bytes = wav_bytes(
            &[
                (b"fmt ", &PCM_FMT),
                (b"data", &[0; 8]),
                (b"LIST", b"INFOtags"),
                (b"id3 ", b"old-tag"),
            ],
            Some(20),
        );
        bytes.extend_from_slice(b"\xbe\xf0\x39\x77");
        bytes.extend_from_slice(&u32::MAX.to_le_bytes()); // a chunk running off the end

        let path = std::env::temp_dir().join(format!("tagrex-wav-id3-{}.wav", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        assert!(write_iff_id3(&path, Some(b"NEW-ID3-BYTES")).unwrap());
        let out = std::fs::read(&path).unwrap();
        assert!(riff_size_matches(&out));
        let expected = wav_bytes(
            &[
                (b"fmt ", &PCM_FMT),
                (b"data", &[0; 8]),
                (b"LIST", b"INFOtags"),
                (b"ID3 ", b"NEW-ID3-BYTES"),
            ],
            None,
        );
        assert_eq!(out, expected);

        // Taking the tag out leaves the rest exactly as it was.
        assert!(write_iff_id3(&path, None).unwrap());
        let out = std::fs::read(&path).unwrap();
        let expected = wav_bytes(
            &[
                (b"fmt ", &PCM_FMT),
                (b"data", &[0; 8]),
                (b"LIST", b"INFOtags"),
            ],
            None,
        );
        assert_eq!(out, expected);
        std::fs::remove_file(&path).ok();
    }

    /// #505: a WAV whose audio chunk this walk cannot reach — a streamed file
    /// with an open-ended `data` size — is left untouched rather than rebuilt
    /// without its audio.
    #[test]
    fn write_iff_id3_leaves_a_wav_alone_when_it_cannot_reach_the_audio() {
        let mut bytes = wav_bytes(&[(b"fmt ", &PCM_FMT)], None);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        bytes.extend_from_slice(&[0; 32]);
        let path =
            std::env::temp_dir().join(format!("tagrex-wav-stream-{}.wav", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        assert!(!write_iff_id3(&path, Some(b"TAG")).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(&path).ok();
    }

    /// #505: the whole path, as a user meets it — repeated edits, the undo of a
    /// block removal — keeps a WAV's RIFF size equal to its length, so the tag
    /// reads back every time. The backend's own WAV writer left it short, and
    /// the next write corrupted the file; one that arrived short could not be
    /// edited at all.
    #[test]
    fn a_wav_survives_repeated_writes_and_a_block_removal_undo() {
        for (name, riff_size) in [("healthy", None), ("short", Some(100u32))] {
            let bytes = wav_bytes(&[(b"fmt ", &PCM_FMT), (b"data", &[0; 4000])], riff_size);
            let path = std::env::temp_dir().join(format!(
                "tagrex-wav-writes-{name}-{}.wav",
                std::process::id()
            ));
            std::fs::write(&path, &bytes).unwrap();
            for title in ["First", "A longer second title", "3"] {
                let mut file = TagEngine::read(&path).expect("read");
                file.tags.insert(TagField::Title, title.to_string());
                TagEngine::write(&file).expect("write");
                let out = std::fs::read(&path).unwrap();
                assert!(
                    riff_size_matches(&out),
                    "{name}: RIFF size after writing {title:?}"
                );
                let reread = TagEngine::read(&path).expect("reread");
                assert_eq!(
                    reread.tags.get(&TagField::Title).map(String::as_str),
                    Some(title)
                );
            }
            let saved = TagEngine::dump_id3v2(&path)
                .expect("dump")
                .expect("a block");
            TagEngine::remove_block(&path, TagBlockKind::Id3v2).expect("remove");
            assert!(riff_size_matches(&std::fs::read(&path).unwrap()));
            assert!(!TagEngine::read(&path)
                .expect("read")
                .tags
                .contains_key(&TagField::Title));
            TagEngine::restore_id3v2_bytes(&path, &saved, &[], None).expect("restore");
            assert!(riff_size_matches(&std::fs::read(&path).unwrap()));
            assert_eq!(
                TagEngine::read(&path)
                    .expect("read")
                    .tags
                    .get(&TagField::Title)
                    .map(String::as_str),
                Some("3")
            );
            std::fs::remove_file(&path).ok();
        }
    }

    /// Build a FORM/AIFF from `(chunk-id, payload)` pairs, for the repair tests.
    fn aiff_bytes(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, payload) in chunks {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            body.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                body.push(0); // word-align
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"FORM");
        out.extend_from_slice(&((4 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(b"AIFF");
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn repair_rebuilds_an_aiff_broken_after_the_audio() {
        // A well-formed COMM + SSND, then a junk chunk whose length runs past the
        // file — the shape a Bandcamp AIFF export leaves (#357).
        let mut bytes = aiff_bytes(&[(b"COMM", &[1, 2, 3, 4]), (b"SSND", &[5, 6, 7, 8])]);
        bytes.extend_from_slice(b"SBRE"); // a plausible id …
        bytes.extend_from_slice(&u32::MAX.to_be_bytes()); // … with an impossible length
        bytes.extend_from_slice(b"trailing junk metadata");

        let path = std::env::temp_dir().join(format!("tagrex-repair-{}.aiff", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        assert!(
            repair_aiff_container(&path).unwrap(),
            "a broken file is repaired"
        );

        let fixed = std::fs::read(&path).unwrap();
        // FORM header rebuilt, junk gone, audio chunks kept byte for byte.
        assert_eq!(&fixed[0..4], b"FORM");
        assert_eq!(&fixed[8..12], b"AIFF");
        assert_eq!(
            u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]) as usize,
            fixed.len() - 8
        );
        assert_eq!(
            fixed,
            aiff_bytes(&[(b"COMM", &[1, 2, 3, 4]), (b"SSND", &[5, 6, 7, 8])])
        );
        assert!(!fixed.windows(4).any(|w| w == b"SBRE"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn repair_leaves_a_well_formed_aiff_untouched() {
        // Every chunk parses to the end — nothing to repair, so the file must not
        // be rewritten (a healthy AIFF is never shortened).
        let bytes = aiff_bytes(&[(b"COMM", &[1, 2, 3, 4]), (b"SSND", &[5, 6, 7, 8])]);
        let path =
            std::env::temp_dir().join(format!("tagrex-repair-ok-{}.aiff", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        assert!(
            !repair_aiff_container(&path).unwrap(),
            "a healthy file is left alone"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "the file is byte-for-byte unchanged"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn repair_declines_a_non_aiff_or_audioless_file() {
        // Not a FORM/AIFF at all.
        let path =
            std::env::temp_dir().join(format!("tagrex-repair-non-{}.bin", std::process::id()));
        std::fs::write(&path, b"not an aiff at all").unwrap();
        assert!(!repair_aiff_container(&path).unwrap());
        // A broken chain but no SSND — nothing safe to keep, so declined.
        let mut bytes = aiff_bytes(&[(b"COMM", &[1, 2, 3, 4])]);
        bytes.extend_from_slice(b"SBRE");
        bytes.extend_from_slice(&u32::MAX.to_be_bytes());
        std::fs::write(&path, &bytes).unwrap();
        assert!(
            !repair_aiff_container(&path).unwrap(),
            "no audio chunk -> not repaired"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn write_aiff_id3_replaces_the_tag_keeps_audio_drops_junk() {
        // COMM + SSND (audio), an old ID3 to replace, then junk to drop (#358).
        let mut bytes = aiff_bytes(&[
            (b"COMM", &[1, 2, 3, 4]),
            (b"SSND", &[5, 6, 7, 8]),
            (b"ID3 ", b"old-tag-bytes"),
        ]);
        bytes.extend_from_slice(b"SBRE");
        bytes.extend_from_slice(&u32::MAX.to_be_bytes()); // trailing junk

        let path =
            std::env::temp_dir().join(format!("tagrex-aiff-id3-{}.aiff", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        assert!(write_iff_id3(&path, Some(b"NEW-ID3-BYTES")).unwrap());

        let out = std::fs::read(&path).unwrap();
        // Well-formed FORM/AIFF with the size field matching the file.
        assert_eq!(&out[0..4], b"FORM");
        assert_eq!(&out[8..12], b"AIFF");
        assert_eq!(
            u32::from_be_bytes([out[4], out[5], out[6], out[7]]) as usize,
            out.len() - 8
        );
        // Audio kept, the old tag and the junk gone, exactly one fresh ID3 with
        // the new bytes as its payload.
        let expected = aiff_bytes(&[
            (b"COMM", &[1, 2, 3, 4]),
            (b"SSND", &[5, 6, 7, 8]),
            (b"ID3 ", b"NEW-ID3-BYTES"),
        ]);
        assert_eq!(out, expected);
        assert_eq!(out.windows(4).filter(|w| *w == b"ID3 ").count(), 1);
        assert!(!out.windows(13).any(|w| w == b"old-tag-bytes"));
        assert!(!out.windows(4).any(|w| w == b"SBRE"));
        std::fs::remove_file(&path).ok();
    }

    /// #620: the WAV/AIFF writers and the AIFF repair change the file itself,
    /// not a temp file renamed over it: the mode and a second hard link stay,
    /// and a read-only file is refused and left as it was.
    #[cfg(unix)]
    #[test]
    fn iff_rewrites_keep_the_file_itself() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let mut broken_aiff = aiff_bytes(&[(b"COMM", &[1, 2, 3, 4]), (b"SSND", &[5, 6, 7, 8])]);
        broken_aiff.extend_from_slice(b"SBRE");
        broken_aiff.extend_from_slice(&u32::MAX.to_be_bytes());
        let wav = wav_bytes(
            &[(b"fmt ", &PCM_FMT), (b"data", &[0; 8]), (b"id3 ", b"old")],
            None,
        );
        type Rewrite<'a> = &'a dyn Fn(&Path) -> Result<bool, TagIoError>;
        let tag_write = |path: &Path| write_iff_id3(path, Some(b"NEW-ID3-BYTES"));
        let cases: [(&str, &[u8], Rewrite); 3] = [
            ("wav", &wav, &tag_write),
            ("aiff", &broken_aiff, &tag_write),
            ("aiff", &broken_aiff, &repair_aiff_container),
        ];
        for (index, (extension, bytes, rewrite)) in cases.into_iter().enumerate() {
            let dir = std::env::temp_dir();
            let name = format!("tagrex-in-place-{}-{index}", std::process::id());
            let path = dir.join(format!("{name}.{extension}"));
            let link = dir.join(format!("{name}-link.{extension}"));
            std::fs::remove_file(&link).ok();
            std::fs::write(&path, bytes).unwrap();
            std::fs::hard_link(&path, &link).unwrap();

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert!(
                rewrite(&path).is_err(),
                "case {index}: read-only file written"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "case {index}");

            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            assert!(rewrite(&path).unwrap(), "case {index}: nothing rewritten");
            let out = std::fs::read(&path).unwrap();
            assert_ne!(out, bytes, "case {index}");
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(meta.mode() & 0o777, 0o640, "case {index}");
            assert_eq!(meta.nlink(), 2, "case {index}");
            assert_eq!(std::fs::read(&link).unwrap(), out, "case {index}");
            std::fs::remove_file(&path).ok();
            std::fs::remove_file(&link).ok();
        }
    }

    /// A number an MP4 integer atom cannot hold was dropped or rounded on a save
    /// that reported success. Every other format keeps it as text (#697).
    #[test]
    fn a_number_is_checked_against_what_an_mp4_atom_holds() {
        let at = |path: &str, field: &TagField, value: &str| {
            is_writable_value_at(Path::new(path), field, value)
        };
        for field in [
            TagField::TrackNumber,
            TagField::TrackTotal,
            TagField::DiscNumber,
            TagField::DiscTotal,
        ] {
            for good in ["", "1", "7", "07", "65535"] {
                assert!(at("a.m4a", &field, good), "{field:?} {good:?}");
            }
            for bad in ["0", "00", "65536", "70000", "999999999999"] {
                assert!(!at("a.m4a", &field, bad), "{field:?} {bad:?}");
                assert!(at("a.mp3", &field, bad), "{field:?} {bad:?}");
                assert!(at("a.flac", &field, bad), "{field:?} {bad:?}");
            }
        }
        for good in ["", "0", "128", "065", "128.0", "128.00", "32767"] {
            assert!(at("a.m4a", &TagField::Bpm, good), "{good:?}");
        }
        for bad in ["128.5", "128.4", "0.5", "32768", "70000", "99999999999"] {
            assert!(!at("a.m4a", &TagField::Bpm, bad), "{bad:?}");
            assert!(at("a.mp3", &TagField::Bpm, bad), "{bad:?}");
            assert!(at("a.flac", &TagField::Bpm, bad), "{bad:?}");
        }
        // A vinyl position has its own rule (#641), and text is not a number.
        assert!(!at("a.m4a", &TagField::TrackNumber, "A1"));
        assert!(!at("a.m4a", &TagField::Bpm, "abc"));
    }

    /// A date an ID3v2 timestamp cannot hold failed the whole save or lost its
    /// month on it. The other tags keep the same value as text (#696).
    #[test]
    fn a_date_is_checked_against_what_an_id3v2_timestamp_holds() {
        let year =
            |path: &str, value: &str| is_writable_value_at(Path::new(path), &TagField::Year, value);
        for good in [
            "",
            "1996",
            "0000",
            "1996-05",
            "1996-05-01",
            "1996-02-29",
            "2000-02-29",
            "1996-05-01T12",
            "1996-05-01T12:30",
            "1996-05-01T12:30:45",
        ] {
            for path in ["a.mp3", "a.wav", "a.aiff", "a.flac", "a.m4a"] {
                assert!(year(path, good), "{path} {good:?}");
            }
        }
        for bad in [
            "1996-13-45",
            "1996-13",
            "1996-00",
            "1996-05-00",
            "1996-02-30",
            "1995-02-29",
            "1900-02-29",
            "1996-04-31",
            "1996-5",
            "1996-5-1",
            "1996-05-1",
            "1996-",
            "1996-05-",
            "1996-xx",
            "1996-05-01-02",
            "1996-05-01 12:30",
            "1996-05-01T25:30:45",
            "1996-05-01T12:61",
            "1996-05-01T12:30:45x",
        ] {
            for path in ["a.mp3", "a.wav", "a.aiff"] {
                assert!(!year(path, bad), "{path} {bad:?}");
            }
            // Text in these formats, so nothing is lost.
            for path in ["a.flac", "a.m4a", "a.ape"] {
                assert!(year(path, bad), "{path} {bad:?}");
            }
        }
        // Still flagged everywhere: the year itself has to be four digits.
        assert!(!year("a.flac", "1996/05"));
        assert!(!year("a.mp3", "1996/05"));

        // The other date frames are read as timestamps too.
        let custom = |name: &str, value: &str| {
            is_writable_value_at(
                Path::new("a.mp3"),
                &TagField::Custom(name.to_string()),
                value,
            )
        };
        assert!(custom("TDEN", "2011-01-01"));
        assert!(!custom("TDEN", "VALUE"));
        assert!(custom("MYDATE", "VALUE"));
    }

    /// A custom field name the file's tag cannot store was written with `Ok` and
    /// then gone on the next read: the preview has to flag it, on exactly the
    /// tag types that forbid it.
    #[test]
    fn a_custom_name_the_tag_cannot_store_is_not_writable() {
        let custom = |name: &str| TagField::Custom(name.to_string());
        for name in ["ÜNI", "a=b", "\u{1F3B5}", ""] {
            assert!(
                !is_storable_custom_name_at(Path::new("a.flac"), name),
                "{name:?}"
            );
            assert!(
                !is_storable_custom_name_at(Path::new("a.ogg"), name),
                "{name:?}"
            );
            assert!(
                !is_storable_custom_name_at(Path::new("a.opus"), name),
                "{name:?}"
            );
            assert!(!is_writable_value_at(
                Path::new("a.flac"),
                &custom(name),
                "value"
            ));
        }
        for name in ["X", "TAG", "oggs", "Ü", &"A".repeat(256)] {
            assert!(
                !is_storable_custom_name_at(Path::new("a.ape"), name),
                "{name:?}"
            );
            assert!(
                !is_storable_custom_name_at(Path::new("a.wv"), name),
                "{name:?}"
            );
        }
        // Allowed where the tag allows it.
        for name in ["MOOD", "Spaces In Name", "DISCOGS_RELEASE_ID", "a-b_c.d"] {
            assert!(
                is_storable_custom_name_at(Path::new("a.flac"), name),
                "{name:?}"
            );
            assert!(
                is_storable_custom_name_at(Path::new("a.ape"), name),
                "{name:?}"
            );
        }
        // `~` is 0x7E: past what Vorbis allows, within what APE allows.
        assert!(!is_storable_custom_name_at(Path::new("a.flac"), "a~b"));
        assert!(is_storable_custom_name_at(Path::new("a.ape"), "a~b"));
        // ID3v2 TXXX and MP4 freeform atoms take any name but an empty one.
        for path in ["a.mp3", "a.m4a", "a.wav", "a.aiff"] {
            assert!(is_storable_custom_name_at(
                Path::new(path),
                "ÜNI a=b \u{1F3B5}"
            ));
            assert!(!is_storable_custom_name_at(Path::new(path), ""));
        }
        // A format's own key for a standard field is that field, not a name
        // for a new one (#694), and only in that format.
        for (path, name) in [
            ("a.mp3", "COMM"),
            ("a.mp3", "TIT2"),
            ("a.mp3", "TPE1"),
            ("a.wav", "TALB"),
            ("a.mp3", "LABEL"),
            ("a.flac", "TITLE"),
            ("a.flac", "title"),
            ("a.flac", "GENRE"),
            ("a.flac", "TRCK"),
            ("a.ogg", "DATE"),
            ("a.opus", "MEDIATYPE"),
            ("a.m4a", "\u{a9}nam"),
            ("a.m4a", "trkn"),
            ("a.m4a", "ISRC"),
            ("a.wv", "Artist"),
            ("a.wv", "WWW"),
            // The lyrics read as their portable name (#1034).
            ("a.mp3", "USLT"),
            ("a.m4a", "\u{a9}lyr"),
        ] {
            assert!(
                !is_storable_custom_name_at(Path::new(path), name),
                "{path} {name:?}"
            );
            assert!(!is_writable_value_at(
                Path::new(path),
                &custom(name),
                "value"
            ));
            assert!(is_writable_value_at(Path::new(path), &custom(name), ""));
        }
        for (path, name) in [
            ("a.mp3", "TITLE"),
            ("a.mp3", "TXXX"),
            ("a.mp3", "LYRICS"),
            ("a.m4a", "LYRICS"),
            ("a.flac", "UNSYNCEDLYRICS"),
            ("a.mp3", "TIT1"),
            ("a.mp3", "BPM"),
            ("a.flac", "COMM"),
            ("a.m4a", "TITLE"),
            ("a.wv", "MOOD"),
            ("a.flac", "RELEASECOUNTRY"),
            ("a.mp3", "RELEASECOUNTRY"),
        ] {
            assert!(
                is_storable_custom_name_at(Path::new(path), name),
                "{path} {name:?}"
            );
        }
        // A NUL ends a TXXX name, and is no use in any other (#695).
        for path in ["a.mp3", "a.m4a", "a.flac", "a.ape"] {
            assert!(!is_storable_custom_name_at(Path::new(path), "MY\0FIELD"));
        }
        // Clearing a field is always fine, whatever it is called.
        assert!(is_writable_value_at(
            Path::new("a.flac"),
            &custom("ÜNI"),
            ""
        ));
        assert!(is_writable_value_at(
            Path::new("a.flac"),
            &custom("MOOD"),
            "Calm"
        ));
    }

    #[test]
    fn an_mp3_is_called_without_ape_only_when_no_place_could_hold_one() {
        let mut audio = Vec::new();
        for _ in 0..4 {
            let mut frame = vec![0u8; 417];
            frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
            audio.extend_from_slice(&frame);
        }
        let id3v2 = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        let mut ape_footer = b"APETAGEX".to_vec();
        ape_footer.resize(32, 0);
        let mut id3v1 = b"TAG".to_vec();
        id3v1.resize(128, 0);
        let cases: [(&str, Vec<u8>, bool); 6] = [
            ("plain", audio.clone(), true),
            (
                "id3v2 + id3v1",
                [id3v2.clone(), audio.clone(), id3v1.clone()].concat(),
                true,
            ),
            (
                "ape at the end",
                [audio.clone(), ape_footer.clone()].concat(),
                false,
            ),
            (
                "ape before id3v1",
                [audio.clone(), ape_footer.clone(), id3v1.clone()].concat(),
                false,
            ),
            (
                "ape after id3v2",
                [id3v2.clone(), ape_footer.clone(), audio.clone()].concat(),
                false,
            ),
            (
                "lyrics3",
                [audio.clone(), b"000011LYRICS200".to_vec(), id3v1.clone()].concat(),
                false,
            ),
        ];
        for (name, bytes, expected) in cases {
            let path =
                std::env::temp_dir().join(format!("tagrex-ape-check-{}.mp3", std::process::id()));
            std::fs::write(&path, &bytes).unwrap();
            let answer = mp3_surely_without_ape(&path).unwrap();
            std::fs::remove_file(&path).ok();
            assert_eq!(answer, expected, "{name}");
        }
    }

    /// An ID3v2 tag with `flags` around `frames`, laid out as `version` does.
    fn link_block(version: u8, flags: u8, frames: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, data) in frames {
            // An unsynchronised 2.4 frame states its length on disk.
            let data = if version == 4 && flags & 0x80 != 0 {
                with_unsynchronisation(data)
            } else {
                data.to_vec()
            };
            body.extend_from_slice(*id);
            if version == 4 {
                body.extend_from_slice(&syncsafe_bytes(data.len() as u32));
            } else {
                body.extend_from_slice(&(data.len() as u32).to_be_bytes());
            }
            body.extend_from_slice(&[
                0,
                if version == 4 && flags & 0x80 != 0 {
                    2
                } else {
                    0
                },
            ]);
            body.extend_from_slice(&data);
        }
        if version == 3 && flags & 0x80 != 0 {
            body = with_unsynchronisation(&body);
        }
        let mut block = vec![b'I', b'D', b'3', version, 0, flags];
        block.extend_from_slice(&syncsafe_bytes(body.len() as u32));
        block.extend_from_slice(&body);
        block
    }

    fn with_unsynchronisation(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (at, byte) in data.iter().enumerate() {
            out.push(*byte);
            if *byte == 0xFF
                && data
                    .get(at + 1)
                    .is_none_or(|next| *next >= 0xE0 || *next == 0)
            {
                out.push(0);
            }
        }
        out
    }

    /// Every link of a block is found, in order, whichever way the tag is laid
    /// out (#1010). The UTF-16 description has the `FF FE` unsynchronisation
    /// splits, ahead of the second link.
    #[test]
    fn every_link_of_a_block_is_found() {
        let first = b"\x01\xFF\xFEs\0\0\0http://a.example/1".as_slice();
        let second = b"\0s\0http://a.example/2".as_slice();
        for (version, flags) in [(3, 0), (3, 0x80), (4, 0), (4, 0x80)] {
            let block = link_block(
                version,
                flags,
                &[(b"WXXX", first), (b"TIT2", b"\0Title"), (b"WXXX", second)],
            );
            let links: Vec<(String, String)> = links_in_block(&block)
                .iter()
                .map(|link| (link.description.to_string(), link.content.to_string()))
                .collect();
            assert_eq!(
                links,
                [
                    ("s".to_string(), "http://a.example/1".to_string()),
                    ("s".to_string(), "http://a.example/2".to_string()),
                ],
                "version {version}, flags {flags:#x}"
            );
        }
    }

    /// The URL of a verbatim link is ISO-8859-1 whatever its description is
    /// (#1019), and the description is in an encoding ID3v2.3 takes too.
    #[test]
    fn a_verbatim_link_stores_its_url_in_latin1() {
        for (encoding, description, expected) in [
            (TextEncoding::Latin1, "s", b"\0s\0http://a".as_slice()),
            (
                TextEncoding::UTF8,
                "\u{451}",
                b"\x01\xFF\xFE\x51\x04\0\0http://a".as_slice(),
            ),
        ] {
            let link = ExtendedUrlFrame::new(encoding, description, "http://a");
            let Frame::Binary(frame) = verbatim_link_frame(&link) else {
                panic!("not a verbatim frame");
            };
            assert_eq!(frame.data.as_ref(), expected);
        }
    }

    /// A link the backend writes back as it is stays its own frame.
    #[test]
    fn an_ordinary_link_is_left_alone() {
        let block = link_block(
            4,
            0,
            &[
                (b"WXXX", b"\0shop\0http://a.example/1"),
                (b"WXXX", b"\0label\0http://a.example/2"),
            ],
        );
        let mut tag = Id3v2Tag::new();
        for link in links_in_block(&block) {
            tag.insert(Frame::UserUrl(link));
        }
        let before = tag.clone();
        keep_links(&mut tag, &block);
        assert_eq!(tag, before);
        assert_eq!((&tag).into_iter().count(), 2);
    }

    /// The body of a chapter frame: a CHAP when `toc` is false, else a CTOC
    /// with no entries, around `frames` laid out as `version` does.
    fn chapter_body(
        version: u8,
        toc: bool,
        element_id: &str,
        frames: &[(&[u8; 4], &[u8])],
    ) -> Vec<u8> {
        let mut body = element_id.as_bytes().to_vec();
        body.push(0);
        if toc {
            body.extend_from_slice(&[0x03, 0]);
        } else {
            body.extend_from_slice(&[
                0, 0, 0, 0, 0, 0, 0x03, 0xE8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            ]);
        }
        for (id, data) in frames {
            body.extend_from_slice(*id);
            if version == 4 {
                body.extend_from_slice(&syncsafe_bytes(data.len() as u32));
            } else {
                body.extend_from_slice(&(data.len() as u32).to_be_bytes());
            }
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(data);
        }
        body
    }

    /// The links of every chapter frame are found, in order, by the element id
    /// of the chapter, whichever way the tag is laid out (#1021).
    #[test]
    fn every_link_of_a_chapter_is_found() {
        let first = b"\x01\xFF\xFEs\0\0\0http://a.example/1".as_slice();
        let second = b"\0s\0http://a.example/2".as_slice();
        let third = b"\0t\0http://a.example/3".as_slice();
        for (version, flags) in [(3, 0), (3, 0x80), (4, 0), (4, 0x80)] {
            let chapter = chapter_body(
                version,
                false,
                "ch1",
                &[(b"WXXX", first), (b"TIT2", b"\0One"), (b"WXXX", second)],
            );
            let contents = chapter_body(version, true, "toc", &[(b"WXXX", third)]);
            let block = link_block(
                version,
                flags,
                &[
                    (b"WXXX", b"\0top\0http://a.example/0"),
                    (b"CHAP", &chapter),
                    (b"CTOC", &contents),
                ],
            );
            let found: Vec<(String, Vec<(String, String)>)> = chapter_links_in_block(&block)
                .into_iter()
                .filter(|(_, _, links)| !links.is_empty())
                .map(|(_, id, links)| {
                    let links = links
                        .iter()
                        .map(|link| (link.description.to_string(), link.content.to_string()))
                        .collect();
                    (id, links)
                })
                .collect();
            let pair = |d: &str, u: &str| (d.to_string(), u.to_string());
            assert_eq!(
                found,
                [
                    (
                        "ch1".to_string(),
                        vec![
                            pair("s", "http://a.example/1"),
                            pair("s", "http://a.example/2")
                        ]
                    ),
                    ("toc".to_string(), vec![pair("t", "http://a.example/3")]),
                ],
                "version {version}, flags {flags:#x}"
            );
        }
    }

    /// The links a chapter needs written verbatim take the place the parse
    /// left for their description, and the other frames keep their order
    /// (#1021). A link the backend writes as it is stays its own frame.
    #[test]
    fn chapter_links_keep_their_place() {
        let title = Frame::Text(TextInformationFrame::new(
            FrameId::Valid("TIT2".into()),
            TextEncoding::Latin1,
            "One".to_string(),
        ));
        let first = ExtendedUrlFrame::new(TextEncoding::UTF16, "s", "http://a.example/1");
        let second = ExtendedUrlFrame::new(TextEncoding::Latin1, "s", "http://a.example/2");
        let plain = ExtendedUrlFrame::new(TextEncoding::Latin1, "t", "http://a.example/3");
        let mut children = FrameList::new();
        children.insert(Frame::UserUrl(plain.clone()));
        children.insert(Frame::UserUrl(second.clone()));
        children.insert(title.clone());
        keep_chapter_links(
            &mut children,
            &[first.clone(), second.clone(), plain.clone()],
        );
        assert_eq!(
            children.to_vec(),
            [
                Frame::UserUrl(plain.clone()),
                verbatim_link_frame(&first),
                verbatim_link_frame(&second),
                title,
            ]
        );

        let mut alone = FrameList::new();
        alone.insert(Frame::UserUrl(plain.clone()));
        keep_chapter_links(&mut alone, std::slice::from_ref(&plain));
        assert_eq!(alone.to_vec(), [Frame::UserUrl(plain)]);
    }

    /// A chapter frame gets the links of its own frame on disk, also when a
    /// CHAP and a CTOC, or two CHAPs, share an element id against the
    /// standard (#1021). Of two CHAPs with one id the parse keeps the last.
    /// A link under a UTF-16 description stays a link frame since the 0.26
    /// backend (#1029).
    #[test]
    fn chapter_links_stay_with_their_own_frame() {
        let links_of = |tag: &Id3v2Tag, kind: &str| -> Vec<Vec<u8>> {
            let mut found = Vec::new();
            for frame in tag {
                let children = match (frame, kind) {
                    (Frame::Chapter(chapter), "CHAP") => &chapter.children,
                    (Frame::TableOfContents(contents), "CTOC") => &contents.children,
                    _ => continue,
                };
                for child in children.iter() {
                    match child {
                        Frame::Binary(binary) => found.push(binary.data.to_vec()),
                        Frame::UserUrl(link) => {
                            found.push(format!("{}={}", link.description, link.content).into())
                        }
                        _ => {}
                    }
                }
            }
            found
        };
        let utf16 = b"\x01\xFF\xFEs\0\0\0http://a/A".as_slice();
        let shared = [
            (b"CHAP", chapter_body(4, false, "x", &[(b"WXXX", utf16)])),
            (
                b"CTOC",
                chapter_body(4, true, "x", &[(b"WXXX", b"\0t\0http://b/B")]),
            ),
        ];
        let twice = [
            (b"CHAP", chapter_body(4, false, "x", &[(b"WXXX", utf16)])),
            (
                b"CHAP",
                chapter_body(
                    4,
                    false,
                    "x",
                    &[(b"WXXX", b"\0t\0http://b/B"), (b"WXXX", b"\0t\0http://b/C")],
                ),
            ),
        ];
        for (frames, chap, toc) in [
            (
                &shared,
                vec![b"s=http://a/A".to_vec()],
                vec![b"t=http://b/B".to_vec()],
            ),
            (
                &twice,
                vec![b"\0t\0http://b/B".to_vec(), b"\0t\0http://b/C".to_vec()],
                vec![],
            ),
        ] {
            let frames: Vec<(&[u8; 4], &[u8])> =
                frames.iter().map(|(id, body)| (*id, &body[..])).collect();
            let block = link_block(4, 0, &frames);
            let mut probe = block.clone();
            let mut silence = vec![0xFF, 0xFB, 0x90, 0x00];
            silence.resize(SILENT_MPEG_FRAME_LEN, 0);
            for _ in 0..SILENT_MPEG_FRAMES {
                probe.extend_from_slice(&silence);
            }
            let mut tag = MpegFile::read_from(&mut Cursor::new(probe), tag_only_options())
                .unwrap()
                .id3v2()
                .cloned()
                .unwrap();
            keep_links(&mut tag, &block);
            assert_eq!(links_of(&tag, "CHAP"), chap);
            assert_eq!(links_of(&tag, "CTOC"), toc);
        }
    }

    #[test]
    fn a_field_that_goes_into_an_id3v1_tag_leaves_the_others() {
        let tag = |pad: u8, end: [u8; 3]| {
            let mut tag = vec![pad; 128];
            tag[..3].copy_from_slice(b"TAG");
            tag[125..].copy_from_slice(&end);
            tag
        };
        let own = tag(b'a', *b"aa\x11");
        let other = tag(b'b', [0, 9, 200]);
        let with = |fields: &[TagField]| with_id3v1_fields(&own, &other, fields);
        assert_eq!(with(&[]), own);
        let album = with(&[TagField::Album]);
        assert!(album[63..93].iter().all(|byte| *byte == b'b'));
        assert_eq!((&album[..63], &album[93..]), (&own[..63], &own[93..]));
        // The new comment has no end of the old one, and brings no letter as a number.
        let comment = with(&[TagField::Comment]);
        assert_eq!(
            comment[96..],
            [b"a".as_slice(), &[b'b'; 28], &[0, 9, 17]].concat()
        );
        // The number takes the end of the comment.
        assert_eq!(with(&[TagField::TrackNumber])[124..], [b'a', 0, 9, 17]);
    }

    #[test]
    fn a_later_field_of_an_id3v1_tag_is_one_with_another_value() {
        let tag = |title: &[u8], comment: &[u8], end: [u8; 3]| {
            let mut tag = vec![0; 128];
            tag[..3].copy_from_slice(b"TAG");
            tag[3..3 + title.len()].copy_from_slice(title);
            tag[125..].copy_from_slice(&end);
            tag[97..97 + comment.len()].copy_from_slice(comment);
            tag
        };
        let left = tag(b"Title", b"Note", [0, 9, 17]);
        let later = |now: &[u8]| later_id3v1_fields(&left, now, &TagMap::new());
        assert_eq!(later(&left), []);
        assert_eq!(later(&tag(b"Title   ", b"Note\0x", [0, 9, 17])), []);
        assert_eq!(later(&tag(b"", b"Note", [0, 9, 17])), [TagField::Title]);
        assert_eq!(later(&tag(b"Title", b"Note", [0, 9, 9])), [TagField::Genre]);
        // A comment over the place of the number is there instead of it.
        let long = tag(b"Title", &[b'n'; 30], [0, 0, 17]);
        assert_eq!(later(&long), [TagField::Comment, TagField::TrackNumber]);
    }

    #[test]
    fn a_value_of_id3v2_in_another_spelling_is_not_another_value() {
        let spells =
            |field, stated: &str, bytes: &[u8]| is_spelling_in_id3v1(&field, stated, bytes);
        assert!(spells(TagField::Title, "A long title", b"A long"));
        assert!(!spells(TagField::Title, "A long title", b"Another"));
        assert!(spells(TagField::Title, "Имя", b"\xc8\xec\xff"));
        assert!(spells(TagField::Artist, "A; B", b"A/B"));
        assert!(spells(TagField::Year, "2021-06-07", b"2021"));
        assert!(!spells(TagField::Year, "2021-06-07", b"1999"));
        assert!(spells(TagField::TrackNumber, "300", &[44]));
        assert!(!spells(TagField::TrackNumber, "5", &[6]));
        assert!(spells(TagField::Genre, "Techno", &[18]));
        assert!(!spells(TagField::Genre, "Techno", &[17]));
        assert!(spells(TagField::Genre, "No such genre", &[12]));
    }
}

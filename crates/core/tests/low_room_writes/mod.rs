//! Writes of every sort in every format, as plans of one file, for the tests of
//! #1093.
//!
//! The crate root must have `mod lyrics_fixture;` and `mod mka_fixture;`.
#![allow(dead_code)]

use std::path::Path;

use crate::lyrics_fixture::*;
use crate::mka_fixture::jpeg_of_len;
use tagrex_core::model::{
    CoverArt, CoverKind, Id3v2Revision, TagBlockContent, TagBlockKind, TagEngine, TagField,
};
use tagrex_core::plan::{BlockChange, ChangePlan, CoverChange, FieldChange, FileChange};

/// A file and one change of it.
pub struct Write {
    pub name: String,
    /// The name of the file, for its extension.
    pub file: String,
    pub bytes: Vec<u8>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// New values, longer than any padding here.
    Fields,
    NoFields,
    Images,
    NoImages,
    Remove(TagBlockKind),
    /// The block with a new title in it.
    Block(TagBlockKind),
    Revision(Id3v2Revision),
    /// Fields and images in one change, as an import writes them. Not in [`writes`].
    Import,
}

pub const COMMENT: &str = "Новый комментарий ";

pub fn image(seed: u8, len: usize, kind: CoverKind) -> CoverArt {
    CoverArt {
        mime: "image/jpeg".to_string(),
        data: jpeg_of_len(seed, len),
        kind,
        description: String::new(),
    }
}

pub fn images() -> Vec<CoverArt> {
    vec![
        image(1, 9_000, CoverKind::Front),
        image(2, 1_500, CoverKind::Back),
    ]
}

pub fn field(field: TagField, old: Option<&str>, new: Option<&str>) -> FieldChange {
    FieldChange {
        field,
        old: old.map(str::to_string),
        new: new.map(str::to_string),
    }
}

impl Action {
    /// The change of the file at `path` as it is now.
    pub fn change(&self, path: &Path) -> FileChange {
        let mut change = FileChange {
            path: path.to_path_buf(),
            ..FileChange::default()
        };
        let old = || TagEngine::read_covers(path).unwrap();
        let block = |kind| TagEngine::read_block(path, kind).unwrap();
        let bytes = |kind| match kind {
            TagBlockKind::Id3v2 => TagEngine::dump_id3v2(path).unwrap(),
            TagBlockKind::VorbisComments => TagEngine::dump_vorbis(path).unwrap(),
            _ => None,
        };
        match self {
            Self::Fields | Self::NoFields => {
                let tags = TagEngine::read(path).unwrap().tags;
                let comment = COMMENT.repeat(100);
                if *self == Self::NoFields {
                    let clear = tags.iter();
                    change.tag_changes = clear
                        .map(|(name, value)| field(name.clone(), Some(value), None))
                        .collect();
                    assert!(!change.tag_changes.is_empty());
                } else {
                    let values = [
                        (TagField::Title, "Новое название"),
                        (TagField::Comment, comment.trim_end()),
                    ];
                    change.tag_changes = values
                        .into_iter()
                        .map(|(name, new)| {
                            let old = tags.get(&name).map(String::as_str);
                            field(name, old, Some(new))
                        })
                        .collect();
                }
            }
            Self::Images => {
                change.cover_change = Some(CoverChange {
                    old: old(),
                    new: images(),
                });
            }
            Self::NoImages => {
                change.cover_change = Some(CoverChange {
                    old: old(),
                    new: Vec::new(),
                });
            }
            Self::Import => {
                let covers = Self::Images.change(path).cover_change;
                change = Self::Fields.change(path);
                change.cover_change = covers;
            }
            Self::Remove(kind) => {
                let mut removal = BlockChange::removal(*kind, block(*kind).unwrap());
                removal.old_bytes = bytes(*kind);
                change.block_changes = vec![removal];
            }
            Self::Block(kind) => {
                let old = block(*kind);
                let mut new = old.clone().unwrap_or(TagBlockContent {
                    tags: Default::default(),
                    covers: Vec::new(),
                });
                let title = "Другое название".to_string();
                new.tags.insert(TagField::Title, title);
                change.block_changes = vec![BlockChange {
                    old_bytes: bytes(*kind),
                    new: Some(new),
                    old,
                    ..BlockChange::removal(*kind, TagBlockContent::default())
                }];
            }
            Self::Revision(revision) => {
                let same = block(TagBlockKind::Id3v2);
                change.block_changes = vec![BlockChange {
                    revision: Some(*revision),
                    old_revision: TagEngine::id3v2_revision(path).unwrap(),
                    old_bytes: bytes(TagBlockKind::Id3v2),
                    old: same.clone(),
                    new: same,
                    ..BlockChange::removal(TagBlockKind::Id3v2, TagBlockContent::default())
                }];
            }
        }
        change
    }
}

pub fn plan(changes: Vec<FileChange>) -> ChangePlan {
    ChangePlan {
        description: "Batch".to_string(),
        changes,
        ..ChangePlan::default()
    }
}

fn blocks_of(kind: Kind) -> Vec<TagBlockKind> {
    match kind {
        Kind::Mp3 => vec![TagBlockKind::Id3v2, TagBlockKind::Ape, TagBlockKind::Id3v1],
        Kind::Aac => vec![TagBlockKind::Id3v2],
        Kind::Aiff => vec![TagBlockKind::Id3v2, TagBlockKind::AiffText],
        Kind::Wav => vec![TagBlockKind::Id3v2, TagBlockKind::RiffInfo],
        Kind::Flac | Kind::Ogg | Kind::Opus => vec![TagBlockKind::VorbisComments],
        Kind::M4a => vec![TagBlockKind::Mp4Ilst],
        Kind::WavPack | Kind::Ape | Kind::Mpc => vec![TagBlockKind::Ape],
        Kind::Mka => vec![TagBlockKind::Matroska],
    }
}

/// A file with a title and lyrics. An MP3 has an APE and an ID3v1 tag too.
pub fn song(kind: Kind) -> Vec<u8> {
    let mut bytes = file_with_lyrics(kind, Some("Words of the song"), &[]);
    if kind == Kind::Mp3 {
        let text = |key: &str, value: &str| (key.to_string(), value.as_bytes().to_vec(), 0);
        bytes.extend(ape_tag(&[text("Title", "Old"), text("Album", "Старый")]));
        bytes.extend(id3v1("Old title", "Old artist"));
    }
    bytes
}

fn with_images(name: &str, bytes: &[u8]) -> Vec<u8> {
    let path = crate::mka_fixture::write_temp("low-room-images", name, bytes);
    TagEngine::write_covers(&path, &images()).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    bytes
}

/// An import into a file of each format, without images and with other ones.
pub fn imports() -> Vec<Write> {
    let mut imports = Vec::new();
    for kind in ALL {
        let name = format!("import-{kind:?}.{}", kind.extension());
        let other = vec![image(5, 20_000, CoverKind::Front)];
        let song = song(kind);
        let path = crate::mka_fixture::write_temp("low-room-images", &name, &song);
        TagEngine::write_covers(&path, &other).unwrap();
        let with_other = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        for (what, bytes) in [("no images", song), ("an image", with_other)] {
            imports.push(Write {
                name: format!("{kind:?}: Import into {what}"),
                file: format!("Песня.{}", kind.extension()),
                bytes,
                action: Action::Import,
            });
        }
    }
    imports
}

pub fn writes() -> Vec<Write> {
    let mut writes = Vec::new();
    for kind in ALL {
        let bytes = song(kind);
        let file = format!("Песня.{}", kind.extension());
        let mut add = |bytes: &[u8], action: Action| {
            writes.push(Write {
                name: format!("{kind:?}: {action:?}"),
                file: file.clone(),
                bytes: bytes.to_vec(),
                action,
            });
        };
        add(&bytes, Action::Fields);
        add(&bytes, Action::NoFields);
        add(&bytes, Action::Images);
        let name = format!("{kind:?}.{}", kind.extension());
        add(&with_images(&name, &bytes), Action::NoImages);
        for block in blocks_of(kind) {
            add(&bytes, Action::Block(block));
            // The other kinds are not in the file yet.
            if !matches!(block, TagBlockKind::AiffText | TagBlockKind::RiffInfo) {
                add(&bytes, Action::Remove(block));
            }
        }
        if ID3V2_KINDS.contains(&kind) {
            add(&bytes, Action::Revision(Id3v2Revision::V3));
        }
    }
    writes
}

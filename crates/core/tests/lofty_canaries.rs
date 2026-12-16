//! Canaries for behaviour of the tag backend that TagRex works around (#671).
//!
//! Each test exercises the backend alone and asserts the behaviour as it is
//! today. One failing after a dependency upgrade does not mean TagRex is
//! broken: it means the backend changed, and the workaround its message names
//! has to be revisited, and most likely removed, before the upgrade ships.

use std::borrow::Cow;
use std::io::Cursor;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::AudioFile;
use lofty::id3::v2::{
    BinaryFrame, ExtendedUrlFrame, Frame, FrameId, Id3v2Tag, TextInformationFrame, TimestampFrame,
};
use lofty::mpeg::MpegFile;
use lofty::prelude::*;
use lofty::tag::items::Timestamp;
use lofty::TextEncoding;

/// A few silent MPEG frames, for a tag to sit in front of.
fn silence() -> Vec<u8> {
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    frame.repeat(5)
}

/// The frame ids of the ID3v2 tag at the head of `file`.
fn frame_ids(file: Vec<u8>) -> Vec<String> {
    MpegFile::read_from(&mut Cursor::new(file), ParseOptions::new())
        .unwrap()
        .id3v2()
        .map(|tag| {
            tag.into_iter()
                .map(|frame| frame.id_str().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The ids the 2.3 writer discards, which `splice_v23_frames` puts back
/// (#667). Should the writer keep any of them, the splice writes it twice.
#[test]
fn the_backend_still_discards_these_frames_from_a_v23_write() {
    let id = |id: &'static str| FrameId::Valid(Cow::Borrowed(id));
    let mut tag = Id3v2Tag::new();
    tag.set_title(String::from("Title"));
    for text in ["TMOO", "TPRO", "TSOA", "TSOP", "TSOT", "TSST"] {
        tag.insert(Frame::Text(TextInformationFrame::new(
            id(text),
            TextEncoding::UTF8,
            String::from("value"),
        )));
    }
    for timestamp in ["TDEN", "TDRL", "TDTG"] {
        tag.insert(Frame::Timestamp(TimestampFrame::new(
            id(timestamp),
            TextEncoding::UTF8,
            Timestamp {
                year: 2022,
                ..Timestamp::default()
            },
        )));
    }
    for binary in ["ASPI", "EQU2", "SEEK", "SIGN"] {
        tag.insert(Frame::Binary(BinaryFrame::new(
            id(binary),
            vec![0, 1, 2, 3],
        )));
    }
    // A volume adjustment the reader accepts: an identification, then one
    // channel with no change and no peak.
    tag.insert(Frame::Binary(BinaryFrame::new(
        id("RVA2"),
        vec![b'x', 0, 1, 0, 0, 0],
    )));

    let mut v24 = Vec::new();
    tag.dump_to(&mut v24, WriteOptions::default()).unwrap();
    v24.extend(silence());
    assert_eq!(frame_ids(v24).len(), 15, "the fixture itself is off");

    let mut v23 = Vec::new();
    tag.dump_to(&mut v23, WriteOptions::default().use_id3v23(true))
        .unwrap();
    v23.extend(silence());
    let kept: Vec<String> = frame_ids(v23)
        .into_iter()
        .filter(|id| id != "TIT2")
        .collect();
    assert!(
        kept.is_empty(),
        "the backend now keeps {kept:?} on a 2.3 write: drop those ids from \
         FRAMES_A_V23_WRITE_DROPS in model.rs, or `splice_v23_frames` writes \
         them twice (#667, #671)"
    );
}

/// Two `WXXX` frames under one description, of which the tag keeps the last, so
/// `keep_links` reads the others from the block (#1010).
#[test]
fn the_backend_still_keeps_one_link_per_description() {
    let mut tag = Id3v2Tag::new();
    for url in ["http://a.example/1", "http://a.example/2"] {
        tag.insert(Frame::UserUrl(ExtendedUrlFrame::new(
            TextEncoding::Latin1,
            "shop",
            url,
        )));
    }
    assert_eq!(
        tag.into_iter().count(),
        1,
        "the backend now keeps several links under one description: \
         `keep_links` in model.rs no longer has to bring them back (#1010)"
    );
}

/// An `ENCODER` comment, which the conversion to the generic tag keeps since
/// 0.26 (#1029). The 0.25 conversion moved it into the vendor string and dropped
/// it, and `save_with_custom_items` put it back by hand; should the backend do
/// that again, an edit loses the comment.
#[test]
fn the_backend_still_keeps_an_encoder_comment_through_the_generic_tag() {
    use lofty::ogg::tag::VorbisComments;
    use lofty::tag::{ItemKey, MergeTag, SplitTag, Tag};

    let mut comments = VorbisComments::default();
    comments.set_vendor(String::from("vendor"));
    comments.push(String::from("encoder"), String::from("encoder 1.0"));
    comments.push(String::from("TITLE"), String::from("Title"));
    let tag: Tag = comments.clone().into();
    assert_eq!(
        tag.get_string(ItemKey::EncoderSoftware),
        Some("encoder 1.0"),
        "the generic tag no longer holds the encoder"
    );
    let (remainder, _) = comments.split_tag();
    let merged = remainder.merge_tag(tag);
    let encoders: Vec<&str> = merged
        .items()
        .filter(|(name, _)| name.eq_ignore_ascii_case("ENCODER"))
        .map(|(_, value)| value)
        .collect();
    assert_eq!(
        encoders,
        vec!["encoder 1.0"],
        "the backend no longer keeps an ENCODER comment through the generic \
         tag: `save_with_custom_items` in model.rs has to put it back by hand \
         again (#197, #1029)"
    );
}

/// The comments (`COMT`) of AIFF text chunks, which the conversion to the
/// generic tag leaves out since 0.26 and `with_aiff_comments` adds (#1029).
/// Should the backend convert them again, they would be read twice.
#[test]
fn the_backend_still_leaves_aiff_comments_out_of_the_generic_tag() {
    use lofty::iff::aiff::{AiffTextChunks, Comment};
    use lofty::tag::{ItemKey, Tag};

    let chunks = AiffTextChunks {
        comments: Some(vec![Comment {
            timestamp: 0,
            marker_id: 0,
            text: String::from("comment"),
        }]),
        ..AiffTextChunks::default()
    };
    let tag: Tag = chunks.into();
    assert_eq!(
        tag.get_strings(ItemKey::Comment).count(),
        0,
        "the backend now converts AIFF comments: `with_aiff_comments` in \
         model.rs reads them twice and can go (#1029)"
    );
}

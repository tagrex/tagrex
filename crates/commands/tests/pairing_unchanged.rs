//! #1050 adds a flag to the pairs of `pair_release` and must not change them.
//! One small folder per rule of the guide, "Auto-match and pairs to check",
//! with every other field of the pair. These pass before the change too.

mod pairing_harness;

use pairing_harness::{flac, track, Library};
use tagrex_commands::PairingDto;
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits, [by_length, by_title, partner]) per file.
type Row<'a> = Option<(usize, &'a str, bool, [Option<usize>; 3])>;

fn rows(pairing: &PairingDto) -> Vec<Row<'_>> {
    pairing
        .pairs
        .iter()
        .map(|pair| {
            pair.as_ref().map(|p| {
                let others = [p.by_length, p.by_title, p.partner];
                (p.track, p.basis.as_str(), p.waits, others)
            })
        })
        .collect()
}

fn plain(track: usize, basis: &str, waits: bool) -> Row<'_> {
    Some((track, basis, waits, [None; 3]))
}

#[test]
fn a_length_at_the_same_position_still_comes_before_the_title() {
    let library = Library::open("keep-length");
    let files = [
        library.flac("a.flac", 10, "1", "Morning Train"),
        library.flac("b.flac", 20, "2", "Nothing Alike"),
        library.flac("Track 3.flac", 30, "3", "Track 3"),
        library.flac("d.flac", 0, "4", "Golden Hour"),
    ];
    let tracks = [
        track("1", "Morning Train", 13), // 3 seconds off is still the same
        track("2", "Evening Boat", 20),
        track("3", "Silver Lake", 30),
        track("4", "Golden Hour", 40),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            plain(0, "length", false),
            plain(1, "length", false),
            plain(2, "length", false),
            plain(3, "title", false),
        ]
    );
}

#[test]
fn pairs_by_title_and_number_and_a_file_left_over_stay() {
    let library = Library::open("keep-title");
    let files = [
        library.flac("a.flac", 0, "1", "Evening Boat"),
        library.flac("b.flac", 0, "2", "Morning Train"),
        library.flac("c.flac", 0, "3", "Silver Lake (Dub)"),
        library.flac("d.flac", 0, "4", "Nothing Alike"),
        library.flac("e.flac", 0, "5", "One Too Many"),
    ];
    let tracks = [
        track("1", "Morning Train", 0),
        track("2", "Evening Boat", 0),
        track("3", "Silver Lake", 0),
        track("4", "Golden Hour", 0),
    ];
    let pairing = library.pair(&files, &tracks);
    assert_eq!(
        rows(&pairing),
        [
            plain(1, "moved-title", false),
            plain(0, "moved-title", false),
            plain(2, "close-title", false),
            plain(3, "number", true),
            None,
        ]
    );
    assert_eq!(pairing.discs, "one");
}

#[test]
fn an_isrc_still_comes_before_length_and_title() {
    let library = Library::open("keep-isrc");
    let files = [library.tagged(
        "a.flac",
        AudioFormat::Flac,
        &flac(10),
        &[
            (TagField::Title, "Morning Train"),
            (TagField::Isrc, "GBAYE1234567"),
        ],
    )];
    let mut other = track("2", "Golden Hour", 50);
    other.isrc = Some("GBAYE1234567".to_string());
    let tracks = [track("1", "Morning Train", 10), other];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [plain(1, "isrc", false)]
    );
}

#[test]
fn a_length_at_another_position_still_waits_only_on_vinyl() {
    let library = Library::open("keep-moved");
    let files = [library.flac("a.flac", 20, "", "Nothing Alike")];
    let cd = [
        track("1", "Morning Train", 40),
        track("2", "Evening Boat", 20),
    ];
    assert_eq!(
        rows(&library.pair(&files, &cd)),
        [plain(1, "length-moved", false)]
    );
    let vinyl = [
        track("A1", "Morning Train", 40),
        track("A2", "Evening Boat", 20),
    ];
    assert_eq!(
        rows(&library.pair(&files, &vinyl)),
        [plain(1, "length-moved", true)]
    );
}

#[test]
fn a_disagreement_still_waits_and_names_both_tracks() {
    let library = Library::open("keep-disagree");
    let (dub, club) = ("Silver Lake (Dub Mix)", "Silver Lake (Club Mix)");
    let files = [
        library.flac("a.flac", 10, "1", club),
        library.flac("b.flac", 40, "2", dub),
    ];
    // The lengths are at their places and the titles are not.
    let titles_crossed = [track("1", dub, 10), track("2", club, 40)];
    assert_eq!(
        rows(&library.pair(&files, &titles_crossed)),
        [
            Some((0, "disagree", true, [Some(0), Some(1), None])),
            Some((1, "disagree", true, [Some(1), Some(0), None])),
        ]
    );
    // The titles are at their places and the lengths are not: a swap.
    let lengths_crossed = [track("1", club, 40), track("2", dub, 10)];
    assert_eq!(
        rows(&library.pair(&files, &lengths_crossed)),
        [
            Some((0, "disagree", true, [Some(1), Some(0), Some(1)])),
            Some((1, "disagree", true, [Some(0), Some(1), Some(0)])),
        ]
    );
}

#[test]
fn an_empty_list_pairs_nothing_and_no_file_changes() {
    let library = Library::open("keep-files");
    let files = [
        library.flac("a.flac", 10, "1", "Morning Train"),
        library.flac("02 Evening Boat.flac", 20, "", ""),
    ];
    let read = || files.each_ref().map(|path| std::fs::read(path).unwrap());
    let before = read();
    let tracks = [track("1", "Morning Train", 10)];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [plain(0, "length", false), None]
    );
    assert_eq!(rows(&library.pair(&files, &[])), [None, None]);
    assert!(library.pair(&[], &tracks).pairs.is_empty());
    assert!(read() == before, "pairing only reads the files");
}

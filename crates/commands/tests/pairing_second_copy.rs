//! #1071: on a whole disc, a file whose title clearly names a track that
//! another file has does not get another track by a similar title. When several
//! files name one track, the same rule as for a part of a disc (#1065) says
//! which of them gets it.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check". Each case is paired with its files
//! in every order, if nothing else is said. silverlakemixa and silverlakemixb
//! share 12 of 13 letter pairs: 0.92. songmixa and songmixb share 6 of 7: 0.86.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, mp3, track, Library};
use tagrex_commands::{ImportTrackDto, PairDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits, [by_length, by_title]) of a file.
type Row = Option<(usize, String, bool, [Option<usize>; 2])>;

/// A file: track number, title and length. Its name is a letter, which says
/// nothing.
type Spec<'a> = (&'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), false, [None; 2]))
}

fn waits(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), true, [None; 2]))
}

/// The length and the title disagree, and the track of the length is offered.
fn clash(by_length: usize, by_title: usize) -> Row {
    let tracks = [Some(by_length), Some(by_title)];
    Some((by_length, "disagree".to_string(), true, tracks))
}

fn row(pair: &PairDto) -> Row {
    let tracks = [pair.by_length, pair.by_title];
    Some((pair.track, pair.basis.clone(), pair.waits, tracks))
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("second-copy-{n}"))
}

fn write_in(library: &Library, folder: &str, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    std::fs::create_dir_all(library.dir.join(folder)).unwrap();
    specs
        .iter()
        .zip('a'..)
        .map(|((number, title, secs), letter)| {
            library.flac(&format!("{folder}/{letter}.flac"), *secs, number, title)
        })
        .collect()
}

fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    write_in(library, "Harbour Lights", specs)
}

/// Pair the files in `order`. The pairs come back in the order of `files`, no
/// track goes to two of them, and a whole disc has no question about several
/// files with one title.
#[track_caller]
fn pair_in(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    order: &[usize],
) -> Vec<Option<PairDto>> {
    let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
    let pairs = library.pair(&paths, tracks).pairs;
    let mut taken: Vec<usize> = pairs.iter().flatten().map(|pair| pair.track).collect();
    taken.sort_unstable();
    assert!(
        taken.windows(2).all(|two| two[0] != two[1]),
        "a track for two files in the order {order:?}: {pairs:?}"
    );
    let asks = pairs.iter().flatten().any(|pair| pair.same_file_title);
    assert!(!asks, "a new question in the order {order:?}: {pairs:?}");
    let mut sorted = vec![None; files.len()];
    for (pair, &i) in pairs.into_iter().zip(order) {
        sorted[i] = pair;
    }
    sorted
}

/// Every order of `n` files, the given one first.
fn every_order(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for shorter in every_order(n - 1) {
        for place in (0..n).rev() {
            let mut order = shorter.clone();
            order.insert(place, n - 1);
            all.push(order);
        }
    }
    all
}

#[track_caller]
fn check_files(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf], want: &[Row]) {
    for order in every_order(files.len()) {
        let pairs = pair_in(library, tracks, files, &order);
        let rows: Vec<Row> = pairs.iter().map(|pair| row(pair.as_ref()?)).collect();
        assert_eq!(rows, want, "in the order {order:?}");
    }
}

#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    let library = open();
    let files = write(&library, specs);
    check_files(&library, tracks, &files, want);
}

const MIX_A: &str = "Silver Lake (Mix A)";
const MIX_B: &str = "Silver Lake (Mix B)";

/// One disc, numbered from 1. A length of 0 is unknown.
fn disc(list: &[(&str, u64)]) -> Vec<ImportTrackDto> {
    list.iter()
        .enumerate()
        .map(|(n, (title, secs))| track(&(n + 1).to_string(), title, *secs))
        .collect()
}

/// Four tracks. The two mixes are the first and the third one.
fn mixes() -> Vec<ImportTrackDto> {
    disc(&[
        (MIX_A, 100),
        ("Evening Boat", 200),
        (MIX_B, 130),
        ("Paper Moon", 400),
    ])
}

const FIRST: Spec<'static> = ("1", MIX_A, 100);
const SECOND: Spec<'static> = ("2", "Evening Boat", 200);
const FOURTH: Spec<'static> = ("4", "Paper Moon", 400);

// ---- Criterion 1: no other track by a similar title ----

#[test]
fn the_reported_second_copy_does_not_get_the_similar_title() {
    let tracks = disc(&[("Song (Mix A)", 200), ("Song (Mix B)", 240)]);
    let first = ("1", "Song (Mix A)", 200);
    for (number, secs) in [("2", 200), ("2", 203), ("2", 0), ("", 200), ("9", 0)] {
        let files = [first, (number, "Song (Mix A)", secs)];
        let want = [sure(0, "length"), waits(1, "number")];
        check(&tracks, &files, &want);
    }
}

// Two files with one number, or without one, and no lengths: either is right.
#[test]
fn two_equal_copies_have_one_pair_that_does_not_wait() {
    let library = open();
    for lengths in [[0, 0], [200, 240]] {
        let tracks = disc(&[("Song (Mix A)", lengths[0]), ("Song (Mix B)", lengths[1])]);
        for number in ["", "1", "9"] {
            for secs in [200, 0] {
                let files = write(&library, &[(number, "Song (Mix A)", secs); 2]);
                for order in every_order(2) {
                    let pairs = pair_in(&library, &tracks, &files, &order);
                    let found = pairs.iter().flatten();
                    let silent: Vec<_> = found.filter(|p| !p.waits).map(|p| p.track).collect();
                    assert_eq!(silent, [0], "{number:?} {secs} {order:?}: {pairs:?}");
                }
            }
        }
    }
}

#[test]
fn a_second_copy_on_a_whole_disc_goes_on_after_the_title() {
    for secs in [100, 0, 150] {
        let copy = ("3", MIX_A, secs);
        let want = [
            sure(0, "length"),
            sure(1, "length"),
            waits(2, "number"),
            sure(3, "length"),
        ];
        check(&mixes(), &[FIRST, SECOND, copy, FOURTH], &want);
    }
}

#[test]
fn more_files_than_tracks_follow_the_same_rule() {
    // Two tracks and three files. The second place goes to the other file.
    let tracks = disc(&[("Song (Mix A)", 200), ("Song (Mix B)", 240)]);
    let files = [
        ("1", "Song (Mix A)", 200),
        ("2", "Nothing Alike", 0),
        ("3", "Song (Mix A)", 200),
    ];
    let want = [sure(0, "length"), waits(1, "number"), None];
    check(&tracks, &files, &want);
    // Five files on four tracks, and two of them are copies.
    let copy = |number| (number, MIX_A, 100);
    let files = [FIRST, SECOND, copy("3"), FOURTH, copy("5")];
    let want = [
        sure(0, "length"),
        sure(1, "length"),
        waits(2, "number"),
        sure(3, "length"),
        None,
    ];
    check(&mixes(), &files, &want);
}

// silverlakemixa is 0.96 like the taken "Mix AA" and 0.72 like the free "Silver
// Lake Jam". songmixadub is 0.82 like songmixa and 0.71 like songmixb.
#[test]
fn a_close_title_that_clearly_names_a_taken_track_counts_too() {
    let tracks = disc(&[
        ("Silver Lake (Mix AA)", 100),
        ("Evening Boat", 200),
        ("Silver Lake Jam", 130),
        ("Paper Moon", 400),
    ]);
    let files = [
        ("1", "Silver Lake (Mix AA)", 100),
        SECOND,
        ("3", MIX_A, 0),
        FOURTH,
    ];
    let want = [
        sure(0, "length"),
        sure(1, "length"),
        waits(2, "number"),
        sure(3, "length"),
    ];
    check(&tracks, &files, &want);
    let tracks = disc(&[("Song (Mix A)", 200), ("Song (Mix B)", 240)]);
    let files = [("1", "Song (Mix A)", 200), ("2", "Song (Mix A) [Dub]", 0)];
    check(&tracks, &files, &[sure(0, "length"), waits(1, "number")]);
}

#[test]
fn it_does_not_matter_how_the_other_file_got_the_track() {
    let copy = ("3", MIX_A, 0);
    let rest = [sure(1, "length"), waits(2, "number"), sure(3, "length")];
    let want = |first: Row| [&[first][..], &rest].concat();
    // By its length alone.
    let files = [("1", "", 100), SECOND, copy, FOURTH];
    check(&mixes(), &files, &want(sure(0, "length")));
    // By its title, with no length.
    let files = [("1", MIX_A, 0), SECOND, copy, FOURTH];
    check(&mixes(), &files, &want(sure(0, "title")));
    // By its ISRC, with nothing else that fits.
    let mut tracks = mixes();
    tracks[0].isrc = Some("GBAYE1234567".to_string());
    let library = open();
    let mut files = write(&library, &[("1", "", 0), SECOND, copy, FOURTH]);
    let tags = [
        (TagField::TrackNumber, "1"),
        (TagField::Title, "Nothing Alike"),
        (TagField::Isrc, "GBAYE1234567"),
    ];
    files[0] = library.tagged("coded.flac", AudioFormat::Flac, &flac(900), &tags);
    check_files(&library, &tracks, &files, &want(sure(0, "isrc")));
}

// Tracks that share a title do not count against each other (#1065).
#[test]
fn a_third_copy_does_not_get_the_similar_title_when_two_tracks_share_its_own() {
    let tracks = disc(&[(MIX_A, 100), (MIX_A, 160), (MIX_B, 130)]);
    let files = [("1", MIX_A, 100), ("2", MIX_A, 160), ("3", MIX_A, 0)];
    let want = [sure(0, "length"), sure(1, "length"), waits(2, "number")];
    check(&tracks, &files, &want);
}

#[test]
fn a_title_from_the_file_name_follows_the_same_rule() {
    let library = open();
    let tracks = disc(&[(MIX_A, 100), (MIX_B, 130)]);
    let files = [
        library.flac("01 - Silver Lake (Mix A).flac", 100, "", ""),
        library.flac("02 - Silver Lake (Mix A).flac", 101, "", ""),
    ];
    let want = [sure(0, "length"), waits(1, "number")];
    check_files(&library, &tracks, &files, &want);
}

#[test]
fn a_copy_in_another_format_follows_the_same_rule() {
    let library = open();
    let tracks = disc(&[(MIX_A, 20), (MIX_B, 50)]);
    let tags = [(TagField::TrackNumber, "2/2"), (TagField::Title, MIX_A)];
    let files = [
        library.flac("a.flac", 20, "1", MIX_A),
        library.tagged("b.mp3", AudioFormat::Mp3, &mp3(20), &tags),
    ];
    let want = [sure(0, "length"), waits(1, "number")];
    check_files(&library, &tracks, &files, &want);
}

#[test]
fn a_whole_record_and_each_whole_disc_follow_the_same_rule() {
    let want = [sure(0, "length"), waits(1, "number")];
    let mut sides = disc(&[(MIX_A, 100), (MIX_B, 130)]);
    sides[0].position = "A1".to_string();
    sides[1].position = "B1".to_string();
    check(&sides, &[("A1", MIX_A, 100), ("B1", MIX_A, 0)], &want);

    // Disc 1 has the copy. Disc 2 has the same titles, and is right.
    let library = open();
    let mut tracks = disc(&[(MIX_A, 100), (MIX_B, 130), (MIX_A, 300), (MIX_B, 330)]);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(if n < 2 { 1 } else { 2 });
        track.position = (n % 2 + 1).to_string();
    }
    let mut files = write_in(&library, "cd1", &[("1", MIX_A, 100), ("2", MIX_A, 0)]);
    files.extend(write_in(
        &library,
        "cd2",
        &[("1", MIX_B, 0), ("2", MIX_A, 0)],
    ));
    let second = [sure(3, "moved-title"), sure(2, "moved-title")];
    let want = [&want[..], &second].concat();
    check_files(&library, &tracks, &files, &want);
}

// ---- Criterion 2: the later rules ----

#[test]
fn a_length_at_another_position_disagrees_with_the_title() {
    // The copy has the length of the track with the similar title, and that of
    // a track with another title. The file with the number has nothing left.
    let copy = ("4", MIX_A, 130);
    let files = [FIRST, SECOND, ("3", "", 0), copy];
    let want = [sure(0, "length"), sure(1, "length"), None, clash(2, 0)];
    check(&mixes(), &files, &want);
    let copy = ("3", MIX_A, 400);
    let files = [FIRST, SECOND, copy, ("4", "", 0)];
    let want = [sure(0, "length"), sure(1, "length"), clash(3, 0), None];
    check(&mixes(), &files, &want);
}

// The fourth place, and its track has another file. Track 3 stays free.
#[test]
fn a_copy_without_another_pair_stays_without_a_track() {
    for secs in [100, 0] {
        let files = [FIRST, SECOND, FOURTH, ("9", MIX_A, secs)];
        let want = [
            sure(0, "length"),
            sure(1, "length"),
            sure(3, "moved-title"),
            None,
        ];
        check(&mixes(), &files, &want);
    }
}

// ---- Criterion 3: the own track is free ----

#[test]
fn a_file_whose_own_track_is_free_gets_it_beside_a_copy() {
    // The copy is at track 2, which has no other file.
    let files = [
        FIRST,
        ("2", MIX_A, 0),
        ("3", MIX_B, 0),
        ("4", "Paper Moon", 0),
    ];
    let want = [
        sure(0, "length"),
        waits(1, "number"),
        sure(2, "title"),
        sure(3, "title"),
    ];
    check(&mixes(), &files, &want);
}

#[test]
fn similar_titles_at_other_positions_each_find_their_own_track() {
    let tracks = disc(&[(MIX_A, 0), (MIX_B, 0), ("Silver Lake (Mix C)", 0)]);
    let files = [
        ("1", MIX_B, 0),
        ("2", "Silver Lake (Mix C)", 0),
        ("3", MIX_A, 0),
    ];
    let want = [
        sure(1, "moved-title"),
        sure(2, "moved-title"),
        sure(0, "moved-title"),
    ];
    check(&tracks, &files, &want);
}

// "Mix C" is 0.92 like the taken "Mix A" and like the free "Mix B". This is not
// a part of the issue. No similar title is taken in the second case.
#[test]
fn a_title_as_close_to_a_free_track_still_gets_it() {
    let tracks = disc(&[(MIX_A, 100), (MIX_B, 130)]);
    let files = [("1", MIX_A, 100), ("2", "Silver Lake (Mix C)", 0)];
    let want = [sure(0, "length"), sure(1, "close-title")];
    check(&tracks, &files, &want);
    let tracks = disc(&[("Evening Boat", 100), (MIX_B, 130)]);
    let files = [("1", "Evening Boat", 100), ("2", MIX_A, 0)];
    check(&tracks, &files, &want);
}

// ---- Criterion 4: which file gets the track ----

/// Two files name track 3, "Silver Lake (Mix A)" of 200 seconds. The other two
/// are right.
fn claimed() -> Vec<ImportTrackDto> {
    disc(&[("Harbour", 100), ("Ember", 120), (MIX_A, 200), (MIX_B, 250)])
}

fn without_lengths(mut tracks: Vec<ImportTrackDto>) -> Vec<ImportTrackDto> {
    tracks.iter_mut().for_each(|t| t.duration_secs = None);
    tracks
}

/// Pair two files that name track 3 beside the files of tracks 1 and 2, and with
/// a file too many, in every order. The file that `winner` names for the places
/// of the two in the list has the track, and does not wait. The other one gets
/// no track without a wait.
#[track_caller]
fn gets_it(
    tracks: &[ImportTrackDto],
    [one, two]: [Spec<'_>; 2],
    winner: impl Fn(usize, usize) -> usize,
) {
    let library = open();
    let rest = [("1", "Harbour", 100), ("2", "Ember", 120), ("12", "", 0)];
    let files = write(&library, &[one, two, rest[0], rest[1], rest[2]]);
    // With the file too many, some of the 120 orders are enough.
    for (count, step) in [(4, 1), (5, 11)] {
        for order in every_order(count).into_iter().step_by(step) {
            let pairs = pair_in(&library, tracks, &files[..count], &order);
            let context = format!("{one:?} {two:?} in the order {order:?}: {pairs:?}");
            let place = |file| order.iter().position(|&i| i == file).unwrap();
            let winner = winner(place(0), place(1));
            let won = pairs[winner].as_ref().expect(&context);
            assert_eq!((won.track, won.waits), (2, false), "{context}");
            let other = &pairs[1 - winner];
            assert!(other.as_ref().is_none_or(|pair| pair.waits), "{context}");
            for (n, file) in [(2, 0), (3, 1)] {
                let pair = pairs[n].as_ref().expect(&context);
                assert_eq!((pair.track, pair.waits), (file, false), "{context}");
            }
        }
    }
}

/// Numbers of two files of which none says track 3 for one file alone.
const NO_NUMBER: [[&str; 2]; 4] = [["", ""], ["3", "3"], ["9", "9"], ["10", "11"]];

#[test]
fn an_equal_title_comes_before_a_close_one() {
    // silverlakemixadub is 0.89 like "Mix A" and 0.83 like "Mix B".
    let mut tracks = claimed();
    tracks[3].title = "Paper Moon".to_string();
    let close = "Silver Lake (Mix A) [Dub]";
    for [one, two] in NO_NUMBER {
        // Also when the other one has the closer length. No length is within 3
        // seconds: a length at the same position comes before the titles.
        for (own, other) in [(206, 206), (240, 205), (0, 205), (205, 240)] {
            gets_it(&tracks, [(one, MIX_A, own), (two, close, other)], |_, _| 0);
        }
    }
    let files = [("9", MIX_A, 240), ("3", close, 205)];
    gets_it(&tracks, files, |_, _| 0);
    let files = [("9", MIX_A, 0), ("3", close, 0)];
    gets_it(&without_lengths(tracks), files, |_, _| 0);
}

#[test]
fn the_closest_length_comes_second() {
    for [one, two] in NO_NUMBER {
        // On either side of the 200 seconds, and a length that is not known.
        for (near, far) in [(190, 220), (210, 180), (210, 211), (190, 180), (240, 0)] {
            let files = [(one, MIX_A, near), (two, MIX_A, far)];
            gets_it(&claimed(), files, |_, _| 0);
        }
    }
    // The other one has the number of the track.
    let files = [("9", MIX_A, 190), ("3", MIX_A, 220)];
    gets_it(&claimed(), files, |_, _| 0);
}

#[test]
fn the_number_of_the_track_comes_third() {
    for other in ["", "4", "9"] {
        for (own, others) in [(195, 205), (205, 195), (190, 190), (0, 0)] {
            let files = [("3", MIX_A, own), (other, MIX_A, others)];
            gets_it(&claimed(), files, |_, _| 0);
        }
        // The release states no length.
        let files = [("3", MIX_A, 230), (other, MIX_A, 200)];
        gets_it(&without_lengths(claimed()), files, |_, _| 0);
    }
}

// "The first file of the list gets it, as before", without a question.
#[test]
fn the_first_file_of_the_list_comes_last() {
    for [one, two] in NO_NUMBER {
        for (own, other) in [(195, 205), (190, 190), (0, 0)] {
            let files = [(one, MIX_A, own), (two, MIX_A, other)];
            gets_it(&claimed(), files, |one, two| usize::from(two < one));
        }
    }
}

// With a part of the disc the question stays (#1065).
#[test]
fn a_part_of_a_disc_still_asks() {
    let library = open();
    let files = write(&library, &[("9", MIX_A, 195), ("9", MIX_A, 205)]);
    for order in every_order(2) {
        let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
        let pairs = library.pair(&paths, &claimed()).pairs;
        let first = pairs[0].as_ref().unwrap();
        assert_eq!((first.track, first.waits), (2, true), "{pairs:?}");
        assert!(first.same_file_title, "{pairs:?}");
        let second = &pairs[1];
        assert!(second.as_ref().is_none_or(|p| p.waits), "{pairs:?}");
    }
}

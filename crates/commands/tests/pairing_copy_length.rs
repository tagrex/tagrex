//! #1077: on a whole disc, a file whose title is equal to the title of another
//! track does not get the track at its position by its length alone, however
//! similar the two titles are. The numbers in the comments are the acceptance
//! criteria of the issue.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check". Each case is paired with its files in
//! every order, if nothing else is said. The random cases are in
//! `crates/core/tests/pairing_copy_length.rs`.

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

/// "The length fits one track, the title another": the track of the length is
/// offered, and the pair waits.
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
    Library::open(&format!("copy-length-{n}"))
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

/// The pairs of `files`, given in `order`, in the order of `files`.
fn rows(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    order: &[usize],
) -> Vec<Row> {
    let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
    let mut rows = vec![None; files.len()];
    for (pair, &i) in library.pair(&paths, tracks).pairs.iter().zip(order) {
        rows[i] = pair.as_ref().and_then(row);
    }
    rows
}

#[track_caller]
fn check_files(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf], want: &[Row]) {
    for order in every_order(files.len()) {
        let rows = rows(library, tracks, files, &order);
        assert_eq!(rows, want, "in the order {order:?}");
    }
}

#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    let library = open();
    let files = write_in(&library, "Harbour Lights", specs);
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

/// The two mixes of the issue.
fn mixes() -> Vec<ImportTrackDto> {
    disc(&[(MIX_A, 381), (MIX_B, 382)])
}

// ---- Criterion 1 ----

#[test]
fn the_reported_second_copy_waits() {
    // The number of track 2, or another one that sorts the copy behind.
    for number in ["2", "2/2", "02", "9"] {
        // Every length that fits track 2, on either side of it.
        for secs in 379..=385 {
            let files = [("1", MIX_A, 381), (number, MIX_A, secs)];
            check(&mixes(), &files, &[sure(0, "length"), clash(1, 0)]);
        }
    }
}

/// Without numbers the place in the list is the position.
#[test]
fn a_second_copy_without_a_number_waits() {
    let library = open();
    for number in ["", "1", "2"] {
        let files = write_in(&library, "Copies", &[(number, MIX_A, 381); 2]);
        for order in every_order(2) {
            let mut want = vec![sure(0, "length"); 2];
            want[order[1]] = clash(1, 0);
            let rows = rows(&library, &mixes(), &files, &order);
            assert_eq!(rows, want, "{number:?} in the order {order:?}");
        }
    }
}

#[test]
fn a_copy_on_a_larger_disc_waits_and_the_others_do_not() {
    let tracks = disc(&[
        ("Evening Boat", 200),
        (MIX_A, 381),
        ("Paper Moon", 400),
        (MIX_B, 382),
    ]);
    let files = [
        ("1", "Evening Boat", 200),
        ("2", MIX_A, 381),
        ("3", "Paper Moon", 400),
        ("4", MIX_A, 381),
    ];
    let want = [
        sure(0, "length"),
        sure(1, "length"),
        sure(2, "length"),
        clash(3, 1),
    ];
    check(&tracks, &files, &want);
}

/// The copy can stand before the file that is right, and its title can be the
/// one of a track that no file has.
#[test]
fn it_does_not_matter_which_file_has_the_track_of_the_title() {
    let files = [("1", MIX_B, 381), ("2", MIX_B, 382)];
    check(&mixes(), &files, &[clash(0, 1), sure(1, "length")]);
    for other in ["", "Nothing Alike"] {
        let files = [("1", other, 381), ("2", MIX_A, 382)];
        check(&mixes(), &files, &[sure(0, "length"), clash(1, 0)]);
    }
}

/// Two files with the title of each other's position. The issue makes no
/// exception for them: neither gets a track without a question.
#[test]
fn two_files_at_each_other_s_position_both_wait() {
    let files = [("1", MIX_B, 382), ("2", MIX_A, 381)];
    check(&mixes(), &files, &[clash(0, 1), clash(1, 0)]);
}

#[test]
fn each_of_several_copies_waits() {
    let tracks = disc(&[(MIX_A, 381), (MIX_B, 382), ("Silver Lake (Mix C)", 383)]);
    let files = [("1", MIX_A, 381), ("2", MIX_A, 381), ("3", MIX_A, 381)];
    let want = [sure(0, "length"), clash(1, 0), clash(2, 0)];
    check(&tracks, &files, &want);
    // More files than tracks are a whole disc too.
    let files = [("1", MIX_A, 381), ("2", MIX_A, 382), ("12", "", 100)];
    let want = [sure(0, "length"), clash(1, 0), None];
    check(&mixes(), &files, &want);
}

/// Case, punctuation and diacritics do not count (the guide).
#[test]
fn an_equal_title_may_be_spelled_another_way() {
    let tracks = disc(&[
        ("Jóga Silver Lake (Mix A)", 381),
        ("Jóga Silver Lake (Mix B)", 382),
    ]);
    for title in [
        "Joga silver lake mix a",
        "JÓGA SILVER LAKE - MIX A",
        "Jo\u{301}ga Silver Lake [Mix A]",
    ] {
        let files = [("1", "Jóga Silver Lake (Mix A)", 381), ("2", title, 381)];
        check(&tracks, &files, &[sure(0, "length"), clash(1, 0)]);
    }
}

#[test]
fn a_title_from_the_file_name_and_another_format_count_too() {
    let library = open();
    let files = [
        library.flac("01 - Silver Lake (Mix A).flac", 381, "", ""),
        library.flac("02 - Silver Lake (Mix A).flac", 381, "", ""),
    ];
    let want = [sure(0, "length"), clash(1, 0)];
    check_files(&library, &mixes(), &files, &want);
    let tags = [(TagField::TrackNumber, "2"), (TagField::Title, MIX_A)];
    let files = [
        library.flac("a.flac", 20, "1", MIX_A),
        library.tagged("b.mp3", AudioFormat::Mp3, &mp3(20), &tags),
    ];
    let tracks = disc(&[(MIX_A, 20), (MIX_B, 21)]);
    check_files(&library, &tracks, &files, &want);
}

#[test]
fn a_record_and_each_whole_disc_follow_the_rule() {
    let want = [sure(0, "length"), clash(1, 0)];
    let mut sides = mixes();
    sides[0].position = "A1".to_string();
    sides[1].position = "B1".to_string();
    check(&sides, &[("A1", MIX_A, 381), ("B1", MIX_A, 381)], &want);

    // Disc 1 is right, and the copy is on disc 2.
    let library = open();
    let mut tracks = disc(&[
        ("Evening Boat", 200),
        ("Paper Moon", 400),
        (MIX_A, 381),
        (MIX_B, 382),
    ]);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(n as u32 / 2 + 1);
        track.position = (n % 2 + 1).to_string();
    }
    let first = [("1", "Evening Boat", 200), ("2", "Paper Moon", 400)];
    let mut files = write_in(&library, "CD1", &first);
    let second = [("1", MIX_A, 381), ("2", MIX_A, 381)];
    files.extend(write_in(&library, "CD2", &second));
    let want = [
        sure(0, "length"),
        sure(1, "length"),
        sure(2, "length"),
        clash(3, 2),
    ];
    check_files(&library, &tracks, &files, &want);
}

// ---- Criterion 2 ----

/// From one letter in a long title to titles with nothing in common.
#[test]
fn the_similarity_of_the_two_titles_does_not_count() {
    let long = |end: &str| {
        format!(
            "{} (Part {end})",
            "An Evening Boat on a Silver Lake ".repeat(6)
        )
    };
    let cases = [
        (long("1"), long("2")),
        ("Озеро (Часть 1)".into(), "Озеро (Часть 2)".into()),
        ("湖の歌 A".into(), "湖の歌 B".into()),
        (
            "Harbour (Extended Mix)".into(),
            "Harbour (Extended Dub)".into(),
        ),
        ("Harbour".into(), "Harbour (Live)".into()),
        ("Harbour (Live)".into(), "Harbour".into()),
        ("Harbour I".into(), "Harbour II".into()),
        ("Song (Mix A)".into(), "Song (Mix B)".into()),
        ("Ember".into(), "Paper Moon".into()),
    ];
    for (own, other) in &cases {
        let tracks = disc(&[(own, 381), (other, 382)]);
        let files = [("1", own.as_str(), 381), ("2", own.as_str(), 381)];
        check(&tracks, &files, &[sure(0, "length"), clash(1, 0)]);
    }
}

// ---- Criterion 3 ----

#[test]
fn a_title_that_the_position_has_too_changes_nothing() {
    // Two tracks with one title, and one of a very similar one.
    let tracks = disc(&[(MIX_A, 381), (MIX_A, 382), (MIX_B, 500)]);
    let files = [("1", MIX_A, 381), ("2", MIX_A, 382), ("3", MIX_B, 500)];
    let want = [sure(0, "length"), sure(1, "length"), sure(2, "length")];
    check(&tracks, &files, &want);
    // The lengths say which one it is also when they are far apart.
    let tracks = disc(&[(MIX_A, 200), (MIX_B, 382), (MIX_A, 500)]);
    let files = [("1", MIX_A, 200), ("2", MIX_B, 382), ("3", MIX_A, 500)];
    check(&tracks, &files, &want);
}

/// The title of two tracks, and neither of them is at the position of the copy.
#[test]
fn a_copy_of_a_title_that_two_tracks_have_waits() {
    let tracks = disc(&[(MIX_A, 200), (MIX_A, 500), (MIX_B, 382)]);
    let files = [("1", MIX_A, 200), ("2", MIX_A, 500), ("3", MIX_A, 382)];
    let library = open();
    let files = write_in(&library, "Harbour Lights", &files);
    for order in every_order(3) {
        let rows = rows(&library, &tracks, &files, &order);
        assert_eq!(rows[..2], [sure(0, "length"), sure(1, "length")]);
        // The issue does not say which of the two tracks is offered.
        let copy = rows[2].clone();
        assert!(copy == clash(2, 0) || copy == clash(2, 1), "{copy:?}");
    }
}

// ---- Criterion 4 ----

/// songmixadub is 0.82 like songmixa and 0.71 like songmixb: a clear lead.
/// silverlakemixc is 0.92 like both mixes, and silverlakemixaa 0.96 like mix A
/// and 0.89 like mix B: no clear lead.
#[test]
fn a_title_that_is_only_close_keeps_the_rule_of_today() {
    let songs = disc(&[("Song (Mix A)", 381), ("Song (Mix B)", 382)]);
    let files = [("1", "Song (Mix A)", 381), ("2", "Song (Mix A) [Dub]", 381)];
    check(&songs, &files, &[sure(0, "length"), clash(1, 0)]);
    for close in ["Silver Lake (Mix C)", "Silver Lake (Mix AA)"] {
        let files = [("1", MIX_A, 381), ("2", close, 381)];
        check(&mixes(), &files, &[sure(0, "length"), sure(1, "length")]);
    }
}

// ---- Criterion 5 ----

/// Two files of three tracks, as decided in #1065.
#[test]
fn a_part_of_a_disc_pairs_as_before() {
    let mut tracks = mixes();
    tracks.push(track("3", "Paper Moon", 400));
    let files = [("1", MIX_A, 381), ("2", MIX_A, 381)];
    check(&tracks, &files, &[sure(0, "length"), clash(1, 0)]);
    let files = [("1", MIX_A, 381), ("2", MIX_B, 382)];
    check(&tracks, &files, &[sure(0, "length"), sure(1, "length")]);
}

// ---- What comes before the title, and files that are right ----

#[test]
fn an_isrc_and_a_file_without_a_title_need_no_question() {
    let mut tracks = mixes();
    tracks[1].isrc = Some("GBAYE1234567".to_string());
    let library = open();
    let tags = [
        (TagField::TrackNumber, "2"),
        (TagField::Title, MIX_A),
        (TagField::Isrc, "GBAYE1234567"),
    ];
    let files = [
        library.flac("a.flac", 381, "1", MIX_A),
        library.tagged("b.flac", AudioFormat::Flac, &flac(381), &tags),
    ];
    let want = [sure(0, "length"), sure(1, "isrc")];
    check_files(&library, &tracks, &files, &want);
    for title in ["", "Track 1", "Track 2", MIX_B] {
        let files = [("1", MIX_A, 381), ("2", title, 381)];
        check(&mixes(), &files, &[sure(0, "length"), sure(1, "length")]);
    }
}

//! #1072: when the length of one free track fits several files, or a file gets
//! a track by its length only because other files took the others, the pair
//! waits. The closest length gets the track, not the first file of the list.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check", and from #1061, #1065 and #1069. Each
//! case is paired with its files in every order.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairDto};
use tagrex_core::model::{AudioFormat, TagField};

/// Why a pair waits, as far as the fields of the pair say it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Why {
    /// It does not wait.
    Sure,
    /// It waits, and no field says more than the basis.
    Waits,
    /// `length_shared`.
    Shared,
    /// `by_number`, with the track.
    Number(usize),
    /// `by_title`, with the track.
    Title(usize),
}

/// (track, basis, reason) of a file.
type Row = Option<(usize, String, Why)>;

/// A file: name without the extension, track number, title and length. A name
/// that is empty or only a folder ("cd1/") gets a letter, which says nothing.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), Why::Sure))
}

/// A pair by length at another position that does not wait.
fn moved(track: usize) -> Row {
    sure(track, "length-moved")
}

/// The same pair, and the length also fits another file or another track.
fn shared(track: usize) -> Row {
    Some((track, "length-moved".to_string(), Why::Shared))
}

/// The number of the file says another free track (#1069).
fn against(track: usize, by_number: usize) -> Row {
    Some((track, "length-moved".to_string(), Why::Number(by_number)))
}

/// The title names a track that is taken (#1065).
fn clash(track: usize, by_title: usize) -> Row {
    Some((track, "disagree".to_string(), Why::Title(by_title)))
}

/// Only the number, or the place, says so.
fn number(track: usize) -> Row {
    Some((track, "number".to_string(), Why::Waits))
}

/// Read through JSON, as the interface gets it.
fn length_shared(pair: &PairDto) -> Option<bool> {
    serde_json::to_value(pair)
        .unwrap()
        .get("length_shared")?
        .as_bool()
}

fn row(pair: &PairDto) -> Row {
    let shared = length_shared(pair) == Some(true);
    let why = match (shared, pair.by_number, pair.by_title) {
        (false, None, None) if pair.waits => Why::Waits,
        (false, None, None) => Why::Sure,
        (true, None, None) => Why::Shared,
        (false, Some(track), None) => Why::Number(track),
        (false, None, Some(track)) => Why::Title(track),
        _ => panic!("more than one reason: {pair:?}"),
    };
    assert_eq!(pair.waits, why != Why::Sure, "{pair:?}");
    assert!(!pair.same_title && !pair.same_file_title, "{pair:?}");
    assert!(!pair.length_far && pair.partner.is_none(), "{pair:?}");
    Some((pair.track, pair.basis.clone(), why))
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("length-fits-two-{n}"))
}

fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    specs
        .iter()
        .zip('a'..)
        .map(|((name, number, title, secs), letter)| {
            let name = match name.is_empty() || name.ends_with('/') {
                true => format!("{name}{letter}.flac"),
                false => format!("{name}.flac"),
            };
            std::fs::create_dir_all(library.dir.join(&name).parent().unwrap()).unwrap();
            library.flac(&name, *secs, number, title)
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

/// The rows of `files` for every order of them. No track goes to two files.
#[track_caller]
fn in_every_order(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
) -> Vec<Vec<Row>> {
    every_order(files.len())
        .into_iter()
        .map(|order| {
            let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
            let pairs = library.pair(&paths, tracks).pairs;
            let mut taken: Vec<usize> = pairs.iter().flatten().map(|pair| pair.track).collect();
            taken.sort_unstable();
            assert!(
                taken.windows(2).all(|two| two[0] != two[1]),
                "a track for two files in the order {order:?}: {pairs:?}"
            );
            let mut rows = vec![None; files.len()];
            for (pair, i) in pairs.iter().zip(order) {
                rows[i] = pair.as_ref().and_then(row);
            }
            rows
        })
        .collect()
}

#[track_caller]
fn check_files(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf], want: &[Row]) {
    let all = in_every_order(library, tracks, files);
    for (rows, order) in all.iter().zip(every_order(files.len())) {
        assert_eq!(rows, want, "in the order {order:?}");
    }
}

#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    let library = open();
    let files = write(&library, specs);
    check_files(&library, tracks, &files, want);
}

/// The first file has the pair `won` in every order, and no other file gets a
/// track without a wait. What the others are offered can be the free track at
/// their place in the list, so it is not compared.
#[track_caller]
fn first_wins(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf], won: Row) {
    let all = in_every_order(library, tracks, files);
    for (rows, order) in all.iter().zip(every_order(files.len())) {
        assert_eq!(rows[0], won, "in the order {order:?}: {rows:?}");
        for other in rows[1..].iter().flatten() {
            assert_eq!(other.2, Why::Waits, "in the order {order:?}: {rows:?}");
        }
    }
}

/// Titles of which no two are close, and none is close to a name used here.
const TITLES: [&str; 8] = [
    "Morning Train",
    "Copper Rain",
    "Silver Lake",
    "Evening Boat",
    "Outro Theme",
    "Golden Hour",
    "Paper Moon",
    "Winter Coat",
];

/// Tracks at these positions with `TITLES` in turn.
fn listed(positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    assert_eq!(positions.len(), secs.len());
    let tracks = positions.iter().zip(TITLES).zip(secs);
    tracks
        .map(|((position, title), secs)| track(position, title, *secs))
        .collect()
}

/// One disc, numbered from 1.
fn disc(secs: &[u64]) -> Vec<ImportTrackDto> {
    listed(
        &["1", "2", "3", "4", "5", "6", "7", "8"][..secs.len()],
        secs,
    )
}

/// The length of the last track is the one that the files have. Files with the
/// numbers 8, 9 and 10 are at no track, so the ones that do not get it are
/// offered the tracks 1, 2 and 3 in the order of their numbers.
fn four() -> Vec<ImportTrackDto> {
    disc(&[500, 600, 700, 200])
}

/// A file with a number and a length only.
fn plain(number: &str, secs: u32) -> Spec<'_> {
    ("", number, "", secs)
}

// ---- Criterion 1: one free track and several files ----

// File 2 is 2 seconds off and file 3 is 3 seconds off. Number 2 is a free track
// too, so this is the reason that the pair of file 2 gives (criterion 5).
#[test]
fn the_reported_files_do_not_depend_on_the_order() {
    let tracks = disc(&[200, 228, 268]);
    let files = [plain("2", 202), plain("3", 203)];
    check(&tracks, &files, &[against(0, 1), number(2)]);
    // The whole disc. The file with the number has no length.
    let files = [plain("2", 202), plain("3", 203), plain("1", 0)];
    check(&tracks, &files, &[against(0, 1), number(2), None]);
}

#[test]
fn the_closest_length_gets_the_track_and_waits() {
    for (one, two, want) in [
        (200, 201, [shared(3), number(1)]),
        (201, 200, [number(0), shared(3)]),
        (199, 202, [shared(3), number(1)]),
        (203, 198, [number(0), shared(3)]),
    ] {
        check(&four(), &[plain("8", one), plain("9", two)], &want);
    }
    let files = [plain("8", 203), plain("9", 202), plain("10", 201)];
    check(&four(), &files, &[number(0), number(1), shared(3)]);
}

#[test]
fn on_a_whole_disc_the_pair_waits_too() {
    // The files are at the places 1 to 4.
    let files = [
        plain("5", 202),
        plain("6", 201),
        plain("7", 0),
        plain("8", 0),
    ];
    let want = [number(0), shared(3), number(2), None];
    check(&four(), &files, &want);
}

#[test]
fn a_length_more_than_three_seconds_off_does_not_count() {
    // 4 seconds off on both sides.
    for other in [204, 196] {
        let files = [plain("8", 202), plain("9", other)];
        check(&four(), &files, &[moved(3), number(1)]);
    }
    // 3 seconds off on both sides.
    let files = [plain("8", 197), plain("9", 203)];
    check(&four(), &files, &[shared(3), number(1)]);
}

#[test]
fn the_lower_track_number_comes_after_the_length() {
    for (low, high) in [("8", "9"), ("9", "10"), ("9/12", "10/12"), ("8", "09")] {
        for [one, two] in [[202, 202], [198, 202], [202, 198]] {
            // The first name belongs to the file with the higher number.
            let files = [plain(high, one), plain(low, two)];
            check(&four(), &files, &[number(1), shared(3)]);
        }
    }
    // The numbers are in the names, and "(" comes before "0".
    let files = [("(3) Harbour", "", "", 200), ("02 - Lantern", "", "", 200)];
    check(&four(), &files, &[number(2), shared(3)]);
}

#[test]
fn the_first_file_name_comes_last() {
    let library = open();
    // No number, one that both have, and names that are no title.
    for (n, (names, same, lengths)) in [
        (["Harbour", "Lantern"], "", [[202, 202], [198, 202]]),
        // Not closer than 4 seconds: with one number and no title in the tag
        // they could be copies, and the issue does not settle that.
        (["Harbour", "Lantern"], "9", [[198, 202], [202, 198]]),
        (["Track", "Unknown"], "", [[202, 202], [198, 202]]),
    ]
    .into_iter()
    .enumerate()
    {
        for [one, two] in lengths {
            let [one, two] = [(names[0], one), (names[1], two)].map(|(name, secs)| {
                let name = format!("{n}/{name}");
                write(&library, &[(&name, same, "", secs)]).remove(0)
            });
            first_wins(&library, &four(), &[one, two], shared(3));
        }
    }
}

// The name includes the extension: "a.flac" comes before "a.wav".
#[test]
fn two_files_that_differ_in_the_extension_do_not_depend_on_the_order() {
    let library = open();
    let title = |title| [(TagField::Title, title)];
    let files = [
        library.tagged("a.flac", AudioFormat::Flac, &flac(20), &title("Harbour")),
        library.tagged("a.wav", AudioFormat::Wav, &wav(20), &title("Lantern")),
    ];
    let tracks = disc(&[50, 60, 70, 20]);
    first_wins(&library, &tracks, &files, shared(3));
}

// The issue does not say which of the two gets the track, but it says that the
// order does not decide.
#[test]
fn two_files_with_one_name_in_two_folders_do_not_depend_on_the_order() {
    let library = open();
    let files = [
        write(&library, &[("Side One/Take", "", "Harbour", 200)]).remove(0),
        write(&library, &[("Side Two/Take", "", "Lantern", 200)]).remove(0),
    ];
    let all = in_every_order(&library, &four(), &files);
    let winner = |rows: &Vec<Row>| rows.iter().position(|row| *row == shared(3));
    assert!(winner(&all[0]).is_some(), "{all:?}");
    assert_eq!(winner(&all[0]), winner(&all[1]), "{all:?}");
}

#[test]
fn only_free_tracks_count() {
    // The first file has the last track by its title, 30 seconds off.
    let files = [
        ("", "10", "Evening Boat", 230),
        plain("8", 200),
        plain("9", 201),
    ];
    let want = [sure(3, "moved-title"), number(0), number(1)];
    check(&four(), &files, &want);
    // The length of the second file fits two tracks, and one of them is taken.
    let tracks = disc(&[500, 600, 200, 203]);
    let files = [("", "10", "Silver Lake", 230), plain("8", 201)];
    check(&tracks, &files, &[sure(2, "moved-title"), moved(3)]);
    // Then it is one of two files whose length fits the other track.
    let files = [files[0], files[1], plain("9", 205)];
    let want = [sure(2, "moved-title"), shared(3), number(1)];
    check(&tracks, &files, &want);
}

// The length at the same position comes first, also when it is not the closest.
#[test]
fn a_file_at_the_position_of_the_track_still_gets_it_without_a_wait() {
    let files = [plain("4", 203), plain("9", 200)];
    check(&four(), &files, &[sure(3, "length"), number(1)]);
}

// ---- Criterion 2: a file whose length fits several free tracks ----

/// The last two tracks are 4 seconds apart.
fn two_fit() -> Vec<ImportTrackDto> {
    disc(&[500, 600, 200, 204])
}

#[test]
fn a_file_that_gets_the_only_track_left_waits() {
    for (one, two) in [("8", "9"), ("9", "8")] {
        // 197 fits track 3 only. 201 fits both, and is closer to track 3.
        let files = [plain(one, 197), plain(two, 201)];
        check(&two_fit(), &files, &[moved(2), shared(3)]);
        // 207 fits track 4 only.
        let files = [plain(one, 207), plain(two, 203)];
        check(&two_fit(), &files, &[moved(3), shared(2)]);
    }
}

#[test]
fn two_files_for_one_track_leave_the_other_one_to_a_third_file() {
    let files = [plain("8", 197), plain("9", 201), plain("10", 198)];
    check(&two_fit(), &files, &[number(0), shared(3), shared(2)]);
}

#[test]
fn a_file_whose_length_fits_two_tracks_still_gets_none_of_them() {
    let one = plain("8", 201);
    check(&two_fit(), &[one], &[number(0)]);
    let files = [one, plain("9", 202)];
    check(&two_fit(), &files, &[number(0), number(1)]);
}

// Each file leaves one track to the next one.
#[test]
fn a_track_that_is_left_can_leave_another_one() {
    let tracks = disc(&[700, 200, 204, 208]);
    let files = [plain("8", 198), plain("9", 202), plain("10", 206)];
    check(&tracks, &files, &[moved(1), shared(2), shared(3)]);
}

// One of the last two files gets track 4. The issue does not say which one, but
// the order of the list does not decide.
#[test]
fn a_track_that_is_left_for_two_files_does_not_depend_on_the_order() {
    let library = open();
    let files = write(
        &library,
        &[plain("8", 197), plain("9", 201), plain("10", 202)],
    );
    let all = in_every_order(&library, &two_fit(), &files);
    for rows in &all {
        assert_eq!(rows, &all[0]);
        assert_eq!(rows[0], moved(2), "{rows:?}");
        let got = rows.iter().filter(|row| **row == shared(3)).count();
        assert_eq!(got, 1, "{rows:?}");
        let asks = rows[1..].iter().flatten().all(|row| row.2 != Why::Sure);
        assert!(asks, "{rows:?}");
    }
}

// ---- Criterion 3: copies ----

/// Of two copies one gets the last track without a wait, and the other one gets
/// nothing without a wait. No other pair is `length_shared`.
#[track_caller]
fn copies(library: &Library, files: &[PathBuf]) {
    for rows in in_every_order(library, &four(), files) {
        let got = rows.iter().filter(|row| **row == moved(3)).count();
        assert_eq!(got, 1, "{files:?}: {rows:?}");
        let rest = rows.iter().flatten().filter(|row| row.0 != 3);
        assert!(rest.clone().all(|row| row.2 == Why::Waits), "{rows:?}");
    }
}

#[test]
fn copies_with_one_title_do_not_count_against_each_other() {
    let library = open();
    for (one, two) in [
        ("Nothing Alike", "Nothing Alike"),
        ("Nothing Alike", "NOTHING ALIKE!"),
    ] {
        for secs in [[200, 200], [200, 202], [199, 202], [203, 200]] {
            for [a, b] in [["8", "9"], ["9", "9"], ["", ""]] {
                let files = [("", a, one, secs[0]), ("", b, two, secs[1])];
                copies(&library, &write(&library, &files));
            }
        }
    }
    // The title is from the file name, and the two are in two folders.
    let name = "02 - Harbour";
    let names = [format!("One/{name}"), format!("Two/{name}")];
    let files = names.each_ref().map(|name| (&**name, "", "", 201));
    copies(&library, &write(&library, &files));
}

#[test]
fn files_with_one_title_and_lengths_further_apart_are_no_copies() {
    let title = "Nothing Alike";
    for (one, two) in [(198, 202), (197, 203)] {
        let files = [("", "8", title, one), ("", "9", title, two)];
        check(&four(), &files, &[shared(3), number(1)]);
    }
    let files = [("", "8", title, 202), ("", "9", title, 199)];
    let library = open();
    copies(&library, &write(&library, &files));
}

// A placeholder title is no title, and the name is one too.
#[test]
fn copies_without_a_title_have_one_track_number() {
    let library = open();
    for (one, two) in [("9", "9"), ("9", "9/12"), ("9", "09")] {
        for secs in [[200, 200], [199, 202]] {
            let files = [("Track 5", one, "", secs[0]), ("Track 6", two, "", secs[1])];
            copies(&library, &write(&library, &files));
        }
    }
    // Another number, or a length that is 4 seconds apart.
    let files = [("Track 5", "8", "", 200), ("Track 6", "9", "", 200)];
    check(&four(), &files, &[shared(3), number(1)]);
    let files = [("Track 5", "9", "", 198), ("Track 6", "9", "", 202)];
    first_wins(&library, &four(), &write(&library, &files), shared(3));
}

#[test]
fn files_with_different_titles_are_no_copies() {
    let library = open();
    for (one, two) in [
        ("Nothing Alike", "Unlike Any"),
        // One of them has no title.
        ("Nothing Alike", ""),
        ("", "Nothing Alike"),
    ] {
        let files = [("Track 5", "9", one, 200), ("Track 6", "9", two, 200)];
        first_wins(&library, &four(), &write(&library, &files), shared(3));
        let files = [("Track 5", "8", one, 200), ("Track 6", "9", two, 200)];
        check(&four(), &files, &[shared(3), number(1)]);
    }
}

#[test]
fn a_third_file_still_counts_against_two_copies() {
    let title = "Nothing Alike";
    let files = [
        ("", "8", title, 200),
        ("", "9", title, 201),
        ("", "10", "Unlike Any", 202),
    ];
    check(&four(), &files, &[shared(3), number(1), number(2)]);
}

#[test]
fn copies_leave_the_other_track_to_a_third_file() {
    let title = "Nothing Alike";
    let library = open();
    let files = write(
        &library,
        &[
            plain("10", 201),
            ("", "8", title, 197),
            ("", "9", title, 197),
        ],
    );
    for rows in in_every_order(&library, &two_fit(), &files) {
        assert_eq!(rows[0], shared(3), "{rows:?}");
        let got = rows.iter().filter(|row| **row == moved(2)).count();
        assert_eq!(got, 1, "{rows:?}");
    }
}

// ---- Criterion 5: the fields, and the other reasons ----

#[test]
fn the_interface_gets_the_reason_as_length_shared() {
    let library = open();
    let files = write(&library, &[plain("8", 200), plain("9", 201)]);
    let pairing = library.pair(&files, &four());
    let mut json = serde_json::to_value(&pairing).unwrap();
    let first = &json["pairs"][0];
    assert_eq!(first["track"], 3, "{json}");
    assert_eq!(first["basis"], "length-moved", "{json}");
    assert_eq!(first["waits"], true, "{json}");
    assert_eq!(first["length_shared"], true, "{json}");
    assert_eq!(first["no_disc"], false, "{json}");
    assert_eq!(json["pairs"][1]["length_shared"], false, "{json}");
    // A pair without the field is one where this is not so.
    let first = json["pairs"][0].as_object_mut().unwrap();
    first.remove("length_shared");
    let pair: PairDto = serde_json::from_value(json["pairs"][0].take()).unwrap();
    assert_eq!(length_shared(&pair), Some(false));
}

#[test]
fn a_title_of_another_track_stays_the_reason() {
    let first = ("", "1", "Morning Train", 500);
    let files = [first, ("", "8", "Morning Train", 200), plain("9", 201)];
    let want = [sure(0, "length"), clash(3, 0), number(2)];
    check(&four(), &files, &want);
    // The other file is closer, so its pair has the new reason.
    let files = [first, ("", "8", "Morning Train", 201), plain("9", 200)];
    let want = [sure(0, "length"), number(1), shared(3)];
    check(&four(), &files, &want);
    // The only track left, and the title says another one.
    let files = [first, plain("8", 197), ("", "9", "Morning Train", 201)];
    let want = [sure(0, "length"), moved(2), clash(3, 0)];
    check(&two_fit(), &files, &want);
}

#[test]
fn a_number_of_another_free_track_stays_the_reason() {
    let tracks = disc(&[250, 600, 700, 200]);
    let files = [plain("1", 200), plain("2", 201)];
    check(&tracks, &files, &[against(3, 0), number(1)]);
    // The number of the closest file is ruled out: 400 seconds off.
    let files = [plain("1", 201), plain("2", 200)];
    check(&tracks, &files, &[number(0), shared(3)]);
    // The track of the number has another file.
    let files = [
        plain("1", 200),
        plain("9", 201),
        ("", "10", "Morning Train", 260),
    ];
    let want = [shared(3), number(1), sure(0, "moved-title")];
    check(&tracks, &files, &want);
    // The only track left, and the number says another one.
    let tracks = disc(&[500, 250, 200, 204]);
    let files = [plain("8", 197), plain("2", 201)];
    check(&tracks, &files, &[moved(2), against(3, 1)]);
}

const SIDES: [&str; 4] = ["A1", "A2", "B1", "B2"];

#[test]
fn on_vinyl_the_reason_is_there_only_when_the_length_fits_two() {
    let waits = || Some((3, "length-moved".to_string(), Why::Waits));
    let tracks = listed(&SIDES, &[500, 600, 700, 200]);
    check(&tracks, &[plain("C1", 200)], &[waits()]);
    let files = [plain("C1", 200), plain("C2", 201)];
    check(&tracks, &files, &[shared(3), number(1)]);
    // The only track left.
    let tracks = listed(&SIDES, &[500, 600, 200, 204]);
    let left = Some((2, "length-moved".to_string(), Why::Waits));
    let files = [plain("C1", 197), plain("C2", 201)];
    check(&tracks, &files, &[left, shared(3)]);
}

// One file for each basis and reason of the other rules.
#[test]
fn length_shared_is_false_for_every_other_pair() {
    let library = open();
    let mut tracks = disc(&[200, 230, 260, 290, 320, 350, 380, 410]);
    tracks[7].isrc = Some("GBAYE1234567".to_string());
    let isrc = [
        (TagField::Isrc, "GBAYE1234567"),
        (TagField::TrackNumber, "8"),
    ];
    let mut files = write(
        &library,
        &[
            plain("1", 200),
            ("", "2", "Copper Rain", 240),
            ("", "3", "Silver Lake (Dub)", 270),
            ("", "5", "Evening Boat", 300),
            ("", "6", "Outro Theme", 350),
            plain("7", 900),
        ],
    );
    files.push(library.tagged("i.flac", AudioFormat::Flac, &flac(900), &isrc));
    let pairs = library.pair(&files, &tracks).pairs;
    let found: Vec<_> = pairs
        .iter()
        .flatten()
        .map(|pair| (&*pair.basis, length_shared(pair)))
        .collect();
    let want = [
        "length",
        "title",
        "close-title",
        "moved-title",
        "disagree",
        "number",
        "isrc",
    ];
    assert_eq!(found, want.map(|basis| (basis, Some(false))));
    let pairs = library.pair(&files[..1], &four()).pairs;
    let pair = pairs[0].as_ref().unwrap();
    assert_eq!((&*pair.basis, pair.waits), ("length-moved", false));
    assert_eq!(length_shared(pair), Some(false));
}

// ---- Discs, and criterion 7 ----

/// Two discs of three tracks. Track 3 of both has 200 seconds.
fn two_discs() -> Vec<ImportTrackDto> {
    let positions = ["1", "2", "3", "1", "2", "3"];
    let mut tracks = listed(&positions, &[500, 600, 200, 700, 800, 200]);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(if n < 3 { 1 } else { 2 });
    }
    tracks
}

#[test]
fn only_files_of_one_disc_count_against_each_other() {
    let files = [("cd1/", "8", "", 200), ("cd2/", "8", "", 200)];
    check(&two_discs(), &files, &[moved(2), moved(5)]);
    let files = [files[0], files[1], ("cd1/", "9", "", 201)];
    check(&two_discs(), &files, &[shared(2), moved(5), number(1)]);
}

#[test]
fn a_file_without_a_known_disc_keeps_its_rules() {
    let library = open();
    let waits = |track| Some((track, "length-moved".to_string(), Why::Waits));
    // It does not count against the file of disc 1, and gets the track of disc 2.
    let files = write(&library, &[("cd1/", "8", "", 203), ("", "9", "", 200)]);
    check_files(&library, &two_discs(), &files, &[moved(2), waits(5)]);
    let pairs = library.pair(&files, &two_discs()).pairs;
    assert!(pairs[1].as_ref().unwrap().no_disc, "{pairs:?}");
    // Two of them for one free track get none (#1061).
    let files = write(
        &library,
        &[("cd1/", "8", "", 203), ("", "9", "", 200), plain("10", 201)],
    );
    check_files(&library, &two_discs(), &files, &[moved(2), None, None]);
}

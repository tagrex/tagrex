//! #1069: a pair by length at another position waits when the number of the
//! file says another track that is free, and the length does not rule that track
//! out. The pair keeps the track of the length and names both tracks.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check", and from #1061, #1063, #1065 and
//! #1067. Each case is paired with its files in every order, if nothing else is
//! said. The similarities in the comments are worked out by hand, as in
//! `pairing_title_fits.rs`.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits, [by_length, by_title, by_number]) of a file.
type Row = Option<(usize, String, bool, [Option<usize>; 3])>;

/// A file: name without the extension, track number, title and length. A name
/// that is empty or only a folder ("cd1/") gets a letter, which says nothing.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), false, [None; 3]))
}

fn waits(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), true, [None; 3]))
}

/// A pair by length at another position that does not wait.
fn moved(track: usize) -> Row {
    sure(track, "length-moved")
}

/// The length fits `track`, and the number of the file says `by_number`.
fn against(track: usize, by_number: usize) -> Row {
    let tracks = [Some(track), None, Some(by_number)];
    Some((track, "length-moved".to_string(), true, tracks))
}

/// The length and the title disagree, and the track of the length is offered.
fn clash(by_length: usize, by_title: usize) -> Row {
    let tracks = [Some(by_length), Some(by_title), None];
    Some((by_length, "disagree".to_string(), true, tracks))
}

fn by_number(pair: &PairDto) -> Option<usize> {
    pair.by_number
}

fn row(pair: &PairDto) -> Row {
    if pair.basis == "length-moved" {
        // No other reason to wait and no other field changes.
        assert!(!pair.same_title && !pair.length_far, "{pair:?}");
        assert!(!pair.same_file_title && !pair.no_disc, "{pair:?}");
        assert!(!pair.title_fits && pair.partner.is_none(), "{pair:?}");
    }
    let tracks = [pair.by_length, pair.by_title, by_number(pair)];
    Some((pair.track, pair.basis.clone(), pair.waits, tracks))
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("length-or-number-{n}"))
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

/// Pair the files in `order`. The pairs come back in the order of `files`, and
/// no track goes to two of them.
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

/// The pairs of `files`, which must be the same in every order of them.
#[track_caller]
fn check_files(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf], want: &[Row]) {
    for order in every_order(files.len()) {
        let pairs = pair_in(library, tracks, files, &order);
        let rows: Vec<Row> = pairs.iter().map(|pair| row(pair.as_ref()?)).collect();
        let names: Vec<_> = files.iter().map(|path| path.file_name()).collect();
        assert_eq!(rows, want, "{names:?} in the order {order:?}");
    }
}

#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    let library = open();
    let files = write(&library, specs);
    check_files(&library, tracks, &files, want);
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

const NUMBERS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];

/// Tracks at these positions with `TITLES` in turn. A length of 0 is unknown.
fn listed(positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    assert_eq!(positions.len(), secs.len());
    let tracks = positions.iter().zip(TITLES).zip(secs);
    tracks
        .map(|((position, title), secs)| track(position, title, *secs))
        .collect()
}

/// One disc, numbered from 1.
fn disc(secs: &[u64]) -> Vec<ImportTrackDto> {
    listed(&NUMBERS[..secs.len()], secs)
}

/// Two discs of four tracks that the release states.
fn two_discs(positions: &[&str; 8], secs: [u64; 8]) -> Vec<ImportTrackDto> {
    let mut tracks = listed(positions, &secs);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(if n < 4 { 1 } else { 2 });
    }
    tracks
}

/// The positions of two discs that each start with 1.
const AGAIN: [&str; 8] = ["1", "2", "3", "4", "1", "2", "3", "4"];

/// The positions of two discs, the second one counting on.
const THROUGH: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];

/// A file with a number and a length only.
fn plain(number: &str, secs: u32) -> Spec<'_> {
    ("", number, "", secs)
}

/// The release of the issue: 180 seconds for track 2 is wrong.
fn reported() -> Vec<ImportTrackDto> {
    disc(&[216, 180, 300, 500])
}

// ---- Criteria 1 and 3: when the pair waits, and what it says ----

#[test]
fn the_reported_file_waits_and_names_both_tracks() {
    for number in ["2", "02", "2/4", "02/04"] {
        check(&reported(), &[plain(number, 219)], &[against(0, 1)]);
    }
    // Beside the next files of the disc.
    let files = [plain("02", 219), plain("03", 300), plain("04", 500)];
    let want = [against(0, 1), sure(2, "length"), sure(3, "length")];
    check(&reported(), &files, &want);
}

// The first file has no length, so it is left with its number, and the track of
// this number is taken.
#[test]
fn a_whole_disc_waits_too() {
    let tracks = disc(&[216, 180, 300]);
    let files = [plain("1", 0), plain("2", 219), plain("3", 300)];
    let want = [None, against(0, 1), sure(2, "length")];
    check(&tracks, &files, &want);
    // More files than tracks.
    let files = [&files[..], &[plain("4", 0)]].concat();
    check(&tracks, &files, &[&want[..], &[None]].concat());
}

#[test]
fn a_track_of_the_number_up_to_sixty_seconds_off_makes_the_pair_wait() {
    for (secs, numbered, want) in [
        (200, 260, against(0, 1)),
        (200, 261, moved(0)),
        (200, 140, against(0, 1)),
        (200, 139, moved(0)),
        // The first length that does not fit the file.
        (200, 204, against(0, 1)),
        (200, 196, against(0, 1)),
        // It is the length of the file that counts, not that of the other track.
        (203, 263, against(0, 1)),
        (203, 264, moved(0)),
        (203, 143, against(0, 1)),
        (203, 142, moved(0)),
        (197, 257, against(0, 1)),
        (197, 258, moved(0)),
        (197, 137, against(0, 1)),
        (197, 136, moved(0)),
    ] {
        let tracks = disc(&[200, numbered, 500, 700]);
        check(&tracks, &[plain("2", secs)], &[want]);
    }
}

#[test]
fn a_track_of_the_number_without_a_length_makes_the_pair_wait() {
    check(
        &disc(&[216, 0, 300, 500]),
        &[plain("2", 219)],
        &[against(0, 1)],
    );
    // Only one length is known.
    check(&disc(&[0, 0, 0, 500]), &[plain("2", 500)], &[against(3, 1)]);
}

#[test]
fn a_length_that_fits_at_the_number_does_not_wait() {
    for numbered in [177, 183] {
        let tracks = disc(&[180, numbered, 300, 500]);
        check(&tracks, &[plain("2", 180)], &[sure(1, "length")]);
    }
}

#[test]
fn a_file_without_a_length_waits_only_by_its_number() {
    check(&reported(), &[plain("2", 0)], &[waits(1, "number")]);
}

// The other file gets track 2 before the lengths at other positions.
#[test]
fn a_track_of_the_number_that_is_taken_does_not_make_the_pair_wait() {
    for (other, want) in [
        // By its title.
        (("", "9", "Copper Rain", 190), sure(1, "moved-title")),
        // By its title, and it waits because the length is far off.
        (("", "9", "Copper Rain", 400), waits(1, "moved-title")),
        // By its length. Without a number it is second, after the other file.
        (("", "", "", 180), sure(1, "length")),
        // The same, and its title is that of another track.
        (("", "", "Evening Boat", 180), clash(1, 3)),
    ] {
        check(&reported(), &[plain("2", 219), other], &[moved(0), want]);
    }
}

#[test]
fn a_track_of_the_number_that_an_isrc_has_does_not_make_the_pair_wait() {
    let library = open();
    let mut tracks = reported();
    tracks[1].isrc = Some("GBAYE1234567".to_string());
    let isrc = [(TagField::Isrc, "GBAYE1234567")];
    let files = [
        library.flac("a.flac", 219, "2", ""),
        library.tagged("b.flac", AudioFormat::Flac, &flac(400), &isrc),
    ];
    check_files(&library, &tracks, &files, &[moved(0), sure(1, "isrc")]);
}

// The second file has only its place, which is track 2. It gets the track after
// the lengths at other positions, so the track is free when they start.
#[test]
fn a_track_that_goes_to_another_file_in_the_last_step_was_free() {
    let files = [plain("2", 219), plain("", 0)];
    check(&reported(), &files, &[against(0, 1), waits(1, "number")]);
}

// The number of the second file says the track that the first one gets.
#[test]
fn the_track_of_the_length_does_not_go_to_the_file_with_its_number() {
    let files = [plain("2", 219), plain("1", 900)];
    check(&reported(), &files, &[against(0, 1), None]);
}

// ---- Criterion 2: the number of the file ----

/// The file of 219 seconds is the third track. Tracks 1 and 2 are less than a
/// minute off. A file without a number is at track 1, which does not fit.
fn third() -> Vec<ImportTrackDto> {
    disc(&[180, 190, 216, 500])
}

#[test]
fn a_file_without_a_usable_number_pairs_as_before() {
    for number in ["", "0", "5", "9", "12/12"] {
        check(&third(), &[plain(number, 219)], &[moved(2)]);
    }
}

#[test]
fn a_number_that_two_files_have_says_no_track() {
    for second in ["2", "02", "2/4"] {
        let files = [plain("2", 219), plain(second, 500)];
        check(&third(), &files, &[moved(2), moved(3)]);
    }
}

// The discs of the files are not known, and the numbers of the release start
// again: number 2 is on two tracks.
#[test]
fn a_number_says_no_track_when_the_numbers_start_again() {
    let secs = [200, 230, 260, 290, 400, 430, 460, 490];
    let per_disc = ["1-1", "1-2", "1-3", "1-4", "2-1", "2-2", "2-3", "2-4"];
    for positions in [AGAIN, per_disc] {
        for tracks in [two_discs(&positions, secs), listed(&positions, &secs)] {
            check(&tracks, &[plain("2", 260)], &[moved(2)]);
            check(&tracks, &[plain("2", 460)], &[moved(6)]);
        }
    }
}

#[test]
fn a_number_says_the_track_in_each_form_of_the_release() {
    let secs = [216, 180, 300, 500];
    for positions in [
        ["1", "2", "3", "4"],
        ["01", "02", "03", "04"],
        ["1-01", "1-02", "1-03", "1-04"],
        // Without a number a track has the number of its place.
        [""; 4],
    ] {
        let tracks = listed(&positions, &secs);
        check(&tracks, &[plain("2", 219)], &[against(0, 1)]);
    }
}

#[test]
fn a_number_in_the_name_says_the_track() {
    for name in [
        "02 - Harbour",
        "02 Harbour",
        "2. Harbour",
        "(2) Harbour",
        "[02] Harbour",
        "Track 2",
    ] {
        let file = (name, "", "", 219);
        check(&third(), &[file], &[against(2, 1)]);
    }
    // A title in the tag that names no track, and a placeholder with the number.
    for (name, title) in [("02 - Harbour", "Lantern"), ("", "Track 2")] {
        let file = (name, "", title, 219);
        check(&third(), &[file], &[against(2, 1)]);
    }
}

#[test]
fn a_name_that_gives_no_number_pairs_as_before() {
    for name in [
        "Harbour",
        "Harbour 02",
        "2 Harbour", // not clear for one file
        "102 - Harbour",
        "1-02 Harbour",
        "02",
        "09 - Harbour",
        "Track 9",
        "Untitled 2",
    ] {
        check(&third(), &[(name, "", "", 219)], &[moved(2)]);
    }
}

#[test]
fn a_number_in_the_tag_comes_before_the_name() {
    for (number, want) in [
        ("1", against(2, 0)),
        ("2", against(2, 1)),
        // Track 4 is too far off, and track 3 is the one of the length.
        ("4", moved(2)),
        ("3", sure(2, "length")),
    ] {
        let file = ("02 - Harbour", number, "", 219);
        check(&third(), &[file], &[want]);
    }
}

#[test]
fn the_other_names_decide_if_a_number_in_a_name_counts() {
    // The form is not clear, but each file has a number.
    let files = [("2 Harbour", "", "", 219), ("4 Lantern", "", "", 500)];
    check(&third(), &files, &[against(2, 1), sure(3, "length")]);
    // Two files with one number: probably two discs, so no name counts.
    let files = [("02 - Harbour", "", "", 219), ("02 - Lantern", "", "", 500)];
    check(&third(), &files, &[moved(2), moved(3)]);
}

#[test]
fn the_names_of_a_whole_disc_count_only_together() {
    let files = [
        ("01 - Harbour", "", "", 900),
        ("02 - Lantern", "", "", 219),
        ("03 - Window", "", "", 800),
        ("04 - Pebble", "", "", 500),
    ];
    let mut want = [waits(0, "number"), against(2, 1), None, sure(3, "length")];
    check(&third(), &files, &want);
    // One file has no number, so each file has only its place in the list.
    let library = open();
    let mut files = files;
    files[2].0 = "Window";
    let files = write(&library, &files);
    let pairs = pair_in(&library, &third(), &files, &[0, 1, 2, 3]);
    let rows: Vec<Row> = pairs.iter().map(|pair| row(pair.as_ref()?)).collect();
    want[1] = moved(2);
    assert_eq!(rows, want);
}

#[test]
fn an_mp3_and_a_wav_wait_like_a_flac() {
    let library = open();
    let number = [(TagField::TrackNumber, "2/4")];
    let files = [
        library.tagged("a.mp3", AudioFormat::Mp3, &mp3(20), &number),
        library.raw("02 - Harbour.mp3", &mp3(20)),
        library.tagged("b.wav", AudioFormat::Wav, &wav(20), &number),
        library.raw("02 - Lantern.wav", &wav(20)),
    ];
    let tracks = disc(&[40, 50, 20, 90]);
    for file in files {
        check_files(&library, &tracks, &[file], &[against(2, 1)]);
    }
}

// On a whole disc the place of a file finds the length at the same position,
// but it is the number that says another track.
#[test]
fn on_a_whole_disc_the_number_counts_and_not_the_place() {
    let tracks = disc(&[200, 230, 260]);
    // The first file has number 3.
    let files = [plain("3", 230), plain("4", 0), plain("5", 0)];
    let want = [against(1, 2), None, waits(2, "number")];
    check(&tracks, &files, &want);
    // The second file has number 3, and its length is the one of track 3.
    let files = [plain("1", 200), plain("3", 260), plain("4", 0)];
    check(&tracks, &files, &[sure(0, "length"), moved(2), None]);
    // Its length is at its place, so this is no pair at another position.
    let files = [plain("1", 200), plain("3", 230), plain("4", 0)];
    let want = [sure(0, "length"), sure(1, "length"), waits(2, "number")];
    check(&tracks, &files, &want);
}

// ---- Criterion 3: the field ----

#[test]
fn the_interface_gets_the_track_as_by_number() {
    let library = open();
    let files = write(&library, &[plain("02", 219), plain("03", 300)]);
    let pairing = library.pair(&files, &reported());
    let mut json = serde_json::to_value(&pairing).unwrap();
    let first = &json["pairs"][0];
    assert_eq!(first["track"], 0, "{json}");
    assert_eq!(first["basis"], "length-moved", "{json}");
    assert_eq!(first["waits"], true, "{json}");
    assert_eq!(first["by_length"], 0, "{json}");
    assert_eq!(first["by_number"], 1, "{json}");
    let second = json["pairs"][1].as_object().unwrap();
    assert_eq!(second.get("by_number"), Some(&serde_json::Value::Null));
    // A pair without the field is one without this track.
    let first = json["pairs"][0].as_object_mut().unwrap();
    first.remove("by_number");
    let pair: PairDto = serde_json::from_value(json["pairs"][0].take()).unwrap();
    assert_eq!(by_number(&pair), None);
}

// One file for each other basis, all of them with a number that says a track.
#[test]
fn by_number_is_empty_for_every_other_pair() {
    let library = open();
    let mut tracks = disc(&[200, 230, 260, 290, 320, 350, 380, 410]);
    tracks[7].isrc = Some("GBAYE1234567".to_string());
    let isrc = [
        (TagField::Isrc, "GBAYE1234567"),
        (TagField::TrackNumber, "7"),
    ];
    let mut files = write(
        &library,
        &[
            plain("1", 200),
            ("", "2", "Copper Rain", 240),
            // silverlake has 9 letter pairs, silverlakedub 12: 0.86.
            ("", "3", "Silver Lake (Dub)", 270),
            ("", "5", "Evening Boat", 300),
            ("", "6", "Outro Theme", 350),
        ],
    );
    files.push(library.tagged("f.flac", AudioFormat::Flac, &flac(900), &isrc));
    let want = [
        sure(0, "length"),
        sure(1, "title"),
        sure(2, "close-title"),
        sure(3, "moved-title"),
        clash(5, 4),
        sure(7, "isrc"),
    ];
    check_files(&library, &tracks, &files, &want);
    let file = [plain("7", 900)];
    check(&tracks, &file, &[waits(6, "number")]);
}

// ---- Criterion 4: the order, and numbers that cross ----

#[test]
fn two_files_with_crossed_numbers_both_wait() {
    let want = [against(1, 0), against(0, 1)];
    // A part of a disc, and a whole one.
    for secs in [&[200, 230, 400, 500][..], &[200, 230]] {
        let files = [plain("1", 230), plain("2", 200)];
        check(&disc(secs), &files, &want);
        let files = [("01 - Harbour", "", "", 230), ("02 - Lantern", "", "", 200)];
        check(&disc(secs), &files, &want);
        // One number in the tag and one in the name.
        let files = [("", "1", "", 230), ("02 - Lantern", "", "", 200)];
        check(&disc(secs), &files, &want);
    }
    // Beside a file that is right.
    let files = [plain("1", 230), plain("2", 200), plain("3", 400)];
    let want = [&want[..], &[sure(2, "length")]].concat();
    check(&disc(&[200, 230, 400]), &files, &want);
}

#[test]
fn a_ring_of_files_waits_in_every_order() {
    for (secs, files, want) in [
        (
            &[200, 230, 260][..],
            vec![plain("1", 230), plain("2", 260), plain("3", 200)],
            vec![against(1, 0), against(2, 1), against(0, 2)],
        ),
        (
            &[200, 220, 240, 260, 900],
            vec![
                plain("1", 220),
                plain("2", 240),
                plain("3", 260),
                plain("4", 200),
            ],
            vec![against(1, 0), against(2, 1), against(3, 2), against(0, 3)],
        ),
    ] {
        check(&disc(secs), &files, &want);
    }
}

// Each file has the length of the next track. The last one has no usable
// number, and it takes the track that the number of the first one says.
#[test]
fn a_track_that_goes_to_another_file_by_its_length_was_free() {
    let tracks = disc(&[200, 230, 260, 900]);
    for last in ["", "9"] {
        let files = [plain("1", 230), plain("2", 260), plain(last, 200)];
        let want = [against(1, 0), against(2, 1), moved(0)];
        check(&tracks, &files, &want);
    }
}

// Criterion 1 decides for each file of the two.
#[test]
fn crossed_numbers_do_not_wait_when_the_lengths_rule_them_out() {
    let files = [plain("1", 300), plain("2", 200)];
    check(&disc(&[200, 300, 500]), &files, &[moved(1), moved(0)]);
    // The first file is 63 seconds off track 1, the second one 60 off track 2.
    let files = [plain("1", 263), plain("2", 200)];
    check(&disc(&[200, 260, 500]), &files, &[moved(1), against(0, 1)]);
}

// ---- Criterion 5: the title ----

// The number says track 2, which is free and 30 seconds off.
#[test]
fn a_title_of_another_track_stays_the_reason() {
    for numbered in [200, 0] {
        let tracks = disc(&[100, numbered, 230, 400]);
        // morningtrain has 11 letter pairs, morningtraindub 14: 0.88.
        for title in ["Morning Train", "MORNING TRAIN (dub)"] {
            let files = [("", "1", "Morning Train", 100), ("", "2", title, 230)];
            check(&tracks, &files, &[sure(0, "length"), clash(2, 0)]);
        }
    }
}

#[test]
fn a_title_that_names_no_track_leaves_the_number() {
    for title in ["Nothing Alike", "Track 1", "Track 2", "Track 9", "Untitled"] {
        let file = ("", "2", title, 219);
        check(&reported(), &[file], &[against(0, 1)]);
    }
    // The titles of the release are placeholders too.
    let mut tracks = reported();
    for (n, track) in tracks.iter_mut().enumerate() {
        track.title = format!("Track {}", n + 1);
    }
    for title in ["Track 1", "Track 2", ""] {
        let file = ("", "2", title, 219);
        check(&tracks, &[file], &[against(0, 1)]);
    }
}

// morningtrains has 12 letter pairs: 0.85 is too near to 0.88, so the title of
// the third file does not name one of the two.
#[test]
fn a_close_title_without_a_lead_leaves_the_number() {
    let mut tracks = disc(&[100, 200, 360, 400, 600]);
    tracks[1].title = "Morning Trains".to_string();
    let files = [
        ("", "1", "Morning Train", 100),
        ("", "2", "Morning Trains", 200),
        ("", "3", "Morning Train (Dub)", 400),
    ];
    let want = [sure(0, "length"), sure(1, "length"), against(3, 2)];
    check(&tracks, &files, &want);
}

#[test]
fn a_title_of_a_free_track_still_makes_the_pair() {
    // The title and the length say one track, the number another one.
    let file = ("", "2", "Morning Train", 219);
    check(&reported(), &[file], &[sure(0, "moved-title")]);
    // The title and the number say one track.
    let file = ("", "2", "Copper Rain", 219);
    check(&reported(), &[file], &[sure(1, "title")]);
    // Crossed numbers with the titles of the lengths.
    let tracks = disc(&[200, 230, 400, 500]);
    let files = [
        ("", "1", "Copper Rain", 230),
        ("", "2", "Morning Train", 200),
    ];
    let want = [sure(1, "moved-title"), sure(0, "moved-title")];
    check(&tracks, &files, &want);
    // Crossed lengths with the titles of the numbers: a swap.
    let files = [
        ("", "1", "Morning Train", 230),
        ("", "2", "Copper Rain", 200),
    ];
    let swap = |own, other| {
        let tracks = [Some(other), Some(own), None];
        Some((own, "disagree".to_string(), true, tracks))
    };
    check(&tracks, &files, &[swap(0, 1), swap(1, 0)]);
}

// ---- Vinyl: the pair waited before ----

const SIDES: [&str; 4] = ["A1", "A2", "B1", "B2"];

#[test]
fn a_vinyl_pair_that_waits_names_the_track_of_the_number() {
    for (numbered, want) in [
        (200, against(2, 1)),
        (320, against(2, 1)),
        (0, against(2, 1)),
        (199, waits(2, "length-moved")),
        (321, waits(2, "length-moved")),
    ] {
        let tracks = listed(&SIDES, &[100, numbered, 260, 500]);
        for file in [plain("A2", 260), ("A2 - Harbour", "", "", 260)] {
            check(&tracks, &[file], std::slice::from_ref(&want));
        }
    }
}

#[test]
fn crossed_sides_both_name_the_track_of_the_number() {
    let tracks = listed(&SIDES, &[100, 230, 260, 500]);
    let files = [plain("A2", 260), plain("B1", 230)];
    check(&tracks, &files, &[against(2, 1), against(1, 2)]);
    // The whole record.
    let files = [&files[..], &[plain("A1", 100), plain("B2", 500)]].concat();
    let want = [
        against(2, 1),
        against(1, 2),
        sure(0, "length"),
        sure(3, "length"),
    ];
    check(&tracks, &files, &want);
}

#[test]
fn a_vinyl_pair_without_another_track_of_the_number_waits_as_before() {
    let tracks = listed(&SIDES, &[100, 230, 260, 500]);
    // No number, a side that is not there, and a number that is no side.
    for number in ["", "C1", "A3", "2"] {
        let file = plain(number, 260);
        check(&tracks, &[file], &[waits(2, "length-moved")]);
    }
    // Track A2 is taken.
    let files = [plain("A2", 260), ("", "C1", "Copper Rain", 240)];
    let want = [waits(2, "length-moved"), sure(1, "moved-title")];
    check(&tracks, &files, &want);
    // The title names a track that is taken.
    let files = [
        ("", "A1", "Morning Train", 100),
        ("", "A2", "Morning Train", 260),
    ];
    check(&tracks, &files, &[sure(0, "length"), clash(2, 0)]);
}

// ---- Several discs ----

const TWICE: [u64; 8] = [200, 230, 400, 500, 200, 230, 400, 500];

// Both files have number 2, each on its own disc.
#[test]
fn a_number_says_the_track_on_the_disc_of_the_file() {
    let per_disc = ["1-1", "1-2", "1-3", "1-4", "2-1", "2-2", "2-3", "2-4"];
    let want = [against(0, 1), against(4, 5)];
    for (positions, second) in [
        (AGAIN, "2"),
        (per_disc, "2"),
        ([""; 8], "2"),
        (THROUGH, "6"),
    ] {
        let tracks = two_discs(&positions, TWICE);
        let files = [("cd1/", "2", "", 200), ("cd2/", second, "", 200)];
        check(&tracks, &files, &want);
        let name = format!("cd2/0{second} - Lantern");
        let files = [("cd1/02 - Harbour", "", "", 200), (&*name, "", "", 200)];
        check(&tracks, &files, &want);
    }
}

#[test]
fn a_number_says_the_track_on_the_disc_of_the_tag() {
    let library = open();
    let file = |name: &str, disc: &str, number: &str, secs| {
        let tags = [
            (TagField::DiscNumber, disc),
            (TagField::TrackNumber, number),
        ];
        library.tagged(name, AudioFormat::Flac, &flac(secs), &tags)
    };
    let files = [
        file("a.flac", "1", "2", 200),
        file("b.flac", "2/2", "2", 200),
        file("c.flac", "2/2", "3", 400),
    ];
    let want = [against(0, 1), against(4, 5), sure(6, "length")];
    check_files(&library, &two_discs(&AGAIN, TWICE), &files, &want);
}

// Number 2 is a track of disc 1, also when the release counts through.
#[test]
fn a_number_of_the_other_disc_is_no_track_of_the_disc() {
    let files = [("cd1/", "1", "", 200), ("cd2/", "2", "", 200)];
    let want = [sure(0, "length"), moved(4)];
    check(&two_discs(&THROUGH, TWICE), &files, &want);
}

// "Evening Boat" is on disc 2, so it names no track of disc 1.
#[test]
fn a_title_of_the_other_disc_leaves_the_number() {
    let mut tracks = two_discs(&AGAIN, TWICE);
    tracks[3].title = "Slow Ferry".to_string();
    tracks[4].title = "Evening Boat".to_string();
    let files = [
        ("cd1/", "2", "Evening Boat", 200),
        ("cd2/", "1", "Evening Boat", 200),
    ];
    check(&tracks, &files, &[against(0, 1), sure(4, "length")]);
}

// No file has a known disc, so the release is one disc of eight tracks (#1063).
#[test]
fn a_number_says_a_track_of_a_release_that_counts_through() {
    let tracks = two_discs(&THROUGH, [200, 230, 260, 290, 320, 350, 380, 410]);
    let files = [plain("2", 200), plain("4", 320), plain("8", 380)];
    let want = [against(0, 1), against(4, 3), against(6, 7)];
    check(&tracks, &files, &want);
}

// ---- Criterion 6: a file whose disc is not known ----

#[test]
fn a_file_without_a_known_disc_waits_for_its_disc_only() {
    // The file of 450 seconds fits the last track. Tracks 3 and 4 of disc 1 and
    // track 3 of disc 2 are free and less than a minute off.
    let tracks = two_discs(&AGAIN, [100, 200, 400, 420, 150, 250, 410, 450]);
    for stray in [
        plain("3", 450),
        plain("4", 450),
        plain("2", 450),
        ("03 - Harbour", "", "", 450),
        ("cd3/", "3", "", 450),
    ] {
        let library = open();
        let known = [("cd1/", "1", "", 100), ("cd2/", "1", "", 150), stray];
        let files = write(&library, &known);
        for order in every_order(3) {
            let pairs = pair_in(&library, &tracks, &files, &order);
            for (pair, want) in pairs.iter().zip([sure(0, "length"), sure(4, "length")]) {
                assert_eq!(row(pair.as_ref().unwrap()), want, "{stray:?}");
            }
            let pair = pairs[2].as_ref().unwrap();
            assert_eq!((pair.track, &*pair.basis), (7, "length-moved"), "{stray:?}");
            assert!(pair.waits && pair.no_disc, "{stray:?}: {pair:?}");
            assert_eq!([pair.by_length, by_number(pair)], [None; 2], "{stray:?}");
        }
    }
}

// The number of the stray file does not repeat on a disc, and it takes no track.
#[test]
fn a_file_without_a_known_disc_does_not_change_the_others() {
    let known = [("cd1/", "2", "", 200), ("cd2/", "1", "", 230)];
    let want = [against(0, 1), against(5, 4), None];
    for number in ["", "1", "2"] {
        let files = [known[0], known[1], ("", number, "Nothing Alike", 900)];
        check(&two_discs(&AGAIN, TWICE), &files, &want);
    }
}

// ---- Any disc, whole or in part ----

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % n
    }

    fn shuffled(&mut self, mut list: Vec<usize>) -> Vec<usize> {
        for n in (1..list.len()).rev() {
            list.swap(n, self.below(n + 1));
        }
        list
    }
}

/// What the issue says about a pair by length at another position, from its
/// track and from the pairs that were made before it. `None`: the pairs do not
/// show if the track of the number was free, because a `disagree` is made both
/// before and by this rule.
fn by_the_issue(
    tracks: &[ImportTrackDto],
    specs: &[Spec<'_>],
    pairs: &[Option<PairDto>],
    file: usize,
) -> Option<Row> {
    let pair = pairs[file].as_ref().unwrap();
    let (_, number, _, secs) = specs[file];
    let alone = specs.iter().filter(|other| other.1 == number).count() == 1;
    let numbered = tracks.iter().position(|track| track.position == number);
    let Some(numbered) = numbered.filter(|&n| alone && n != pair.track) else {
        return Some(moved(pair.track));
    };
    let near = tracks[numbered]
        .duration_secs
        .is_none_or(|listed| listed.abs_diff(secs.into()) <= 60);
    let holder = pairs.iter().flatten().find(|pair| pair.track == numbered);
    let free = match holder.map(|pair| pair.basis.as_str()) {
        Some("disagree") => return None,
        None | Some("length-moved" | "number") => true,
        Some(_) => false,
    };
    Some(match near && free {
        true => against(pair.track, numbered),
        false => moved(pair.track),
    })
}

// Files with right, wrong, repeated and missing numbers, and wrong or missing
// lengths on the release. Half of the rounds have titles too.
#[test]
fn any_selection_waits_exactly_when_the_issue_says_so() {
    let mut random = Random(1069);
    let (mut waiting, mut silent) = (0, 0);
    for round in 0..240 {
        let real: Vec<usize> = random.shuffled((0..20).collect());
        let real: Vec<u64> = real[..8].iter().map(|n| 200 + 12 * *n as u64).collect();
        let stated: Vec<u64> = real
            .iter()
            .map(|secs| match random.below(8) {
                0 => 0,
                1 => secs - 40,
                2 => secs + 90,
                _ => *secs,
            })
            .collect();
        let tracks = disc(&stated);
        let count = 1 + round % 8;
        let own = random.shuffled((0..8).collect());
        let specs: Vec<Spec<'_>> = own[..count]
            .iter()
            .map(|&n| {
                let number = match random.below(6) {
                    0 => "",
                    1 | 2 => NUMBERS[n],
                    _ => NUMBERS[random.below(NUMBERS.len())],
                };
                let title = match random.below(6) {
                    _ if round % 2 == 0 => "",
                    0 | 1 => TITLES[n],
                    2 => TITLES[random.below(8)],
                    _ => "",
                };
                ("", number, title, real[n] as u32)
            })
            .collect();
        let library = open();
        let files = write(&library, &specs);
        for _ in 0..3 {
            let order = random.shuffled((0..count).collect());
            let pairs = pair_in(&library, &tracks, &files, &order);
            for (file, pair) in pairs.iter().enumerate() {
                let Some(pair) = pair else { continue };
                let context = format!("{:?}\n{specs:?}\n{stated:?}\n{order:?}", specs[file]);
                if pair.basis != "length-moved" {
                    assert_eq!(by_number(pair), None, "{context}");
                    continue;
                }
                let Some(want) = by_the_issue(&tracks, &specs, &pairs, file) else {
                    continue;
                };
                assert_eq!(row(pair), want, "{context}");
                match pair.waits {
                    true => waiting += 1,
                    false => silent += 1,
                }
            }
        }
    }
    // Both sides of the rule were really there.
    assert!(waiting > 50 && silent > 50, "{waiting} and {silent}");
}

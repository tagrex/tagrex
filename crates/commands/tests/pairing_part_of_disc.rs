//! #1065: Auto-match with a part of a disc, which is fewer files than tracks.
//! There the position of a file is the track with its number, not its place
//! among the selected files. For each selection a length at another position
//! waits when the title clearly names another track.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check". The similarities in the comments
//! are worked out by hand, as in `pairing_title_fits.rs`.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits, [by_length, by_title]) of a file.
type Row = Option<(usize, String, bool, [Option<usize>; 2])>;

/// A file: track number, folder in the album, title and length. "" is none.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), false, [None; 2]))
}

fn waits(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), true, [None; 2]))
}

/// The length and the title disagree, and the track of the length is offered.
fn clash(by_length: usize, by_title: usize) -> Row {
    let both = [Some(by_length), Some(by_title)];
    Some((by_length, "disagree".to_string(), true, both))
}

fn row(pair: &PairDto) -> (usize, String, bool, [Option<usize>; 2]) {
    // The bar shows one reason, and none here is about a shared title, several
    // files with one title or a length that is far off.
    assert!(!pair.same_title && !pair.length_far, "{pair:?}");
    assert!(!pair.same_file_title, "{pair:?}");
    let both = [pair.by_length, pair.by_title];
    (pair.track, pair.basis.clone(), pair.waits, both)
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("part-of-disc-{n}"))
}

/// Write the files. Their names (a, b, c) say nothing about a track.
fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    specs
        .iter()
        .zip('a'..)
        .map(|((number, folder, title, secs), name)| {
            std::fs::create_dir_all(library.dir.join(folder)).unwrap();
            let name = match *folder {
                "" => format!("{name}.flac"),
                _ => format!("{folder}/{name}.flac"),
            };
            library.flac(&name, *secs, number, title)
        })
        .collect()
}

/// Pair the files in `order`. The pairs come back in the order of `files`, and
/// no track goes to two of them (criterion 7).
fn pair_in(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    order: &[usize],
) -> Vec<Option<PairDto>> {
    let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
    let PairingDto { pairs, .. } = library.pair(&paths, tracks);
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

#[track_caller]
fn check_orders(
    tracks: &[ImportTrackDto],
    specs: &[Spec<'_>],
    want: &[Row],
    orders: &[Vec<usize>],
) {
    let library = open();
    let files = write(&library, specs);
    for order in orders {
        let pairs = pair_in(&library, tracks, &files, order);
        let rows: Vec<Row> = pairs.iter().map(|pair| pair.as_ref().map(row)).collect();
        assert_eq!(rows, want, "{specs:?} in the order {order:?}");
    }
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

/// The pairs of `specs`, which must be the same in every order of the files.
#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    check_orders(tracks, specs, want, &every_order(specs.len()));
}

/// The pairs of `specs` in the order given. For files that only their place in
/// the selection tells apart: without a number, or with the same one.
#[track_caller]
fn check_as_given(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    check_orders(tracks, specs, want, &[(0..specs.len()).collect()]);
}

/// Titles of which no two are close.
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

/// Tracks at these positions, with `TITLES` in turn. A length of 0 is unknown.
fn listed(positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    assert_eq!(positions.len(), secs.len());
    let tracks = positions.iter().zip(TITLES).zip(secs);
    tracks
        .map(|((position, title), secs)| track(position, title, *secs))
        .collect()
}

/// One disc, numbered from 1.
fn disc(secs: &[u64]) -> Vec<ImportTrackDto> {
    let numbers = ["1", "2", "3", "4", "5", "6", "7", "8"];
    listed(&numbers[..secs.len()], secs)
}

/// The same tracks with other titles.
fn titled(mut tracks: Vec<ImportTrackDto>, titles: &[&str]) -> Vec<ImportTrackDto> {
    assert_eq!(tracks.len(), titles.len());
    for (track, title) in tracks.iter_mut().zip(titles) {
        track.title = title.to_string();
    }
    tracks
}

/// Two discs that the release states, the first one of `first` tracks.
fn two_discs(first: usize, positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    let mut tracks = listed(positions, secs);
    for (n, listed) in tracks.iter_mut().enumerate() {
        listed.disc = Some(if n < first { 1 } else { 2 });
    }
    tracks
}

/// A file of one disc without a title.
fn plain(number: &str, secs: u32) -> Spec<'_> {
    (number, "", "", secs)
}

// ---- Criterion 1: the position is the track with the number ----

/// The disc of the issue. Track 4 is 2:51 and track 5 is 2:53.
fn reported() -> Vec<ImportTrackDto> {
    disc(&[200, 230, 260, 171, 173, 300, 330, 360])
}

#[test]
fn the_reported_part_of_a_disc_pairs_right_without_a_wait() {
    let want = [0, 1, 3, 4].map(|track| sure(track, "length"));
    let files = [
        ("1", "", "Morning Train", 200),
        ("2", "", "Copper Rain", 230),
        ("4", "", "Evening Boat", 171),
        ("5", "", "Outro Theme", 173),
    ];
    check(&reported(), &files, &want);
    // Without the titles nothing else would show a wrong pair.
    let files = [
        plain("1", 200),
        plain("02", 230),
        plain("4/8", 171),
        plain("05/08", 173),
    ];
    check(&reported(), &files, &want);
}

// All lengths fit each other, so only the position tells the tracks apart.
#[test]
fn a_part_with_nearly_equal_lengths_pairs_by_the_numbers() {
    let tracks = disc(&[100, 101, 102, 101, 100, 102]);
    for files in [
        vec![plain("6", 102)],
        vec![plain("3", 102), plain("5", 100)],
        vec![plain("2", 101), plain("4", 101), plain("6", 102)],
        vec![plain("2", 100), plain("3", 100), plain("6", 100)],
    ] {
        let want: Vec<Row> = files
            .iter()
            .map(|file| sure(file.0.parse::<usize>().unwrap() - 1, "length"))
            .collect();
        check(&tracks, &files, &want);
    }
}

#[test]
fn an_mp3_and_a_wav_pair_by_their_numbers() {
    let library = open();
    let number = |value| [(TagField::TrackNumber, value)];
    let files = [
        library.tagged("a.mp3", AudioFormat::Mp3, &mp3(20), &number("4/8")),
        library.tagged("b.wav", AudioFormat::Wav, &wav(21), &number("5")),
        library.tagged("c.flac", AudioFormat::Flac, &flac(21), &number("7")),
    ];
    let tracks = disc(&[20, 20, 20, 20, 21, 21, 21, 21]);
    let want = [3, 4, 6].map(|track| sure(track, "length"));
    for order in every_order(files.len()) {
        let pairs = pair_in(&library, &tracks, &files, &order);
        let rows: Vec<Row> = pairs.iter().map(|pair| pair.as_ref().map(row)).collect();
        assert_eq!(rows, want, "{order:?}");
    }
}

#[test]
fn a_length_at_the_number_fits_up_to_three_seconds_off() {
    let tracks = disc(&[100, 200, 300, 400]);
    for (secs, want) in [
        (297, sure(2, "length")),
        (303, sure(2, "length")),
        (296, waits(2, "number")),
        (304, waits(2, "number")),
    ] {
        check(&tracks, &[plain("3", secs)], &[want]);
    }
}

// Files that count from 2. One file fewer than tracks is a part of the disc:
// the first file is not at track 1 any more, and its length finds that track.
#[test]
fn a_part_of_a_disc_is_fewer_files_than_tracks() {
    let tracks = disc(&[100, 200, 300, 400]);
    let whole = [
        plain("2", 100),
        plain("3", 200),
        plain("4", 300),
        plain("5", 400),
    ];
    let place = [0, 1, 2, 3].map(|track| sure(track, "length"));
    check(&tracks, &whole, &place);
    let more = [&whole[..], &[plain("6", 900)]].concat();
    check(&tracks, &more, &[&place[..], &[None]].concat());
    let moved = [0, 1, 2].map(|track| sure(track, "length-moved"));
    check(&tracks, &whole[..3], &moved);
}

// The place of each file is a track of its length, and there is a second track
// of this length. So the place would make a silent pair, and the length alone
// makes none.
#[test]
fn a_number_that_names_no_track_gives_no_position() {
    let secs = [100, 200, 100, 200];
    // Not on the release.
    for number in ["9", "5", "12/12"] {
        check(
            &disc(&secs),
            &[plain(number, 100)],
            &[waits(0, "number")], // criterion 5: at its place
        );
    }
    // Another selected file has the number too.
    for second in ["1", "01/4"] {
        check_as_given(
            &disc(&secs),
            &[plain("1", 100), plain(second, 200)],
            &[waits(0, "number"), waits(1, "number")],
        );
    }
    // The numbers of the release start again.
    let again = [["1", "2", "1", "2"], ["1-1", "1-2", "2-1", "2-2"]];
    for positions in again {
        for tracks in [listed(&positions, &secs), two_discs(2, &positions, &secs)] {
            let want = [waits(0, "number"), waits(1, "number")];
            check(&tracks, &[plain("1", 100), plain("2", 200)], &want);
        }
    }
}

// The number 3 is on one track only, but the numbers start again, so it does
// not name this track.
#[test]
fn a_number_on_one_track_does_not_count_when_the_numbers_start_again() {
    let tracks = listed(&["1", "2", "1", "2", "3"], &[200, 300, 200, 300, 200]);
    check(&tracks, &[plain("3", 200)], &[waits(0, "number")]);
}

#[test]
fn a_file_without_a_position_still_pairs_by_its_length_or_title() {
    let tracks = disc(&[100, 200, 300, 400]);
    check(&tracks, &[plain("9", 300)], &[sure(2, "length-moved")]);
    let file = [("9", "", "Silver Lake", 330)];
    check(&tracks, &file, &[sure(2, "moved-title")]);
    let files = [
        ("2", "", "Silver Lake", 330),
        ("2", "", "Evening Boat", 430),
    ];
    let want = [sure(2, "moved-title"), sure(3, "moved-title")];
    check(&tracks, &files, &want);
}

// ---- Criterion 2: where the position counts ----

#[test]
fn a_title_is_at_the_position_by_the_number() {
    for secs in [0, 30] {
        let tracks = disc(&[100, 200, 300, 400, 500].map(|listed| listed * u64::from(secs > 0)));
        let near = |listed: u32| if secs > 0 { listed + secs } else { 0 };
        check(
            &tracks,
            &[
                ("3", "", "Silver Lake", near(300)),
                // copperrain has 9 letter pairs, copperraindub 12: 0.86.
                ("2", "", "Copper Rain (Dub)", near(200)),
                ("5", "", "Evening Boat", near(400)),
            ],
            &[
                sure(2, "title"),
                sure(1, "close-title"),
                sure(3, "moved-title"),
            ],
        );
    }
}

// The length fits the track at the place of the file, which is not its
// position. The title and the number agree.
#[test]
fn a_length_at_the_place_does_not_disagree_with_title_and_number() {
    let tracks = disc(&[100, 200, 300, 400, 150]);
    let file = [("5", "", "Outro Theme", 100)];
    check(&tracks, &file, &[sure(4, "title")]);
}

// "The pair waits as before", also when the length of the track of the title
// fits too.
#[test]
fn a_title_against_the_length_at_the_number_waits() {
    for fourth in [400, 303, 300, 0] {
        let tracks = disc(&[100, 200, 300, fourth, 500]);
        for title in ["Evening Boat", "Evening Boat (Dub)"] {
            // eveningboat has 10 letter pairs, eveningboatdub 13: 0.87.
            check(&tracks, &[("3", "", title, 300)], &[clash(2, 3)]);
        }
    }
}

#[test]
fn two_files_of_a_part_that_changed_places_stay_a_swap() {
    let library = open();
    let tracks = disc(&[100, 200, 300, 400, 500]);
    let files = write(
        &library,
        &[("3", "", "Silver Lake", 500), ("5", "", "Outro Theme", 300)],
    );
    for order in every_order(2) {
        let pairs = pair_in(&library, &tracks, &files, &order);
        for (pair, (own, other)) in pairs.iter().zip([(2, 4), (4, 2)]) {
            let pair = pair.as_ref().unwrap();
            let both = [Some(other), Some(own)];
            assert_eq!(row(pair), (own, "disagree".to_string(), true, both));
            assert!(pair.partner.is_some(), "{pair:?}");
        }
    }
}

// ---- Criterion 3: a file without a number ----

#[test]
fn a_file_without_a_number_keeps_its_place() {
    let tracks = disc(&[100, 101, 100, 101, 100]);
    let want = [0, 1, 2].map(|track| sure(track, "length"));
    let files = [plain("", 100), plain("", 101), plain("", 100)];
    check_as_given(&tracks, &files, &want);
    // An unrelated title says nothing.
    let file = [("", "", "Nothing Alike", 100)];
    check(&tracks, &file, &[sure(0, "length")]);
}

// The file is third, wherever it is in the selection. Its length fits three
// tracks.
#[test]
fn files_with_a_number_come_before_a_file_without_one() {
    let tracks = disc(&[100, 200, 300, 300, 300, 400]);
    for (one, two) in [(("1", 100), ("2", 200)), (("2", 200), ("6", 400))] {
        let files = [plain("", 300), plain(one.0, one.1), plain(two.0, two.1)];
        let at = |number: &str| number.parse::<usize>().unwrap() - 1;
        let want = [
            sure(2, "length"),
            sure(at(one.0), "length"),
            sure(at(two.0), "length"),
        ];
        check(&tracks, &files, &want);
    }
}

// Number 3 and the third place are one track. The file with the number has it,
// and the length of the other file fits one more track.
#[test]
fn a_number_comes_before_the_place_of_another_file() {
    let tracks = disc(&[100, 200, 300, 300, 500]);
    let files = [plain("", 300), plain("1", 100), plain("3", 300)];
    let want = [
        sure(3, "length-moved"),
        sure(0, "length"),
        sure(2, "length"),
    ];
    check(&tracks, &files, &want);
}

#[test]
fn the_title_decides_when_the_length_fits_both_tracks() {
    // The first track is at the place of the file.
    for (secs, listed, want) in [
        (100, [100, 200, 100, 400], sure(2, "moved-title")),
        (100, [103, 200, 97, 400], sure(2, "moved-title")),
        (100, [100, 200, 103, 400], sure(2, "moved-title")),
        // Only the length of the track at the place fits: as before.
        (100, [100, 200, 104, 400], clash(0, 2)),
        (100, [100, 200, 96, 400], clash(0, 2)),
        (100, [100, 200, 0, 400], clash(0, 2)),
        // Not at the place: the title makes the pair, as before.
        (100, [104, 200, 100, 400], sure(2, "moved-title")),
    ] {
        // silverlake has 9 letter pairs, silverlakedub 12: 0.86.
        for title in ["Silver Lake", "Silver Lake (Dub)"] {
            let file = [("", "", title, secs)];
            check(&disc(&listed), &file, std::slice::from_ref(&want));
        }
    }
}

// The second file has nothing, so it is offered the track at its place.
#[test]
fn the_title_decides_only_with_a_part_of_a_disc() {
    let files = [("", "", "Copper Rain", 101), plain("", 0)];
    // As many files as tracks, then one file fewer.
    let whole = [clash(0, 1), waits(1, "number")];
    check_as_given(&disc(&[100, 102]), &files, &whole);
    let part = [sure(1, "moved-title"), None];
    check_as_given(&disc(&[100, 102, 300]), &files, &part);
}

// Files without numbers in the wrong order, and one track is missing.
#[test]
fn a_part_without_numbers_in_any_order_pairs_by_the_titles() {
    let library = open();
    let tracks = disc(&[100, 101, 102, 101]);
    let files = write(
        &library,
        &[
            ("", "", "Copper Rain", 101),
            ("", "", "Silver Lake", 102),
            ("", "", "Evening Boat", 101),
        ],
    );
    for order in every_order(3) {
        let pairs = pair_in(&library, &tracks, &files, &order);
        let got: Vec<_> = pairs.iter().flatten().map(|p| (p.track, p.waits)).collect();
        assert_eq!(got, [(1, false), (2, false), (3, false)], "{order:?}");
    }
}

// Another file has the track of the title, so the title cannot decide, and the
// length at the place still disagrees with it.
#[test]
fn a_title_of_a_taken_track_against_the_length_at_the_place_waits() {
    let tracks = disc(&[300, 101, 102, 400]);
    let files = [("3", "", "Silver Lake", 102), ("", "", "Silver Lake", 101)];
    check(&tracks, &files, &[sure(2, "length"), clash(1, 2)]);
}

// ---- Criterion 4: a length at another position against the title ----

/// The first file has "Morning Train" by its length, and the second one, with
/// `title` and a length of `secs`, finds that track taken.
#[track_caller]
fn second_file(tracks: &[ImportTrackDto], number: &str, title: &str, secs: u32, want: Row) {
    let files = [("1", "", "Morning Train", 100), (number, "", title, secs)];
    check(tracks, &files, &[sure(0, "length"), want]);
}

#[test]
fn a_length_at_another_position_waits_when_the_title_names_a_taken_track() {
    let tracks = disc(&[100, 200, 300, 400]);
    for number in ["2", "4", "9", ""] {
        second_file(&tracks, number, "Morning Train", 300, clash(2, 0));
        // morningtrain has 11 letter pairs, morningtraindub 14: 0.88.
        second_file(&tracks, number, "MORNING TRAIN (dub)", 300, clash(2, 0));
    }
}

#[test]
fn a_length_against_the_title_fits_up_to_three_seconds_off() {
    let tracks = disc(&[100, 200, 300, 400]);
    for (secs, want) in [
        (297, clash(2, 0)),
        (303, clash(2, 0)),
        (296, waits(1, "number")),
        (304, waits(1, "number")),
    ] {
        second_file(&tracks, "2", "Morning Train", secs, want);
    }
}

#[test]
fn a_length_against_the_title_waits_also_for_a_whole_disc() {
    let tracks = disc(&[100, 200, 300]);
    let files = [
        ("1", "", "Morning Train", 100),
        ("2", "", "Morning Train", 300),
        plain("3", 0),
        plain("4", 0),
    ];
    let want = [sure(0, "length"), clash(2, 0), None, None];
    // As many files as tracks, and more.
    check(&tracks, &files[..3], &want[..3]);
    check(&tracks, &files, &want);
}

#[test]
fn a_length_at_another_position_does_not_wait_without_a_clear_title() {
    let tracks = disc(&[100, 200, 300, 400]);
    for title in ["", "Track 1", "Nothing Alike"] {
        second_file(&tracks, "2", title, 300, sure(2, "length-moved"));
    }
    // The title of the track that the length fits.
    second_file(&tracks, "2", "Silver Lake", 300, sure(2, "moved-title"));
}

// morningtrains has 12 letter pairs: 0.85 is too near to 0.88. Both tracks are
// taken, and the title says nothing.
#[test]
fn a_close_title_without_a_lead_does_not_hold_the_length_back() {
    let mut tracks = disc(&[100, 200, 300, 400, 500]);
    tracks[1].title = "Morning Trains".to_string();
    let files = [
        ("1", "", "Morning Train", 100),
        ("2", "", "Morning Trains", 200),
        ("3", "", "Morning Train (Dub)", 400),
    ];
    let want = [
        sure(0, "length"),
        sure(1, "length"),
        sure(3, "length-moved"),
    ];
    check(&tracks, &files, &want);
}

#[test]
fn a_length_of_two_free_tracks_makes_no_pair_against_the_title() {
    let tracks = disc(&[100, 200, 300, 300]);
    second_file(&tracks, "2", "Morning Train", 300, waits(1, "number"));
}

#[test]
fn a_length_against_the_title_names_both_tracks_on_vinyl_too() {
    let tracks = listed(&["A1", "A2", "B1", "B2"], &[100, 200, 300, 400]);
    let files = [
        ("A1", "", "Morning Train", 100),
        ("A2", "", "Morning Train", 300),
    ];
    check(&tracks, &files, &[sure(0, "length"), clash(2, 0)]);
}

// "Another track of the disc": a title of the other disc says nothing.
#[test]
fn only_a_title_of_the_same_disc_holds_the_length_back() {
    let positions = ["1", "2", "3", "1", "2", "3"];
    let tracks = two_discs(3, &positions, &[100, 200, 300, 100, 200, 300]);
    for (title, want) in [
        ("Evening Boat", sure(2, "length-moved")),
        ("Morning Train", clash(2, 0)),
    ] {
        let files = [
            ("1", "cd1", "Morning Train", 100),
            ("2", "cd1", title, 300),
            ("1", "cd2", "Evening Boat", 100),
        ];
        let want = [sure(0, "length"), want, sure(3, "length")];
        check(&tracks, &files, &want);
    }
}

/// Pair `part`, then the same files with others that have only a number, so
/// that there are as many files as tracks. The numbers are the places.
#[track_caller]
fn check_part_and_whole(
    tracks: &[ImportTrackDto],
    part: &[Spec<'_>],
    want: &[Row],
    rest: &[(&str, Row)],
) {
    assert!(part.len() < tracks.len() && part.len() + rest.len() == tracks.len());
    check(tracks, part, want);
    let mut files = part.to_vec();
    let mut all = want.to_vec();
    for (number, row) in rest {
        files.push(plain(number, 0));
        all.push(row.clone());
    }
    check(tracks, &files, &all);
}

// Two of the titles share 21 of 22 letter pairs: 0.95. Parts 3 and 4 are as
// close to the title of the last file, so only its length finds a free track.
#[test]
fn an_equal_title_holds_back_the_length_of_a_very_similar_one() {
    let tracks = titled(
        disc(&[100, 200, 300, 400]),
        &[
            "The Long Journey Home Part 2",
            "The Long Journey Home Part 3",
            "The Long Journey Home Part 4",
            "Evening Boat",
        ],
    );
    for title in [
        "The Long Journey Home Part 2",
        "the long journey home, part 2",
    ] {
        check_part_and_whole(
            &tracks,
            &[
                ("1", "", "The Long Journey Home Part 2", 100),
                ("4", "", title, 200),
            ],
            &[sure(0, "length"), clash(1, 0)],
            &[("2", None), ("3", waits(2, "number"))],
        );
    }
}

// Part 3 is the only free track with a similar title, so criterion 6 leaves the
// file to its length.
#[test]
fn an_equal_title_holds_back_the_length_of_the_only_similar_one() {
    let tracks = titled(
        disc(&[100, 200, 300, 400]),
        &[
            "The Long Journey Home Part 2",
            "Evening Boat",
            "The Long Journey Home Part 3",
            "Paper Moon",
        ],
    );
    let first = ("1", "", "The Long Journey Home Part 2", 100);
    for number in ["", "2", "4", "9"] {
        let second = (number, "", "The Long Journey Home Part 2", 300);
        check(&tracks, &[first, second], &[sure(0, "length"), clash(2, 0)]);
    }
}

// Both tracks with the title are taken. The third file is closest to the one of
// 300 seconds, which is the first or the second of them.
#[test]
fn a_shared_title_against_the_length_offers_the_closest_track() {
    for (group, closest) in [([100, 300], 2), ([300, 100], 0)] {
        let tracks = titled(
            disc(&[group[0], 200, group[1], 400, 500]),
            &[
                "Morning Train",
                "Evening Boat",
                "Morning Train",
                "Silver Lake",
                "Paper Moon",
            ],
        );
        // Equal, and close: 0.88 for both, as above.
        for title in ["Morning Train", "Morning Train (Dub)"] {
            check_part_and_whole(
                &tracks,
                &[
                    ("1", "", "Morning Train", group[0] as u32),
                    ("3", "", "Morning Train", group[1] as u32),
                    ("2", "", title, 500),
                ],
                &[sure(0, "length"), sure(2, "length"), clash(4, closest)],
                &[("4", waits(3, "number")), ("5", None)],
            );
        }
    }
}

// ---- Criterion 6: a copy does not get the next similar title ----

/// silverlakemixa and silverlakemixb share 12 of 13 letter pairs: 0.92. Their
/// lengths are less than a minute apart, so a wrong pair would not wait for that.
fn mixes() -> Vec<ImportTrackDto> {
    titled(
        disc(&[100, 200, 130, 400]),
        &[
            "Silver Lake (Mix A)",
            "Evening Boat",
            "Silver Lake (Mix B)",
            "Paper Moon",
        ],
    )
}

// The first file has its track by number and length, in both orders.
#[test]
fn a_copy_goes_on_after_the_title() {
    let first = ("1", "", "Silver Lake (Mix A)", 100);
    for (number, secs, want) in [
        // Nothing but the place, which is the second one.
        ("", 100, waits(1, "number")),
        ("", 0, waits(1, "number")),
        ("9", 100, waits(1, "number")),
        ("9", 0, waits(1, "number")),
        // The number of a track, also of the one with the similar title.
        ("4", 100, waits(3, "number")),
        ("3", 100, waits(2, "number")),
        // The length of the track with the similar title, and of another one.
        ("", 130, clash(2, 0)),
        ("9", 130, clash(2, 0)),
        ("3", 130, clash(2, 0)),
        ("9", 400, clash(3, 0)),
    ] {
        let copy = (number, "", "Silver Lake (Mix A)", secs);
        check(&mixes(), &[first, copy], &[sure(0, "length"), want]);
    }
}

// The number does not tell the two files apart, and the issue does not say
// which of them is the copy. The other one gets no track silently.
#[test]
fn two_copies_without_a_number_of_their_own_never_get_the_similar_title_silently() {
    let library = open();
    let title = "Silver Lake (Mix A)";
    for (one, two) in [("1", "1"), ("1", "01/4"), ("3", "3"), ("9", "9"), ("", "")] {
        for secs in [[100, 100], [100, 130], [100, 0], [0, 0]] {
            let specs = [(one, "", title, secs[0]), (two, "", title, secs[1])];
            let files = write(&library, &specs);
            for order in every_order(2) {
                let pairs = pair_in(&library, &mixes(), &files, &order);
                let found = pairs.iter().flatten();
                let silent: Vec<usize> = found.filter(|p| !p.waits).map(|p| p.track).collect();
                assert!(silent.iter().all(|&t| t == 0), "{specs:?}: {pairs:?}");
                let has_it = pairs.iter().flatten().any(|pair| pair.track == 0);
                assert!(has_it, "{specs:?}: {pairs:?}");
            }
        }
    }
}

// Without lengths both files have only the title. The number of the first one
// names the track.
#[test]
fn a_copy_without_lengths_never_gets_the_similar_title_silently() {
    let library = open();
    let mut tracks = mixes();
    tracks
        .iter_mut()
        .for_each(|track| track.duration_secs = None);
    let title = "Silver Lake (Mix A)";
    for number in ["", "9", "1"] {
        let files = write(&library, &[("1", "", title, 100), (number, "", title, 100)]);
        for order in every_order(2) {
            let pairs = pair_in(&library, &tracks, &files, &order);
            let found = pairs.iter().flatten();
            assert!(
                found.clone().all(|pair| pair.waits || pair.track == 0),
                "{number:?} in the order {order:?}: {pairs:?}"
            );
        }
    }
}

// The title is close, not equal: 26/27 = 0.96 to "Mix AA", which is taken, and
// 18/25 = 0.72 to the free "Silver Lake Jam".
fn close_mixes() -> Vec<ImportTrackDto> {
    titled(
        disc(&[100, 200, 130, 400]),
        &[
            "Silver Lake (Mix AA)",
            "Evening Boat",
            "Silver Lake Jam",
            "Paper Moon",
        ],
    )
}

#[test]
fn a_close_title_of_a_taken_track_does_not_get_the_next_one_silently() {
    let first = ("1", "", "Silver Lake (Mix AA)", 100);
    for number in ["", "9"] {
        let copy = (number, "", "Silver Lake (Mix A)", 100);
        let want = [sure(0, "length"), waits(1, "number")];
        check(&close_mixes(), &[first, copy], &want);
    }
}

// The other side: the track that the title names is free.
#[test]
fn a_title_of_a_free_track_still_pairs_silently_on_a_part() {
    // The other track with a similar title is taken.
    let other = ("3", "", "Silver Lake Jam", 130);
    for (number, basis) in [("1", "close-title"), ("9", "moved-title")] {
        let file = (number, "", "Silver Lake (Mix A)", 150);
        let want = [sure(2, "length"), sure(0, basis)];
        check(&close_mixes(), &[other, file], &want);
    }
    // An equal title, and the similar one is taken.
    let other = ("1", "", "Silver Lake (Mix A)", 100);
    for (number, basis) in [("3", "title"), ("9", "moved-title"), ("", "moved-title")] {
        let file = (number, "", "Silver Lake (Mix B)", 150);
        check(
            &mixes(),
            &[other, file],
            &[sure(0, "length"), sure(2, basis)],
        );
    }
    // No similar title at all: 0.86.
    let other = ("1", "", "Morning Train", 100);
    for (number, basis) in [
        ("3", "close-title"),
        ("9", "moved-title"),
        ("", "moved-title"),
    ] {
        let file = (number, "", "Silver Lake (Dub)", 330);
        let tracks = disc(&[100, 200, 300, 400]);
        check(
            &tracks,
            &[other, file],
            &[sure(0, "length"), sure(2, basis)],
        );
    }
}

/// Numbers of two files that give them no position on a disc of 4 tracks. A file
/// without a number is at track 1 or 2, which no length here fits.
const NO_POSITION: [[&str; 2]; 3] = [["", ""], ["3", "3"], ["21", "22"]];

fn claimed(third: &str, fourth: &str) -> Vec<ImportTrackDto> {
    let titles = ["Harbour", "Ember", third, fourth];
    titled(disc(&[100, 120, 200, 250]), &titles)
}

/// Both titles name track 3. The first file gets it without a wait in both
/// orders, and the other one gets no track silently.
#[track_caller]
fn the_first_one_gets_it(tracks: &[ImportTrackDto], files: [(&str, u32); 2]) {
    let library = open();
    for [one, two] in NO_POSITION {
        let [first, second] = files;
        let specs = [(one, "", first.0, first.1), (two, "", second.0, second.1)];
        let paths = write(&library, &specs);
        for order in every_order(2) {
            let pairs = pair_in(&library, tracks, &paths, &order);
            let won = pairs[0].as_ref().map(row);
            assert_eq!(won, sure(2, "moved-title"), "{specs:?}, {order:?}");
            let other = &pairs[1];
            assert!(
                other.as_ref().is_none_or(|pair| pair.waits),
                "{specs:?} in the order {order:?}: {other:?}"
            );
        }
    }
}

#[test]
fn the_closest_length_gets_the_track_that_two_equal_titles_name() {
    let title = "Silver Lake (Mix A)";
    let tracks = claimed(title, "Silver Lake (Mix B)");
    // The other file has the length of Mix B, which disagrees with its title.
    for [one, two] in NO_POSITION {
        let files = [(one, "", title, 250), (two, "", title, 200)];
        check(&tracks, &files, &[clash(3, 2), sure(2, "moved-title")]);
    }
    // No length fits: 10 and 20 seconds off, on either side.
    for (near, far) in [(190, 220), (210, 180), (210, 220), (190, 180)] {
        the_first_one_gets_it(&tracks, [(title, near), (title, far)]);
    }
}

#[test]
fn an_equal_title_gets_the_track_before_a_close_one_with_a_closer_length() {
    let tracks = claimed("Silver Lake", "Paper Moon");
    // 40 seconds off, against a length that fits and one that is 5 off.
    for secs in [200, 205] {
        let files = [("Silver Lake", 240), ("Silver Lake (Dub)", secs)];
        the_first_one_gets_it(&tracks, files);
    }
    // Two titles that are as close: the length decides.
    let files = [("Silver Lake (Dub)", 210), ("Silver Lake (Dub)", 240)];
    the_first_one_gets_it(&tracks, files);
}

/// The title of track 3 in `claimed_mixes`.
const MIX_A: &str = "Silver Lake (Mix A)";

/// The tracks of `claimed`, and the same without lengths.
fn claimed_mixes() -> [Vec<ImportTrackDto>; 2] {
    let tracks = claimed(MIX_A, "Silver Lake (Mix B)");
    let mut silent = tracks.clone();
    silent.iter_mut().for_each(|t| t.duration_secs = None);
    [tracks, silent]
}

/// Pair two files that name track 3 in both orders. The one that gets it, as
/// `winner` says for the order, must wait with `same_file_title` or not at all.
/// The other one gets no track silently, and not for this reason.
#[track_caller]
fn one_gets_it(
    tracks: &[ImportTrackDto],
    specs: [Spec<'_>; 2],
    winner: impl Fn(&[usize]) -> Option<usize>,
    waits: bool,
) {
    let library = open();
    let files = write(&library, &specs);
    for order in every_order(2) {
        let pairs = pair_in(&library, tracks, &files, &order);
        let context = format!("{specs:?} in the order {order:?}: {pairs:?}");
        let has_it = |i: &usize| pairs[*i].as_ref().is_some_and(|pair| pair.track == 2);
        let found = (0..2).find(has_it).expect(&context);
        assert!(winner(&order).is_none_or(|i| i == found), "{context}");
        let won = pairs[found].as_ref().unwrap();
        assert_eq!(
            (won.waits, won.same_file_title),
            (waits, waits),
            "{context}"
        );
        assert!(!won.same_title && !won.length_far, "{context}");
        if let Some(other) = &pairs[1 - found] {
            assert!(other.waits && !other.same_file_title, "{context}");
        }
    }
}

// The lengths are not known, or 5 seconds off on both sides.
#[test]
fn the_number_of_the_track_settles_two_equal_titles() {
    for tracks in claimed_mixes() {
        for number in ["1", "4", "9", ""] {
            for (own, other) in [(195, 205), (205, 195)] {
                let files = [("3", "", MIX_A, own), (number, "", MIX_A, other)];
                one_gets_it(&tracks, files, |_| Some(0), false);
            }
        }
    }
    // No file has a length, or only one has, and the release has none.
    let [_, silent] = claimed_mixes();
    for (own, other) in [(0, 0), (200, 0), (0, 200)] {
        let files = [("3", "", MIX_A, own), ("1", "", MIX_A, other)];
        one_gets_it(&silent, files, |_| Some(0), false);
    }
}

// The title comes first, then the length, and then the number.
#[test]
fn a_better_title_or_a_closer_length_comes_before_the_number() {
    let [tracks, silent] = claimed_mixes();
    let files = [("1", "", MIX_A, 190), ("3", "", MIX_A, 220)];
    one_gets_it(&tracks, files, |_| Some(0), false);
    // An equal title, and a close one with the number of the track.
    let tracks = titled(silent, &["Harbour", "Ember", "Silver Lake", "Paper Moon"]);
    let files = [
        ("1", "", "Silver Lake", 195),
        ("3", "", "Silver Lake (Dub)", 205),
    ];
    one_gets_it(&tracks, files, |_| Some(0), false);
}

/// Numbers of which none or both are that of track 3.
const UNSETTLED: [[&str; 2]; 6] = [
    ["", ""],
    ["3", "3"],
    ["3", "03/4"],
    ["9", "9"],
    ["21", "22"],
    ["1", "4"],
];

// "The first of these files in the list gets the track and waits."
#[test]
fn two_files_that_nothing_separates_wait_with_their_own_reason() {
    for [one, two] in UNSETTLED {
        for tracks in claimed_mixes() {
            let files = [(one, "", MIX_A, 195), (two, "", MIX_A, 205)];
            one_gets_it(&tracks, files, |order| Some(order[0]), true);
        }
        // Lengths that are not known are not the same length.
        let [_, silent] = claimed_mixes();
        for secs in [[0, 0], [200, 0]] {
            let files = [(one, "", MIX_A, secs[0]), (two, "", MIX_A, secs[1])];
            one_gets_it(&silent, files, |order| Some(order[0]), true);
        }
    }
}

#[test]
fn copies_of_the_same_length_do_not_wait() {
    let [tracks, silent] = claimed_mixes();
    for [one, two] in UNSETTLED {
        let check = |tracks: &[ImportTrackDto], secs: [u32; 2], waits: bool| {
            let files = [(one, "", MIX_A, secs[0]), (two, "", MIX_A, secs[1])];
            // The issue does not say which of two copies gets the track.
            let winner = |order: &[usize]| waits.then_some(order[0]);
            one_gets_it(tracks, files, winner, waits);
        };
        for (apart, waits) in [(0, false), (3, false), (4, true)] {
            check(&silent, [210, 210 + apart], waits);
        }
        // Equally far from the track of 200 seconds.
        for (secs, waits) in [([190, 190], false), ([199, 201], false), ([198, 202], true)] {
            check(&tracks, secs, waits);
        }
    }
}

// ---- `same_file_title` is false for every other reason ----

// `row` holds this for the pairs by number, on vinyl and for a disagreement.
#[test]
fn a_far_length_and_a_shared_title_do_not_say_same_file_title() {
    let library = open();
    let shared = titled(
        disc(&[0, 0, 200, 400]),
        &["Intro", "Intro", "Silver Lake", "Paper Moon"],
    );
    let files = write(
        &library,
        &[
            ("9", "", "Intro", 100),
            ("8", "", "Intro", 150),
            ("3", "", "Silver Lake", 261),
        ],
    );
    for order in every_order(3) {
        let pairs = pair_in(&library, &shared, &files, &order);
        let reasons: Vec<_> = pairs
            .iter()
            .flatten()
            .map(|p| (p.waits, p.same_title, p.length_far, p.same_file_title))
            .collect();
        let want = [
            (true, true, false, false),
            (true, true, false, false),
            (true, false, true, false),
        ];
        assert_eq!(reasons, want, "{order:?}: {pairs:?}");
    }
}

// As many files as tracks, and more: the same pairs as before.
#[test]
fn a_whole_disc_never_says_same_file_title() {
    let library = open();
    for tracks in claimed_mixes() {
        for [one, two] in [["", ""], ["3", "3"], ["3", "4"], ["9", "9"]] {
            let files = write(
                &library,
                &[
                    (one, "", MIX_A, 195),
                    (two, "", MIX_A, 205),
                    ("1", "", "Harbour", 100),
                    ("2", "", "Ember", 120),
                    ("5", "", "", 0),
                ],
            );
            for count in [4, 5] {
                for order in every_order(count) {
                    let pairs = pair_in(&library, &tracks, &files[..count], &order);
                    let said = pairs.iter().flatten().any(|pair| pair.same_file_title);
                    assert!(!said, "{one:?} {two:?} {order:?}: {pairs:?}");
                }
            }
        }
    }
}

#[test]
fn the_interface_gets_the_reason_as_same_file_title() {
    let library = open();
    let [tracks, _] = claimed_mixes();
    let files = write(&library, &[("", "", MIX_A, 195), ("", "", MIX_A, 205)]);
    let json = serde_json::to_value(library.pair(&files, &tracks)).unwrap();
    let (first, second) = (&json["pairs"][0], &json["pairs"][1]);
    assert_eq!(first["track"], 2, "{json}");
    assert_eq!(first["same_file_title"], true, "{json}");
    assert_eq!(second["same_file_title"], false, "{json}");
}

// "An equal title is clear here too": the length fits at the number, and the
// track with the title is free.
#[test]
fn an_equal_title_disagrees_with_a_very_similar_one_at_the_number() {
    let tracks = claimed("Silver Lake (Mix A)", "Silver Lake (Mix B)");
    let file = [("4", "", "Silver Lake (Mix A)", 250)];
    check(&tracks, &file, &[clash(3, 2)]);
}

// ---- Criterion 5: the last step ----

#[test]
fn a_file_with_only_a_number_is_offered_its_track() {
    let tracks = disc(&[100, 200, 300, 400, 500, 600]);
    let want = [waits(2, "number"), waits(4, "number")];
    check(&tracks, &[plain("3", 0), plain("05/6", 0)], &want);
    let files = [
        ("3", "", "Nothing Alike", 900),
        ("5", "", "Track 9", 950),
        ("6", "", "Golden Hour", 600),
    ];
    let want = [waits(2, "number"), waits(4, "number"), sure(5, "length")];
    check(&tracks, &files, &want);
}

#[test]
fn a_file_without_a_position_is_offered_the_free_track_at_its_place() {
    let tracks = disc(&[100, 200, 300, 400, 500]);
    // No number, and a number that names no track.
    for number in ["", "9"] {
        check(&tracks, &[plain(number, 0)], &[waits(0, "number")]);
        // Second, after the file with a lower number or with a number at all.
        let files = [plain("3", 0), plain(number, 0)];
        check(&tracks, &files, &[waits(2, "number"), waits(1, "number")]);
        // The track at its place is taken.
        let files = [plain("2", 0), plain(number, 0)];
        check(&tracks, &files, &[waits(1, "number"), None]);
        let files = [("3", "", "Copper Rain", 200), plain(number, 0)];
        check(&tracks, &files, &[sure(1, "moved-title"), None]);
    }
    // The same number twice.
    let files = [plain("4", 0), plain("4", 0)];
    let want = [waits(0, "number"), waits(1, "number")];
    check_as_given(&tracks, &files, &want);
}

// The track at the place of the first file stays free.
#[test]
fn a_file_whose_number_names_a_taken_track_gets_no_pair() {
    let tracks = disc(&[100, 200, 300, 400, 500]);
    for (number, title, secs, basis) in [
        ("5", "Silver Lake", 0, "moved-title"),
        ("5", "", 300, "length-moved"),
    ] {
        let files = [plain("3", 0), (number, "", title, secs)];
        check(&tracks, &files, &[None, sure(2, basis)]);
    }
}

// ---- Discs, records and two discs taken as one ----

/// Lengths that all fit each other: 4 tracks twice.
const NEAR: [u64; 8] = [100, 101, 102, 101, 102, 101, 100, 101];

#[test]
fn a_part_of_each_disc_pairs_by_the_numbers_in_its_folder() {
    let files = |second: [&'static str; 2]| {
        [
            ("2", "cd1", "", 101),
            ("4", "cd1", "", 101),
            (second[0], "cd2", "", 100),
            (second[1], "cd2", "", 101),
        ]
    };
    let want = [1, 3, 6, 7].map(|track| sure(track, "length"));
    // The release counts for each disc, or on from the disc before.
    for (positions, second) in [
        (["1", "2", "3", "4", "1", "2", "3", "4"], ["3", "4"]),
        (
            ["1-1", "1-2", "1-3", "1-4", "2-1", "2-2", "2-3", "2-4"],
            ["3", "4"],
        ),
        ([""; 8], ["3", "4"]),
        (["1", "2", "3", "4", "5", "6", "7", "8"], ["7", "8"]),
    ] {
        let tracks = two_discs(4, &positions, &NEAR);
        check(&tracks, &files(second), &want);
    }
}

// The files count from 2 on both discs. Disc 1 is whole, so its files keep
// their places; disc 2 has one more track.
#[test]
fn each_disc_is_a_part_or_whole_by_its_own_files() {
    let tracks = two_discs(2, &["1", "2", "1", "2", "3"], &[100, 102, 100, 102, 101]);
    let files = [
        ("2", "cd1", "", 100),
        ("3", "cd1", "", 102),
        ("2", "cd2", "", 100),
        ("3", "cd2", "", 102),
    ];
    let want = [0, 1, 3, 4].map(|track| sure(track, "length"));
    check(&tracks, &files, &want);
}

// With the extra file there are as many files as disc 1 has tracks, but it is
// not a file of disc 1.
#[test]
fn a_file_without_a_disc_does_not_make_the_disc_whole() {
    let positions = ["1", "2", "3", "1", "2"];
    let tracks = two_discs(3, &positions, &[100, 101, 102, 300, 400]);
    let files = [
        ("2", "cd1", "", 101),
        ("3", "cd1", "", 102),
        ("1", "", "Nothing Alike", 900),
    ];
    let want = [sure(1, "length"), sure(2, "length"), None];
    check(&tracks, &files, &want);
}

// No file has a known disc, so the release is one disc of 8 tracks, and four
// files of one disc are a part of it.
#[test]
fn a_disc_without_a_known_disc_is_a_part_of_the_release() {
    // The numbers run through both discs: they name the tracks.
    let through = ["1", "2", "3", "4", "5", "6", "7", "8"];
    let files = ["5", "6", "7", "8"];
    let files: Vec<Spec<'_>> = files
        .iter()
        .zip(&NEAR[4..])
        .map(|(number, secs)| plain(number, *secs as u32))
        .collect();
    let want = [4, 5, 6, 7].map(|track| sure(track, "length"));
    check(&two_discs(4, &through, &NEAR), &files, &want);
    // They start again: the second disc must not get the first one silently.
    let again = ["1", "2", "3", "4", "1", "2", "3", "4"];
    let files: Vec<Spec<'_>> = again[4..]
        .iter()
        .zip(&NEAR[4..])
        .map(|(number, secs)| plain(number, *secs as u32))
        .collect();
    let want = [0, 1, 2, 3].map(|track| waits(track, "number"));
    check(&two_discs(4, &again, &NEAR), &files, &want);
    // The titles find the right disc.
    let titled: Vec<Spec<'_>> = files
        .iter()
        .zip(&TITLES[4..])
        .map(|(file, title)| (file.0, "", *title, file.3))
        .collect();
    let want = [4, 5, 6, 7].map(|track| sure(track, "moved-title"));
    check(&two_discs(4, &again, &NEAR), &titled, &want);
}

#[test]
fn a_side_is_a_part_of_the_number() {
    let sides = ["A1", "A2", "B1", "B2"];
    let near = listed(&sides, &[100, 101, 102, 101]);
    // The files have the sides too.
    let files = [plain("A2", 101), plain("B1", 102)];
    let want = [sure(1, "length"), sure(2, "length")];
    check(&near, &files, &want);
    check(&near, &files[1..], &want[1..]);
    check(&near, &[plain("B2", 0)], &[waits(3, "number")]);
    // The files count through both sides: no number names a track.
    let files = [plain("3", 102), plain("4", 101)];
    let want = [waits(0, "number"), waits(1, "number")];
    check(&near, &files, &want);
    let apart = listed(&sides, &[100, 200, 300, 400]);
    let files = [plain("3", 300), plain("4", 400)];
    let want = [waits(2, "length-moved"), waits(3, "length-moved")];
    check(&apart, &files, &want);
    // The whole record keeps the places.
    let files = [
        plain("1", 100),
        plain("2", 101),
        plain("3", 102),
        plain("4", 101),
    ];
    let want = [0, 1, 2, 3].map(|track| sure(track, "length"));
    check(&near, &files, &want);
}

// ---- Shared titles (#1063) at the number ----

// "Does not wait, also when the length of another track with this title fits
// too", and also when that track is closer or at the place of the file.
#[test]
fn a_shared_title_with_a_length_that_fits_at_the_number_does_not_wait() {
    let mut tracks = disc(&[118, 500, 600, 700, 120, 119]);
    for n in [0, 4, 5] {
        tracks[n].title = "Intro".to_string();
    }
    for secs in [117, 118, 119, 120, 121] {
        for (number, found) in [("1", 0), ("5", 4), ("6", 5)] {
            let file = [(number, "", "Intro", secs)];
            check(&tracks, &file, &[sure(found, "length")]);
        }
        let files = [("5", "", "Intro", secs), ("6", "", "Intro", 118)];
        check(&tracks, &files, &[sure(4, "length"), sure(5, "length")]);
    }
}

// ---- Whole albums, parts of them, lengths up to 3 seconds off ----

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

    /// `count` of the 8 tracks, in any order.
    fn part(&mut self, count: usize) -> Vec<usize> {
        let mut part = self.shuffled((0..8).collect());
        part.truncate(count);
        part
    }

    /// Lengths near each other, so that most of them fit several tracks.
    fn lengths(&mut self) -> [u64; 8] {
        [0; 8].map(|_| 200 + self.below(12) as u64)
    }

    fn near(&mut self, secs: u64) -> u32 {
        secs as u32 + self.below(7) as u32 - 3
    }
}

const NUMBERS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];

/// The pairs of `specs`, files of the tracks `own`, in the order given and in
/// two other ones. No pair without a wait may be wrong.
#[track_caller]
fn never_silently_wrong(
    random: &mut Random,
    tracks: &[ImportTrackDto],
    own: &[usize],
    specs: &[Spec<'_>],
) -> Vec<Vec<Option<PairDto>>> {
    let library = open();
    let files = write(&library, specs);
    let lengths: Vec<_> = tracks.iter().map(|track| track.duration_secs).collect();
    let mut all = Vec::new();
    for turn in 0..3 {
        let mut order: Vec<usize> = (0..own.len()).collect();
        if turn > 0 {
            order = random.shuffled(order);
        }
        let pairs = pair_in(&library, tracks, &files, &order);
        for (pair, own) in pairs.iter().zip(own) {
            assert!(
                pair.as_ref()
                    .is_none_or(|pair| pair.waits || pair.track == *own),
                "the file of track {own} got {pair:?}\n{specs:?} in the order {order:?}\n\
                 lengths of the release: {lengths:?}"
            );
        }
        all.push(pairs);
    }
    all
}

#[track_caller]
fn all_right(all: &[Vec<Option<PairDto>>], own: &[usize], basis: Option<&str>) {
    for pairs in all {
        for (pair, own) in pairs.iter().zip(own) {
            let pair = pair.as_ref().expect("a pair for each file");
            assert_eq!((pair.track, pair.waits), (*own, false), "{pairs:?}");
            assert!(basis.is_none_or(|basis| pair.basis == basis), "{pairs:?}");
        }
    }
}

// Some files have a title and some do not.
#[test]
fn any_part_of_a_numbered_disc_pairs_by_number_and_length() {
    let mut random = Random(1065);
    for round in 0..60 {
        let secs = random.lengths();
        let own = random.part(1 + round % 7);
        let specs: Vec<Spec<'_>> = own
            .iter()
            .map(|&n| {
                let title = ["", TITLES[n]][random.below(2)];
                (NUMBERS[n], "", title, random.near(secs[n]))
            })
            .collect();
        let all = never_silently_wrong(&mut random, &disc(&secs), &own, &specs);
        all_right(&all, &own, Some("length"));
    }
}

#[test]
fn any_titled_part_of_a_disc_with_missing_numbers_pairs_right() {
    let mut random = Random(10_651);
    for round in 0..60 {
        let secs = random.lengths();
        let own = random.part(1 + round % 7);
        let specs: Vec<Spec<'_>> = own
            .iter()
            .map(|&n| {
                let number = ["", NUMBERS[n]][random.below(2)];
                (number, "", TITLES[n], random.near(secs[n]))
            })
            .collect();
        let all = never_silently_wrong(&mut random, &disc(&secs), &own, &specs);
        all_right(&all, &own, None);
    }
}

// Also the whole disc (criterion 4), and lengths that are apart.
#[test]
fn wrong_numbers_make_no_silent_wrong_pair() {
    let mut random = Random(10_652);
    for round in 0..120 {
        let mut secs = random.lengths();
        if round % 2 == 1 {
            // Groups of tracks with one length.
            secs = secs.map(|secs| 200 + 10 * (secs % 4));
        }
        let own = random.part(2 + round % 7);
        let specs: Vec<Spec<'_>> = own
            .iter()
            .map(|&n| {
                let number = match random.below(4) {
                    0 => "",
                    _ => NUMBERS[random.below(NUMBERS.len())],
                };
                (number, "", TITLES[n], random.near(secs[n]))
            })
            .collect();
        never_silently_wrong(&mut random, &disc(&secs), &own, &specs);
    }
}

// Eight mixes of one song, wrong numbers, and copies. A file whose own track is
// taken must not get another mix without a wait.
#[test]
fn parts_with_similar_titles_and_copies_have_no_silent_wrong_pair() {
    const MIXES: [&str; 8] = [
        "Silver Lake (Mix A)",
        "Silver Lake (Mix B)",
        "Silver Lake (Mix C)",
        "Silver Lake (Mix D)",
        "Silver Lake (Dub E)",
        "Silver Lake (Dub F)",
        "Silver Lake (Dub G)",
        "Evening Boat",
    ];
    let mut random = Random(10_654);
    for round in 0..120 {
        let mut secs = random.lengths();
        if round % 2 == 1 {
            secs = secs.map(|secs| 200 + 10 * (secs % 4));
        }
        let mut own = random.part(1 + round % 5);
        // One or two copies: 7 files at most.
        for _ in 0..1 + random.below(2) {
            own.push(own[random.below(own.len())]);
        }
        let specs: Vec<Spec<'_>> = own
            .iter()
            .map(|&n| {
                let number = match random.below(4) {
                    0 => "",
                    1 => NUMBERS[random.below(NUMBERS.len())],
                    _ => NUMBERS[n],
                };
                (number, "", MIXES[n], random.near(secs[n]))
            })
            .collect();
        let tracks = titled(disc(&secs), &MIXES);
        never_silently_wrong(&mut random, &tracks, &own, &specs);
    }
}

/// Two discs of four tracks, or two sides of a record: the positions, if the
/// release states the disc, the files (number, folder), and if each number
/// names the track of the file.
type Way = (
    [&'static str; 8],
    bool,
    [(&'static str, &'static str); 8],
    bool,
);

fn ways() -> Vec<Way> {
    let through = ["1", "2", "3", "4", "5", "6", "7", "8"];
    let again = ["1", "2", "3", "4", "1", "2", "3", "4"];
    let per_disc = ["1-1", "1-2", "1-3", "1-4", "2-1", "2-2", "2-3", "2-4"];
    let sides = ["A1", "A2", "A3", "A4", "B1", "B2", "B3", "B4"];
    let loose = |numbers: [&'static str; 8]| numbers.map(|number| (number, ""));
    let folders = |numbers: [&'static str; 8]| {
        let mut files = numbers.map(|number| (number, "cd1"));
        files[4..].iter_mut().for_each(|file| file.1 = "cd2");
        files
    };
    vec![
        (through, true, loose(through), true),
        (through, true, folders(through), true),
        (again, true, folders(again), true),
        (per_disc, true, folders(again), true),
        (sides, false, loose(sides), true),
        // Two discs taken as one, or numbered in another way than the files.
        (again, false, loose(again), false),
        (per_disc, true, loose(again), false),
        (per_disc, false, loose(through), false),
        (again, true, folders(through), false),
        (through, true, folders(again), false),
        (sides, false, loose(through), false),
    ]
}

#[test]
fn any_part_of_two_discs_or_sides_has_no_silent_wrong_pair() {
    let mut random = Random(10_653);
    for (positions, stated, numbers, right) in ways() {
        for round in 0..14 {
            let secs = random.lengths();
            let tracks = match stated {
                true => two_discs(4, &positions, &secs),
                false => listed(&positions, &secs),
            };
            let own = random.part(1 + round % 7);
            // A right number needs no title.
            let titled = !right || round % 2 == 0;
            let specs: Vec<Spec<'_>> = own
                .iter()
                .map(|&n| {
                    let (number, folder) = numbers[n];
                    let title = if titled { TITLES[n] } else { "" };
                    (number, folder, title, random.near(secs[n]))
                })
                .collect();
            let all = never_silently_wrong(&mut random, &tracks, &own, &specs);
            if right {
                all_right(&all, &own, Some("length"));
            }
        }
    }
}

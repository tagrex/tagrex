//! #1063: a title that several tracks of a disc share does not say which of
//! them a file is, and a title that fits while the length is far off is
//! probably another recording. The length settles the first where it can;
//! everything else waits for the user and says why.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check". The similarities in the comments
//! are worked out by hand, as in `pairing_title_fits.rs`. Each case is paired
//! with its files in every order.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, state) of a file. The state is one of the four below.
type Row = Option<(usize, String, &'static str)>;

const SURE: &str = "does not wait";
const SAME: &str = "waits: several tracks have this title";
const FAR: &str = "waits: the length is far off";
const WAITS: &str = "waits for another reason";

fn state(pair: &PairDto) -> &'static str {
    match (pair.waits, pair.same_title, pair.length_far) {
        (false, false, false) => SURE,
        (true, true, false) => SAME,
        (true, false, true) => FAR,
        (true, false, false) => WAITS,
        _ => panic!("at most one reason, and only on a pair that waits: {pair:?}"),
    }
}

fn row(pairing: &PairingDto, file: usize) -> Row {
    pairing.pairs[file]
        .as_ref()
        .map(|pair| (pair.track, pair.basis.clone(), state(pair)))
}

fn is(track: usize, basis: &str, state: &'static str) -> Row {
    Some((track, basis.to_string(), state))
}

/// A library with a folder of its own: the tests run at the same time, and two
/// of them can use one name.
fn open(name: &str) -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("same-title-{n}-{name}"))
}

/// Every order of `n` files, the given one first.
fn orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for shorter in orders(n - 1) {
        for place in (0..n).rev() {
            let mut order = shorter.clone();
            order.insert(place, n - 1);
            all.push(order);
        }
    }
    all
}

/// The rows of `files`, which must be the same in every order of the files. No
/// track goes to two of them.
fn in_every_order(library: &Library, tracks: &[ImportTrackDto], files: &[PathBuf]) -> Vec<Row> {
    in_every_order_but(library, tracks, files, &vec![false; files.len()])
}

/// The same, for files of which some are `placed`: without a number of their
/// own. The order given is their place on the disc, and the place decides if a
/// title is "moved", so every title pair of such a file is `title` here.
fn in_every_order_but(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    placed: &[bool],
) -> Vec<Row> {
    let mut first: Option<Vec<Row>> = None;
    for order in orders(files.len()) {
        let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
        let pairing = library.pair(&paths, tracks);
        let mut rows = vec![None; files.len()];
        for (place, &i) in order.iter().enumerate() {
            rows[i] = row(&pairing, place).map(|(track, basis, state)| match basis.as_str() {
                "moved-title" | "close-title" if placed[i] => (track, "title".to_string(), state),
                _ => (track, basis, state),
            });
        }
        let mut taken: Vec<usize> = rows.iter().flatten().map(|row| row.0).collect();
        taken.sort_unstable();
        assert!(
            taken.windows(2).all(|two| two[0] != two[1]),
            "a track for two files in the order {order:?}: {rows:?}"
        );
        match &first {
            Some(first) => assert_eq!(&rows, first, "the files in the order {order:?}"),
            None => first = Some(rows),
        }
    }
    first.unwrap()
}

/// A file: its folder in the album ("" for none), title and length.
type Spec<'a> = (&'a str, &'a str, u32);

/// Write the files. Their track numbers count up in the order given, so a file
/// is at the position that its place in the list (on its disc) says.
fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    specs
        .iter()
        .enumerate()
        .map(|(n, (folder, title, secs))| {
            std::fs::create_dir_all(library.dir.join(folder)).unwrap();
            let number = (n + 1).to_string();
            let name = match *folder {
                "" => format!("{number}.flac"),
                _ => format!("{folder}/{number}.flac"),
            };
            library.flac(&name, *secs, &number, title)
        })
        .collect()
}

fn rows(name: &str, tracks: &[ImportTrackDto], specs: &[Spec<'_>]) -> Vec<Row> {
    let library = open(name);
    let files = write(&library, specs);
    in_every_order(&library, tracks, &files)
}

/// Pair the files in every order and compare all rows.
#[track_caller]
fn check(name: &str, tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    assert_eq!(rows(name, tracks, specs), want, "{specs:?}");
}

fn release(list: &[(&str, u64)]) -> Vec<ImportTrackDto> {
    list.iter()
        .enumerate()
        .map(|(n, (title, secs))| track(&(n + 1).to_string(), title, *secs))
        .collect()
}

/// Four tracks with their own titles and lengths that nothing else here has.
const OTHERS: [(&str, u64); 4] = [
    ("Evening Boat", 500),
    ("Silver Lake", 600),
    ("Paper Moon", 700),
    ("Golden Hour", 800),
];

/// `group` first: file 1 is at the position of its first track, and so on.
fn at_position(group: &[(&str, u64)]) -> Vec<ImportTrackDto> {
    release(&[group, &OTHERS].concat())
}

/// `OTHERS` first: files 1 to 4 are not at the position of a track of `group`.
fn elsewhere(group: &[(&str, u64)]) -> Vec<ImportTrackDto> {
    release(&[&OTHERS, group].concat())
}

/// The index of the first track of the group in `elsewhere`.
const G: usize = OTHERS.len();

/// Tracks "Intro" of these lengths; 0 is not known.
fn intros<const N: usize>(secs: [u64; N]) -> [(&'static str, u64); N] {
    secs.map(|secs| ("Intro", secs))
}

fn intro(secs: u32) -> Spec<'static> {
    ("", "Intro", secs)
}

/// The file of the last of `OTHERS`. In front of another file it moves that
/// one to the next position, and pairs by its own title.
const MOVER: Spec<'static> = ("", "Golden Hour", 800);

// ---- Rule 1: one free track fits by its length ----

#[test]
fn the_reported_file_gets_the_track_of_its_length() {
    let tracks = release(&[
        ("Intro", 45),
        ("Evening Boat", 200),
        ("Silver Lake", 210),
        ("Paper Moon", 220),
        ("Intro", 120),
    ]);
    check(
        "reported",
        &tracks,
        &[intro(120)],
        &[is(4, "moved-title", SURE)],
    );
    // The whole folder, the numbers of the two files crossed.
    check(
        "reported-all",
        &tracks,
        &[
            intro(120),
            ("", "Evening Boat", 200),
            ("", "Silver Lake", 210),
            ("", "Paper Moon", 220),
            intro(45),
        ],
        &[
            is(4, "moved-title", SURE),
            is(1, "length", SURE),
            is(2, "length", SURE),
            is(3, "length", SURE),
            is(0, "moved-title", SURE),
        ],
    );
}

#[test]
fn a_length_fits_up_to_three_seconds_off() {
    let tracks = elsewhere(&intros([100, 300]));
    for (secs, state) in [(297, SURE), (303, SURE), (296, SAME), (304, SAME)] {
        let want = [is(G + 1, "moved-title", state)];
        check("three-seconds", &tracks, &[intro(secs)], &want);
    }
}

#[test]
fn two_free_tracks_that_fit_do_not_settle_it() {
    // 102 is 2 and 1 off, then 2 off both.
    for (secs, found) in [([100, 103], G + 1), ([100, 104], G)] {
        let want = [is(found, "moved-title", SAME)];
        check("two-fit", &elsewhere(&intros(secs)), &[intro(102)], &want);
    }
}

// 43 fits only the track of 45. 46 fits both, until that one is taken.
#[test]
fn a_track_taken_by_its_length_settles_the_other_file() {
    check(
        "cascade",
        &elsewhere(&intros([45, 48])),
        &[intro(46), intro(43)],
        &[is(G + 1, "moved-title", SURE), is(G, "moved-title", SURE)],
    );
}

#[test]
fn a_track_taken_at_its_position_settles_the_other_file() {
    // The third file fits both tracks; the first file has one of them.
    check(
        "taken-at-position",
        &at_position(&intros([100, 102])),
        &[intro(100), MOVER, intro(101)],
        &[
            is(0, "length", SURE),
            is(5, "moved-title", SURE),
            is(1, "moved-title", SURE),
        ],
    );
}

// The second file has no length and takes the track at its position. Then one
// free track is left that fits the first file.
#[test]
fn a_track_taken_by_rule_two_settles_the_other_file() {
    let tracks = release(&[("Evening Boat", 500), ("Intro", 100), ("Intro", 102)]);
    let want = [is(2, "moved-title", SURE), is(1, "title", SURE)];
    check("rule-two-settles", &tracks, &[intro(100), intro(0)], &want);
}

/// Every file waits because of the shared title, each with its own track.
#[track_caller]
fn all_wait(rows: &[Row]) {
    let mut taken = Vec::new();
    for row in rows {
        let (track, basis, state) = row.as_ref().expect("a track for each file");
        assert_eq!((basis.as_str(), *state), ("moved-title", SAME), "{rows:?}");
        assert!(!taken.contains(track), "{rows:?}");
        taken.push(*track);
    }
}

// Which of the two files gets the track they claim is not stated, only that
// their order does not decide it. 44 and 46 are both 1 second off.
#[test]
fn two_files_that_claim_one_track_both_wait() {
    for (one, two) in [(45, 46), (44, 46), (48, 45)] {
        let tracks = elsewhere(&intros([45, 120]));
        let rows = rows("claims", &tracks, &[intro(one), intro(two)]);
        all_wait(&rows);
    }
}

// The other track with the title is taken, so one of the two files finds none.
#[test]
fn two_files_that_claim_the_last_free_track_are_never_silent() {
    let tracks = release(&[
        ("Evening Boat", 500),
        ("Silver Lake", 600),
        ("Golden Hour", 800),
        ("Intro", 120),
        ("Intro", 45),
    ]);
    let rows = rows(
        "claims-last",
        &tracks,
        &[intro(44), intro(46), MOVER, intro(120)],
    );
    assert_eq!(rows[2..], [is(2, "length", SURE), is(3, "length", SURE)]);
    let claimants = &rows[..2];
    assert!(
        claimants.iter().flatten().all(|row| row.2 != SURE),
        "{claimants:?}"
    );
    let got = |row: &&Row| **row == is(4, "moved-title", SAME);
    assert_eq!(claimants.iter().filter(got).count(), 1, "{claimants:?}");
}

// Files 2 and 3 claim the track of 45 by their lengths. File 1 is at the
// position of that track and nothing contradicts it, but it waits too.
#[test]
fn a_claimed_track_does_not_go_silently_to_the_file_at_its_position() {
    for secs in [0, 60] {
        let rows = rows(
            "claimed-position",
            &at_position(&intros([45, 120, 200])),
            &[intro(secs), intro(44), intro(46)],
        );
        let mut taken: Vec<usize> = rows.iter().flatten().map(|row| row.0).collect();
        taken.sort_unstable();
        assert_eq!(taken, [0, 1, 2], "{rows:?}");
        assert!(rows.iter().flatten().all(|row| row.2 == SAME), "{rows:?}");
    }
}

// 43 and 42 claim the track of 45. 50 takes the track of 48, and then the
// claimed track is the only one that fits 47: still not without a wait.
#[test]
fn a_claimed_track_does_not_go_silently_to_a_third_file_by_its_length() {
    let rows = rows(
        "claimed-length",
        &elsewhere(&intros([45, 48, 200, 300])),
        &[intro(43), intro(42), intro(47), intro(50)],
    );
    assert_eq!(rows[3], is(G + 1, "moved-title", SURE));
    all_wait(&rows[..3]);
}

// The length fits track 2 and the number says track 1. The number counts as
// long as the length does not rule its track out.
#[test]
fn a_length_against_the_number_waits_up_to_sixty_seconds() {
    for (first, state) in [
        (290, SAME),
        (240, SAME),
        (239, SURE),
        (360, SAME),
        (361, SURE),
        (0, SAME),
    ] {
        let tracks = at_position(&intros([first, 300]));
        let want = [is(1, "moved-title", state)];
        check("against-number", &tracks, &[intro(300)], &want);
    }
}

// Files 1 and 2 have each other's number. A pair that waits settles nothing for
// the other file, so both wait.
#[test]
fn crossed_numbers_are_silent_only_when_the_lengths_rule_them_out() {
    for (first, state) in [(240, SAME), (239, SURE)] {
        check(
            "crossed",
            &at_position(&intros([u64::from(first), 300])),
            &[intro(300), intro(first)],
            &[is(1, "moved-title", state), is(0, "moved-title", state)],
        );
    }
}

// The length of file 1 fits track 3, but its number says track 1, 40 seconds
// off. File 3 has the number and the length of track 3.
#[test]
fn a_file_against_its_number_does_not_hold_back_the_file_with_the_number() {
    let tracks = release(&[("Intro", 100), ("Evening Boat", 300), ("Intro", 140)]);
    let (first, third) = (("1", "", "Intro", 140), ("3", "", "Intro", 141));
    let want = [(0, SAME), (2, SURE)];
    check_numbered("not-held-back", &tracks, &[first, third], &want);
    // The same with the whole disc.
    let files = [first, ("2", "", "Evening Boat", 300), third];
    let want = [(0, SAME), (1, SURE), (2, SURE)];
    check_numbered("not-held-back", &tracks, &files, &want);
}

// ---- Rule 2: the track at the position of the file ----

// Without lengths on one side or on both, each file keeps its own position.
#[test]
fn without_lengths_the_position_decides() {
    for (listed, secs) in [(0, 0), (0, 200), (200, 0)] {
        let tracks = release(&[
            ("Interlude", listed),
            ("Evening Boat", 500),
            ("Interlude", listed),
            ("Silver Lake", 600),
            ("Interlude", listed),
        ]);
        let interlude = ("", "Interlude", secs);
        check(
            "no-lengths",
            &tracks,
            &[
                interlude,
                ("", "Evening Boat", 500),
                interlude,
                ("", "Silver Lake", 600),
                interlude,
            ],
            &[
                is(0, "title", SURE),
                is(1, "length", SURE),
                is(2, "title", SURE),
                is(3, "length", SURE),
                is(4, "title", SURE),
            ],
        );
    }
}

#[test]
fn sixty_seconds_off_at_the_position_do_not_contradict_it() {
    for (group, secs, state) in [
        ([100, 300], 160, SURE),
        ([100, 300], 161, SAME),
        ([200, 500], 140, SURE),
        ([200, 500], 139, SAME),
    ] {
        // More than 60 seconds off waits too, and still says "same title".
        let want = [is(0, "title", state)];
        check("sixty", &at_position(&intros(group)), &[intro(secs)], &want);
    }
}

#[test]
fn a_closer_free_track_contradicts_the_position() {
    for (group, secs, want) in [
        ([100, 200], 149, is(0, "title", SURE)), // 49 and 51 off
        ([100, 200], 150, is(0, "title", SURE)), // as close, not closer
        ([100, 200], 151, is(1, "moved-title", SAME)), // 51 and 49 off
    ] {
        check(
            "closer",
            &at_position(&intros(group)),
            &[intro(secs)],
            &[want],
        );
    }
}

#[test]
fn a_closer_track_that_is_taken_contradicts_the_position() {
    // The first file is 20 seconds off its position.
    for (other, state) in [(130, SAME), (140, SURE), (150, SURE)] {
        check(
            "closer-taken",
            &at_position(&intros([100, u64::from(other)])),
            &[intro(120), intro(other)],
            &[is(0, "title", state), is(1, "length", SURE)],
        );
    }
}

#[test]
fn an_unknown_length_at_the_position_is_contradicted_by_a_length_that_fits() {
    let tracks = at_position(&intros([0, 120]));
    // The other track is free: it fits and is offered, or it says nothing.
    check(
        "unknown-free",
        &tracks,
        &[intro(123)],
        &[is(1, "moved-title", SAME)],
    );
    check(
        "unknown-free",
        &tracks,
        &[intro(124)],
        &[is(0, "title", SURE)],
    );
    // The other track is taken.
    for (secs, state) in [(123, SAME), (124, SURE)] {
        let want = [is(0, "title", state), is(1, "length", SURE)];
        check("unknown-taken", &tracks, &[intro(secs), intro(120)], &want);
    }
    // Two other tracks fit.
    let tracks = at_position(&intros([0, 122, 120]));
    check(
        "unknown-two",
        &tracks,
        &[intro(120)],
        &[is(2, "moved-title", SAME)],
    );
}

// By its position the first file would keep track 1, but the length of the
// second file is the stronger evidence for it.
#[test]
fn a_length_that_fits_comes_before_the_position_of_another_file() {
    check(
        "one-before-two",
        &at_position(&intros([100, 300])),
        &[intro(0), intro(100)],
        &[is(1, "moved-title", SAME), is(0, "moved-title", SURE)],
    );
}

// The first file has no evidence at all and could get either track. It must
// not take the one at the position of the second file.
#[test]
fn a_guess_does_not_take_the_track_at_the_position_of_another_file() {
    let tracks = release(&[("Evening Boat", 500), ("Intro", 0), ("Intro", 0)]);
    let want = [is(2, "moved-title", SAME), is(1, "title", SURE)];
    check("two-before-three", &tracks, &[intro(0), intro(0)], &want);
}

// ---- Rule 3: the closest length, and the pair waits ----

#[test]
fn the_closest_free_track_is_offered() {
    let tracks = elsewhere(&intros([100, 200, 300]));
    // The last one is more than 60 seconds off as well: one reason, the first.
    for (secs, found) in [(130, G), (240, G + 1), (260, G + 2), (400, G + 2)] {
        let want = [is(found, "moved-title", SAME)];
        check("closest", &tracks, &[intro(secs)], &want);
    }
}

#[test]
fn equal_distances_go_by_the_order_of_the_release() {
    for group in [[170, 230], [230, 170], [150, 150]] {
        let want = [is(G, "moved-title", SAME)];
        check("equal", &elsewhere(&intros(group)), &[intro(200)], &want);
    }
}

#[test]
fn equal_distances_go_by_the_position_first() {
    // The second file is 70 seconds off both tracks, at the second position.
    for group in [[130, 270], [130, 130]] {
        check(
            "equal-position",
            &at_position(&intros(group)),
            &[MOVER, intro(200)],
            &[is(5, "moved-title", SURE), is(1, "title", SAME)],
        );
    }
}

#[test]
fn unknown_lengths_go_by_the_order_of_the_release() {
    for (group, secs) in [([0, 0], 200), ([0, 0], 0), ([200, 100], 0)] {
        let want = [is(G, "moved-title", SAME)];
        check("unknown", &elsewhere(&intros(group)), &[intro(secs)], &want);
    }
}

// The third file is as long as the first track, which is taken, so its
// position is contradicted. The two free tracks have no length.
#[test]
fn unknown_lengths_go_by_the_position_first() {
    check(
        "unknown-position",
        &at_position(&intros([100, 0, 0])),
        &[intro(100), MOVER, intro(100)],
        &[
            is(0, "length", SURE),
            is(6, "moved-title", SURE),
            is(2, "title", SAME),
        ],
    );
}

#[test]
fn a_known_length_comes_before_an_unknown_one() {
    // 30 and 700 seconds off.
    for known in [230, 900] {
        let want = [is(G + 1, "moved-title", SAME)];
        let tracks = elsewhere(&intros([0, known]));
        check("known-first", &tracks, &[intro(200)], &want);
    }
}

// The title is shared, also when only one track with it is still free.
#[test]
fn the_last_free_track_waits_when_the_length_does_not_fit() {
    for secs in [80, 0, 300] {
        check(
            "last-free",
            &at_position(&intros([45, 120])),
            &[intro(45), MOVER, intro(secs)],
            &[
                is(0, "length", SURE),
                is(5, "moved-title", SURE),
                is(1, "moved-title", SAME),
            ],
        );
    }
}

// ---- Rule 4: no track with the title is free ----

#[test]
fn a_file_too_many_pairs_as_before() {
    let tracks = release(&[
        ("Intro", 45),
        ("Intro", 120),
        ("Evening Boat", 500),
        ("Silver Lake", 600),
    ]);
    // By its number, or by the length of a free track at another position. That
    // length disagrees with the title, so the pair waits (#1065).
    for (secs, want) in [
        (300, is(2, "number", WAITS)),
        (600, is(3, "disagree", WAITS)),
    ] {
        check(
            "too-many",
            &tracks,
            &[intro(45), intro(120), intro(secs)],
            &[is(0, "length", SURE), is(1, "length", SURE), want],
        );
    }
}

// ---- Which titles are shared ----

// morningtrain has 11 letter pairs, morningtraindub 14: 22/25 = 0.88.
#[test]
fn a_close_title_follows_the_same_rules() {
    let group = [("Morning Train", 100), ("Morning Train", 300)];
    let dub = |secs| [("", "Morning Train (Dub)", secs)];
    // Rule 1, then rule 3.
    for (secs, state) in [(300, SURE), (240, SAME)] {
        let want = [is(G + 1, "moved-title", state)];
        check("close", &elsewhere(&group), &dub(secs), &want);
    }
    // Rule 2, then rule 3.
    for (secs, state) in [(150, SURE), (0, SURE), (165, SAME)] {
        let want = [is(0, "close-title", state)];
        check("close-position", &at_position(&group), &dub(secs), &want);
    }
}

// morningtrains has 12 letter pairs: 22/26 = 0.85 is too near to 0.88. The
// title says nothing then, and the number offers the track.
#[test]
fn a_close_title_must_still_lead_the_other_titles() {
    let tracks = release(&[
        ("Morning Train", 0),
        ("Morning Train", 0),
        ("Morning Trains", 0),
    ]);
    let file = [("", "Morning Train (Dub)", 100)];
    check("no-lead", &tracks, &file, &[is(0, "number", WAITS)]);
}

#[test]
fn an_equal_title_of_another_track_comes_before_a_shared_close_one() {
    let tracks = release(&[
        ("Morning Train", 300),
        ("Morning Train", 100),
        ("Morning Train (Dub)", 200),
    ]);
    let file = [("", "Morning Train (Dub)", 240)];
    check("equal-other", &tracks, &file, &[is(2, "moved-title", SURE)]);
}

#[test]
fn case_punctuation_and_diacritics_do_not_keep_titles_apart() {
    for (one, two, title) in [
        ("Canción", "CANCION!", "Cancion"),
        ("Последний поезд", "ПОСЛЕДНИЙ ПОЕЗД...", "последний поезд"),
    ] {
        let tracks = elsewhere(&[(one, 100), (two, 300)]);
        for (secs, state) in [(300, SURE), (240, SAME)] {
            let want = [is(G + 1, "moved-title", state)];
            check("normalized", &tracks, &[("", title, secs)], &want);
        }
    }
}

// "Intro 2" is close to "Intro" (8/9), not equal: nobody shares a title here.
#[test]
fn close_titles_of_two_tracks_are_not_shared() {
    let tracks = elsewhere(&[("Intro", 150), ("Intro 2", 200)]);
    for (secs, state) in [(200, SURE), (215, FAR)] {
        let want = [is(G, "moved-title", state)];
        check("not-shared", &tracks, &[intro(secs)], &want);
    }
}

// A placeholder counts as no title (guide, rule 4).
#[test]
fn placeholder_titles_are_not_shared() {
    let tracks = elsewhere(&[("Track 7", 100), ("Track 7", 300)]);
    for (secs, want) in [
        (300, is(G + 1, "length-moved", SURE)),
        (240, is(0, "number", WAITS)),
    ] {
        check("placeholder", &tracks, &[("", "Track 7", secs)], &[want]);
    }
}

#[test]
fn a_title_from_the_file_name_follows_the_same_rules() {
    let library = open("file-name");
    let files = [
        library.flac("07 - Intro.flac", 300, "", ""),
        library.flac("Track 3.flac", 800, "9", "Golden Hour"),
    ];
    let tracks = elsewhere(&intros([100, 300]));
    assert_eq!(
        in_every_order(&library, &tracks, &files),
        [is(G + 1, "moved-title", SURE), is(3, "moved-title", SURE)]
    );
}

#[test]
fn an_mp3_and_a_wav_follow_the_same_rules() {
    let library = open("formats");
    let tags = |number| [(TagField::Title, "Intro"), (TagField::TrackNumber, number)];
    let files = [
        library.tagged("a.mp3", AudioFormat::Mp3, &mp3(90), &tags("1")),
        library.tagged("b.wav", AudioFormat::Wav, &wav(20), &tags("2")),
    ];
    let tracks = elsewhere(&intros([20, 90]));
    assert_eq!(
        in_every_order(&library, &tracks, &files),
        [is(G + 1, "moved-title", SURE), is(G, "moved-title", SURE)]
    );
}

// ---- Discs ----

/// A release that states the disc of each track.
fn on_discs(list: &[(u32, &str, u64)]) -> Vec<ImportTrackDto> {
    list.iter()
        .map(|(disc, title, secs)| ImportTrackDto {
            disc: Some(*disc),
            ..track("", title, *secs)
        })
        .collect()
}

#[test]
fn a_shared_title_is_settled_on_the_disc_of_the_file() {
    let tracks = on_discs(&[
        (1, "Intro", 45),
        (1, "Evening Boat", 500),
        (1, "Intro", 120),
        (2, "Intro", 120),
        (2, "Silver Lake", 600),
        (2, "Intro", 45),
    ]);
    // The first file of each disc fits a track of either disc.
    check(
        "discs",
        &tracks,
        &[("cd1", "Intro", 120), ("cd2", "Intro", 45)],
        &[is(2, "moved-title", SURE), is(5, "moved-title", SURE)],
    );
    // 80 is 35 and 40 off on disc 1: its position. 90 is 45 and 30 off.
    check(
        "discs",
        &tracks,
        &[("cd1", "Intro", 80), ("cd2", "Intro", 80)],
        &[is(0, "title", SURE), is(5, "moved-title", SAME)],
    );
}

// The track of the other disc fits exactly, and is not looked at.
#[test]
fn the_same_title_on_two_discs_is_not_shared() {
    for (secs, state) in [(160, SURE), (161, FAR)] {
        let tracks = on_discs(&[
            (1, "Intro", 100),
            (1, "Evening Boat", 500),
            (2, "Silver Lake", 600),
            (2, "Intro", u64::from(secs)),
        ]);
        check(
            "two-discs",
            &tracks,
            &[("cd1", "Intro", secs), ("cd2", "Silver Lake", 600)],
            // The second file has number 2 of its disc, which is "Intro" (#1065).
            &[is(0, "title", state), is(2, "moved-title", SURE)],
        );
    }
}

#[test]
fn without_a_known_disc_the_whole_release_shares_the_title() {
    let tracks = on_discs(&[
        (1, "Evening Boat", 500),
        (1, "Intro", 100),
        (2, "Silver Lake", 600),
        (2, "Intro", 150),
    ]);
    for (secs, state) in [(150, SURE), (135, SAME)] {
        let want = [is(3, "moved-title", state)];
        check("unknown-discs", &tracks, &[intro(secs)], &want);
    }
}

#[test]
fn a_vinyl_release_follows_the_same_rules() {
    let tracks = [
        track("A1", "Intro", 45),
        track("A2", "Evening Boat", 500),
        track("B1", "Silver Lake", 600),
        track("B2", "Intro", 120),
    ];
    // The two sides crossed: each file has the number of the other.
    let library = open("vinyl");
    let files = [
        library.flac("a.flac", 120, "A1", "Intro"),
        library.flac("b.flac", 500, "A2", "Evening Boat"),
        library.flac("c.flac", 600, "B1", "Silver Lake"),
        library.flac("d.flac", 45, "B2", "Intro"),
    ];
    assert_eq!(
        in_every_order(&library, &tracks, &files),
        [
            is(3, "moved-title", SURE),
            is(1, "length", SURE),
            is(2, "length", SURE),
            is(0, "moved-title", SURE),
        ]
    );
    // 55 and 20 off.
    check(
        "vinyl",
        &tracks,
        &[intro(100)],
        &[is(3, "moved-title", SAME)],
    );
}

// The release states no disc, but it is laid out by record.
#[test]
fn two_records_share_a_title_only_when_the_disc_is_not_known() {
    let tracks = [
        track("A1", "Intro", 100),
        track("B1", "Evening Boat", 500),
        track("C1", "Intro", 150),
        track("D1", "Silver Lake", 600),
    ];
    let on_record = [("cd1", "Intro", 150), ("cd2", "Intro", 100)];
    // One file of two tracks each, and no number has a side: no position (#1065).
    let want = [is(0, "moved-title", SURE), is(2, "moved-title", SURE)];
    check("records", &tracks, &on_record, &want);
    check(
        "records",
        &tracks,
        &[intro(150)],
        &[is(2, "moved-title", SURE)],
    );
}

// ---- A file without a known disc beside others that have one (#1061) ----

// The length chooses, or there is no pair: the position and the closest length
// say nothing for such a file.
#[test]
fn a_file_without_a_disc_keeps_its_own_rules_for_a_shared_title() {
    for discs in [[1, 1, 1], [1, 2, 2], [1, 1, 2]] {
        let tracks = on_discs(&[
            (discs[0], "Evening Boat", 500),
            (discs[1], "Intro", 100),
            (discs[2], "Intro", 150),
            (2, "Silver Lake", 600),
        ]);
        for (secs, want) in [
            (150, is(2, "moved-title", SURE)),
            (135, None),
            (400, None),
            (0, None),
        ] {
            check(
                "stray",
                &tracks,
                &[("cd1", "Evening Boat", 500), intro(secs)],
                &[is(0, "length", SURE), want],
            );
        }
    }
}

#[test]
fn a_file_without_a_disc_does_not_disturb_a_shared_title_on_a_disc() {
    let tracks = on_discs(&[
        (1, "Intro", 45),
        (1, "Evening Boat", 500),
        (1, "Intro", 120),
        (2, "Silver Lake", 600),
    ]);
    // The extra file fits the same track, or the one that is left.
    for (secs, want) in [(120, None), (45, is(0, "moved-title", SURE))] {
        let library = open("stray-beside");
        let files = write(&library, &[("cd1", "Intro", 120), intro(secs)]);
        let rows = in_every_order(&library, &tracks, &files);
        assert_eq!(rows[0], is(2, "moved-title", SURE));
        match want {
            Some(_) => assert_eq!(rows[1], want),
            // No track, or one that waits: #1061 leaves both open.
            None => assert!(rows[1].as_ref().is_none_or(|row| row.2 != SURE), "{rows:?}"),
        }
    }
}

#[test]
fn a_far_length_waits_also_for_a_file_without_a_disc() {
    for (listed, title, secs, state) in [
        (200, "Silver Lake", 260, SURE),
        (200, "Silver Lake", 261, FAR),
        (200, "Silver Lake", 140, SURE),
        (200, "Silver Lake", 139, FAR),
        (200, "Silver Lake", 0, SURE),
        (0, "Silver Lake", 261, SURE),
        // silverlake has 9 letter pairs, silverlakedub 12: 18/21 = 0.86.
        (200, "Silver Lake (Dub)", 260, SURE),
        (200, "Silver Lake (Dub)", 261, FAR),
    ] {
        let tracks = on_discs(&[
            (1, "Evening Boat", 500),
            (2, "Paper Moon", 700),
            (2, "Silver Lake", listed),
        ]);
        check(
            "stray-far",
            &tracks,
            &[("cd1", "Evening Boat", 500), ("", title, secs)],
            &[is(0, "length", SURE), is(2, "moved-title", state)],
        );
    }
}

// ---- What comes before the title ----

/// The FLAC of `spec` with an ISRC.
fn coded(library: &Library, name: &str, number: &str, title: &str, secs: u32) -> PathBuf {
    let tags = [
        (TagField::TrackNumber, number),
        (TagField::Title, title),
        (TagField::Isrc, "GBAYE1234567"),
    ];
    library.tagged(name, AudioFormat::Flac, &flac(secs), &tags)
}

fn with_code(mut tracks: Vec<ImportTrackDto>, index: usize) -> Vec<ImportTrackDto> {
    tracks[index].isrc = Some("GBAYE1234567".to_string());
    tracks
}

// The code names the track of 45, the length the one of 120.
#[test]
fn an_isrc_comes_before_the_length_of_a_shared_title() {
    let library = open("isrc");
    let tracks = with_code(elsewhere(&intros([45, 120])), G);
    let first = coded(&library, "a.flac", "1", "Intro", 120);
    // The other file finds only the track of 120 free.
    for (secs, state) in [(120, SURE), (45, SAME)] {
        let files = [first.clone(), library.flac("b.flac", secs, "2", "Intro")];
        assert_eq!(
            in_every_order(&library, &tracks, &files),
            [is(G, "isrc", SURE), is(G + 1, "moved-title", state)]
        );
    }
}

#[test]
fn a_position_taken_by_an_isrc_is_not_free() {
    let library = open("isrc-position");
    let tracks = with_code(at_position(&intros([45, 120])), 0);
    let files = [
        library.flac("a.flac", 45, "1", "Intro"),
        coded(&library, "b.flac", "2", "Intro", 300),
    ];
    assert_eq!(
        in_every_order(&library, &tracks, &files),
        [is(1, "moved-title", SAME), is(0, "isrc", SURE)]
    );
}

#[test]
fn an_isrc_with_a_far_length_does_not_wait() {
    let library = open("isrc-far");
    let file = [coded(&library, "a.flac", "1", "Evening Boat", 420)];
    let tracks = with_code(release(&[("Evening Boat", 210)]), 0);
    assert_eq!(
        in_every_order(&library, &tracks, &file),
        [is(0, "isrc", SURE)]
    );
    // The same beside a file with a known disc.
    let mut tracks = on_discs(&[(1, "Silver Lake", 600), (2, "Evening Boat", 210)]);
    tracks = with_code(tracks, 1);
    let known = write(&library, &[("cd1", "Silver Lake", 600)]);
    let files = [known[0].clone(), file[0].clone()];
    assert_eq!(
        in_every_order(&library, &tracks, &files),
        [is(0, "length", SURE), is(1, "isrc", SURE)]
    );
}

// 3 seconds off at the position comes before an exact fit at another one.
#[test]
fn a_length_at_the_same_position_comes_before_a_shared_title() {
    let tracks = at_position(&intros([103, 100]));
    check(
        "length-first",
        &tracks,
        &[intro(100)],
        &[is(0, "length", SURE)],
    );
}

// The length fits "Evening Boat" at the position of the file. The title is
// offered as the other choice, with the closest of the tracks that share it.
#[test]
fn a_disagreement_offers_the_closest_track_with_the_title() {
    for (group, closest) in [
        ([45, 100, 200], 2),
        ([100, 45, 200], 1),
        ([45, 200, 121], 3),
        ([0, 45, 100], 3),
    ] {
        let library = open("disagree");
        let files = write(&library, &[intro(120)]);
        let tracks = release(&[&[("Evening Boat", 120)][..], &intros(group)].concat());
        let pairing = library.pair(&files, &tracks);
        assert_eq!(row(&pairing, 0), is(0, "disagree", WAITS), "{group:?}");
        let pair = pairing.pairs[0].as_ref().unwrap();
        assert_eq!(
            (pair.by_length, pair.by_title, pair.partner),
            (Some(0), Some(closest), None),
            "{group:?}"
        );
    }
}

/// Two files whose titles fit tracks 0 and 1 and whose lengths fit the other.
#[track_caller]
fn swapped(name: &str, tracks: &[ImportTrackDto], specs: [Spec<'_>; 2]) {
    let library = open(name);
    let files = write(&library, &specs);
    for order in [[0, 1], [1, 0]] {
        let paths = order.map(|i| files[i].clone());
        let pairing = library.pair(&paths, tracks);
        for (place, &i) in order.iter().enumerate() {
            assert_eq!(row(&pairing, place), is(i, "disagree", WAITS), "{order:?}");
            let pair = pairing.pairs[place].as_ref().unwrap();
            assert_eq!(
                (pair.by_length, pair.by_title, pair.partner),
                (Some(1 - i), Some(i), Some(1 - place)),
                "{order:?}"
            );
        }
    }
}

// 200 seconds off, but it is the swap that the bar explains.
#[test]
fn a_swap_with_far_lengths_stays_a_swap() {
    swapped(
        "swap-far",
        &release(&[("Golden Hour", 200), ("Paper Moon", 400)]),
        [("", "Golden Hour", 400), ("", "Paper Moon", 200)],
    );
}

// The first file gets track 0 by its position: 30 seconds off, and the other
// "Intro" is 170 off. Then the lengths of the two files are crossed.
#[test]
fn a_swap_with_a_shared_title_stays_a_swap() {
    swapped(
        "swap-shared",
        &release(&[("Intro", 100), ("Evening Boat", 130), ("Intro", 300)]),
        [("", "Intro", 130), ("", "Evening Boat", 100)],
    );
}

// ---- A title that fits with a length far off ----

#[test]
fn a_title_pair_waits_when_the_length_is_more_than_sixty_seconds_off() {
    for (listed, secs, state) in [
        (210, 420, FAR), // the example of the issue
        (200, 260, SURE),
        (200, 261, FAR),
        (200, 140, SURE),
        (200, 139, FAR),
        (200, 0, SURE),
        (0, 900, SURE),
        (0, 0, SURE),
    ] {
        let boat = ("Evening Boat", listed);
        let here = release(&[boat, ("Silver Lake", 600)]);
        let moved = release(&[("Silver Lake", 600), boat]);
        // eveningboat has 10 letter pairs, eveningboatdub 13: 20/23 = 0.87.
        for (title, basis) in [
            ("Evening Boat", "title"),
            ("Evening Boat (Dub)", "close-title"),
        ] {
            let file = [("", title, secs)];
            check("far", &here, &file, &[is(0, basis, state)]);
            check("far", &moved, &file, &[is(1, "moved-title", state)]);
        }
    }
}

#[test]
fn a_far_length_waits_on_vinyl_and_on_a_known_disc() {
    let vinyl = [
        track("A1", "Silver Lake", 600),
        track("B1", "Evening Boat", 210),
    ];
    let boat = ("", "Evening Boat", 420);
    check("far-vinyl", &vinyl, &[boat], &[is(1, "moved-title", FAR)]);
    let tracks = on_discs(&[(1, "Silver Lake", 600), (2, "Evening Boat", 210)]);
    check(
        "far-disc",
        &tracks,
        &[("cd1", "Silver Lake", 600), ("cd2", "Evening Boat", 420)],
        &[is(0, "length", SURE), is(1, "title", FAR)],
    );
}

// The title still makes the pair, also when the length fits a free track. At
// the position of that track the two disagree, as before.
#[test]
fn a_far_length_changes_no_track() {
    let (boat, lake) = (("Evening Boat", 210), ("Silver Lake", 420));
    let file = [("", "Evening Boat", 420)];
    check(
        "far-track",
        &release(&[boat, lake]),
        &file,
        &[is(0, "title", FAR)],
    );
    let want = [is(0, "disagree", WAITS)];
    check("far-track", &release(&[lake, boat]), &file, &want);
}

#[test]
fn a_pair_by_number_does_not_get_a_new_reason() {
    let tracks = release(&[("Evening Boat", 210)]);
    let file = [("", "Nothing Alike", 900)];
    check("far-number", &tracks, &file, &[is(0, "number", WAITS)]);
}

// ---- Both rules together, and what the interface gets ----

// The first file is 80 seconds off "Intro" (120), whose length fits the second
// one, which is 80 seconds off "Evening Boat". Both wait; the issue does not
// say if this is a swap or two reasons of their own.
#[test]
fn a_shared_title_and_a_far_length_that_cross_both_wait() {
    let tracks = release(&[("Intro", 45), ("Evening Boat", 200), ("Intro", 120)]);
    let rows = rows("cross", &tracks, &[intro(200), ("", "Evening Boat", 120)]);
    let got: Vec<_> = rows.iter().flatten().map(|r| (r.0, r.2 != SURE)).collect();
    assert_eq!(got, [(2, true), (1, true)], "{rows:?}");
}

#[test]
fn the_interface_gets_the_two_reasons_by_name() {
    let library = open("json");
    let tracks = release(&[
        ("Evening Boat", 500),
        ("Silver Lake", 600),
        ("Intro", 100),
        ("Intro", 300),
        ("Paper Moon", 700),
    ]);
    let files = write(
        &library,
        &[
            intro(240),
            ("", "Paper Moon", 900),
            ("", "Silver Lake", 600),
        ],
    );
    let json = serde_json::to_value(library.pair(&files, &tracks)).unwrap();
    for (file, waits, same_title, length_far) in [
        (0, true, true, false),
        (1, true, false, true),
        (2, false, false, false),
    ] {
        let pair = &json["pairs"][file];
        assert_eq!(pair["waits"], waits, "{pair}");
        assert_eq!(pair["same_title"], same_title, "{pair}");
        assert_eq!(pair["length_far"], length_far, "{pair}");
        assert_eq!(pair["title_fits"], true, "{pair}");
    }
}

// ---- The position of the file: its track number ----

/// A file: its track number ("" for none), folder, title and length.
type Numbered<'a> = (&'a str, &'a str, &'a str, u32);

fn write_numbered(library: &Library, specs: &[Numbered<'_>]) -> Vec<PathBuf> {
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

/// (track, state) of each file, the same in every order. The basis says if the
/// track is "moved", and #1063 does not say against which position.
fn settled(
    name: &str,
    tracks: &[ImportTrackDto],
    specs: &[Numbered<'_>],
) -> Vec<Option<(usize, &'static str)>> {
    let library = open(name);
    let files = write_numbered(&library, specs);
    let number = |spec: &Numbered<'_>| {
        let digits = spec.0.split('/').next().unwrap_or("");
        digits.trim_start_matches('0').to_string()
    };
    let placed: Vec<bool> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let shares = |(j, other): (usize, &Numbered<'_>)| {
                i != j && spec.1 == other.1 && number(spec) == number(other)
            };
            spec.0.is_empty() || specs.iter().enumerate().any(shares)
        })
        .collect();
    in_every_order_but(&library, tracks, &files, &placed)
        .into_iter()
        .map(|row| row.map(|(track, _, state)| (track, state)))
        .collect()
}

#[track_caller]
fn check_numbered(
    name: &str,
    tracks: &[ImportTrackDto],
    specs: &[Numbered<'_>],
    want: &[(usize, &'static str)],
) {
    let want: Vec<_> = want.iter().copied().map(Some).collect();
    assert_eq!(settled(name, tracks, specs), want, "{specs:?}");
}

/// Every file waits because of the shared title, and they share out `tracks`.
#[track_caller]
fn wait_for(rows: &[Option<(usize, &'static str)>], tracks: &[usize]) {
    let mut taken: Vec<usize> = rows.iter().flatten().map(|row| row.0).collect();
    taken.sort_unstable();
    assert_eq!(taken, tracks, "{rows:?}");
    assert!(rows.iter().flatten().all(|row| row.1 == SAME), "{rows:?}");
}

/// "Intro" as tracks 3 and 5 of five.
fn third_and_fifth(third: u64, fifth: u64) -> Vec<ImportTrackDto> {
    release(&[
        ("Evening Boat", 500),
        ("Silver Lake", 600),
        ("Intro", third),
        ("Paper Moon", 700),
        ("Intro", fifth),
    ])
}

// Only a part of the disc is selected, so the places are 1 and 2.
#[test]
fn a_part_of_a_disc_pairs_by_the_track_numbers() {
    let tracks = third_and_fifth(0, 0);
    for secs in [0, 200] {
        let (third, fifth) = (("3", "", "Intro", secs), ("05/12", "", "Intro", secs));
        check_numbered("part-one", &tracks, &[third], &[(2, SURE)]);
        check_numbered("part-one", &tracks, &[fifth], &[(4, SURE)]);
        let want = [(2, SURE), (4, SURE)];
        check_numbered("part-some", &tracks, &[third, fifth], &want);
    }
}

// The lengths can still contradict the number.
#[test]
fn a_part_of_a_disc_with_lengths_follows_rules_two_and_three() {
    let tracks = third_and_fifth(100, 300);
    for (number, secs, want) in [
        ("3", 150, (2, SURE)),
        ("5", 250, (4, SURE)),
        ("5", 240, (4, SURE)),
        ("5", 150, (2, SAME)),
        ("3", 250, (4, SAME)),
        ("5", 361, (4, SAME)),
    ] {
        let file = [(number, "", "Intro", secs)];
        check_numbered("part-lengths", &tracks, &file, &[want]);
    }
}

// Number 4 is "Paper Moon" and number 9 is nothing: a guess, which leaves the
// track of the other file alone.
#[test]
fn a_number_of_another_track_gives_no_position() {
    let tracks = third_and_fifth(0, 0);
    for number in ["4", "9"] {
        let other = (number, "", "Intro", 200);
        check_numbered("other-number", &tracks, &[other], &[(2, SAME)]);
        let third = ("3", "", "Intro", 200);
        let want = [(4, SAME), (2, SURE)];
        check_numbered("other-number", &tracks, &[other, third], &want);
    }
}

#[test]
fn a_file_without_a_number_has_no_position() {
    // Its place is that of the first "Intro".
    for (first, second, secs, found) in [
        (0, 0, 0, 0),
        (0, 0, 200, 0),
        (100, 300, 150, 0),
        (100, 300, 0, 0),
        (100, 300, 240, 5),
    ] {
        let tracks = release(&[&[("Intro", first)][..], &OTHERS, &[("Intro", second)]].concat());
        let file = [("", "", "Intro", secs)];
        check_numbered("no-number", &tracks, &file, &[(found, SAME)]);
    }
    // The length does not need a position.
    let tracks = at_position(&intros([100, 300]));
    let file = [("", "", "Intro", 300)];
    check_numbered("no-number", &tracks, &file, &[(1, SURE)]);
}

// The whole disc is selected, and the place still does not count.
#[test]
fn a_whole_disc_without_numbers_waits() {
    let tracks = release(&[("Intro", 0), ("Evening Boat", 0), ("Intro", 0)]);
    let rows = settled(
        "whole-no-numbers",
        &tracks,
        &[
            ("", "", "Intro", 200),
            ("", "", "Evening Boat", 500),
            ("", "", "Intro", 210),
        ],
    );
    assert_eq!(rows[1], Some((1, SURE)));
    wait_for(&[rows[0], rows[2]], &[0, 2]);
}

#[test]
fn two_files_with_one_number_have_no_position() {
    let tracks = release(&[("Intro", 0), ("Evening Boat", 0), ("Intro", 0)]);
    for (one, two) in [("1", "1"), ("1", "01/3"), ("3", "3")] {
        // The lengths differ, so the order of the files must not decide.
        let rows = settled(
            "same-number",
            &tracks,
            &[
                (one, "", "Intro", 200),
                ("2", "", "Evening Boat", 500),
                (two, "", "Intro", 210),
            ],
        );
        assert_eq!(rows[1], Some((1, SURE)));
        wait_for(&[rows[0], rows[2]], &[0, 2]);
    }
    // The other file with the number has another title.
    let files = [("1", "", "Intro", 0), ("1", "", "Evening Boat", 0)];
    check_numbered("same-number", &tracks, &files, &[(0, SAME), (1, SURE)]);
}

// Each folder names its disc, so the same number is on two discs.
#[test]
fn the_same_number_on_another_disc_does_not_matter() {
    let tracks = on_discs(&[
        (1, "Evening Boat", 500),
        (1, "Intro", 0),
        (1, "Intro", 0),
        (2, "Silver Lake", 600),
        (2, "Intro", 0),
        (2, "Intro", 0),
    ]);
    check_numbered(
        "number-per-disc",
        &tracks,
        &[("2", "cd1", "Intro", 200), ("2", "cd2", "Intro", 200)],
        &[(1, SURE), (4, SURE)],
    );
}

// Equal in all but their numbers, which are not those of an "Intro".
#[test]
fn files_that_differ_only_in_their_numbers_do_not_depend_on_the_order() {
    let tracks = third_and_fifth(0, 0);
    let files = [("1", "", "Intro", 200), ("2", "", "Intro", 200)];
    wait_for(&settled("only-numbers", &tracks, &files), &[2, 4]);
}

/// Writes a position from the disc and the number of a track.
type Position = fn(u32, usize) -> String;

// Another file has the track of the number, by its code or by its length. Then
// the number does not disagree any more.
#[test]
fn a_taken_track_of_the_number_does_not_hold_the_length_back() {
    let tracks = with_code(third_and_fifth(240, 300), 2);
    let library = open("number-taken");
    let third = library.flac("a.flac", 300, "3", "Intro");
    let others = [
        (coded(&library, "b.flac", "9", "Intro", 200), "isrc"),
        (library.flac("c.flac", 240, "9", "Intro"), "moved-title"),
    ];
    for (other, basis) in others {
        let rows = in_every_order(&library, &tracks, &[third.clone(), other]);
        assert_eq!(rows, [is(4, "moved-title", SURE), is(2, basis, SURE)]);
    }
}

/// Two discs of five tracks, "Intro" third and fifth on each and without a
/// length.
fn numbered_discs(position: Position) -> Vec<ImportTrackDto> {
    let mut tracks = on_discs(&[
        (1, "Evening Boat", 500),
        (1, "Silver Lake", 600),
        (1, "Intro", 0),
        (1, "Paper Moon", 700),
        (1, "Intro", 0),
        (2, "Golden Hour", 800),
        (2, "Copper Rain", 900),
        (2, "Intro", 0),
        (2, "Glass Orchard", 1000),
        (2, "Intro", 0),
    ]);
    for (n, listed) in tracks.iter_mut().enumerate() {
        listed.position = position(n as u32 / 5 + 1, n % 5 + 1);
    }
    tracks
}

// Without numbers on the release a track has the number of its place on its
// disc.
#[test]
fn each_way_to_write_a_position_gives_the_number() {
    let ways: [(&str, Position); 5] = [
        ("3", |_, n| n.to_string()),
        ("03", |_, n| format!("{n:02}")),
        ("1-03", |disc, n| format!("{disc}-{n:02}")),
        ("1-3", |disc, n| format!("{disc}-{n}")),
        ("none", |_, _| String::new()),
    ];
    for (way, position) in ways {
        let tracks = numbered_discs(position);
        let rows = settled(
            "ways",
            &tracks,
            &[
                ("3", "cd1", "Intro", 200),
                ("5", "cd1", "Intro", 200),
                ("5", "cd2", "Intro", 200),
            ],
        );
        let want = [2, 4, 9].map(|track| Some((track, SURE)));
        assert_eq!(rows, want, "positions such as {way:?}");
    }
}

// The disc of the file is not known: 1-03 and 2-03 both have its number.
#[test]
fn a_number_on_two_discs_gives_no_position_without_a_known_disc() {
    let tracks = numbered_discs(|disc, n| format!("{disc}-{n:02}"));
    let file = [("3", "", "Intro", 200)];
    check_numbered("two-discs-number", &tracks, &file, &[(2, SAME)]);
}

// The release gives two tracks the number 2.
#[test]
fn a_number_that_two_tracks_have_gives_no_position() {
    let tracks = [
        track("1", "Evening Boat", 500),
        track("2", "Intro", 0),
        track("2", "Intro", 0),
        track("3", "Silver Lake", 600),
    ];
    let file = [("2", "", "Intro", 200)];
    check_numbered("double-number", &tracks, &file, &[(1, SAME)]);
}

// ---- The place among the selected files ----

fn sides(list: &[(&str, &str, u64)]) -> Vec<ImportTrackDto> {
    list.iter()
        .map(|(position, title, secs)| track(position, title, *secs))
        .collect()
}

fn two_sides() -> Vec<ImportTrackDto> {
    sides(&[
        ("A1", "Evening Boat", 500),
        ("A2", "Intro", 0),
        ("B1", "Silver Lake", 600),
        ("B2", "Intro", 0),
    ])
}

// Number 2 is on both sides and number 4 on none.
#[test]
fn numbers_through_both_sides_count_by_place_on_a_whole_record() {
    let files = [
        ("1", "", "Evening Boat", 500),
        ("2", "", "Intro", 200),
        ("3", "", "Silver Lake", 600),
        ("4", "", "Intro", 200),
    ];
    let want = [0, 1, 2, 3].map(|track| (track, SURE));
    check_numbered("sides-whole", &two_sides(), &files, &want);
}

#[test]
fn numbers_one_to_eight_count_by_place_on_sides_a_and_b() {
    let titles = [
        "Interlude",
        "Evening Boat",
        "Interlude",
        "Silver Lake",
        "Interlude",
        "Paper Moon",
        "Golden Hour",
        "Interlude",
    ];
    let positions = ["A1", "A2", "A3", "A4", "B1", "B2", "B3", "B4"];
    let tracks: Vec<ImportTrackDto> = positions
        .iter()
        .zip(titles)
        .map(|(position, title)| track(position, title, 0))
        .collect();
    let library = open("one-to-eight");
    let mut files: Vec<(usize, PathBuf)> = titles
        .iter()
        .enumerate()
        .map(|(n, title)| {
            let name = format!("{n}.flac");
            (n, library.flac(&name, 200, &(n + 1).to_string(), title))
        })
        .collect();
    // In the order of the disc, backwards, and from the middle.
    for turn in 0..3 {
        match turn {
            1 => files.reverse(),
            2 => files.rotate_left(3),
            _ => {}
        }
        let paths: Vec<PathBuf> = files.iter().map(|(_, path)| path.clone()).collect();
        let pairing = library.pair(&paths, &tracks);
        for (place, (n, _)) in files.iter().enumerate() {
            assert_eq!(row(&pairing, place), is(*n, "title", SURE), "turn {turn}");
        }
    }
}

// The place of the file says nothing here, but its side does.
#[test]
fn a_part_of_a_record_pairs_only_by_its_side() {
    let tracks = two_sides();
    for (number, want) in [
        ("A2", (1, SURE)),
        ("B2", (3, SURE)),
        ("2", (1, SAME)),
        ("4", (1, SAME)),
    ] {
        let file = [(number, "", "Intro", 200)];
        check_numbered("sides-part", &tracks, &file, &[want]);
    }
}

// Five files for four tracks: the places do not count.
#[test]
fn more_files_than_tracks_give_no_place() {
    let rows = settled(
        "sides-too-many",
        &two_sides(),
        &[
            ("1", "", "Evening Boat", 500),
            ("2", "", "Intro", 200),
            ("3", "", "Silver Lake", 600),
            ("4", "", "Intro", 200),
            ("5", "", "Nothing Alike", 900),
        ],
    );
    assert_eq!([rows[0], rows[2]], [Some((0, SURE)), Some((2, SURE))]);
    wait_for(&[rows[1], rows[3]], &[1, 3]);
}

// Only B2 has a 2, but a side is a part of the number: file 2 is B1.
#[test]
fn a_number_that_one_side_has_is_not_silently_wrong() {
    let tracks = sides(&[
        ("A1", "Evening Boat", 500),
        ("B1", "Intro", 0),
        ("B2", "Intro", 0),
    ]);
    let files = [
        ("1", "", "Evening Boat", 500),
        ("2", "", "Intro", 200),
        ("3", "", "Intro", 200),
    ];
    let want = [(0, SURE), (1, SURE), (2, SURE)];
    check_numbered("one-side", &tracks, &files, &want);
    // Alone the place does not count, and the number is still not B2.
    check_numbered("one-side", &tracks, &files[1..2], &[(1, SAME)]);
}

/// A whole disc whose files count from 2: the second file has the number of
/// the third track, and both of these tracks are "Intro". The rows of the two
/// "Intro" files.
fn counted_from_two(intros: [u64; 2], secs: [u32; 2]) -> [Option<(usize, &'static str)>; 2] {
    let tracks = release(&[
        ("Evening Boat", 500),
        ("Intro", intros[0]),
        ("Intro", intros[1]),
        ("Silver Lake", 600),
        ("Paper Moon", 700),
    ]);
    let rows = settled(
        "from-two",
        &tracks,
        &[
            ("2", "", "Evening Boat", 500),
            ("3", "", "Intro", secs[0]),
            ("4", "", "Intro", secs[1]),
            ("5", "", "Silver Lake", 600),
            ("6", "", "Paper Moon", 700),
        ],
    );
    let others = [rows[0], rows[3], rows[4]];
    assert_eq!(others, [0, 3, 4].map(|track| Some((track, SURE))));
    [rows[1], rows[2]]
}

#[test]
fn a_place_at_another_track_with_the_title_contradicts_the_number() {
    // No length on one side or on both.
    for (intros, secs) in [([0, 0], [200, 200]), ([0, 0], [0, 0]), ([200, 100], [0, 0])] {
        let want = [Some((2, SAME)), Some((1, SAME))];
        assert_eq!(counted_from_two(intros, secs), want, "{intros:?} {secs:?}");
    }
    // The track of the number has no length; the other one does not fit.
    wait_for(&counted_from_two([100, 0], [160, 300]), &[1, 2]);
}

#[test]
fn a_closer_known_length_at_the_number_settles_the_place() {
    // 160 is 40 off the track of its number and 60 off the one at its place.
    let want = [Some((2, SURE)), Some((1, SAME))];
    assert_eq!(counted_from_two([100, 200], [160, 140]), want);
    // As close is not closer.
    let want = [Some((2, SAME)), Some((1, SAME))];
    assert_eq!(counted_from_two([100, 200], [150, 140]), want);
    // The one at the place is closer.
    let want = [Some((1, SAME)), Some((2, SAME))];
    assert_eq!(counted_from_two([100, 200], [140, 190]), want);
}

/// "Intro" as tracks 1 and 3.
fn first_and_third(first: u64, third: u64) -> Vec<ImportTrackDto> {
    release(&[("Intro", first), ("Evening Boat", 500), ("Intro", third)])
}

// One file, whose place points to the first "Intro" and whose number to the
// second. The track is that of the number, and only a closer length of that
// track settles it.
#[test]
fn a_single_file_gets_the_track_of_its_number() {
    for (first, third, secs, want) in [
        (0, 0, 0, (2, SAME)),
        (0, 0, 200, (2, SAME)),
        (100, 200, 150, (2, SAME)), // as close
        (100, 200, 160, (2, SURE)),
        // The track of the number has no length, and a known one comes first.
        (200, 0, 150, (0, SAME)),
    ] {
        let file = [("3", "", "Intro", secs)];
        check_numbered("single", &first_and_third(first, third), &file, &[want]);
    }
}

// The length at the number is known, the one at the place is not. An unknown
// length is never closer, so the place contradicts nothing.
#[test]
fn an_unknown_length_at_the_place_does_not_contradict_the_number() {
    for (secs, state) in [(160, SURE), (260, SURE), (261, SAME)] {
        let file = [("3", "", "Intro", secs)];
        check_numbered(
            "place-unknown",
            &first_and_third(0, 200),
            &file,
            &[(2, state)],
        );
    }
    // The whole disc, counted from 2.
    let want = [Some((2, SURE)), Some((1, SAME))];
    assert_eq!(counted_from_two([0, 200], [160, 140]), want);
    // Without a length of the file there is nothing to compare.
    let want = [Some((2, SAME)), Some((1, SAME))];
    assert_eq!(counted_from_two([0, 200], [0, 0]), want);
}

// File 6 has the number of no track, and its place is that of track 4, which
// file 4 has by its number.
#[test]
fn a_track_never_goes_to_two_files() {
    let tracks = release(&[
        ("Evening Boat", 0),
        ("Intro", 0),
        ("Silver Lake", 0),
        ("Intro", 0),
        ("Paper Moon", 0),
    ]);
    check_numbered(
        "two-files",
        &tracks,
        &[
            ("1", "", "Evening Boat", 200),
            ("3", "", "Silver Lake", 200),
            ("4", "", "Intro", 200),
            ("6", "", "Intro", 200),
            ("7", "", "Paper Moon", 200),
        ],
        &[(0, SURE), (2, SURE), (3, SURE), (1, SAME), (4, SURE)],
    );
}

// File 4 is the first file with a number, so its place is A1.
#[test]
fn the_place_counts_only_when_each_file_has_its_own_number() {
    let tracks = sides(&[
        ("A1", "Intro", 0),
        ("A2", "Evening Boat", 0),
        ("B1", "Silver Lake", 0),
        ("B2", "Intro", 0),
    ]);
    // Without a number, or two files with the same one.
    for (boat, lake, other) in [("", "", ""), ("2", "2", "1"), ("2", "3", "")] {
        let rows = settled(
            "own-numbers",
            &tracks,
            &[
                ("4", "", "Intro", 200),
                (boat, "", "Evening Boat", 300),
                (lake, "", "Silver Lake", 310),
                (other, "", "Intro", 210),
            ],
        );
        assert_eq!([rows[1], rows[2]], [Some((1, SURE)), Some((2, SURE))]);
        wait_for(&[rows[0], rows[3]], &[0, 3]);
    }
}

#[test]
fn a_side_with_a_dash_is_a_part_of_the_number() {
    let tracks = sides(&[
        ("A-1", "Evening Boat", 0),
        ("A-2", "Silver Lake", 0),
        ("B-1", "Intro", 0),
        ("B-2", "Paper Moon", 0),
        ("B-3", "Intro", 0),
    ]);
    for (number, want) in [("3", (2, SAME)), ("B3", (4, SURE)), ("B1", (2, SURE))] {
        let file = [(number, "", "Intro", 200)];
        check_numbered("dash", &tracks, &file, &[want]);
    }
}

// ---- The length at the same place, when another track with the title fits ----

/// "Intro" as tracks 1 and 5.
fn first_and_fifth(first: u64, fifth: u64) -> Vec<ImportTrackDto> {
    release(&[
        ("Intro", first),
        ("Evening Boat", 500),
        ("Silver Lake", 600),
        ("Paper Moon", 700),
        ("Intro", fifth),
    ])
}

// One file, so its place is track 1, and its length fits both tracks. A length
// that fits at the number settles it, also when the other one is closer (#1065).
#[test]
fn a_length_at_the_same_place_needs_the_number() {
    let tracks = first_and_fifth(118, 120);
    for (number, secs, want) in [
        ("5", 120, (4, SURE)),
        ("5", 121, (4, SURE)),
        ("5", 119, (4, SURE)), // as close to the track at the place
        ("5", 118, (4, SURE)), // closer to it
        ("1", 118, (0, SURE)),
        ("1", 120, (0, SURE)), // number and place agree
        ("", 120, (4, SAME)),
        ("", 118, (0, SAME)),
        ("", 119, (0, SAME)),
        ("2", 120, (4, SAME)),
        ("9", 118, (0, SAME)),
    ] {
        let file = [(number, "", "Intro", secs)];
        check_numbered("same-place", &tracks, &file, &[want]);
    }
}

// Only the track at the place fits. The length decides, as before, when the
// number names no other track with the title, or one that is too far off. The
// place is the position only for a file without a number (#1065).
#[test]
fn a_length_that_fits_only_the_same_place_does_not_need_the_number() {
    for (fifth, number) in [
        (200, "5"),
        (181, "5"),
        (59, "5"),
        (200, ""),
        (130, ""),
        (0, ""),
        (130, "2"),
        (0, "9"),
    ] {
        let library = open("only-place");
        let tracks = first_and_fifth(118, fifth);
        let file = [library.flac("a.flac", 120, number, "Intro")];
        let rows = in_every_order(&library, &tracks, &file);
        let basis = match number {
            "" => "length",
            _ => "moved-title",
        };
        assert_eq!(rows, [is(0, basis, SURE)], "{fifth} {number:?}");
    }
}

// Only file 5 is selected, so its place is track 1, and its length fits that
// one by chance. The track of its number is not known, or up to 60 seconds off.
#[test]
fn a_length_at_the_same_place_does_not_overrule_the_number() {
    let file = [("5", "", "Intro", 120)];
    for fifth in [0, 130, 180, 60] {
        let tracks = first_and_fifth(118, fifth);
        check_numbered("against-place", &tracks, &file, &[(0, SAME)]);
    }
    // Another file has the track of the number: nothing disagrees any more.
    let library = open("against-place-taken");
    let tracks = with_code(first_and_fifth(118, 130), 4);
    let files = [
        library.flac("a.flac", 120, "5", "Intro"),
        coded(&library, "b.flac", "9", "Intro", 300),
    ];
    let rows = in_every_order(&library, &tracks, &files);
    let first = rows[0].as_ref().map(|row| (row.0, row.2));
    assert_eq!((first, &rows[1]), (Some((0, SURE)), &is(4, "isrc", SURE)));
}

// Each length fits all three tracks, and is closest to that of another one.
#[test]
fn a_whole_numbered_disc_with_nearly_equal_lengths_does_not_wait() {
    let tracks = release(&[
        ("Intro", 118),
        ("Evening Boat", 500),
        ("Intro", 119),
        ("Silver Lake", 600),
        ("Intro", 120),
    ]);
    check(
        "nearly-equal",
        &tracks,
        &[
            intro(120),
            ("", "Evening Boat", 500),
            intro(118),
            ("", "Silver Lake", 600),
            intro(119),
        ],
        &[0, 1, 2, 3, 4].map(|track| is(track, "length", SURE)),
    );
}

// Each length fits both tracks. A pair that waits settles nothing for the other
// file, so both wait.
#[test]
fn a_whole_disc_with_nearly_equal_lengths_and_no_numbers_waits() {
    let files = [("", "", "Intro", 118), ("", "", "Intro", 120)];
    let want = [(0, SAME), (1, SAME)];
    let tracks = release(&intros([118, 120]));
    check_numbered("nearly-equal-none", &tracks, &files, &want);
}

// Numbers through both sides: the place is the position.
#[test]
fn a_whole_record_with_nearly_equal_lengths_does_not_wait() {
    let tracks = sides(&[
        ("A1", "Intro", 118),
        ("A2", "Evening Boat", 500),
        ("B1", "Silver Lake", 600),
        ("B2", "Intro", 120),
    ]);
    let files = [
        ("1", "", "Intro", 118),
        ("2", "", "Evening Boat", 500),
        ("3", "", "Silver Lake", 600),
        ("4", "", "Intro", 120),
    ];
    let want = [0, 1, 2, 3].map(|track| (track, SURE));
    check_numbered("nearly-equal-sides", &tracks, &files, &want);
}

// ---- Whole albums with right numbers ----

/// The files of an album, one per track and in the same order: number, folder.
type Numbers = [(&'static str, &'static str); 7];

/// Two discs of 3 and 4 tracks. The two "Intro" are on the second one.
const ALBUM: [(u32, &str); 7] = [
    (1, "Evening Boat"),
    (1, "Silver Lake"),
    (1, "Paper Moon"),
    (2, "Intro"),
    (2, "Harbour Lights"),
    (2, "Ember Days"),
    (2, "Intro"),
];

/// The ways to number the release and the files: positions, if the release
/// states the disc, and the files.
fn albums() -> Vec<(&'static str, [&'static str; 7], bool, Numbers)> {
    let per_disc = ["1-01", "1-02", "1-03", "2-01", "2-02", "2-03", "2-04"];
    let through = ["1", "2", "3", "4", "5", "6", "7"];
    let again = ["1", "2", "3", "1", "2", "3", "4"];
    let no_disc = through.map(|number| (number, ""));
    let in_folders = |numbers: [&'static str; 7]| {
        let mut files = numbers.map(|number| (number, "cd1"));
        files[3..].iter_mut().for_each(|file| file.1 = "cd2");
        files
    };
    vec![
        ("one-disc", through, false, no_disc),
        ("discs-as-one", per_disc, false, no_disc),
        ("discs-not-known", per_disc, true, no_disc),
        ("discs-start-again", again, true, no_disc),
        ("release-counts-on", through, true, in_folders(again)),
        ("files-count-on", again, true, in_folders(through)),
        ("files-count-on", per_disc, true, in_folders(through)),
        ("both-start-again", again, true, in_folders(again)),
        ("both-count-on", through, true, in_folders(through)),
    ]
}

fn album_tracks(positions: [&str; 7], stated: bool, secs: [u64; 7]) -> Vec<ImportTrackDto> {
    let listed = positions.iter().zip(ALBUM).zip(secs);
    listed
        .map(|((position, (disc, title)), secs)| ImportTrackDto {
            disc: stated.then_some(disc),
            ..track(position, title, secs)
        })
        .collect()
}

/// (track, state) of the files, in the order of the album, for each order of
/// the selection that is tried: every rotation, forwards and backwards.
fn album_rows(
    tracks: &[ImportTrackDto],
    numbers: Numbers,
    secs: [u32; 7],
) -> Vec<Vec<Option<(usize, &'static str)>>> {
    let library = open("album");
    let specs: Vec<Numbered<'_>> = numbers
        .iter()
        .zip(ALBUM)
        .zip(secs)
        .map(|(((number, folder), (_, title)), secs)| (*number, *folder, title, secs))
        .collect();
    let files = write_numbered(&library, &specs);
    let mut all = Vec::new();
    for turn in 0..14 {
        let mut order: Vec<usize> = (0..7).collect();
        order.rotate_left(turn % 7);
        if turn >= 7 {
            order.reverse();
        }
        let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
        let pairing = library.pair(&paths, tracks);
        let mut rows = vec![None; 7];
        for (place, &i) in order.iter().enumerate() {
            rows[i] = row(&pairing, place).map(|(track, _, state)| (track, state));
        }
        all.push(rows);
    }
    all
}

#[track_caller]
fn right_and_silent(way: &str, tracks: &[ImportTrackDto], numbers: Numbers, secs: [u32; 7]) {
    let want: Vec<_> = (0..7).map(|track| Some((track, SURE))).collect();
    for rows in album_rows(tracks, numbers, secs) {
        assert_eq!(rows, want, "{way}, files of {secs:?}");
    }
}

/// The lengths of the release: the two "Intro" 2, 18 and 78 seconds apart.
const LENGTHS: [[u64; 7]; 3] = [
    [300, 400, 500, 212, 600, 700, 214],
    [300, 400, 500, 212, 600, 700, 230],
    [300, 400, 500, 290, 600, 700, 212],
];

#[test]
fn a_whole_album_without_lengths_pairs_silently() {
    let known = LENGTHS[0].map(|secs| secs as u32);
    for (way, positions, stated, numbers) in albums() {
        let silent = album_tracks(positions, stated, [0; 7]);
        right_and_silent(way, &silent, numbers, known);
        right_and_silent(way, &silent, numbers, [0; 7]);
        let tracks = album_tracks(positions, stated, LENGTHS[0]);
        right_and_silent(way, &tracks, numbers, [0; 7]);
    }
}

#[test]
fn a_whole_album_with_lengths_up_to_three_seconds_off_pairs_silently() {
    for (way, positions, stated, numbers) in albums() {
        for lengths in LENGTHS {
            let tracks = album_tracks(positions, stated, lengths);
            for off in [
                [0; 7],
                [0, 0, 0, 3, 0, 0, 0], // no. 4 is closer to the last track
                [3; 7],
                [-3; 7],
                [3, -3, 3, -3, 3, -3, 3],
                [-3, 3, -3, 3, -3, 3, -3],
            ] {
                let mut secs = [0; 7];
                for (n, secs) in secs.iter_mut().enumerate() {
                    *secs = (lengths[n] as i64 + off[n]) as u32;
                }
                right_and_silent(way, &tracks, numbers, secs);
            }
        }
    }
}

// Lengths up to 20 seconds off, and some that the release does not state. A
// pair can wait then, but none may be wrong without a wait.
#[test]
fn a_whole_album_with_lengths_further_off_has_no_silent_wrong_pair() {
    let mut seed = 1063u32;
    let mut random = |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % below
    };
    for (way, positions, stated, numbers) in albums() {
        for round in 0..15 {
            let mut listed = LENGTHS[round % LENGTHS.len()];
            let mut secs = [0; 7];
            for (n, secs) in secs.iter_mut().enumerate() {
                *secs = listed[n] as u32 + random(41) - 20;
                if round >= 9 && random(3) == 0 {
                    listed[n] = 0;
                }
            }
            let tracks = album_tracks(positions, stated, listed);
            for rows in album_rows(&tracks, numbers, secs) {
                let mut taken: Vec<usize> = rows.iter().flatten().map(|row| row.0).collect();
                taken.sort_unstable();
                let count = taken.len();
                taken.dedup();
                assert_eq!(taken.len(), count, "{way}: a track for two files, {rows:?}");
                for (n, row) in rows.iter().enumerate() {
                    assert!(
                        row.is_none_or(|(track, state)| track == n || state != SURE),
                        "{way}: file {n} of {secs:?}, tracks of {listed:?}, {rows:?}"
                    );
                }
            }
        }
    }
}

// The numbers of the release start again, so 4 is not the last track, although
// no other one has this number.
#[test]
fn numbers_that_start_again_name_no_track() {
    for positions in [
        ["1-01", "1-02", "1-03", "2-01", "2-02", "2-03", "2-04"],
        ["1", "2", "3", "1", "2", "3", "4"],
    ] {
        for stated in [true, false] {
            let tracks = album_tracks(positions, stated, [0; 7]);
            for number in ["4", "7", "1"] {
                let file = [(number, "", "Intro", 200)];
                check_numbered("start-again", &tracks, &file, &[(3, SAME)]);
            }
        }
    }
}

// Files 2 to 4 of the first disc, so no place agrees with a number.
#[test]
fn a_disc_before_the_number_is_not_a_part_of_it() {
    let ways: [Position; 6] = [
        |disc, n| format!("{disc}-{n}"),
        |disc, n| format!("{disc}.{n}"),
        |disc, n| format!("CD{disc}-{n}"),
        |disc, n| format!("D{disc}-{n}"),
        |disc, n| format!("Disc{disc}-{n}"),
        |disc, n| format!("{disc}/{n}"),
    ];
    for position in ways {
        let mut tracks = numbered_discs(position);
        tracks.iter_mut().for_each(|t| t.duration_secs = None);
        let rows = settled(
            "disc-before",
            &tracks,
            &[
                ("2", "cd1", "Silver Lake", 200),
                ("3", "cd1", "Intro", 200),
                ("4", "cd1", "Paper Moon", 200),
            ],
        );
        let want = [1, 2, 3].map(|track| Some((track, SURE)));
        assert_eq!(rows, want, "positions such as {:?}", position(1, 3));
    }
}

// ---- A close title and an unknown length, as the issue now says ----

// morningtrain and morningtraindub: 0.88, as above.
#[test]
fn a_length_at_the_position_disagrees_with_a_close_shared_title() {
    for (group, closest) in [([45, 100], 2), ([100, 45], 1), ([0, 45], 2)] {
        let library = open("disagree-close");
        let files = write(&library, &[("", "Morning Train (Dub)", 120)]);
        let [one, two] = group;
        let tracks = release(&[
            ("Evening Boat", 120),
            ("Morning Train", one),
            ("Morning Train", two),
        ]);
        let pairing = library.pair(&files, &tracks);
        assert_eq!(row(&pairing, 0), is(0, "disagree", WAITS), "{group:?}");
        let pair = pairing.pairs[0].as_ref().unwrap();
        assert_eq!(
            (pair.by_length, pair.by_title, pair.partner),
            (Some(0), Some(closest), None),
            "{group:?}"
        );
    }
    // "Morning Trains" is as close (0.85), so the title says nothing.
    let tracks = release(&[
        ("Evening Boat", 120),
        ("Morning Train", 45),
        ("Morning Train", 100),
        ("Morning Trains", 200),
    ]);
    let file = [("", "Morning Train (Dub)", 120)];
    check("disagree-no-lead", &tracks, &file, &[is(0, "length", SURE)]);
}

// Nothing can be compared with an unknown length, so a known length of a track
// is not better than none.
#[test]
fn a_file_without_a_length_goes_by_the_order_of_the_release() {
    for group in [[0, 200], [200, 0]] {
        let want = [is(G, "moved-title", SAME)];
        check("no-length", &elsewhere(&intros(group)), &[intro(0)], &want);
    }
}

// The two files differ only in their titles. The equal one gets what both
// want: the closest track, or the first one without lengths.
#[test]
fn an_equal_title_comes_before_a_close_one() {
    for (group, secs) in [
        ([100, 300], 150),
        ([100, 300], 101),
        ([0, 0], 150),
        ([0, 0], 0),
    ] {
        let tracks = elsewhere(&[("Morning Train", group[0]), ("Morning Train", group[1])]);
        for number in ["", "9"] {
            check_numbered(
                "equal-and-close",
                &tracks,
                &[
                    (number, "", "Morning Train (Dub)", secs),
                    (number, "", "Morning Train", secs),
                ],
                &[(G + 1, SAME), (G, SAME)],
            );
        }
    }
}

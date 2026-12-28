//! #1073: two pairs by title are a swap that waits only when the length of each
//! file fits the track of the other one and neither length fits its own track.
//! The order of the files does not matter.
//!
//! The expected pairs are from the issue, and those of the guards from the
//! guide, "Auto-match and pairs to check". Each case is paired with its files
//! in every order. In most cases the numbers of the files are on no track, so
//! that no length is at the same position and the titles make the pairs.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{track, Library};
use tagrex_commands::{ImportTrackDto, PairDto};

/// (track, basis, waits, [by_length, by_title, partner]) of a file.
type Row = Option<(usize, String, bool, [Option<usize>; 3])>;

/// A file: folder ("." is the album), track number, title and length.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), false, [None; 3]))
}

/// A pair by title that does not wait. The file is not at the track.
fn titled(track: usize) -> Row {
    sure(track, "moved-title")
}

/// One of two files that changed places: its own track, that of the other file,
/// and the other file.
fn swap(own: usize, other: usize, partner: usize) -> Row {
    let tracks = [Some(other), Some(own), Some(partner)];
    Some((own, "disagree".to_string(), true, tracks))
}

fn row(pair: &PairDto) -> Row {
    let tracks = [pair.by_length, pair.by_title, pair.partner];
    Some((pair.track, pair.basis.clone(), pair.waits, tracks))
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("swap-order-{n}"))
}

/// Write the files, with letters as names, which say nothing.
fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    specs
        .iter()
        .zip('a'..)
        .map(|((folder, number, title, secs), letter)| {
            std::fs::create_dir_all(library.dir.join(folder)).unwrap();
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

/// Pair the files in `order`. The pairs and their partners come back as places
/// in `files`.
fn pair_in(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    order: &[usize],
) -> Vec<Option<PairDto>> {
    let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
    let pairs = library.pair(&paths, tracks).pairs;
    let mut sorted = vec![None; files.len()];
    for (mut pair, &i) in pairs.into_iter().zip(order) {
        if let Some(pair) = &mut pair {
            pair.partner = pair.partner.map(|place| order[place]);
        }
        sorted[i] = pair;
    }
    sorted
}

#[track_caller]
fn check(tracks: &[ImportTrackDto], specs: &[Spec<'_>], want: &[Row]) {
    let library = open();
    let files = write(&library, specs);
    for order in every_order(files.len()) {
        let pairs = pair_in(&library, tracks, &files, &order);
        let rows: Vec<Row> = pairs.iter().map(|pair| row(pair.as_ref()?)).collect();
        assert_eq!(rows, want, "{specs:?} in the order {order:?}");
    }
}

const TRAIN: &str = "Morning Train";
const RAIN: &str = "Copper Rain";

/// Tracks 1 and 2 with these lengths, and two others.
fn tracks(train: u64, rain: u64) -> Vec<ImportTrackDto> {
    vec![
        track("1", TRAIN, train),
        track("2", RAIN, rain),
        track("3", "Silver Lake", 500),
        track("4", "Evening Boat", 600),
    ]
}

/// The files of tracks 1 and 2, at no track by their numbers.
fn files(train: u32, rain: u32) -> [Spec<'static>; 2] {
    [(".", "8", TRAIN, train), (".", "9", RAIN, rain)]
}

// ---- Criteria 1 to 3: one length fits its own track ----

#[test]
fn a_length_that_fits_its_own_track_is_no_swap() {
    for (listed, own) in [
        // The length of the first file fits both tracks, the other one does not
        // fit its own: 4 seconds.
        ([200, 203], [203, 199]),
        ([200, 203], [200, 199]),
        // The same for the second file.
        ([200, 203], [204, 200]),
        ([200, 203], [204, 203]),
        // Exactly 3 seconds off its own track, on the other side.
        ([200, 206], [203, 201]),
        ([200, 206], [205, 203]),
    ] {
        let want = [titled(0), titled(1)];
        check(&tracks(listed[0], listed[1]), &files(own[0], own[1]), &want);
        // The two tracks the other way round.
        check(&tracks(listed[1], listed[0]), &files(own[1], own[0]), &want);
    }
}

#[test]
fn two_lengths_that_fit_both_tracks_are_no_swap() {
    for own in [[200, 200], [202, 201], [203, 200], [200, 203]] {
        let want = [titled(0), titled(1)];
        check(&tracks(200, 203), &files(own[0], own[1]), &want);
        check(&tracks(200, 200), &files(own[0], own[1]), &want);
    }
}

// ---- Criterion 4: a swap as before ----

#[test]
fn two_files_that_fit_only_the_track_of_the_other_one_are_a_swap() {
    for (listed, own) in [
        ([200, 230], [230, 200]),
        // 3 seconds off the other track.
        ([200, 230], [233, 197]),
        ([200, 230], [227, 203]),
        // 4 seconds off its own track, and 1 or 2 off the other one.
        ([200, 205], [204, 201]),
        ([200, 206], [204, 202]),
        // More than a minute off its own track.
        ([200, 400], [400, 200]),
    ] {
        let want = [swap(0, 1, 1), swap(1, 0, 0)];
        check(&tracks(listed[0], listed[1]), &files(own[0], own[1]), &want);
    }
}

#[test]
fn one_length_that_fits_the_other_track_is_no_swap() {
    // The second file is 4 seconds off track 1, or 40, or has no length.
    for rain in [204, 240, 0] {
        let want = [titled(0), titled(1)];
        check(&tracks(200, 230), &files(230, rain), &want);
    }
    // The release does not state one of the lengths.
    for listed in [[200, 0], [0, 230]] {
        let want = [titled(0), titled(1)];
        check(&tracks(listed[0], listed[1]), &files(230, 200), &want);
    }
}

// ---- With other files, on a whole disc, on several discs ----

#[test]
fn other_files_do_not_matter() {
    let with = |own: [Spec<'static>; 2]| [own[0], own[1], (".", "4", "Evening Boat", 600)];
    let want = [titled(0), titled(1), sure(3, "length")];
    check(&tracks(200, 203), &with(files(204, 200)), &want);
    let want = [swap(0, 1, 1), swap(1, 0, 0), sure(3, "length")];
    check(&tracks(200, 230), &with(files(230, 200)), &want);
}

// A swap, and two pairs of which one length fits its own track.
#[test]
fn each_two_files_are_checked_on_their_own() {
    let mut tracks = tracks(200, 230);
    tracks[2].duration_secs = Some(300);
    tracks[3].duration_secs = Some(303);
    tracks.push(track("5", "Outro Theme", 900));
    let [train, rain] = files(230, 200);
    let others = [
        (".", "10", "Silver Lake", 304),
        (".", "11", "Evening Boat", 300),
    ];
    let want = [swap(0, 1, 1), swap(1, 0, 0), titled(2), titled(3)];
    check(&tracks, &[train, rain, others[0], others[1]], &want);
}

// Each file has the number of another track, whose length is far from its own.
#[test]
fn on_a_whole_disc_the_same_rule_applies() {
    let last = [
        (".", "1", "Silver Lake", 500),
        (".", "2", "Evening Boat", 600),
    ];
    let with = |train, rain| {
        [
            (".", "3", TRAIN, train),
            (".", "4", RAIN, rain),
            last[0],
            last[1],
        ]
    };
    let want = [titled(0), titled(1), titled(2), titled(3)];
    check(&tracks(200, 203), &with(204, 200), &want);
    check(&tracks(200, 203), &with(203, 199), &want);
    let want = [swap(0, 1, 1), swap(1, 0, 0), titled(2), titled(3)];
    check(&tracks(200, 206), &with(204, 202), &want);
}

#[test]
fn on_several_discs_and_on_vinyl_the_same_rule_applies() {
    // Disc 2 has the two tracks that are near each other.
    let mut discs = tracks(200, 203);
    discs.rotate_left(2);
    for (n, track) in discs.iter_mut().enumerate() {
        track.disc = Some(if n < 2 { 1 } else { 2 });
        track.position = (n % 2 + 1).to_string();
    }
    discs.push(ImportTrackDto {
        disc: Some(2),
        ..track("3", "Outro Theme", 900)
    });
    let on_disc = |train, rain| [("cd2", "8", TRAIN, train), ("cd2", "9", RAIN, rain)];
    check(&discs, &on_disc(204, 200), &[titled(2), titled(3)]);
    discs[3].duration_secs = Some(230);
    let want = [swap(2, 3, 1), swap(3, 2, 0)];
    check(&discs, &on_disc(230, 200), &want);

    let mut sides = tracks(200, 203);
    for (track, side) in sides.iter_mut().zip(["A1", "A2", "B1", "B2"]) {
        track.position = side.to_string();
    }
    check(&sides, &files(204, 200), &[titled(0), titled(1)]);
}

// Track 1 has the length of two other files, and both have the length of its
// file. Each of the three is in a swap, and the first one can name only one of
// the others. The issue does not say which, but the order must not decide.
#[test]
fn a_file_in_two_swaps_does_not_depend_on_the_order() {
    let library = open();
    let mut tracks = tracks(200, 230);
    tracks[2].duration_secs = Some(230);
    let own = files(230, 200);
    let files = write(&library, &[own[0], own[1], (".", "10", "Silver Lake", 200)]);
    let first = pair_in(&library, &tracks, &files, &[0, 1, 2]);
    for order in every_order(3) {
        let pairs = pair_in(&library, &tracks, &files, &order);
        let rows: Vec<Row> = pairs.iter().map(|pair| row(pair.as_ref()?)).collect();
        assert_eq!(rows[1], swap(1, 0, 0), "{order:?}");
        assert_eq!(rows[2], swap(2, 0, 0), "{order:?}");
        // The track of a file is its place here, so the two agree.
        let train = pairs[0].as_ref().unwrap();
        assert!(matches!(train.partner, Some(1 | 2)), "{train:?}");
        assert_eq!(
            rows[0],
            swap(0, train.by_length.unwrap(), train.by_length.unwrap())
        );
        assert_eq!(pairs, first, "in the order {order:?}");
    }
}

// ---- A pair that waits for another reason ----

// The file "Intro" fits both tracks with this title, so it waits for that
// (#1063). The other file is 4 seconds off its own track and 2 off this one.
#[test]
fn a_pair_that_is_no_swap_keeps_its_other_question() {
    let library = open();
    let tracks = [
        track("1", "Intro", 200),
        track("2", RAIN, 201),
        track("3", "Intro", 203),
        track("4", "Evening Boat", 600),
    ];
    let files = write(&library, &[(".", "8", "Intro", 202), (".", "9", RAIN, 205)]);
    for order in every_order(2) {
        let pairs = pair_in(&library, &tracks, &files, &order);
        let intro = pairs[0].as_ref().unwrap();
        assert_eq!(
            (intro.track, &*intro.basis),
            (2, "moved-title"),
            "{order:?}"
        );
        assert!(intro.waits && intro.same_title, "{order:?}: {intro:?}");
        let rain = pairs[1].as_ref().and_then(row);
        assert_eq!(rain, titled(1), "{order:?}");
    }
}

//! #1070: disc tags count only when they name the same discs as the release,
//! not only the same number of discs. Otherwise the discs come from the
//! folders, or the files count as one disc.
//!
//! The expected pairs are from the issue and from the guide, "Auto-match and
//! pairs to check". Criterion 3 compares files that differ only in their disc
//! tag, so there the pairs with the disc tag 1 are the expected ones.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits) of a file.
type Row<'a> = Option<(usize, &'a str, bool)>;

/// A file: disc tag, track number, title and length. Empty: no tag.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

fn sure(track: usize, basis: &str) -> Row<'_> {
    Some((track, basis, false))
}

fn waits(track: usize, basis: &str) -> Row<'_> {
    Some((track, basis, true))
}

fn rows(pairing: &PairingDto) -> Vec<Row<'_>> {
    pairing
        .pairs
        .iter()
        .map(|pair| pair.as_ref().map(|p| (p.track, p.basis.as_str(), p.waits)))
        .collect()
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("other-disc-tag-{n}"))
}

/// Write the files into `folder`, with letters as names, which say nothing.
fn write(library: &Library, folder: &str, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    std::fs::create_dir_all(library.dir.join(folder)).unwrap();
    specs
        .iter()
        .zip('a'..)
        .map(|((disc, number, title, secs), letter)| {
            let tags: Vec<(TagField, &str)> = [
                (TagField::DiscNumber, *disc),
                (TagField::TrackNumber, *number),
                (TagField::Title, *title),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .collect();
            let name = format!("{folder}/{letter}.flac");
            library.tagged(&name, AudioFormat::Flac, &flac(*secs), &tags)
        })
        .collect()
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

/// Tracks at these positions with `TITLES` in turn. A length of 0 is unknown.
fn listed(positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    assert_eq!(positions.len(), secs.len());
    let tracks = positions.iter().zip(TITLES).zip(secs);
    tracks
        .map(|((position, title), secs)| track(position, title, *secs))
        .collect()
}

/// The release of one disc in most of the tests.
fn four() -> Vec<ImportTrackDto> {
    listed(&["1", "2", "3", "4"], &[200, 230, 260, 290])
}

fn on_discs(discs: &[u32], mut tracks: Vec<ImportTrackDto>) -> Vec<ImportTrackDto> {
    assert_eq!(discs.len(), tracks.len());
    for (track, disc) in tracks.iter_mut().zip(discs) {
        track.disc = Some(*disc);
    }
    tracks
}

/// Every order of `n` files.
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

/// The pairs of `files` in every order, and where their discs come from.
#[track_caller]
fn check(
    library: &Library,
    tracks: &[ImportTrackDto],
    files: &[PathBuf],
    want: &[Row<'_>],
    discs: &str,
) {
    for order in every_order(files.len()) {
        let paths: Vec<PathBuf> = order.iter().map(|&i| files[i].clone()).collect();
        let pairing = library.pair(&paths, tracks);
        let expected: Vec<Row<'_>> = order.iter().map(|&i| want[i]).collect();
        assert_eq!(rows(&pairing), expected, "in the order {order:?}");
        assert_eq!(pairing.discs, discs, "in the order {order:?}");
    }
}

/// Disc tags that all name one disc that is not disc 1.
const OTHER: [&str; 7] = ["2", "2/2", "0", "02", "3", "3/3", "2/1"];

// ---- Criteria 1 to 3: a release of one disc ----

// One file for each rule that the disc can stop: the length at the same
// position, the number alone, the length at another position, and no track.
#[test]
fn files_of_another_disc_pair_with_a_release_of_one_disc() {
    let library = open();
    let want = [
        sure(0, "length"),
        waits(1, "number"),
        // Number 3 is free and 31 seconds off (#1069).
        waits(3, "length-moved"),
        None,
    ];
    for (n, disc) in ["1", "2", "2/2", "0"].into_iter().enumerate() {
        let specs = [
            (disc, "1", "", 200),
            (disc, "2", "", 0),
            (disc, "3", "", 291),
            (disc, "4", "", 0),
        ];
        let files = write(&library, &format!("Album {n}"), &specs);
        // The tag 1 counts, the others do not.
        let discs = if disc == "1" { "tags" } else { "one" };
        check(&library, &four(), &files, &want, discs);
    }
}

/// Selections in which each rule of the guide makes a pair. The disc tag is
/// filled in by the test.
fn selections() -> Vec<(Vec<ImportTrackDto>, Vec<Spec<'static>>)> {
    let mut coded = four();
    coded[3].isrc = Some("GBAYE1234567".to_string());
    let mut alike = four();
    alike[2].title = "Morning Train".to_string();
    let mut mixes = listed(&["1", "2"], &[0, 0]);
    mixes[0].title = "Silver Lake (Mix A)".to_string();
    mixes[1].title = "Silver Lake (Mix B)".to_string();
    vec![
        // A part of the disc.
        (four(), vec![("", "2", "", 231), ("", "4", "", 200)]),
        // No numbers, so the place in the list counts.
        (four(), vec![("", "", "", 200), ("", "", "", 290)]),
        // The titles changed places, and a title that is not on the release.
        (
            four(),
            vec![
                ("", "1", "Copper Rain", 200),
                ("", "2", "Morning Train", 230),
                ("", "3", "Nothing Alike", 0),
                ("", "4", "Nothing Alike", 200),
            ],
        ),
        // More files than tracks.
        (
            four(),
            vec![
                ("", "1", "", 200),
                ("", "2", "", 230),
                ("", "3", "", 260),
                ("", "4", "", 0),
                ("", "5", "", 290),
                ("", "6", "", 400),
            ],
        ),
        // The number is on no track, or on two files.
        (four(), vec![("", "9", "", 260), ("", "9", "", 0)]),
        // Two tracks have one title.
        (
            alike,
            vec![
                ("", "9", "Morning Train", 260),
                ("", "8", "Morning Train", 0),
            ],
        ),
        // A title that is close to two tracks: both are 0.92.
        (mixes, vec![("", "2", "Silver Lake (Mix C)", 0)]),
        (coded, vec![("", "1", "", 290), ("", "4", "", 200)]),
        // A record.
        (
            listed(&["A1", "A2", "B1", "B2"], &[200, 230, 260, 290]),
            vec![
                ("", "A1", "", 200),
                ("", "A2", "", 0),
                ("", "B1", "", 291),
                ("", "B2", "", 0),
            ],
        ),
        // The second record of a set as a release of its own.
        (
            listed(&["C1", "C2", "D1", "D2"], &[200, 230, 260, 290]),
            vec![("", "C2", "", 230), ("", "D1", "", 0), ("", "D2", "", 200)],
        ),
    ]
}

#[test]
fn another_disc_tag_on_all_files_gives_the_pairs_of_disc_1() {
    let library = open();
    for (n, (tracks, specs)) in selections().into_iter().enumerate() {
        let with = |disc| -> Vec<Spec<'_>> {
            let specs = specs.iter();
            specs
                .map(|&(_, no, title, secs)| (disc, no, title, secs))
                .collect()
        };
        let first = write(&library, &format!("Album {n}"), &with("1"));
        let want = library.pair(&first, &tracks).pairs;
        assert!(want.iter().any(Option::is_some), "selection {n}");
        for (m, disc) in OTHER.into_iter().enumerate() {
            let files = write(&library, &format!("Album {n} {m}"), &with(disc));
            // All fields of the pairs, also those that say why one waits.
            let got = library.pair(&files, &tracks).pairs;
            assert_eq!(got, want, "selection {n}, disc tag {disc:?}");
        }
    }
}

#[test]
fn one_disc_written_in_several_ways_is_one_disc() {
    let library = open();
    let specs = [
        ("2", "1", "", 200),
        ("2/2", "2", "", 0),
        ("02", "4", "", 290),
    ];
    let files = write(&library, "Album", &specs);
    let want = [sure(0, "length"), waits(1, "number"), sure(3, "length")];
    check(&library, &four(), &files, &want, "one");
}

#[test]
fn an_mp3_and_a_wav_of_another_disc_pair_too() {
    let library = open();
    let tags = [
        (TagField::DiscNumber, "2/2"),
        (TagField::TrackNumber, "2/4"),
    ];
    let files = [
        library.tagged("a.mp3", AudioFormat::Mp3, &mp3(20), &tags),
        library.tagged("b.wav", AudioFormat::Wav, &wav(20), &tags),
    ];
    let tracks = listed(&["1", "2", "3", "4"], &[40, 20, 60, 90]);
    for file in files {
        check(&library, &tracks, &[file], &[sure(1, "length")], "one");
    }
}

// Before the change such a title already turned the wrong tags off.
#[test]
fn a_clear_title_still_pairs_whatever_the_disc_tag() {
    let library = open();
    for (n, disc) in OTHER.into_iter().enumerate() {
        let specs = [(disc, "1", "Silver Lake", 0), (disc, "3", "", 290)];
        let files = write(&library, &format!("Album {n}"), &specs);
        // Number 3 is taken by the title, so the length alone says track 4.
        let want = [sure(2, "moved-title"), sure(3, "length-moved")];
        check(&library, &four(), &files, &want, "one");
    }
}

#[test]
fn different_disc_tags_on_a_release_of_one_disc_pair_as_before() {
    let library = open();
    for (n, [one, two]) in [["1", "2"], ["2", "3"], ["", "2"], ["", "1"]]
        .into_iter()
        .enumerate()
    {
        // A part of the disc, so each file is at its number.
        let specs = [(one, "2", "", 230), (two, "4", "", 290)];
        let files = write(&library, &format!("Album {n}"), &specs);
        let want = [sure(1, "length"), sure(3, "length")];
        check(&library, &four(), &files, &want, "one");
    }
}

// The release says disc 2, as a source can do for the second disc of a set.
#[test]
fn a_release_of_disc_2_alone_counts_the_tags_of_disc_2_only() {
    let library = open();
    let tracks = on_discs(&[2; 4], four());
    let want = [sure(0, "length"), waits(1, "number"), sure(3, "length")];
    for (n, (disc, discs)) in [("2", "tags"), ("2/2", "tags"), ("1", "one"), ("3", "one")]
        .into_iter()
        .enumerate()
    {
        let specs = [
            (disc, "1", "", 200),
            (disc, "2", "", 0),
            (disc, "4", "", 290),
        ];
        let files = write(&library, &format!("Album {n}"), &specs);
        check(&library, &tracks, &files, &want, discs);
    }
}

#[test]
fn a_disc_folder_counts_when_the_tags_do_not() {
    let library = open();
    // The folder of disc 2 is not on the release either.
    for (folder, discs) in [("CD1", "folders"), ("Disc 1", "folders"), ("CD2", "one")] {
        let specs = [("2", "1", "", 200), ("2", "2", "", 0), ("2", "4", "", 290)];
        let files = write(&library, folder, &specs);
        let want = [sure(0, "length"), waits(1, "number"), sure(3, "length")];
        check(&library, &four(), &files, &want, discs);
    }
}

// ---- Criterion 4: a release of several discs ----

/// Two discs of two tracks. The numbers start again on the second one.
fn two_discs([one, two]: [u32; 2]) -> Vec<ImportTrackDto> {
    let tracks = listed(&["1", "2", "1", "2"], &[200, 230, 260, 290]);
    on_discs(&[one, one, two, two], tracks)
}

/// All four files with these two disc tags, each with the length of its track.
fn whole_set<'a>(one: &'a str, two: &'a str) -> [Spec<'a>; 4] {
    [
        (one, "1", "", 200),
        (one, "2", "", 230),
        (two, "1", "", 260),
        (two, "2", "", 290),
    ]
}

const IN_PLACE: [Row<'static>; 4] = [
    Some((0, "length", false)),
    Some((1, "length", false)),
    Some((2, "length", false)),
    Some((3, "length", false)),
];

// The files count as one disc then, in the order of the tags and the numbers.
#[test]
fn as_many_discs_as_the_release_are_not_the_same_discs() {
    let library = open();
    for (n, (one, two)) in [
        ("2", "3"),
        ("2/3", "3/3"),
        ("3", "4"),
        ("0", "1"),
        ("1", "3"),
    ]
    .into_iter()
    .enumerate()
    {
        let files = write(&library, &format!("Album {n}"), &whole_set(one, two));
        check(&library, &two_discs([1, 2]), &files, &IN_PLACE, "one");
    }
    // The release has the discs 2 and 3, and the files say 1 and 2.
    let files = write(&library, "Later", &whole_set("1", "2"));
    check(&library, &two_discs([2, 3]), &files, &IN_PLACE, "one");
}

#[test]
fn three_discs_with_one_other_disc_do_not_count() {
    let library = open();
    let tracks = on_discs(&[1, 2, 3], listed(&["1", "1", "1"], &[200, 200, 200]));
    for (folder, last, discs) in [("Same", "3", "tags"), ("Other", "4", "one")] {
        let specs = [
            ("1", "1", "", 200),
            ("2", "1", "", 200),
            (last, "1", "", 200),
        ];
        let files = write(&library, folder, &specs);
        // As one disc the place of each file comes from the disc tag.
        check(&library, &tracks, &files, &IN_PLACE[..3], discs);
    }
}

#[test]
fn the_folders_give_the_discs_when_the_tags_name_others() {
    // The same lengths on both discs, so only the disc tells the files apart.
    let mut tracks = two_discs([1, 2]);
    tracks[2].duration_secs = Some(200);
    tracks[3].duration_secs = Some(230);
    // Both ways round: the folder counts, not the order of the tags.
    for [one, two] in [["2", "3"], ["3", "2"]] {
        let library = open();
        let first = [(one, "1", "", 200), (one, "2", "", 230)];
        let second = [(two, "1", "", 200), (two, "2", "", 230)];
        let mut files = write(&library, "cd1", &first);
        files.extend(write(&library, "cd2", &second));
        check(&library, &tracks, &files, &IN_PLACE, "folders");
    }
}

// Tags that do not count say nothing about a file outside the disc folders, so
// its disc is not known (#1061).
#[test]
fn a_file_outside_the_folders_has_no_disc_when_the_tags_do_not_count() {
    let library = open();
    let mut files = write(&library, "cd1", &[("2", "1", "", 200)]);
    files.extend(write(&library, "cd2", &[("3", "1", "", 260)]));
    files.extend(write(&library, "Album", &[("3", "2", "", 290)]));
    let want = [
        sure(0, "length"),
        sure(2, "length"),
        waits(3, "length-moved"),
    ];
    check(&library, &two_discs([1, 2]), &files, &want, "folders");
    let pairing = library.pair(&files, &two_discs([1, 2]));
    assert!(pairing.pairs[2].as_ref().unwrap().no_disc, "{pairing:?}");
}

// No selected file has a known disc, so the release is one disc for all of them
// (#1061), and here its numbers count through.
#[test]
fn a_file_without_a_tag_is_no_exception_when_the_tags_do_not_count() {
    let library = open();
    let tracks = on_discs(&[1, 1, 2, 2], four());
    let specs = [("", "1", "", 200), ("2", "3", "", 260), ("3", "4", "", 0)];
    let files = write(&library, "Album", &specs);
    let want = [sure(0, "length"), sure(2, "length"), waits(3, "number")];
    check(&library, &tracks, &files, &want, "one");
    let pairing = library.pair(&files, &tracks);
    assert!(pairing.pairs.iter().flatten().all(|pair| !pair.no_disc));
}

// ---- Criterion 5: the same discs, as before ----

#[test]
fn tags_that_name_the_discs_of_the_release_still_count() {
    let library = open();
    for (n, discs) in [[1, 2], [2, 3], [1, 3]].into_iter().enumerate() {
        // Disc by disc, with the same lengths on both.
        let mut tracks = two_discs(discs);
        tracks[2].duration_secs = Some(200);
        tracks[3].duration_secs = None;
        let [one, two] = discs.map(|disc| disc.to_string());
        let specs = [
            (&*one, "1", "", 200),
            (&*one, "2", "", 230),
            (&*two, "1", "", 200),
            (&*two, "2", "", 200),
        ];
        let files = write(&library, &format!("Album {n}"), &specs);
        let want = [IN_PLACE[0], IN_PLACE[1], IN_PLACE[2], waits(3, "number")];
        check(&library, &tracks, &files, &want, "tags");
        // Without one of the files the tags still name both discs.
        check(&library, &tracks, &files[1..], &want[1..], "tags");
    }
}

#[test]
fn a_clear_title_on_another_disc_still_turns_the_tags_off() {
    let library = open();
    let specs = [("1", "1", "Silver Lake", 0), ("2", "1", "Morning Train", 0)];
    let files = write(&library, "Album", &specs);
    let want = [sure(2, "moved-title"), sure(0, "moved-title")];
    check(&library, &two_discs([1, 2]), &files, &want, "one");
}

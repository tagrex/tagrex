//! #1061: one file without a known disc must not turn off the disc pairing of
//! a release with two or more discs. Such an extra file pairs after all others
//! with a track that is still free, by ISRC or title. By its length alone it
//! waits for the user.
//!
//! The expected pairs are from the issue and from the guide, "Auto-match and
//! pairs to check". Most files here state no title, and the two discs have the
//! same lengths, so a pair on the wrong disc shows no other sign.

mod pairing_harness;

use std::path::{Path, PathBuf};

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagEngine, TagField};

/// (track, basis, waits) of a file.
type Row<'a> = Option<(usize, &'a str, bool)>;

const EVIDENT: bool = false;
const WAITS: bool = true;

fn row(pairing: &PairingDto, file: usize) -> Row<'_> {
    pairing.pairs[file]
        .as_ref()
        .map(|pair| (pair.track, pair.basis.as_str(), pair.waits))
}

/// The row of an extra file. It has no position, so "moved" says nothing about
/// it and the issue does not name the basis: every title pair is `title` here.
fn extra_row(pairing: &PairingDto, file: usize) -> Row<'_> {
    row(pairing, file).map(|(track, basis, waits)| match basis {
        "close-title" | "moved-title" => (track, "title", waits),
        _ => (track, basis, waits),
    })
}

/// Write a FLAC at `name`, which may name a folder, and check its length.
fn file(library: &Library, name: &str, secs: u32, tags: &[(TagField, &str)]) -> PathBuf {
    file_of(library, name, AudioFormat::Flac, &flac(secs), secs, tags)
}

fn file_of(
    library: &Library,
    name: &str,
    format: AudioFormat,
    bytes: &[u8],
    secs: u32,
    tags: &[(TagField, &str)],
) -> PathBuf {
    std::fs::create_dir_all(library.dir.join(name).parent().unwrap()).unwrap();
    let path = library.tagged(name, format, bytes, tags);
    // The frames of an MP3 end a little before or after the full second.
    let read = TagEngine::read_duration(&path).unwrap().as_secs();
    assert!(read.abs_diff(secs.into()) <= 1, "{name}: {read} seconds");
    path
}

fn number(value: &str) -> (TagField, &str) {
    (TagField::TrackNumber, value)
}

fn disc(value: &str) -> (TagField, &str) {
    (TagField::DiscNumber, value)
}

fn title(value: &str) -> (TagField, &str) {
    (TagField::Title, value)
}

fn isrc(value: &str) -> (TagField, &str) {
    (TagField::Isrc, value)
}

fn on_disc(disc: u32, position: &str, title: &str, secs: u64) -> ImportTrackDto {
    let mut listed = track(position, title, secs);
    listed.disc = Some(disc);
    listed
}

/// Two discs of three tracks, with the same lengths on both.
fn two_discs() -> Vec<ImportTrackDto> {
    vec![
        on_disc(1, "1", "Morning Train", 10),
        on_disc(1, "2", "Evening Boat", 20),
        on_disc(1, "3", "Silver Lake", 30),
        on_disc(2, "1", "Golden Hour", 10),
        on_disc(2, "2", "Paper Moon", 20),
        on_disc(2, "3", "Winter Coat", 30),
    ]
}

/// All of `two_discs` but "Evening Boat" (track 1) and "Paper Moon" (4), which
/// stay free. The files of `cd2` come first. No tags.
fn all_but_the_second_tracks(library: &Library) -> (Vec<PathBuf>, Vec<Row<'static>>) {
    let files = vec![
        file(library, "cd2/a.flac", 10, &[number("1")]),
        file(library, "cd2/c.flac", 30, &[title("Winter Coat")]),
        file(library, "cd1/a.flac", 10, &[number("1")]),
        file(library, "cd1/c.flac", 30, &[title("Silver Lake")]),
    ];
    // The third file of a disc is second in its folder: its length is at
    // another position, and its title settles it before that.
    let want = vec![
        Some((3, "length", EVIDENT)),
        Some((5, "moved-title", EVIDENT)),
        Some((0, "length", EVIDENT)),
        Some((2, "moved-title", EVIDENT)),
    ];
    (files, want)
}

/// Pair `known` alone, then with `extra` at every place in the selection. The
/// files with a disc must get `want` each time and the extra one `want_extra`.
fn at_every_place(
    library: &Library,
    tracks: &[ImportTrackDto],
    known: &[PathBuf],
    want: &[Row<'_>],
    extra: &Path,
    want_extra: Row<'_>,
) {
    let alone = library.pair(known, tracks);
    let rows: Vec<Row> = (0..known.len()).map(|i| row(&alone, i)).collect();
    assert_eq!(rows, want, "without the extra file");
    for place in 0..=known.len() {
        let mut files = known.to_vec();
        files.insert(place, extra.to_path_buf());
        let pairing = library.pair(&files, tracks);
        let rows: Vec<Row> = (0..files.len())
            .filter(|&i| i != place)
            .map(|i| row(&pairing, i))
            .collect();
        let name = extra.strip_prefix(&library.dir).unwrap().display();
        assert_eq!(rows, want, "the files with a disc, {name} at {place}");
        assert_eq!(extra_row(&pairing, place), want_extra, "{name} at {place}");
    }
}

// ---- The files that have a disc ----

// The example of the issue: no tags, cd2 first, and one more file from the
// album folder or from a folder that names no disc of the release.
#[test]
fn an_extra_file_does_not_swap_the_discs_of_the_folders() {
    let library = Library::open("stray-folders");
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd2/b.flac", 20, &[]),
        file(&library, "cd2/c.flac", 30, &[]),
        file(&library, "cd1/a.flac", 10, &[]),
        file(&library, "cd1/b.flac", 20, &[]),
        file(&library, "cd1/c.flac", 30, &[]),
    ];
    let want = [3, 4, 5, 0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    for name in ["Bonus.flac", "cd3/a.flac", "Extras/b.flac"] {
        let extra = file(&library, name, 20, &[]);
        at_every_place(&library, &two_discs(), &known, &want, &extra, None);
    }
}

// Files of one disc only: the whole other disc is free, and an extra file must
// not move them there.
#[test]
fn an_extra_file_does_not_move_the_files_of_a_single_selected_disc() {
    let library = Library::open("stray-one-disc-selected");
    let known = [
        file(&library, "Disc 2/a.flac", 10, &[]),
        file(&library, "Disc 2/b.flac", 20, &[]),
        file(&library, "Disc 2/c.flac", 30, &[]),
    ];
    let want = [3, 4, 5].map(|track| Some((track, "length", EVIDENT)));
    let extra = file(&library, "Bonus.flac", 50, &[title("Evening Boat")]);
    let found = Some((1, "title", EVIDENT));
    at_every_place(&library, &two_discs(), &known, &want, &extra, found);
}

#[test]
fn an_extra_file_without_a_disc_tag_does_not_turn_off_the_disc_tags() {
    let library = Library::open("stray-tags");
    let mp3_file = |name, secs, tags: &[(TagField, &str)]| {
        file_of(&library, name, AudioFormat::Mp3, &mp3(secs), secs, tags)
    };
    let known = [
        mp3_file("d.mp3", 10, &[disc("2/2"), number("1/3")]),
        file(&library, "e.flac", 20, &[disc("2"), number("2")]),
        file_of(
            &library,
            "f.wav",
            AudioFormat::Wav,
            &wav(30),
            30,
            &[disc("2"), number("3")],
        ),
        mp3_file("a.mp3", 10, &[disc("1/2"), number("1/3")]),
        file(&library, "b.flac", 20, &[disc("1"), number("2")]),
        file(&library, "c.flac", 30, &[disc("01"), number("3")]),
    ];
    let want = [3, 4, 5, 0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    let extras = [
        file(&library, "Bonus.flac", 20, &[]),
        mp3_file("bonus.mp3", 20, &[number("2")]),
        file(&library, "cd3/x.flac", 20, &[number("2")]),
    ];
    for extra in &extras {
        at_every_place(&library, &two_discs(), &known, &want, extra, None);
    }
}

// A file in `cd2` without a disc tag is a file of disc 2 like the others, and
// its track number ranks it among them. All lengths are equal, so a wrong
// place on the disc would be a wrong pair that does not wait.
#[test]
fn a_file_without_a_disc_tag_takes_the_disc_and_the_place_from_its_folder() {
    let library = Library::open("stray-tag-from-folder");
    let mut tracks = two_discs();
    for listed in &mut tracks {
        listed.duration_secs = Some(10);
    }
    let known = [
        file(&library, "cd2/a.flac", 10, &[disc("2"), number("1")]),
        file(&library, "cd2/b.flac", 10, &[disc("2"), number("2")]),
        file(&library, "cd2/c.flac", 10, &[number("3")]),
        file(&library, "cd1/a.flac", 10, &[disc("1"), number("1")]),
        file(&library, "cd1/b.flac", 10, &[number("2")]),
        file(&library, "cd1/c.flac", 10, &[disc("1"), number("3")]),
    ];
    let want = [3, 4, 5, 0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    let extra = file(&library, "Bonus.flac", 10, &[number("3")]);
    at_every_place(&library, &tracks, &known, &want, &extra, None);
}

// The tagged files are not in disc folders, the file without a tag is.
#[test]
fn a_folder_gives_the_disc_to_the_one_file_without_a_tag() {
    let library = Library::open("stray-tag-one-folder");
    let files = [
        file(&library, "Disc 2/z.flac", 30, &[number("3")]),
        file(&library, "d.flac", 10, &[disc("2"), number("1")]),
        file(&library, "e.flac", 20, &[disc("2"), number("2")]),
        file(&library, "a.flac", 10, &[disc("1"), number("1")]),
        file(&library, "b.flac", 20, &[disc("1"), number("2")]),
        file(&library, "c.flac", 30, &[disc("1"), number("3")]),
    ];
    let pairing = library.pair(&files, &two_discs());
    let rows: Vec<Row> = (0..files.len()).map(|i| row(&pairing, i)).collect();
    let want = [5, 3, 4, 0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    assert_eq!(rows, want);
}

// The disc tags are crossed and the titles say so, so the folders count. The
// extra file has a disc tag too, which is as unusable as the others: it has no
// known disc, and its title finds the free track on the other disc.
#[test]
fn contradicted_disc_tags_leave_the_folders_in_force() {
    let library = Library::open("stray-contradicted");
    let known = [
        file(
            &library,
            "cd2/a.flac",
            10,
            &[disc("1"), number("1"), title("Golden Hour")],
        ),
        file(
            &library,
            "cd2/b.flac",
            20,
            &[disc("1"), number("2"), title("Paper Moon")],
        ),
        file(
            &library,
            "cd1/a.flac",
            10,
            &[disc("2"), number("1"), title("Morning Train")],
        ),
        file(
            &library,
            "cd1/b.flac",
            20,
            &[disc("2"), number("2"), title("Evening Boat")],
        ),
    ];
    let want = [3, 4, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    let untagged = file(&library, "Bonus.flac", 50, &[]);
    at_every_place(&library, &two_discs(), &known, &want, &untagged, None);
    let tagged = file(&library, "x.flac", 50, &[disc("1"), title("Winter Coat")]);
    let found = Some((5, "title", EVIDENT));
    at_every_place(&library, &two_discs(), &known, &want, &tagged, found);
}

// Two titles of disc 2 changed places. `partner` is an index into the paths,
// so it moves with the extra file.
#[test]
fn a_swap_on_a_disc_still_names_both_files() {
    let library = Library::open("stray-swap");
    let known = [
        file(
            &library,
            "cd2/a.flac",
            20,
            &[number("1"), title("Golden Hour")],
        ),
        file(
            &library,
            "cd2/b.flac",
            10,
            &[number("2"), title("Paper Moon")],
        ),
        file(&library, "cd1/a.flac", 10, &[number("1")]),
        file(&library, "cd1/b.flac", 20, &[number("2")]),
    ];
    let extra = file(&library, "Bonus.flac", 50, &[]);
    for place in 0..=known.len() {
        let mut files = known.to_vec();
        files.insert(place, extra.to_path_buf());
        let pairing = library.pair(&files, &two_discs());
        let at = |i: usize| if i < place { i } else { i + 1 };
        let whole = |i: usize| {
            pairing.pairs[at(i)].as_ref().map(|p| {
                (
                    p.track,
                    p.basis.as_str(),
                    p.by_length,
                    p.by_title,
                    p.partner,
                )
            })
        };
        assert_eq!(
            [whole(0), whole(1), whole(2), whole(3)],
            [
                Some((3, "disagree", Some(4), Some(3), Some(at(1)))),
                Some((4, "disagree", Some(3), Some(4), Some(at(0)))),
                Some((0, "length", None, None, None)),
                Some((1, "length", None, None, None)),
            ],
            "the extra file at {place}"
        );
        let waits = |i: usize| row(&pairing, at(i)).unwrap().2;
        assert_eq!([0, 1, 2, 3].map(waits), [WAITS, WAITS, EVIDENT, EVIDENT]);
        assert_eq!(row(&pairing, place), None);
    }
}

// A file that has a disc and finds no track there does not look on the other
// disc, also when the extra file does.
#[test]
fn a_file_left_over_on_its_disc_stays_without_a_track() {
    let library = Library::open("stray-left-over");
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd2/b.flac", 20, &[]),
        file(&library, "cd2/c.flac", 30, &[]),
        file(&library, "cd2/d.flac", 50, &[title("Evening Boat")]),
        file(&library, "cd1/a.flac", 10, &[]),
    ];
    let length = |track| Some((track, "length", EVIDENT));
    let want = [length(3), length(4), length(5), None, length(0)];
    let extra = file(&library, "Bonus.flac", 50, &[title("Evening Boat")]);
    let found = Some((1, "title", EVIDENT));
    at_every_place(&library, &two_discs(), &known, &want, &extra, found);
}

// Two records without a stated disc: each record is a disc of the release.
#[test]
fn an_extra_file_does_not_turn_off_the_discs_of_a_vinyl_release() {
    let library = Library::open("stray-vinyl");
    let tracks = [
        track("A1", "Morning Train", 10),
        track("B1", "Evening Boat", 20),
        track("C1", "Golden Hour", 10),
        track("D1", "Paper Moon", 20),
    ];
    let known = [
        file(&library, "c.flac", 10, &[disc("2"), number("1")]),
        file(&library, "d.flac", 20, &[disc("2"), number("2")]),
        file(&library, "a.flac", 10, &[disc("1"), number("1")]),
        file(&library, "b.flac", 20, &[disc("1"), number("2")]),
    ];
    let want = [2, 3, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    // With a number the extra file would come before the others.
    for (name, tags) in [("x.flac", vec![]), ("y.flac", vec![number("2")])] {
        let extra = file(&library, name, 20, &tags);
        at_every_place(&library, &tracks, &known, &want, &extra, None);
    }
}

#[test]
fn a_missing_or_broken_extra_file_changes_nothing() {
    let library = Library::open("stray-broken");
    let (known, want) = all_but_the_second_tracks(&library);
    let extras = [
        library.dir.join("Gone.flac"),
        library.raw("Broken.flac", b"fLaC and then no blocks"),
        library.raw("Empty.mp3", b""),
    ];
    for extra in &extras {
        at_every_place(&library, &two_discs(), &known, &want, extra, None);
    }
}

// ---- The extra file ----

#[test]
fn an_extra_file_pairs_by_title_with_a_free_track_on_any_disc() {
    let library = Library::open("stray-title");
    let (known, want) = all_but_the_second_tracks(&library);
    // Case and punctuation do not count. Track number 1 and a length that fits
    // nothing do not hold the pair back.
    let extras = [
        ("w.flac", "evening boat!", 1),
        ("x.flac", "PAPER MOON", 4),
        // papermoon has 8 letter pairs, papermoondub 11: 16/19 = 0.84.
        ("y.flac", "Paper Moon (Dub)", 4),
        ("cd3/z.flac", "Paper Moon", 4),
    ];
    for (name, words, found) in extras {
        let extra = file(&library, name, 50, &[number("1"), title(words)]);
        let found = Some((found, "title", EVIDENT));
        at_every_place(&library, &two_discs(), &known, &want, &extra, found);
    }
}

#[test]
fn an_extra_file_without_a_title_pairs_by_its_name() {
    let library = Library::open("stray-name");
    let (known, want) = all_but_the_second_tracks(&library);
    let mut tracks = two_discs();
    tracks[4].title = "Последний поезд".to_string();
    // No length and no tags at all, then a placeholder title.
    let extras = [
        file(&library, "07 - Последний Поезд.flac", 0, &[]),
        file(
            &library,
            "Последний поезд.flac",
            50,
            &[title("AudioTrack 07")],
        ),
    ];
    for extra in &extras {
        let found = Some((4, "title", EVIDENT));
        at_every_place(&library, &tracks, &known, &want, extra, found);
    }
}

// The other track of this length is on disc 1 and is taken, so one free track
// fits. 3 seconds off is still the same length, 4 are not.
#[test]
fn an_extra_file_waits_when_only_its_length_fits_one_free_track() {
    let library = Library::open("stray-length");
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd1/a.flac", 10, &[]),
        file(&library, "cd1/b.flac", 20, &[]),
        file(&library, "cd1/c.flac", 30, &[]),
    ];
    let want = [3, 0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    let waiting = Some((4, "length-moved", WAITS));
    let extras = [
        ("Bonus.flac", 20, waiting),
        ("Near.flac", 23, waiting),
        ("cd3/b.flac", 20, waiting),
        ("Far.flac", 24, None),
    ];
    for (name, secs, found) in extras {
        let extra = file(&library, name, secs, &[number("2")]);
        at_every_place(&library, &two_discs(), &known, &want, &extra, found);
    }
    // A second copy: its title fits a track that is taken, not a free one.
    let copy = file(&library, "Copy.flac", 20, &[title("Morning Train")]);
    at_every_place(&library, &two_discs(), &known, &want, &copy, waiting);
    let pairing = library.pair(std::slice::from_ref(&copy), &two_discs());
    assert_eq!(row(&pairing, 0).map(|r| r.0), Some(0), "alone it is free");
}

#[test]
fn a_length_that_fits_two_free_tracks_makes_no_pair() {
    let library = Library::open("stray-two-lengths");
    let (known, want) = all_but_the_second_tracks(&library);
    let extra = file(&library, "Bonus.flac", 20, &[number("2")]);
    at_every_place(&library, &two_discs(), &known, &want, &extra, None);
}

// Today a number alone makes a pair that waits. An extra file has no position.
#[test]
fn a_number_alone_makes_no_pair_for_an_extra_file() {
    let library = Library::open("stray-number");
    let (known, want) = all_but_the_second_tracks(&library);
    let extras = [
        file(&library, "Track 2.flac", 50, &[number("2")]),
        file(&library, "x.flac", 0, &[number("2"), title("Track 2")]),
        file(&library, "y.flac", 50, &[title("Nothing Alike")]),
        file(&library, "z.flac", 0, &[]),
    ];
    for extra in &extras {
        at_every_place(&library, &two_discs(), &known, &want, extra, None);
    }
}

// Even a pair by number, which waits, comes before the title of an extra file.
#[test]
fn an_extra_file_never_takes_the_track_of_a_file_with_a_disc() {
    let library = Library::open("stray-taken");
    let known = [
        file(&library, "cd2/a.flac", 10, &[number("1")]),
        file(
            &library,
            "cd2/b.flac",
            0,
            &[number("2"), title("Nothing Alike")],
        ),
        file(&library, "cd1/a.flac", 10, &[number("1")]),
        file(&library, "cd1/b.flac", 20, &[number("2")]),
    ];
    let want = [
        Some((3, "length", EVIDENT)),
        Some((4, "number", WAITS)),
        Some((0, "length", EVIDENT)),
        Some((1, "length", EVIDENT)),
    ];
    let extra = file(&library, "Bonus.flac", 20, &[title("Paper Moon")]);
    at_every_place(&library, &two_discs(), &known, &want, &extra, None);
}

#[test]
fn an_extra_file_pairs_by_isrc_before_title_and_length() {
    let library = Library::open("stray-isrc");
    let (known, want) = all_but_the_second_tracks(&library);
    let mut tracks = two_discs();
    tracks[4].isrc = Some("GBAYE1234567".to_string());
    let extra = file(
        &library,
        "Bonus.flac",
        50,
        &[title("Evening Boat"), isrc("GB-AYE-12-34567")],
    );
    let found = Some((4, "isrc", EVIDENT));
    at_every_place(&library, &tracks, &known, &want, &extra, found);
}

// The extra file is a copy of a file on disc 2. An ISRC on two files pairs
// neither today, and then the file on disc 2 would lose its pair by ISRC.
#[test]
fn a_copy_with_the_same_isrc_does_not_change_the_pair_of_the_file_with_a_disc() {
    let library = Library::open("stray-isrc-copy");
    let mut tracks = two_discs();
    tracks[4].isrc = Some("GBAYE1234567".to_string());
    let known = [
        file(&library, "cd2/a.flac", 10, &[number("1")]),
        file(
            &library,
            "cd2/b.flac",
            0,
            &[number("2"), isrc("GBAYE1234567")],
        ),
        file(&library, "cd1/a.flac", 10, &[number("1")]),
    ];
    let want = [
        Some((3, "length", EVIDENT)),
        Some((4, "isrc", EVIDENT)),
        Some((0, "length", EVIDENT)),
    ];
    let copy = file(&library, "Copy.flac", 0, &[isrc("GBAYE1234567")]);
    at_every_place(&library, &tracks, &known, &want, &copy, None);
}

// "Pairs after all others, only with a track that is still free": also by
// ISRC, where today an ISRC comes before the length of any other file.
#[test]
fn an_isrc_of_an_extra_file_does_not_take_a_track_from_a_file_with_a_disc() {
    let library = Library::open("stray-isrc-taken");
    let mut tracks = two_discs();
    tracks[1].isrc = Some("GBAYE1234567".to_string());
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd1/a.flac", 10, &[]),
        file(&library, "cd1/b.flac", 20, &[]),
    ];
    let want = [3, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    let extra = file(&library, "Bonus.flac", 50, &[isrc("GBAYE1234567")]);
    at_every_place(&library, &tracks, &known, &want, &extra, None);
}

// ---- Several extra files, and extra files that fit twice ----

// A length alone must not take the track that the title of another extra file
// names, whichever of the two comes first.
#[test]
fn the_title_of_one_extra_file_comes_before_the_length_of_another() {
    let library = Library::open("stray-two-extras");
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd1/a.flac", 10, &[]),
        file(&library, "cd1/b.flac", 20, &[]),
    ];
    let by_length = file(&library, "x.flac", 20, &[]);
    let by_title = file(&library, "y.flac", 50, &[title("Paper Moon")]);
    let [a, b, c] = known;
    let found = Some((4, "title", EVIDENT));
    let length = |track| Some((track, "length", EVIDENT));

    let files = [&by_length, &a, &b, &by_title, &c].map(PathBuf::clone);
    let pairing = library.pair(&files, &two_discs());
    assert_eq!(
        [0, 1, 2, 3, 4].map(|i| extra_row(&pairing, i)),
        [None, length(3), length(0), found, length(1)]
    );
    let files = [&by_title, &a, &b, &by_length, &c].map(PathBuf::clone);
    let pairing = library.pair(&files, &two_discs());
    assert_eq!(
        [0, 1, 2, 3, 4].map(|i| extra_row(&pairing, i)),
        [found, length(3), length(0), None, length(1)]
    );
}

// Which of the two gets the track is not stated, only that their places in the
// selection do not decide it.
#[test]
fn an_equal_and_a_close_title_do_not_depend_on_the_order() {
    let library = Library::open("stray-equal-close");
    let (known, _) = all_but_the_second_tracks(&library);
    let equal = file(&library, "x.flac", 50, &[title("Paper Moon")]);
    let close = file(&library, "y.flac", 50, &[title("Paper Moon (Dub)")]);
    let with = |extras: [&PathBuf; 2]| {
        let mut files = known.clone();
        files.extend(extras.map(PathBuf::clone));
        library.pair(&files, &two_discs())
    };
    let (first, second) = (with([&equal, &close]), with([&close, &equal]));
    assert_eq!(
        [extra_row(&first, 4), extra_row(&first, 5)],
        [extra_row(&second, 5), extra_row(&second, 4)],
        "the equal title, then the close one"
    );
}

// The guide: "No pair is made on a guess." No track or a pair that waits are
// both right here, a silent pair is not.
#[test]
fn a_title_that_fits_two_free_tracks_makes_no_silent_pair() {
    let library = Library::open("stray-two-titles");
    let (known, want) = all_but_the_second_tracks(&library);
    let cases = [
        ("x.flac", "Interlude", ["Interlude", "Interlude"]),
        (
            "y.flac",
            "Fired Up (Twilo Edit)",
            ["Fired Up (Twilo Edit A)", "Fired Up (Twilo Edit B)"],
        ),
    ];
    for (name, words, listed) in cases {
        let mut tracks = two_discs();
        tracks[1].title = listed[0].to_string();
        tracks[4].title = listed[1].to_string();
        let mut files = known.clone();
        files.push(file(&library, name, 50, &[title(words)]));
        let pairing = library.pair(&files, &tracks);
        let rows: Vec<Row> = (0..known.len()).map(|i| row(&pairing, i)).collect();
        assert_eq!(rows, want, "{words}");
        let extra = row(&pairing, known.len());
        assert!(extra.is_none_or(|pair| pair.2), "{words}: {extra:?}");
    }
}

// One title on two free tracks: the length chooses, or there is no pair.
#[test]
fn the_length_chooses_between_two_free_tracks_with_one_title() {
    let library = Library::open("stray-length-chooses");
    let (known, want) = all_but_the_second_tracks(&library);
    let mut tracks = two_discs();
    for (j, secs) in [(1, 40), (4, 20)] {
        tracks[j].title = "Interlude".to_string();
        tracks[j].duration_secs = Some(secs);
    }
    for (name, secs, found) in [
        ("w.flac", 40, Some((1, "title", EVIDENT))),
        ("x.flac", 20, Some((4, "title", EVIDENT))),
        ("y.flac", 50, None),
        ("z.flac", 0, None),
    ] {
        let extra = file(&library, name, secs, &[title("Interlude")]);
        at_every_place(&library, &tracks, &known, &want, &extra, found);
    }
    tracks[1].duration_secs = Some(20);
    let extra = file(&library, "x.flac", 20, &[title("Interlude")]);
    at_every_place(&library, &tracks, &known, &want, &extra, None);
}

// The better title gets the track, then the length. When neither decides, no
// pair is made. "Paper Moon" (20 seconds) is the free track they claim.
#[test]
fn two_extra_files_that_claim_one_track_do_not_share_it_by_order() {
    let library = Library::open("stray-two-claims");
    let known = [
        file(&library, "cd2/a.flac", 10, &[]),
        file(&library, "cd1/a.flac", 10, &[]),
        file(&library, "cd1/b.flac", 20, &[]),
    ];
    let won = Some((4, "title", EVIDENT));
    let cases = [
        // The winner is named first.
        (("Paper Moon", 50), ("Paper Moon (Dub)", 50), won),
        (("Paper Moon", 50), ("Paper Moon (Dub)", 20), won),
        (("Paper Moon", 20), ("Paper Moon", 50), won),
        (("Paper Moon", 50), ("Paper Moon", 50), None),
        (("Paper Moon", 20), ("Paper Moon", 20), None),
        (("", 20), ("", 20), None),
    ];
    for (one, two, found) in cases {
        let one_file = file(&library, "x.flac", one.1, &[title(one.0)]);
        let two_file = file(&library, "y.flac", two.1, &[title(two.0)]);
        for (extras, first) in [([&one_file, &two_file], 0), ([&two_file, &one_file], 1)] {
            let mut files = extras.map(PathBuf::clone).to_vec();
            files.extend(known.iter().cloned());
            let pairing = library.pair(&files, &two_discs());
            assert_eq!(
                [extra_row(&pairing, first), extra_row(&pairing, 1 - first)],
                [found, None],
                "{one:?} and {two:?}, the first of them at {first}"
            );
        }
    }
}

// ---- An extra file that belongs to a taken track ----

/// Pair `extra` at every place among `known`, which must keep `want`. The
/// extra file may get no track, or a free track with a pair that waits.
fn never_silent(
    library: &Library,
    tracks: &[ImportTrackDto],
    known: &[PathBuf],
    want: &[Row<'_>],
    extra: &Path,
) {
    for place in 0..=known.len() {
        let mut files = known.to_vec();
        files.insert(place, extra.to_path_buf());
        let pairing = library.pair(&files, tracks);
        let rows: Vec<Row> = (0..files.len())
            .filter(|&i| i != place)
            .map(|i| row(&pairing, i))
            .collect();
        let name = extra.strip_prefix(&library.dir).unwrap().display();
        assert_eq!(rows, want, "the files with a disc, {name} at {place}");
        if let Some((track, basis, waits)) = row(&pairing, place) {
            assert_eq!(waits, WAITS, "{name} at {place}: {track} by {basis}");
            let taken = rows.iter().flatten().any(|other| other.0 == track);
            assert!(!taken, "{name} at {place}: {track} is taken");
        }
    }
}

// The example of the issue: a second copy of 1-1, and the file of 2-2 is
// missing. "Fjord Signal" and "Fjord Signal Dub" are close: 20/23 = 0.87.
#[test]
fn a_copy_does_not_silently_take_the_free_track_with_a_close_title() {
    let library = Library::open("stray-copy");
    let tracks = [
        on_disc(1, "1", "Fjord Signal", 200),
        on_disc(1, "2", "Evening Boat", 240),
        on_disc(2, "1", "Golden Hour", 300),
        on_disc(2, "2", "Fjord Signal Dub", 420),
    ];
    let original = [number("1"), title("Fjord Signal")];
    let known = [
        file(&library, "cd1/a.flac", 200, &original),
        file(&library, "cd1/b.flac", 240, &[number("2")]),
        file(&library, "cd2/a.flac", 300, &[number("1")]),
    ];
    let want = [0, 1, 2].map(|track| Some((track, "length", EVIDENT)));
    // A true copy, one without a length, one by its name, and one whose length
    // fits the free track.
    let copies = [
        file(&library, "a.flac", 200, &original),
        file(&library, "b.flac", 0, &original),
        file(&library, "01 Fjord Signal.flac", 200, &[]),
        file(&library, "cd3/c.flac", 420, &original),
    ];
    for copy in &copies {
        never_silent(&library, &tracks, &known, &want, copy);
    }
    // The missing file itself: its title fits the free track better.
    let missing = file(&library, "d.flac", 0, &[title("Fjord Signal (Dub)")]);
    let found = Some((3, "title", EVIDENT));
    at_every_place(&library, &tracks, &known, &want, &missing, found);
}

// 30/31 = 0.97 for both tracks. Each track in turn is the taken one, and the
// length of the extra file is that of the taken track, of none, or unknown.
#[test]
fn a_title_as_close_to_a_taken_track_makes_no_silent_pair() {
    let library = Library::open("stray-as-close");
    let tracks = [
        on_disc(1, "1", "Fired Up (Twilo Edit A)", 200),
        on_disc(2, "1", "Fired Up (Twilo Edit B)", 300),
    ];
    for (folder, taken_secs, taken) in [("cd1", 200, 0), ("cd2", 300, 1)] {
        let name = format!("{folder}/a.flac");
        let known = [file(&library, &name, taken_secs, &[])];
        let want = [Some((taken, "length", EVIDENT))];
        for (name, secs) in [("x.flac", taken_secs), ("y.flac", 400), ("z.flac", 0)] {
            let extra = file(&library, name, secs, &[title("Fired Up (Twilo Edit)")]);
            never_silent(&library, &tracks, &known, &want, &extra);
        }
    }
}

// The pair is silent only if the length fits the free track and not the taken
// one. Each track in turn is the taken one.
#[test]
fn one_title_on_two_discs_needs_the_length_of_the_free_track() {
    let library = Library::open("stray-one-title");
    let release = |first, second| {
        [
            on_disc(1, "1", "Interlude", first),
            on_disc(2, "1", "Interlude", second),
        ]
    };
    for (folder, taken) in [("cd1", 0), ("cd2", 1)] {
        // The taken track has 200 seconds, the free one `free`.
        let known = [file(
            &library,
            &format!("{folder}/a.flac"),
            200,
            &[title("Interlude")],
        )];
        let want = [Some((taken, "length", EVIDENT))];
        let tracks = |free| match taken {
            0 => release(200, free),
            _ => release(free, 200),
        };
        let extra = |name, secs| file(&library, name, secs, &[title("Interlude")]);

        let fits = extra("fits.flac", 240);
        let found = Some((1 - taken, "title", EVIDENT));
        at_every_place(&library, &tracks(240), &known, &want, &fits, found);

        let silent_never = [
            (extra("taken.flac", 200), 240),
            (extra("neither.flac", 300), 240),
            (extra("unknown.flac", 0), 240),
            (extra("both.flac", 202), 204),
            (extra("same.flac", 200), 200),
            (extra("unstated.flac", 240), 0),
        ];
        for (file, free) in &silent_never {
            never_silent(&library, &tracks(*free), &known, &want, file);
        }
    }
}

// The code says that the file is a copy, whatever its title and length say.
// The taken track is paired by its length, then by the same code.
#[test]
fn an_isrc_of_a_taken_track_makes_no_silent_pair_with_a_free_one() {
    let library = Library::open("stray-isrc-named");
    let mut tracks = two_discs();
    tracks[1].isrc = Some("GBAYE1234567".to_string());
    let code = isrc("GBAYE1234567");
    for (name, tags, basis) in [
        ("cd1/b.flac", vec![], "length"),
        ("cd1/c.flac", vec![code.clone()], "isrc"),
    ] {
        let known = [
            file(&library, "cd2/a.flac", 10, &[]),
            file(&library, "cd1/a.flac", 10, &[]),
            file(&library, name, 20, &tags),
        ];
        let want = [
            Some((3, "length", EVIDENT)),
            Some((0, "length", EVIDENT)),
            Some((1, basis, EVIDENT)),
        ];
        let extras = [
            file(&library, "x.flac", 20, &[code.clone(), title("Paper Moon")]),
            file(&library, "y.flac", 0, &[code.clone(), title("Paper Moon")]),
            file(&library, "z.flac", 20, std::slice::from_ref(&code)),
        ];
        for extra in &extras {
            never_silent(&library, &tracks, &known, &want, extra);
        }
    }
}

// ---- Disc tags on some files that contradict the folders ----

/// Two discs of two tracks, 200 and 240 seconds each.
fn two_short_discs() -> [ImportTrackDto; 4] {
    [
        on_disc(1, "1", "Morning Train", 200),
        on_disc(1, "2", "Evening Boat", 240),
        on_disc(2, "1", "Golden Hour", 200),
        on_disc(2, "2", "Paper Moon", 240),
    ]
}

// The example of the issue: cd1 has no disc tags, and the disc tags in cd2 are
// 1 and 2, so they name as many discs as the release has.
#[test]
fn a_disc_tag_on_some_files_that_contradicts_its_folder_does_not_count() {
    let library = Library::open("stray-tag-folder");
    let known = [
        file(&library, "cd1/a.flac", 200, &[]),
        file(&library, "cd1/b.flac", 240, &[]),
        file(&library, "cd2/a.flac", 200, &[disc("1")]),
        file(&library, "cd2/b.flac", 240, &[disc("2")]),
    ];
    let want = [0, 1, 2, 3].map(|track| Some((track, "length", EVIDENT)));
    let extra = file(&library, "Bonus.flac", 300, &[]);
    at_every_place(&library, &two_short_discs(), &known, &want, &extra, None);

    // cd2 first: the order of the discs in the selection does not matter.
    let [a, b, c, d] = known;
    let want = [2, 3, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    let known = [c, d, a, b];
    at_every_place(&library, &two_short_discs(), &known, &want, &extra, None);
}

// The place on the disc is from the track number alone. All lengths are equal,
// so a place by the disc tag would be a wrong pair that does not wait.
#[test]
fn a_disc_tag_that_does_not_count_does_not_order_the_files() {
    let library = Library::open("stray-tag-order");
    let mut tracks = two_short_discs();
    for listed in &mut tracks {
        listed.duration_secs = Some(200);
    }
    let known = [
        file(&library, "cd2/a.flac", 200, &[disc("2"), number("1")]),
        file(&library, "cd2/b.flac", 200, &[disc("1"), number("2")]),
        file(&library, "cd1/a.flac", 200, &[number("1")]),
        file(&library, "cd1/b.flac", 200, &[number("2")]),
    ];
    let want = [2, 3, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    let extra = file(&library, "Bonus.flac", 200, &[number("1")]);
    at_every_place(&library, &tracks, &known, &want, &extra, None);
}

// With a disc tag on every file the tags come before the folders, as before.
#[test]
fn disc_tags_on_all_files_still_come_before_the_folders() {
    let library = Library::open("stray-all-tagged");
    let files = [
        file(&library, "cd1/a.flac", 200, &[disc("2"), number("1")]),
        file(&library, "cd1/b.flac", 240, &[disc("2"), number("2")]),
        file(&library, "cd2/a.flac", 200, &[disc("1"), number("1")]),
        file(&library, "cd2/b.flac", 240, &[disc("1"), number("2")]),
    ];
    let pairing = library.pair(&files, &two_short_discs());
    let want = [2, 3, 0, 1].map(|track| Some((track, "length", EVIDENT)));
    assert_eq!([0, 1, 2, 3].map(|i| row(&pairing, i)), want);
    assert_eq!(pairing.discs, "tags");
}

// ---- What must stay the same ----

// No file has a usable disc: no disc at all, a tag that names one disc of two,
// or a folder that is no disc of the release. The selection is one disc that
// holds the whole release, and the last pair has only its number.
#[test]
fn without_any_known_disc_nothing_changes() {
    let library = Library::open("stray-none-known");
    let sets: [(&str, &[(TagField, &str)]); 3] = [("", &[]), ("one/", &[disc("1")]), ("cd3/", &[])];
    for (folder, first_tags) in sets {
        let at = |name: &str, secs, tags: &[(TagField, &str)]| {
            file(&library, &format!("{folder}{name}.flac"), secs, tags)
        };
        let files = [
            at("a", 10, first_tags),
            at("b", 20, &[]),
            at("c", 30, &[]),
            at("d", 10, &[]),
            at("e", 0, &[]),
        ];
        let pairing = library.pair(&files, &two_discs());
        assert_eq!(
            [0, 1, 2, 3, 4].map(|i| row(&pairing, i)),
            [
                Some((0, "length", EVIDENT)),
                Some((1, "length", EVIDENT)),
                Some((2, "length", EVIDENT)),
                Some((3, "length", EVIDENT)),
                Some((4, "number", WAITS)),
            ],
            "{folder:?}"
        );
        assert_eq!(pairing.discs, "one", "{folder:?}");
    }
}

// On a release with one disc a file outside `CD1` keeps its position, so its
// length and its number still pair it. All lengths are equal.
#[test]
fn a_release_with_one_disc_does_not_change() {
    let library = Library::open("stray-single");
    let titles = ["Morning Train", "Evening Boat", "Silver Lake", "Paper Moon"];
    let mut files = vec![
        file(&library, "CD1/a.flac", 10, &[disc("1/1"), number("1")]),
        file(&library, "CD1/b.flac", 10, &[disc("1/1"), number("2")]),
        file(&library, "CD1/c.flac", 10, &[]),
    ];
    for (name, secs, last) in [
        ("d.flac", 10, Some((3, "length", EVIDENT))),
        ("e.flac", 0, Some((3, "number", WAITS))),
    ] {
        files.push(file(&library, name, secs, &[]));
        for stated in [None, Some(1)] {
            let tracks: Vec<ImportTrackDto> = titles
                .iter()
                .enumerate()
                .map(|(n, words)| {
                    let mut listed = track(&(n + 1).to_string(), words, 10);
                    listed.disc = stated;
                    listed
                })
                .collect();
            let pairing = library.pair(&files, &tracks);
            assert_eq!(
                [0, 1, 2, 3].map(|i| row(&pairing, i)),
                [
                    Some((0, "length", EVIDENT)),
                    Some((1, "length", EVIDENT)),
                    Some((2, "length", EVIDENT)),
                    last,
                ],
                "{name}, the release states disc {stated:?}"
            );
        }
        files.pop();
    }
}

/// The ISRC names a track that another extra file takes by its title, so the
/// second file does not go to the track with its own title (review of #1061).
#[test]
fn an_isrc_of_a_track_taken_by_another_extra_file_makes_no_silent_pair() {
    for swapped in [false, true] {
        let library = Library::open("pairing-stray-code");
        let mut tracks = vec![
            on_disc(1, "1-1", "Fjord Signal", 200),
            on_disc(1, "1-2", "Copper Rain", 300),
            on_disc(2, "2-1", "Glass Orchard", 310),
            on_disc(2, "2-2", "Night Market", 420),
        ];
        tracks[0].isrc = Some("GBAAA0000001".into());
        std::fs::create_dir_all(library.dir.join("cd1")).unwrap();
        let known = library.flac("cd1/Copper Rain.flac", 300, "2", "Copper Rain");
        let coded = |name: &str, title: &str| {
            library.tagged(
                &format!("{name}.flac"),
                AudioFormat::Flac,
                &flac(200),
                &[(TagField::Title, title), (TagField::Isrc, "GBAAA0000001")],
            )
        };
        let mut extra = vec![coded("a", "Fjord Signal"), coded("b", "Night Market")];
        if swapped {
            extra.reverse();
        }
        let pairing = library.pair(&[vec![known], extra].concat(), &tracks);
        let market = pairing.pairs[if swapped { 1 } else { 2 }].as_ref();
        assert!(market.is_none_or(|pair| pair.waits), "{market:?}");
    }
}

/// A pair by length alone says that the disc is what is not known, on vinyl
/// too, where a length at another position waits for its own reason.
#[test]
fn a_pair_that_waits_for_the_disc_says_so() {
    for positions in [["1-1", "2-1"], ["A1", "C1"]] {
        let library = Library::open("pairing-stray-reason");
        std::fs::create_dir_all(library.dir.join("cd1")).unwrap();
        let known = library.flac("cd1/01.flac", 200, "", "");
        let extra = library.flac("extra.flac", 420, "", "");
        let tracks = [track(positions[0], "Fjord Signal", 200), {
            let mut second = track(positions[1], "Night Market", 420);
            second.disc = Some(2);
            second
        }];
        let pairing = library.pair(&[known, extra], &tracks);
        let pair = pairing.pairs[1].as_ref().expect("a pair to check");
        assert!(
            pair.waits && pair.no_disc && pair.basis == "length-moved",
            "{pair:?}"
        );
        assert!(!pairing.pairs[0].as_ref().unwrap().no_disc);
    }
}

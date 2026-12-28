//! #1067: Auto-match reads the track number from the file name when the track
//! number tag has none. A wrong number is worse than no number, so half of the
//! names here must give none.
//!
//! The expected pairs are from the issue, and from #1061, #1063 and #1065 for
//! what a number does in each step. In most tests all lengths are equal: then
//! only the position tells the tracks apart, and a number that is read wrong
//! or not at all is another track.

mod pairing_harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use pairing_harness::{mp3, track, wav, Library};
use tagrex_commands::{ImportTrackDto, PairDto};
use tagrex_core::model::{TagEngine, TagField};

/// (track, basis, waits) of a file.
type Row = Option<(usize, String, bool)>;

/// A file: its name without the extension (it can name a folder), track number
/// tag, title tag and length. "" writes no tag.
type Spec<'a> = (&'a str, &'a str, &'a str, u32);

/// The length of the tracks and files that only their position tells apart.
const SECS: u32 = 100;

fn named(name: &str) -> Spec<'_> {
    (name, "", "", SECS)
}

fn tagged<'a>(name: &'a str, number: &'a str) -> Spec<'a> {
    (name, number, "", SECS)
}

fn sure(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), false))
}

fn waits(track: usize, basis: &str) -> Row {
    Some((track, basis.to_string(), true))
}

fn row(pair: &Option<PairDto>) -> Row {
    pair.as_ref()
        .map(|pair| (pair.track, pair.basis.clone(), pair.waits))
}

/// A library with a folder of its own: the tests run at the same time.
fn open() -> Library {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let n = OPENED.fetch_add(1, Ordering::Relaxed);
    Library::open(&format!("name-number-{n}"))
}

fn write(library: &Library, specs: &[Spec<'_>]) -> Vec<PathBuf> {
    specs
        .iter()
        .map(|(name, number, title, secs)| {
            let name = format!("{name}.flac");
            let path = library.dir.join(&name);
            assert!(!path.exists(), "two files with the name {name}");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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
        let rows: Vec<Row> = pairs.iter().map(row).collect();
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

/// Every order of a few files, and of many files the given one, the reverse
/// and two mixed ones.
fn some_orders(n: usize) -> Vec<Vec<usize>> {
    if n <= 5 {
        return every_order(n);
    }
    let given: Vec<usize> = (0..n).collect();
    let mixed = |step: usize| (0..n).map(|i| (i * step + 3) % n).collect();
    let mut orders = vec![given.clone(), given.into_iter().rev().collect()];
    // Steps that share no divisor with `n` reach each file once.
    orders.extend(
        [5, 7, 11]
            .into_iter()
            .filter(|s| !n.is_multiple_of(*s))
            .map(mixed),
    );
    orders
}

/// Pair files in every order, or in some when they are many. All lengths are
/// equal. A file with a
/// number (`Some`: the index of its track) gets this track, wherever it is in
/// the selection. A file without one (`None`) has its place among the selected
/// files of its disc as its position, after the files with a number (#1065).
/// Files in the folder `cd2` are on disc 2.
#[track_caller]
fn check_places(tracks: &[ImportTrackDto], specs: &[Spec<'_>], numbers: &[Option<usize>]) {
    assert_eq!(specs.len(), numbers.len());
    let library = open();
    let files = write(&library, specs);
    let on_two = |i: usize| specs[i].0.starts_with("cd2/");
    let second = tracks.iter().position(|track| track.disc == Some(2));
    for order in some_orders(files.len()) {
        let mut want = vec![None; files.len()];
        for disc in [false, true] {
            let these: Vec<usize> = order
                .iter()
                .copied()
                .filter(|&i| on_two(i) == disc)
                .collect();
            let start = if disc { second.unwrap_or(0) } else { 0 };
            let first = numbers.iter().enumerate();
            let first = first.filter(|(i, number)| on_two(*i) == disc && number.is_some());
            let mut place = start + first.count();
            for i in these {
                let track = numbers[i].unwrap_or_else(|| {
                    place += 1;
                    place - 1
                });
                want[i] = sure(track, "length");
            }
        }
        let mut taken: Vec<usize> = want.iter().flatten().map(|row| row.0).collect();
        taken.sort_unstable();
        taken.dedup();
        assert_eq!(taken.len(), files.len(), "the test wants a track twice");
        let pairs = pair_in(&library, tracks, &files, &order);
        let rows: Vec<Row> = pairs.iter().map(row).collect();
        assert_eq!(rows, want, "{specs:?} in the order {order:?}");
    }
}

/// Titles of which no two are close, and none is close to a name used here.
const TITLES: [&str; 12] = [
    "Morning Train",
    "Copper Rain",
    "Silver Lake",
    "Evening Boat",
    "Outro Theme",
    "Golden Hour",
    "Paper Moon",
    "Winter Coat",
    "Plastic Thunder",
    "Glass Orchard",
    "Slow Ferry",
    "Night Market",
];

/// Tracks at these positions with `TITLES` in turn. A length of 0 is unknown.
fn listed(positions: &[&str], secs: &[u64]) -> Vec<ImportTrackDto> {
    assert_eq!(positions.len(), secs.len());
    let tracks = positions.iter().zip(TITLES).zip(secs);
    tracks
        .map(|((position, title), secs)| track(position, title, *secs))
        .collect()
}

const NUMBERS: [&str; 12] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12",
];

/// One disc, numbered from 1.
fn disc(secs: &[u64]) -> Vec<ImportTrackDto> {
    listed(&NUMBERS[..secs.len()], secs)
}

/// One disc of 12 tracks of one length.
fn twelve() -> Vec<ImportTrackDto> {
    disc(&[SECS.into(); 12])
}

/// 120 tracks of one length on one disc, so that no number in a name used here
/// is higher than the number of tracks.
fn many() -> Vec<ImportTrackDto> {
    (1..=120)
        .map(|n| track(&n.to_string(), &format!("Meadow Path {n}"), SECS.into()))
        .collect()
}

/// Two discs of four tracks that the release states, each numbered from 1.
fn two_discs(secs: [u64; 8]) -> Vec<ImportTrackDto> {
    let mut tracks = listed(&["1", "2", "3", "4", "1", "2", "3", "4"], &secs);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(if n < 4 { 1 } else { 2 });
    }
    tracks
}

/// A record of two sides with three tracks each, all of one length.
fn record() -> Vec<ImportTrackDto> {
    listed(&["A1", "A2", "A3", "B1", "B2", "B3"], &[SECS.into(); 6])
}

/// What the name of a file says about its track among the 120 of `many`. Five
/// files with a number tag are selected too, so a file without a number has
/// place 6. No name here that must give no number has a 6 in it.
#[track_caller]
fn check_names(names: &[&str], title: &str, number: Option<usize>) {
    let library = open();
    let mut files = write(
        &library,
        &[
            tagged("a", "60"),
            tagged("b", "61"),
            tagged("c", "62"),
            tagged("d", "63"),
            tagged("e", "64"),
        ],
    );
    let others = [59, 60, 61, 62, 63].map(|track| sure(track, "length"));
    let mut wrong = Vec::new();
    for name in names {
        files.push(write(&library, &[(name, "", title, SECS)]).remove(0));
        // The file last, first and between the others.
        for order in [[0, 1, 2, 3, 4, 5], [5, 4, 3, 2, 1, 0], [2, 0, 5, 1, 4, 3]] {
            let pairs = pair_in(&library, &many(), &files, &order);
            let rows: Vec<Row> = pairs.iter().map(row).collect();
            assert_eq!(rows[..5], others, "the files beside {name:?}");
            if rows[5] != sure(number.unwrap_or(6) - 1, "length") {
                wrong.push(format!("{name:?}: {:?}", rows[5]));
            }
        }
        // Alone, place 1.
        let alone = row(&pair_in(&library, &many(), &files[5..], &[0])[0]);
        if alone != sure(number.unwrap_or(1) - 1, "length") {
            wrong.push(format!("{name:?} alone: {alone:?}"));
        }
        files.pop();
    }
    assert!(wrong.is_empty(), "want {number:?}, got {wrong:#?}");
}

// ---- Criterion 1: when, and in each step ----

// The files 1, 2, 4 and 5 of 8. Tracks 4 and 5 are 2 seconds apart.
#[test]
fn a_part_of_a_disc_pairs_by_the_numbers_in_the_names() {
    let tracks = disc(&[200, 230, 260, 171, 173, 300, 330, 360]);
    let want = [0, 1, 3, 4].map(|track| sure(track, "length"));
    let titled = [
        ("01 - Morning Train", "", "", 200),
        ("02 - Copper Rain", "", "", 230),
        ("04 - Evening Boat", "", "", 171),
        ("05 - Outro Theme", "", "", 173),
    ];
    check(&tracks, &titled, &want);
    // The titles help nothing here, so without the numbers a pair is wrong and
    // does not wait.
    let plain = [
        ("01 - Harbour", "", "", 200),
        ("02 - Lantern", "", "", 230),
        ("04 - Window", "", "", 171),
        ("05 - Pebble", "", "", 173),
    ];
    check(&tracks, &plain, &want);
}

#[test]
fn a_whole_disc_pairs_by_the_numbers_in_the_names_in_any_order() {
    let files = ["01 - Harbour", "02 - Lantern", "03 - Window", "04 - Pebble"];
    let want = [0, 1, 2, 3].map(|track| sure(track, "length"));
    check(&disc(&[100, 101, 100, 102]), &files.map(named), &want);
}

/// An ID3v1 tag. A `number` of 0 writes none (ID3v1.0).
fn id3v1(title: &str, number: u8) -> Vec<u8> {
    let mut tag = b"TAG".to_vec();
    tag.extend_from_slice(title.as_bytes());
    tag.resize(126, 0);
    tag.extend_from_slice(&[number, 255]);
    tag
}

// The files that the issue is about: old MP3 files and WAV files.
#[test]
fn an_mp3_with_only_an_id3v1_tag_and_a_wav_pair_by_their_names() {
    let library = open();
    let old = |name: &str, title: &str, number: u8| {
        let path = library.raw(name, &[mp3(20), id3v1(title, number)].concat());
        let tags = TagEngine::read(&path).unwrap().tags;
        assert_eq!(tags.get(&TagField::Title).unwrap(), title);
        assert_eq!(tags.contains_key(&TagField::TrackNumber), number > 0);
        path
    };
    let files = [
        old("07 - Harbour.mp3", "Harbour", 0),
        library.raw("05 - Lantern.wav", &wav(20)),
        old("Window.mp3", "Track 11", 0),
        // ID3v1.1 has a track number, and a tag comes first.
        old("09 - Pebble.mp3", "Pebble", 3),
    ];
    let want = [6, 4, 10, 2].map(|track| sure(track, "length"));
    check_files(&library, &disc(&[20; 12]), &files, &want);
}

// Without a length and tags only the name is left.
#[test]
fn a_file_that_cannot_be_read_is_offered_the_track_of_its_name() {
    let library = open();
    let files = [
        library.raw("07 - Harbour.mp3", b""),
        library.raw("09 - Lantern.flac", b"not audio"),
    ];
    let want = [waits(6, "number"), waits(8, "number")];
    check_files(&library, &twelve(), &files, &want);
}

#[test]
fn a_number_in_the_tag_comes_before_the_name() {
    for number in ["3", "03", "3/12"] {
        let file = [tagged("07 - Harbour", number)];
        check(&twelve(), &file, &[sure(2, "length")]);
    }
    // A number that names no track is a number too: the file is offered the
    // track at its place (#1065), not the one of its name.
    let file = [tagged("07 - Harbour", "99")];
    check(&twelve(), &file, &[waits(0, "number")]);
}

#[test]
fn a_tag_without_a_number_gives_way_to_the_name() {
    let library = open();
    let files = write(&library, &[tagged("07 - Harbour", "abc")]);
    let tags = TagEngine::read(&files[0]).unwrap().tags;
    assert_eq!(tags.get(&TagField::TrackNumber).unwrap(), "abc");
    check_files(&library, &twelve(), &files, &[sure(6, "length")]);
}

// Zero is not a number in a name (criterion 6), so it is not a usable one in
// the tag.
#[test]
fn a_zero_in_the_tag_gives_way_to_the_name() {
    for zero in ["0", "0/12", "00"] {
        let file = [tagged("07 - Harbour", zero)];
        check(&twelve(), &file, &[sure(6, "length")]);
    }
}

// "Intro" is on tracks 3 and 5, and no length is known (#1063, rule 2).
#[test]
fn a_number_in_the_name_settles_a_shared_title() {
    let mut tracks = disc(&[0; 6]);
    tracks[2].title = "Intro".to_string();
    tracks[4].title = "Intro".to_string();
    for (name, own) in [("05 - Intro", 4), ("03 - Intro", 2)] {
        check(&tracks, &[(name, "", "", 0)], &[sure(own, "title")]);
        check(&tracks, &[(name, "", "Intro", 200)], &[sure(own, "title")]);
    }
}

// Both files name track 3 and no length is known (#1065, rule 6): the file
// with the number of the track gets it. The other one goes on to the last step.
#[test]
fn a_number_in_the_name_settles_several_files_with_one_title() {
    let files = [
        ("03 - Silver Lake", "", "", 0),
        ("05 - Silver Lake", "", "", 0),
    ];
    let want = [sure(2, "title"), waits(4, "number")];
    check(&disc(&[0; 8]), &files, &want);
}

#[test]
fn the_last_step_offers_the_track_of_the_name() {
    let tracks = disc(&[100, 200, 300, 400, 500, 600]);
    let file = ("05 - Harbour", "", "", 777);
    check(&tracks, &[file], &[waits(4, "number")]);
    // Another file has the track by its length: no pair (#1065, rule 5).
    let other = ("Outro Theme", "", "", 500);
    let want = [None, sure(4, "moved-title")];
    check(&tracks, &[file, other], &want);
}

/// Pair the same files twice in every order, with the numbers in the names and
/// in the tags. All fields of the pairs must be equal.
#[track_caller]
fn like_tags(tracks: &[ImportTrackDto], specs: &[Spec<'_>]) {
    like_tags_in(tracks, specs, |number| format!("{number:0>2} - "));
}

#[track_caller]
fn like_tags_in(tracks: &[ImportTrackDto], specs: &[Spec<'_>], form: impl Fn(&str) -> String) {
    let names: Vec<String> = specs
        .iter()
        .map(|(name, number, ..)| {
            let (folder, name) = name.rsplit_once('/').unwrap_or(("", name));
            let slash = if folder.is_empty() { "" } else { "/" };
            format!("{folder}{slash}{}{name}", form(number))
        })
        .collect();
    let in_names: Vec<Spec<'_>> = specs
        .iter()
        .zip(&names)
        .map(|((_, _, title, secs), name)| (name.as_str(), "", *title, *secs))
        .collect();
    let (by_name, by_tag) = (open(), open());
    let name_files = write(&by_name, &in_names);
    let tag_files = write(&by_tag, specs);
    for order in every_order(specs.len()) {
        assert_eq!(
            pair_in(&by_name, tracks, &name_files, &order),
            pair_in(&by_tag, tracks, &tag_files, &order),
            "names (left) and tags (right), {names:?} in the order {order:?}"
        );
    }
}

#[test]
fn a_number_in_the_name_is_used_like_one_in_the_tag() {
    let mut intros = disc(&[45, 100, 300, 400, 120, 119, 100, 500]);
    for n in [0, 4, 5] {
        intros[n].title = "Intro".to_string();
    }
    // Shared titles: the length and the number agree, disagree, or are far off.
    for secs in [45, 80, 119, 121, 250, 0] {
        for number in ["1", "5", "6", "3"] {
            like_tags(&intros, &[("One", number, "Intro", secs)]);
        }
    }
    like_tags(
        &intros,
        &[
            ("One", "1", "Intro", 120),
            ("Two", "6", "Intro", 45),
            ("Three", "7", "", 100),
            ("Four", "2", "Evening Boat", 100),
        ],
    );
    // Two files that changed places, and a length against the title.
    like_tags(
        &disc(&[100, 200, 300, 400, 500]),
        &[
            ("One", "3", "Silver Lake", 500),
            ("Two", "5", "Outro Theme", 300),
            ("Three", "1", "Copper Rain", 100),
        ],
    );
}

#[test]
fn numbers_in_names_follow_the_rules_for_discs_and_sides() {
    let secs = [SECS.into(); 8];
    // Disc 2 counted on from disc 1, a whole disc.
    like_tags(
        &two_discs(secs),
        &[
            tagged("cd2/Harbour", "5"),
            tagged("cd2/Lantern", "6"),
            tagged("cd2/Window", "7"),
            tagged("cd2/Pebble", "8"),
        ],
    );
    // The disc of the files is not known, and the numbers start again.
    like_tags(
        &two_discs(secs),
        &[tagged("Harbour", "1"), tagged("Lantern", "2")],
    );
    // A record whose files count from 1.
    like_tags(
        &listed(&["A1", "A2", "B1", "B2"], &[SECS.into(); 4]),
        &[
            tagged("Harbour", "1"),
            tagged("Lantern", "2"),
            tagged("Window", "3"),
            tagged("Pebble", "4"),
        ],
    );
    // A part of a record: file 2 is not track B2.
    like_tags(&record(), &[tagged("Harbour", "2")]);
}

// The number is not higher than the 8 tracks of the release, but no track of
// disc 1 has it. So the file has no position (#1065, rule 1).
#[test]
fn a_number_in_the_name_that_is_not_on_the_disc_gives_no_position() {
    let file = [named("cd1/07 - Harbour")];
    let tracks = two_discs([SECS.into(); 8]);
    check(&tracks, &file, &[waits(0, "number")]);
}

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % n
    }
}

// Lengths near each other, some titles, and each form of criterion 2 and 3.
#[test]
fn any_part_of_a_disc_pairs_by_names_like_by_tags() {
    let mut random = Random(1067);
    for round in 0..45 {
        let secs = [0; 12].map(|_| 200 + random.below(12) as u64);
        let mut left: Vec<usize> = (0..12).collect();
        let names = ["One", "Two", "Three", "Four"];
        let specs: Vec<Spec<'_>> = names[..2 + round % 3]
            .iter()
            .map(|name| {
                let n = left.remove(random.below(left.len()));
                let title = ["", TITLES[n], TITLES[random.below(12)]][random.below(3)];
                let near = secs[n] as u32 + random.below(7) as u32 - 3;
                (*name, NUMBERS[n], title, near)
            })
            .collect();
        let tracks = disc(&secs);
        like_tags_in(&tracks, &specs, |number| match round % 9 {
            0 => format!("{number:0>2} "),
            1 => format!("{number:0>2}_"),
            2 => format!("{number}. "),
            3 => format!("{number}) "),
            4 => format!("{number}-"),
            5 => format!("({number:0>2}) "),
            6 => format!("[{number}] "),
            7 => format!("{number} "),
            _ => format!("{number}_"),
        });
    }
}

#[test]
fn pairing_by_names_changes_no_file() {
    let library = open();
    let files = write(
        &library,
        &[named("07 - Harbour"), ("Lantern", "", "Track 9", SECS)],
    );
    let read = || -> Vec<Vec<u8>> {
        let bytes = files.iter().map(|path| std::fs::read(path).unwrap());
        bytes.collect()
    };
    let before = read();
    library.pair(&files, &twelve());
    assert!(read() == before, "pairing only reads the files");
    assert_eq!(std::fs::read_dir(&library.dir).unwrap().count(), 2);
}

// ---- Criterion 2: clear forms ----

#[test]
fn a_number_with_a_zero_in_front_counts() {
    let names = ["07 Harbour", "07_harbour", "07-Harbour", "07 - Harbour"];
    check_names(&names, "", Some(7));
    check_names(&["07. Harbour", "07) Harbour"], "", Some(7));
    check_names(&["01 Harbour"], "", Some(1));
}

#[test]
fn a_number_with_a_dot_a_bracket_or_a_dash_after_it_counts() {
    let names = ["7. Harbour", "7) Harbour", "7 - Harbour", "7-Harbour"];
    check_names(&names, "", Some(7));
    check_names(&["7.Harbour", "7)Harbour"], "", Some(7));
    let names = ["11-Harbour", "11 - Harbour", "11. Harbour", "11) Harbour"];
    check_names(&names, "", Some(11));
}

#[test]
fn a_number_in_brackets_counts() {
    let names = ["(07) Harbour", "(07)_harbour", "[7] Harbour"];
    check_names(&names, "", Some(7));
    check_names(&["[07] Harbour", "(7) Harbour"], "", Some(7));
    check_names(&["(11) Harbour", "[11]_harbour"], "", Some(11));
}

#[test]
fn a_number_before_a_name_in_another_script_counts() {
    let names = ["07 - Гавань", "07 Ærø", "7. 港", "(07) Λιμάνι"];
    check_names(&names, "", Some(7));
}

// A title in the tag says nothing about the number.
#[test]
fn a_number_in_the_name_counts_also_with_a_title_in_the_tag() {
    check_names(&["07 Harbour", "7. Lantern"], "Harbour", Some(7));
}

// ---- Criterion 3: the unclear form ----

#[test]
fn unclear_numbers_count_when_each_file_has_one() {
    let two = ["11 Harbour", "9 Lantern"].map(named);
    check_places(&twelve(), &two, &[Some(10), Some(8)]);
    let three = ["11_harbour", "12_lantern", "5_window"].map(named);
    check_places(&twelve(), &three, &[Some(10), Some(11), Some(4)]);
    // Beside a clear form.
    let mixed = ["07 - Harbour", "11 Lantern", "(4) Window"].map(named);
    check_places(&twelve(), &mixed, &[Some(6), Some(10), Some(3)]);
    // A file with a number in its tag needs none in its name.
    let files = [named("11 Harbour"), named("9 Lantern"), tagged("a", "4")];
    check_places(&twelve(), &files, &[Some(10), Some(8), Some(3)]);
}

#[test]
fn an_unclear_number_does_not_count_for_a_single_file() {
    for name in ["11 Harbour", "2 Unlimited - No Limit", "7_harbour"] {
        check_places(&many(), &[named(name)], &[None]);
    }
}

#[test]
fn unclear_numbers_do_not_count_when_a_file_has_none() {
    let files = ["11 Harbour", "9 Lantern", "Window"].map(named);
    check_places(&twelve(), &files, &[None; 3]);
    // A name of criterion 6 has none either.
    for name in [
        "1999",
        "07",
        "101 Window",
        "00 - Window",
        "4ever",
        "7th Window",
    ] {
        let files = ["11 Harbour", "9 Lantern", name].map(named);
        check_places(&twelve(), &files, &[None; 3]);
    }
    // 50 is higher than the number of tracks.
    let files = ["2 Unlimited - No Limit", "50 Cent - Candy Shop"].map(named);
    check_places(&twelve(), &files, &[None; 2]);
    // The clear form beside them still counts.
    let files = ["07 - Harbour", "11 Lantern", "Window"].map(named);
    check_places(&twelve(), &files, &[Some(6), None, None]);
}

// The forms of criteria 4 and 5 are not forms of rule 2 or 3.
#[test]
fn unclear_numbers_do_not_count_beside_a_placeholder_name() {
    let files = ["11 Harbour", "9 Lantern", "Track 8"].map(named);
    check_places(&twelve(), &files, &[None, None, Some(7)]);
}

#[test]
fn unclear_numbers_do_not_count_when_all_are_the_same() {
    let files = ["7 Unlimited - Harbour", "7 Unlimited - Lantern"].map(named);
    check_places(&twelve(), &files, &[None; 2]);
    let more = ["7 Unlimited - Window", "7 Unlimited - Pebble"].map(named);
    check_places(&twelve(), &[files, more].concat(), &[None; 4]);
    // The clear one is a number still.
    let files = ["07 - Harbour", "7 Lanterns"].map(named);
    check_places(&twelve(), &files, &[Some(6), None]);
}

// One number is the same as itself: nothing shows that it is not a part of the
// artist or the title.
#[test]
fn a_single_unclear_number_beside_tagged_files_does_not_count() {
    let names = ["2 Unlimited - No Limit", "50 Cent - Candy Shop"];
    check_names(&names, "", None);
    check_names(&["11 Harbour", "11_harbour"], "", None);
    // The name of a file with a number in its tag is not read at all.
    let files = [named("11 Harbour"), tagged("9 Lantern", "4")];
    check_places(&twelve(), &files, &[None, Some(3)]);
}

#[test]
fn unclear_numbers_are_settled_disc_by_disc() {
    let tracks = two_discs([SECS.into(); 8]);
    // One file on disc 1.
    let files = ["cd1/2 Harbour", "cd2/4 Lantern", "cd2/3 Window"].map(named);
    check_places(&tracks, &files, &[None, Some(7), Some(6)]);
    // A file of disc 1 without a number.
    let files = [
        "cd1/4 Harbour",
        "cd1/Pebble",
        "cd2/4 Lantern",
        "cd2/3 Window",
    ];
    let want = [None, None, Some(7), Some(6)];
    check_places(&tracks, &files.map(named), &want);
}

// ---- Criterion 4: sides ----

#[test]
fn a_side_and_a_number_count_on_a_record_with_this_position() {
    let names = ["B2 Harbour", "B2 - Harbour", "(B2) Harbour", "B2_harbour"];
    let more = ["B2. Harbour", "B2-Harbour", "B2) Harbour", "[B2] Harbour"];
    for name in names.into_iter().chain(more) {
        check_places(&record(), &[named(name)], &[Some(4)]);
    }
    for name in ["A1 Harbour", "(A1) Harbour"] {
        let files = [named("A3 Lantern"), named(name)];
        check_places(&record(), &files, &[Some(2), Some(0)]);
    }
}

#[test]
fn a_whole_record_pairs_by_the_sides_in_the_names_in_any_order() {
    let files = ["A1 Harbour", "A2 - Lantern", "B1. Window", "(B2) Pebble"];
    let want = [0, 1, 2, 3].map(|track| sure(track, "length"));
    let tracks = listed(&["A1", "A2", "B1", "B2"], &[SECS.into(); 4]);
    check(&tracks, &files.map(named), &want);
}

#[test]
fn a_side_that_the_release_does_not_have_is_not_a_number() {
    // Never on a release without sides.
    let sides = ["U2 - One", "A3 Harbour", "B2 - Harbour", "(A3) Harbour"];
    check_names(&sides, "", None);
    // Not on a record that has other positions.
    let files = ["U2 - One", "A4 Harbour", "C1 - Lantern", "B3 Window"].map(named);
    check_places(&record(), &files, &[None, None, None, Some(5)]);
    let files = ["B2ever", "A3 Harbour"].map(named);
    check_places(&record(), &files, &[None, Some(2)]);
}

// Side C is on the second record.
#[test]
fn a_side_of_another_disc_is_not_a_number() {
    let positions = ["A1", "A2", "B1", "B2", "C1", "C2", "D1", "D2"];
    let mut tracks = listed(&positions, &[SECS.into(); 8]);
    for (n, track) in tracks.iter_mut().enumerate() {
        track.disc = Some(if n < 4 { 1 } else { 2 });
    }
    let files = ["cd1/B1 - Harbour", "cd1/C1 - Lantern", "cd2/D1 - Window"];
    check_places(&tracks, &files.map(named), &[Some(2), None, Some(6)]);
}

// ---- Criterion 5: placeholder names ----

#[test]
fn the_number_of_a_placeholder_counts() {
    check_names(&["Harbour", "Lantern"], "Track 16", Some(16));
    check_names(&["Harbour"], "AudioTrack 04", Some(4));
    check_names(&["Track 16"], "", Some(16));
    check_names(&["track 16"], "", Some(16));
    check_names(&["Track 07"], "", Some(7));
    // A name of criterion 6 has no number.
    check_names(&["07", "101 Harbour", "7th Heaven"], "Track 16", Some(16));
}

#[test]
fn the_number_of_the_name_comes_before_the_placeholder() {
    let names = ["07 - Harbour", "7. Harbour", "(07) Harbour"];
    check_names(&names, "Track 16", Some(7));
}

#[test]
fn untitled_and_unknown_with_a_number_do_not_count() {
    check_names(&["Untitled 3", "Unknown 3"], "", None);
    check_names(&["Harbour"], "Untitled 3", None);
    check_names(&["Harbour"], "Unknown 3", None);
}

#[test]
fn a_placeholder_without_a_usable_number_does_not_count() {
    check_names(&["Track", "Track 0", "Track 00"], "", None);
    // Only a whole title is a placeholder.
    check_names(&["Track 16 Harbour"], "", None);
    check_names(&["Harbour"], "Track 16 Harbour", None);
    // Higher than the number of tracks.
    let files = [named("Track 16"), tagged("a", "7")];
    check_places(&twelve(), &files, &[None, Some(6)]);
}

// ---- Criterion 6: what is not a number ----

#[test]
fn a_name_of_only_digits_is_not_a_number() {
    check_names(&["1999", "07", "7", "11", "101"], "", None);
}

#[test]
fn three_digits_or_more_are_not_a_number() {
    let names = [
        "101 Harbour",
        "1999 - Harbour",
        "007 Harbour",
        "101. Harbour",
    ];
    check_names(&names, "", None);
    let names = ["(101) Harbour", "[1999] Harbour", "0103 - Harbour"];
    check_names(&names, "", None);
}

#[test]
fn zero_is_not_a_number() {
    let names = ["00 - Harbour", "0 - Harbour", "00 Harbour", "(00) Harbour"];
    check_names(&names, "", None);
}

#[test]
fn a_disc_and_a_track_are_not_a_number() {
    let names = ["1-03 Harbour", "1.03 Harbour", "CD1-03 Harbour"];
    check_names(&names, "", None);
    let names = ["2-04 - Harbour", "01-03 Harbour", "1-03. Harbour"];
    check_names(&names, "", None);
}

#[test]
fn digits_with_a_letter_or_a_sign_after_them_are_not_a_number() {
    check_names(&["4ever", "7th Heaven", "10cc", "2+2"], "", None);
    let names = [
        "07th Heaven",
        "10cc - Harbour",
        "50% Harbour",
        "7, 8 Harbour",
    ];
    check_names(&names, "", None);
}

#[test]
fn a_number_higher_than_the_number_of_tracks_does_not_count() {
    let last = [named("12 - Harbour"), tagged("a", "7")];
    check_places(&twelve(), &last, &[Some(11), Some(6)]);
    for name in ["13 - Harbour", "(13) Harbour", "50 - Harbour"] {
        let files = [named(name), tagged("a", "7")];
        check_places(&twelve(), &files, &[None, Some(6)]);
    }
    // It repeats nothing and does not hold the others back.
    let files = ["50 - Harbour", "50 - Lantern", "07 - Window"].map(named);
    check_places(&twelve(), &files, &[None, None, Some(6)]);
}

// ---- Criterion 7: numbers that repeat ----

#[test]
fn a_number_in_two_names_turns_off_all_numbers_of_the_names() {
    let files = ["01 - Harbour", "02 - Lantern", "01 - Window", "02 - Pebble"];
    check_places(&twelve(), &files.map(named), &[None; 4]);
    for repeated in [
        ["07 - Harbour", "07 - Lantern", "05 - Window"],
        // Another form of the same number.
        ["07 - Harbour", "[7] Lantern", "05 - Window"],
        ["07 - Harbour", "Track 7", "05 - Window"],
        // The unclear form: not all the same, and each file has one.
        ["11 Harbour", "11 Lantern", "12 Window"],
    ] {
        check_places(&twelve(), &repeated.map(named), &[None; 3]);
    }
    let sides = ["B2 - Harbour", "B2 - Lantern", "B3 - Window"];
    check_places(&record(), &sides.map(named), &[None; 3]);
}

#[test]
fn a_number_in_a_name_and_a_tag_turns_off_the_names_only() {
    let files = [
        tagged("a", "1"),
        tagged("b", "2"),
        named("02 - Lantern"),
        named("09 - Window"),
    ];
    check_places(&twelve(), &files, &[Some(0), Some(1), None, None]);
}

// The number of the tags names no track then (#1065, rule 1), but no number of
// a name repeats.
#[test]
fn a_number_in_two_tags_does_not_turn_off_the_names() {
    let files = [
        tagged("Harbour", "7"),
        tagged("Lantern", "7"),
        named("05 - Window"),
    ];
    third_file(&twelve(), files, true);
}

// The letter is a part of the number, and one digit is the same number as two.
#[test]
fn numbers_that_only_look_alike_do_not_repeat() {
    let files = ["A2 - Harbour", "B2 - Lantern", "B3 - Window"].map(named);
    check_places(&record(), &files, &[Some(1), Some(4), Some(5)]);
    // "7 Lanterns" has no number, because the last file has none.
    let files = ["07 - Harbour", "7 Lanterns", "Window"].map(named);
    check_places(&twelve(), &files, &[Some(6), None, None]);
}

/// The first two files have one number. If the number of the third one, a 5,
/// counts, it gets track 5 in every order, and else the track at its place.
#[track_caller]
fn third_file(tracks: &[ImportTrackDto], specs: [Spec<'_>; 3], counts: bool) {
    let library = open();
    let files = write(&library, &specs);
    for order in every_order(3) {
        let pairs = pair_in(&library, tracks, &files, &order);
        // Files with a number in the tag come first.
        let before = order.iter().take_while(|&&i| i != 2);
        let in_tags = specs.iter().filter(|spec| !spec.1.is_empty()).count();
        let place = in_tags + before.filter(|&&i| specs[i].1.is_empty()).count();
        let want = sure(if counts { 4 } else { place }, "length");
        assert_eq!(row(&pairs[2]), want, "{specs:?} in the order {order:?}");
        // Two files with one number in the tag have no position, and here
        // nothing else settles them.
        if counts {
            let settled = pairs[..2].iter().flatten().find(|pair| !pair.waits);
            assert_eq!(settled, None, "{specs:?} in the order {order:?}");
        }
    }
}

#[test]
fn two_copies_do_not_turn_off_the_numbers_of_the_names() {
    let third = named("05 - Window");
    for (one, two, copies) in [
        (100, 100, true),
        (100, 103, true),
        (103, 100, true),
        (100, 104, false),
        (104, 100, false),
        (100, 0, true),
        (0, 100, true),
        (0, 0, true),
    ] {
        // The titles are in the names, then in the tags.
        let files = [
            ("07 - Harbour", "", "", one),
            ("7. Harbour", "", "", two),
            third,
        ];
        third_file(&twelve(), files, copies);
        let files = [
            ("07 - a", "", "Harbour", one),
            ("07 - b", "", "Harbour", two),
            third,
        ];
        third_file(&twelve(), files, copies);
        // One of the numbers is in the tag.
        let files = [
            ("a", "7", "Harbour", one),
            ("07 - b", "", "Harbour", two),
            third,
        ];
        third_file(&twelve(), files, copies);
    }
}

#[test]
fn files_with_different_titles_are_not_copies() {
    for (one, two, copies) in [
        ("Harbour", "Lantern", false),
        ("Harbour", "Harbour (Dub)", false),
        ("Harbour Mix A", "Harbour Mix B", false),
        // Equal without case, punctuation and diacritics, as in #1063.
        ("Harbour", "HARBOUR!", true),
        ("Déjà Vu", "deja vu", true),
    ] {
        let files = [
            ("07 - a", "", one, SECS),
            ("07 - b", "", two, SECS),
            named("05 - Window"),
        ];
        third_file(&twelve(), files, copies);
    }
}

#[test]
fn a_third_file_with_the_number_of_two_copies_turns_the_numbers_off() {
    let files = ["07 - Harbour", "7. Harbour", "07 - Lantern", "05 - Window"];
    check_places(&twelve(), &files.map(named), &[None; 4]);
}

#[test]
fn copies_are_treated_like_files_with_one_number_in_the_tag() {
    let secs = [100, 200, 300, 400, 500, 600, 700, 800];
    for [one, two] in [[700, 700], [700, 702], [650, 650], [650, 0], [0, 0]] {
        like_tags(
            &disc(&secs),
            &[
                ("One", "7", "Paper Moon", one),
                ("Two", "7", "Paper Moon", two),
                ("Three", "2", "", 200),
            ],
        );
        like_tags(
            &disc(&secs),
            &[
                ("One", "7", "Harbour", one),
                ("Two", "7", "Harbour", two),
                ("Three", "2", "", 777),
            ],
        );
    }
}

// Rips of two discs in one selection, and the release does not state a disc. A
// placeholder counts as no title, and no title is not an equal one.
#[test]
fn placeholder_names_of_two_discs_are_not_copies() {
    let files = ["one/Track 1", "one/Track 2", "two/Track 1", "two/Track 2"];
    check_places(&twelve(), &files.map(named), &[None; 4]);
}

#[test]
fn a_number_on_another_disc_does_not_repeat() {
    let tracks = two_discs([SECS.into(); 8]);
    let files = [
        "cd1/02 - Harbour",
        "cd1/04 - Lantern",
        "cd2/02 - Window",
        "cd2/03 - Pebble",
    ];
    let want = [Some(1), Some(3), Some(5), Some(6)];
    check_places(&tracks, &files.map(named), &want);
    // A number that repeats on disc 1 says nothing about disc 2.
    let files = [
        "cd1/04 - Harbour",
        "cd1/04 - Lantern",
        "cd2/04 - Window",
        "cd2/03 - Pebble",
    ];
    let want = [None, None, Some(7), Some(6)];
    check_places(&tracks, &files.map(named), &want);
}

// ---- Criterion 8: a file whose disc is not known ----

// The lengths fit all tracks, so a file without a disc gets none (#1061).
#[test]
fn a_number_does_not_help_a_file_without_a_known_disc() {
    let tracks = two_discs([SECS.into(); 8]);
    let known = [
        named("cd1/02 - Harbour"),
        named("cd1/04 - Lantern"),
        named("cd2/03 - Window"),
    ];
    let want = [1, 3, 6].map(|track| sure(track, "length"));
    // A free number, a number that a file on disc 1 has, and a placeholder.
    for extra in ["01 - Pebble", "02 - Pebble", "Track 1", "cd3/01 - Pebble"] {
        let files = [&known[..], &[named(extra)]].concat();
        check(&tracks, &files, &[&want[..], &[None]].concat());
    }
}

#[test]
fn a_file_without_a_known_disc_still_waits_by_its_length() {
    let tracks = two_discs([100, 200, 300, 400, 150, 250, 350, 450]);
    let files = [
        ("cd1/01 - Harbour", "", "", 100),
        ("cd2/01 - Lantern", "", "", 150),
        ("02 - Window", "", "", 450),
    ];
    let want = [
        sure(0, "length"),
        sure(4, "length"),
        waits(7, "length-moved"),
    ];
    check(&tracks, &files, &want);
}

// It is not on the disc, so it does not count for criterion 3.
#[test]
fn a_file_without_a_known_disc_does_not_change_the_unclear_numbers() {
    let tracks = two_discs([SECS.into(); 8]);
    let files = ["cd1/2 Harbour", "cd1/4 Lantern", "Window"].map(named);
    let want = [sure(1, "length"), sure(3, "length"), None];
    check(&tracks, &files, &want);
    // One file on the disc and one that is not.
    let files = ["cd1/4 Harbour", "2 Lantern"].map(named);
    check(&tracks, &files, &[sure(0, "length"), None]);
}

// ---- No other change ----

#[test]
fn files_with_numbers_in_their_tags_pair_as_before() {
    let files = [
        tagged("05 - Harbour", "3"),
        tagged("03 - Lantern", "8"),
        ("Track 9", "11", "Track 2", SECS),
        tagged("05 - Window", "6"),
    ];
    let want = [Some(2), Some(7), Some(10), Some(5)];
    check_places(&twelve(), &files, &want);
}

#[test]
fn files_without_a_number_in_their_names_pair_as_before() {
    let files = ["Harbour 07", "Lantern", "Window (05)", "Studio 54 - Pebble"];
    check_places(&many(), &files.map(named), &[None; 4]);
    let files = [named("Harbour 07"), tagged("Lantern", "9")];
    check_places(&twelve(), &files, &[None, Some(8)]);
}

// ---- Criterion 2, 4 and 5: the forms in detail ----

#[test]
fn an_en_dash_and_an_em_dash_are_dashes() {
    let names = [
        "7 \u{2013} Harbour",
        "7\u{2013}Harbour",
        "07 \u{2013} Harbour",
    ];
    check_names(&names, "", Some(7));
    let names = [
        "7 \u{2014} Harbour",
        "7\u{2014}Harbour",
        "07\u{2014}Harbour",
    ];
    check_names(&names, "", Some(7));
    check_names(&["11 \u{2013} Harbour", "11\u{2014}Harbour"], "", Some(11));
    // A disc and a track.
    let names = ["1\u{2013}03 Harbour", "1 \u{2014} 03 \u{2014} Harbour"];
    check_names(&names, "", None);
    let side = named("B2 \u{2013} Harbour");
    check_places(&record(), &[side], &[Some(4)]);
}

#[test]
fn a_side_in_lower_case_or_with_a_zero_is_the_same_side() {
    for name in ["b2 harbour", "(b2) harbour", "b2_harbour", "b2 - harbour"] {
        check_places(&record(), &[named(name)], &[Some(4)]);
    }
    for name in ["B02 Harbour", "b02 - harbour", "(B02) Harbour"] {
        check_places(&record(), &[named(name)], &[Some(4)]);
    }
    let files = ["A03 Lantern", "a01 harbour"].map(named);
    check_places(&record(), &files, &[Some(2), Some(0)]);
    // They are one number, so they can repeat.
    let files = ["B2 - Harbour", "b02 - Lantern", "B3 - Window"].map(named);
    check_places(&record(), &files, &[None; 3]);
    // Still only a position of the release.
    check_names(&["u2 - one", "a3 harbour", "A03 Harbour"], "", None);
    let files = ["u2 - one", "C01 Harbour", "b3 window"].map(named);
    check_places(&record(), &files, &[None, None, Some(5)]);
}

#[test]
fn the_placeholder_in_the_title_tag_comes_before_the_file_name() {
    check_names(&["Track 7", "Track 07"], "Track 16", Some(16));
}

// A title that gives no number leaves the one of the file name.
#[test]
fn a_placeholder_title_without_a_number_leaves_the_file_name() {
    check_names(&["Track 7"], "Track", Some(7));
    check_names(&["Track 7"], "Track 0", Some(7));
    // Higher than the 12 tracks.
    let files = [("Track 7", "", "Track 16", SECS), tagged("a", "3")];
    check_places(&twelve(), &files, &[Some(6), Some(2)]);
}

#[test]
fn a_placeholder_counts_when_the_number_in_the_name_does_not() {
    // The unclear form for a single name, and an unclear second number.
    let names = ["11 Harbour", "2 Unlimited - No Limit", "07 - 99 Harbours"];
    check_names(&names, "Track 16", Some(16));
    // A disc and a track, and zero.
    let names = ["1-03 Harbour", "01 03 Harbour", "00 - Harbour"];
    check_names(&names, "Track 16", Some(16));
    // The unclear numbers count here, and then they come first.
    let files = [("11 Harbour", "", "Track 8", SECS), named("9 Lantern")];
    check_places(&twelve(), &files, &[Some(10), Some(8)]);
    // The last file has none.
    let files = [
        ("11 Harbour", "", "Track 8", SECS),
        named("9 Lantern"),
        named("Window"),
    ];
    check_places(&twelve(), &files, &[Some(7), None, None]);
}

#[test]
fn the_number_of_a_placeholder_title_counts_as_one_from_the_name() {
    let one = ("Harbour", "", "Track 7", SECS);
    let third = named("05 - Window");
    for two in [
        ("Lantern", "", "Track 7", SECS),
        named("07 - Lantern"),
        named("Track 7"),
    ] {
        check_places(&twelve(), &[one, two, third], &[None; 3]);
    }
    let files = [one, tagged("Lantern", "1"), tagged("Pebble", "7"), third];
    check_places(&twelve(), &files, &[None, Some(0), Some(6), None]);
}

// ---- Criterion 6: a second number ----

#[test]
fn a_disc_and_a_track_in_each_form_are_not_a_number() {
    let names = ["1_03 Harbour", "01 03 Harbour", "1 - 03 - Harbour"];
    check_names(&names, "", None);
    let names = ["01_03_harbour", "1 - 03 Harbour", "(1) 03 Harbour"];
    check_names(&names, "", None);
    // A clear form beside it changes nothing.
    for name in ["01 03 Harbour", "1 - 03 - Harbour", "1-03 Harbour"] {
        let files = [name, "05 - Lantern"].map(named);
        check_places(&twelve(), &files, &[None, Some(4)]);
    }
}

/// Words that no title of `TITLES` is close to, one per track.
const WORDS: [&str; 12] = [
    "Harbour", "Lantern", "Window", "Pebble", "Bicycle", "Umbrella", "Compass", "Feather",
    "Kettle", "Marble", "Orbit", "Violin",
];

/// The files of disc 1 with the disc and the track in each name keep their
/// places, on a release of `count` tracks.
#[track_caller]
fn disc_and_track_names(count: usize, tracks: std::ops::RangeInclusive<usize>) {
    let forms: [fn(usize, &str) -> String; 5] = [
        |n, word| format!("01 {n:02} {word}"),
        |n, word| format!("1 - {n:02} - {word}"),
        |n, word| format!("01_{n:02}_{word}"),
        |n, word| format!("1-{n:02} {word}"),
        |n, word| format!("1 - {n:02} {word}"),
    ];
    for form in forms {
        let names: Vec<String> = tracks.clone().map(|n| form(n, WORDS[n - 1])).collect();
        let files: Vec<Spec<'_>> = names.iter().map(|name| named(name)).collect();
        let release = disc(&vec![SECS.into(); count]);
        check_places(&release, &files, &vec![None; files.len()]);
    }
}

// From track 10 on the second number has no zero in front.
#[test]
fn a_disc_and_a_track_in_every_name_leave_all_files_at_their_places() {
    disc_and_track_names(10, 1..=10);
    disc_and_track_names(12, 1..=12);
    disc_and_track_names(12, 1..=10);
    disc_and_track_names(12, 10..=12);
    disc_and_track_names(12, 9..=11);
    disc_and_track_names(12, 10..=10);
}

#[test]
fn a_second_number_without_a_zero_does_not_count_alone() {
    let names = ["07 - 99 Harbours", "(05) 99 Harbours", "01 10 Harbour"];
    check_names(&names, "", None);
    let names = ["1 - 10 - Harbour", "01_10_harbour", "7. 99 Harbours"];
    check_names(&names, "", None);
    // Two of them do not help each other.
    let files = ["07 - 99 Harbours", "(05) 98 Lanterns"].map(named);
    check_places(&twelve(), &files, &[None; 2]);
}

#[test]
fn a_second_number_is_the_title_beside_a_clear_form() {
    for clear in ["03 - Lantern", "03 Lantern", "3. Lantern", "[3] Lantern"] {
        let files = ["07 - 99 Harbours", "(05) 99 Windows", clear].map(named);
        check_places(&twelve(), &files, &[Some(6), Some(4), Some(2)]);
        for name in ["07 - 99 Harbours", "07 99 Harbours", "(07) 99 Harbours"] {
            let files = [name, clear].map(named);
            check_places(&twelve(), &files, &[Some(6), Some(2)]);
        }
    }
}

#[test]
fn only_a_clear_form_without_a_tag_makes_the_second_number_a_title() {
    // The unclear form, a placeholder and a name without a number.
    for (other, number) in [("11 Lantern", None), ("Track 8", Some(7)), ("Window", None)] {
        let files = ["07 - 99 Harbours", other].map(named);
        check_places(&twelve(), &files, &[None, number]);
    }
    // The name of a file with a number in its tag is not read.
    let files = [named("07 - 99 Harbours"), tagged("05 - Lantern", "5")];
    check_places(&twelve(), &files, &[None, Some(4)]);
    // A file on another disc.
    let files = ["cd1/02 - 99 Harbours", "cd2/03 - Lantern"].map(named);
    let tracks = two_discs([SECS.into(); 8]);
    check_places(&tracks, &files, &[None, Some(6)]);
}

#[test]
fn a_name_with_a_disc_and_a_track_leaves_the_second_number_open() {
    for name in ["1-03 Window", "01 03 Window", "1 - 03 - Window"] {
        let files = ["07 - 99 Harbours", "05 - Lantern", name].map(named);
        check_places(&twelve(), &files, &[None, Some(4), None]);
    }
    // Not when that file has a number in its tag.
    let files = [
        named("07 - 99 Harbours"),
        named("05 - Lantern"),
        tagged("1-03 Window", "9"),
    ];
    check_places(&twelve(), &files, &[Some(6), Some(4), Some(8)]);
}

// "A second number of one or two digits". Digits with a letter after them are
// not a number.
#[test]
fn a_longer_number_or_a_word_with_digits_is_not_a_second_number() {
    let names = ["07 - 1999 Harbour", "07 - 101 Harbours", "(07) 1999"];
    check_names(&names, "", Some(7));
    let names = ["07 - 4ever", "07 - 7th Heaven", "07 10cc"];
    check_names(&names, "", Some(7));
}

// ---- Criterion 9: a whole disc ----

/// Pair the same files twice in every order, with these names and with names
/// that have no number, the first ones in `specs`. All fields of the pairs must
/// be equal: names without a number pair as before (no other change).
#[track_caller]
fn like_no_numbers(tracks: &[ImportTrackDto], specs: &[(&str, Spec<'_>)]) {
    let (with, without) = (open(), open());
    let named: Vec<Spec<'_>> = specs.iter().map(|(_, spec)| *spec).collect();
    let plain: Vec<Spec<'_>> = specs
        .iter()
        .map(|(plain, (_, number, title, secs))| (*plain, *number, *title, *secs))
        .collect();
    let with_files = write(&with, &named);
    let without_files = write(&without, &plain);
    for order in every_order(specs.len()) {
        assert_eq!(
            pair_in(&with, tracks, &with_files, &order),
            pair_in(&without, tracks, &without_files, &order),
            "with (left) and without a number (right), {named:?} in the order {order:?}"
        );
    }
}

fn four() -> Vec<ImportTrackDto> {
    disc(&[SECS.into(); 4])
}

#[test]
fn a_whole_disc_keeps_its_places_when_a_file_gets_no_number() {
    for (first, others) in [
        (
            "00 - Harbour",
            ["01 - Lantern", "02 - Window", "03 - Pebble"],
        ),
        ("07", ["01 - Lantern", "02 - Window", "03 - Pebble"]),
        ("1999", ["02. Lantern", "03. Window", "04. Pebble"]),
        ("Harbour", ["04 Lantern", "03 Window", "01 Pebble"]),
        ("Harbour", ["Track 4", "Track 2", "Track 1"]),
        (
            "1-03 Harbour",
            ["04 - Lantern", "02 - Window", "01 - Pebble"],
        ),
        // Higher than the number of tracks.
        (
            "05 - Harbour",
            ["04 - Lantern", "03 - Window", "02 - Pebble"],
        ),
        // The unclear form beside a file without a number.
        ("Harbour", ["4 Lantern", "03 - Window", "02 - Pebble"]),
    ] {
        let [two, three, last] = others;
        let files = [first, two, three, last].map(named);
        check_places(&four(), &files, &[None; 4]);
    }
}

// One more file than tracks, and each of the five is a file of its own.
#[test]
fn more_files_than_tracks_are_a_whole_disc_too() {
    like_no_numbers(
        &four(),
        &[
            ("Harbour", named("04 - Harbour")),
            ("Lantern", named("03 - Lantern")),
            ("Window", named("02 - Window")),
            ("Pebble", named("01 - Pebble")),
            ("Kettle", named("05 - Kettle")),
        ],
    );
    like_no_numbers(
        &disc(&[100, 200, 300]),
        &[
            ("Harbour", ("03 - Harbour", "", "", 100)),
            ("Lantern", ("Lantern", "", "", 200)),
            ("Window", ("02 - Window", "", "", 300)),
            ("Pebble", ("01 - Pebble", "", "", 300)),
        ],
    );
}

#[test]
fn a_whole_disc_with_tags_on_some_files_keeps_its_places() {
    let files = [
        tagged("a", "1"),
        named("04 - Lantern"),
        named("Window"),
        named("02 - Pebble"),
    ];
    check_places(&four(), &files, &[Some(0), None, None, None]);
    // Whatever the number in the tag is, the others are where they were.
    for number in ["1", "2", "3", "4", "9", "0"] {
        like_no_numbers(
            &four(),
            &[
                ("a", tagged("a", number)),
                ("Lantern", named("04 - Lantern")),
                ("Harbour", named("00 - Harbour")),
                ("Pebble", named("02 - Pebble")),
            ],
        );
        like_no_numbers(
            &disc(&[100, 101, 200, 102]),
            &[
                ("a", ("a", number, "Silver Lake", 200)),
                ("Lantern", ("01 - Lantern", "", "", 101)),
                ("Copper Rain", ("Copper Rain", "", "", 102)),
                ("Evening Boat", ("02 - Evening Boat", "", "", 100)),
            ],
        );
    }
}

// Each step of the pairing sees the places of before: a length, a title, a
// shared title, and a file that only its place can offer a track.
#[test]
fn a_whole_disc_without_all_numbers_gets_no_new_silent_pair() {
    for secs in [[100, 101, 102, 103], [100, 200, 300, 400], [0; 4]] {
        let mut tracks = disc(&secs);
        for shared in [false, true] {
            if shared {
                tracks[1].title = "Intro".to_string();
                tracks[3].title = "Intro".to_string();
            }
            let near = |n: usize| secs[n] as u32;
            like_no_numbers(
                &tracks,
                &[
                    ("Harbour", ("00 - Harbour", "", "", near(0))),
                    ("Intro", ("01 - Intro", "", "", near(1))),
                    ("Silver Lake", ("02 - Silver Lake", "", "", near(2))),
                    ("Pebble", ("03 - Pebble", "", "", 777)),
                ],
            );
        }
    }
}

#[test]
fn a_whole_disc_counts_when_every_file_gets_a_number() {
    for files in [
        ["01 - Harbour", "02. Lantern", "(03) Window", "04 Pebble"],
        ["1 Harbour", "2 Lantern", "3 Window", "4 Pebble"],
        ["01 - Harbour", "02 - 99 Lanterns", "Track 3", "4) Pebble"],
    ] {
        let want = [Some(0), Some(1), Some(2), Some(3)];
        check_places(&four(), &files.map(named), &want);
    }
    // With a number in the tag of one file, and in a placeholder title.
    let files = [
        named("01 - Harbour"),
        tagged("Lantern", "2"),
        ("Window", "", "Track 3", SECS),
        named("04 - Pebble"),
    ];
    let want = [Some(0), Some(1), Some(2), Some(3)];
    check_places(&four(), &files, &want);
}

// Copies are files with one number in the tag, and each file has a number.
#[test]
fn a_whole_disc_with_copies_pairs_like_with_tags() {
    like_tags(
        &disc(&[100, 200, 300, 400]),
        &[
            ("One", "4", "", 400),
            ("Two", "3", "Silver Lake", 300),
            ("Three", "3", "Silver Lake", 301),
            ("Four", "1", "", 100),
        ],
    );
}

// On disc 1 a file gets no number, on disc 2 every file has one.
#[test]
fn each_disc_is_a_whole_disc_of_its_own() {
    let library = open();
    let files = write(
        &library,
        &[
            "cd1/00 - Harbour",
            "cd1/01 - Lantern",
            "cd1/02 - Window",
            "cd1/03 - Pebble",
            "cd2/01 - Bicycle",
            "cd2/02 - Umbrella",
            "cd2/03 - Compass",
            "cd2/04 - Feather",
        ]
        .map(named),
    );
    let tracks = two_discs([SECS.into(); 8]);
    let want: Vec<Row> = (0..8).map(|track| sure(track, "length")).collect();
    // Disc 2 in any order, and disc 1 in the order of the files.
    for second in every_order(4) {
        let mut order: Vec<usize> = second.iter().map(|i| i + 4).collect();
        order.extend(0..4);
        let pairs = pair_in(&library, &tracks, &files, &order);
        let rows: Vec<Row> = pairs.iter().map(row).collect();
        assert_eq!(rows, want, "in the order {order:?}");
    }
}

// Four files are selected, but one of them is not on the disc of four tracks.
#[test]
fn a_file_without_a_known_disc_does_not_make_the_disc_whole() {
    let tracks = two_discs([SECS.into(); 8]);
    let files = [
        "cd1/02 - Harbour",
        "cd1/04 - Lantern",
        "cd1/Window",
        "Pebble",
    ];
    let want = [
        sure(1, "length"),
        sure(3, "length"),
        sure(2, "length"),
        None,
    ];
    check(&tracks, &files.map(named), &want);
    // And it does not take the numbers from a whole disc.
    let files = [
        "cd1/01 - Harbour",
        "cd1/02 - Lantern",
        "cd1/03 - Window",
        "cd1/04 - Pebble",
        "Kettle",
    ];
    let want: Vec<Row> = (0..4).map(|track| sure(track, "length")).collect();
    check(&tracks, &files.map(named), &[&want[..], &[None]].concat());
}

// ---- Criterion 9: one count on a whole disc ----

/// The tracks A1, A2, B1 and B2 of one length.
fn short_record() -> Vec<ImportTrackDto> {
    listed(&["A1", "A2", "B1", "B2"], &[SECS.into(); 4])
}

// "All of them are sides, or none is."
#[test]
fn sides_and_plain_numbers_on_a_whole_record_are_two_counts() {
    let files = [
        tagged("01 - Harbour", "A1"),
        named("02 - Lantern"),
        named("03 - Window"),
        named("04 - Pebble"),
    ];
    check_places(&short_record(), &files, &[Some(0), None, None, None]);
    let files = [
        tagged("Harbour", "A1"),
        tagged("Lantern", "A2"),
        named("03 - Window"),
        named("04 - Pebble"),
    ];
    check_places(&short_record(), &files, &[Some(0), Some(1), None, None]);
    // Both kinds in the names.
    let files = ["A1 Harbour", "A2 Lantern", "03 Window", "04 Pebble"];
    check_places(&short_record(), &files.map(named), &[None; 4]);
    let files = ["01 - Harbour", "02 - Lantern", "B1 - Window", "B2 - Pebble"];
    check_places(&short_record(), &files.map(named), &[None; 4]);
    // Numbers in the tags and sides in the names.
    like_no_numbers(
        &short_record(),
        &[
            ("Harbour", tagged("Harbour", "3")),
            ("Lantern", tagged("Lantern", "4")),
            ("Window", named("A1 - Window")),
            ("Pebble", named("A2 - Pebble")),
        ],
    );
}

// Two discs of two tracks. The tags count through both, the name does not.
#[test]
fn a_name_that_starts_again_after_tags_that_count_on_does_not_count() {
    for positions in [["1", "2", "1", "2"], ["1", "2", "3", "4"]] {
        let mut tracks = listed(&positions, &[SECS.into(); 4]);
        for (n, track) in tracks.iter_mut().enumerate() {
            track.disc = Some(if n < 2 { 1 } else { 2 });
        }
        let files = [
            tagged("cd1/01 Harbour", "1"),
            tagged("cd1/02 Lantern", "2"),
            tagged("cd2/01 Window", "3"),
            named("cd2/02 Pebble"),
        ];
        let want = [0, 1, 2, 3].map(|track| sure(track, "length"));
        check(&tracks, &files, &want);
    }
}

#[test]
fn tags_and_names_that_leave_a_gap_on_a_whole_disc_do_not_count() {
    for (one, two) in [("1", "1"), ("1", "9"), ("2", "5"), ("1", "3"), ("7", "8")] {
        like_no_numbers(
            &four(),
            &[
                ("Harbour", tagged("Harbour", one)),
                ("Lantern", tagged("Lantern", two)),
                ("Window", named("04 - Window")),
                ("Pebble", named("03 - Pebble")),
            ],
        );
    }
    // Two copies have number 3, and no file has number 2.
    like_no_numbers(
        &four(),
        &[
            ("a", tagged("a", "4")),
            ("b", ("03 - b", "", "Harbour", SECS)),
            ("c", ("03 - c", "", "Harbour", SECS)),
            ("d", named("01 - d")),
        ],
    );
    // Disc 1 does not count from 5, and disc 2 either from 1 or from 5.
    for (folder, tags, names) in [
        ("cd1", ["5", "6"], ["08", "07"]),
        ("cd2", ["1", "2"], ["08", "07"]),
        ("cd2", ["5", "6"], ["04", "03"]),
    ] {
        let plain = ["a", "b", "c", "d"].map(|name| format!("{folder}/{name}"));
        let [three, last] = names.map(|number| format!("{folder}/{number} - x{number}"));
        like_no_numbers(
            &two_discs([SECS.into(); 8]),
            &[
                (&plain[0], tagged(&plain[0], tags[0])),
                (&plain[1], tagged(&plain[1], tags[1])),
                (&plain[2], named(&three)),
                (&plain[3], named(&last)),
            ],
        );
    }
}

#[test]
fn tags_and_names_that_make_one_count_pair_in_any_order() {
    let want = [Some(0), Some(1), Some(2), Some(3)];
    let words = ["Harbour", "Lantern", "Window", "Pebble"];
    // Each choice of files with a tag, on a disc and on a record.
    for in_tags in 1..15 {
        let names = [1, 2, 3, 4].map(|n| format!("0{n} - {}", words[n - 1]));
        let files: Vec<Spec<'_>> = (0..4)
            .map(|n| match in_tags & (1 << n) {
                0 => named(&names[n]),
                _ => tagged(words[n], NUMBERS[n]),
            })
            .collect();
        check_places(&four(), &files, &want);
        check_places(&short_record(), &files, &want);
    }
    // Sides in both.
    let files = [
        tagged("Harbour", "A1"),
        named("A2 - Lantern"),
        named("B1 Window"),
        tagged("Pebble", "B2"),
    ];
    check_places(&short_record(), &files, &want);
}

#[test]
fn tags_and_names_that_count_on_from_the_disc_before_pair_in_any_order() {
    let tracks = two_discs([SECS.into(); 8]);
    let want = [Some(4), Some(5), Some(6), Some(7)];
    let on = [
        tagged("cd2/Harbour", "5"),
        named("cd2/06 - Lantern"),
        tagged("cd2/Window", "7"),
        named("cd2/08 - Pebble"),
    ];
    check_places(&tracks, &on, &want);
    let again = [
        tagged("cd2/Harbour", "1"),
        named("cd2/02 - Lantern"),
        tagged("cd2/Window", "3"),
        named("cd2/04 - Pebble"),
    ];
    check_places(&tracks, &again, &want);
}

// One file more than tracks, and still a number for every track.
#[test]
fn a_copy_beside_one_count_pairs_like_with_tags() {
    let library = [open(), open()];
    let copy = |name| (name, "", "Silver Lake", 300);
    let names = [
        ("One", "1", "", 100),
        ("02 - Two", "", "", 200),
        copy("03 - Three"),
        copy("03 - Four"),
        ("04 - Five", "", "", 400),
    ];
    let copy = |name| (name, "3", "Silver Lake", 300);
    let tags = [
        ("One", "1", "", 100),
        ("Two", "2", "", 200),
        copy("Three"),
        copy("Four"),
        ("Five", "4", "", 400),
    ];
    let files = [write(&library[0], &names), write(&library[1], &tags)];
    let tracks = disc(&[100, 200, 300, 400]);
    for order in every_order(5) {
        assert_eq!(
            pair_in(&library[0], &tracks, &files[0], &order),
            pair_in(&library[1], &tracks, &files[1], &order),
            "names (left) and tags (right) in the order {order:?}"
        );
    }
}

// ---- Criterion 6: more on a second number ----

#[test]
fn an_unclear_number_with_a_second_number_never_counts() {
    check_names(&["2 10 Harbour", "2_10_harbour", "7 10 Harbour"], "", None);
    for (other, number) in [("05 - Lantern", Some(4)), ("9 Lantern", None)] {
        for name in ["2 10 Harbour", "7 10 Harbour", "7_10_harbour"] {
            // Two places, so that no place is the number itself.
            let files = [
                named(name),
                named(other),
                tagged("a", "11"),
                tagged("b", "12"),
            ];
            check_places(&twelve(), &files, &[None, number, Some(10), Some(11)]);
        }
    }
}

#[test]
fn a_clear_form_that_is_too_high_does_not_help_a_second_number() {
    for high in ["50 - Lantern", "13. Lantern", "(99) Lantern"] {
        for name in ["01 10 Harbour", "07 - 99 Harbours", "1 - 10 - Harbour"] {
            let files = [name, high].map(named);
            check_places(&twelve(), &files, &[None; 2]);
        }
        // Another clear form does.
        let files = ["07 - 99 Harbours", high, "05 - Window"].map(named);
        check_places(&twelve(), &files, &[Some(6), None, Some(4)]);
    }
}

// ---- Criterion 9: disc tags when the files count as one disc ----

/// Write the files, each with a disc tag; "" writes none.
fn write_on(library: &Library, specs: &[Spec<'_>], discs: &[&str]) -> Vec<PathBuf> {
    assert_eq!(specs.len(), discs.len());
    let files = write(library, specs);
    for (path, disc) in files.iter().zip(discs).filter(|(_, disc)| !disc.is_empty()) {
        let mut file = TagEngine::read(path).unwrap();
        file.tags.insert(TagField::DiscNumber, disc.to_string());
        TagEngine::write(&file).unwrap();
        let tags = TagEngine::read(path).unwrap().tags;
        assert!(tags[&TagField::DiscNumber].starts_with(disc.split('/').next().unwrap()));
    }
    files
}

/// Releases of four tracks of one length on which the files count as one disc
/// unless their disc tags name two: one disc, the same with its disc stated,
/// one record, and two discs with one running count.
fn as_one_disc() -> [Vec<ImportTrackDto>; 4] {
    let on = |mut tracks: Vec<ImportTrackDto>, discs: [u32; 4]| {
        for (track, disc) in tracks.iter_mut().zip(discs) {
            track.disc = Some(disc);
        }
        tracks
    };
    [
        four(),
        on(four(), [1; 4]),
        short_record(),
        on(four(), [1, 1, 2, 2]),
    ]
}

const PLAIN: [&str; 4] = ["Harbour", "Lantern", "Window", "Pebble"];
const COUNTED: [&str; 4] = ["01 - Harbour", "02 - Lantern", "03 - Window", "04 - Pebble"];
const SIDES: [&str; 4] = ["A1 - Harbour", "A2 - Lantern", "B1 - Window", "B2 - Pebble"];

/// The files pair like files without a number in the name, in every order of
/// the selection. The track numbers in the tags and the disc tags are the same.
#[track_caller]
fn discs_turn_off(tracks: &[ImportTrackDto], names: [&str; 4], numbers: [&str; 4], discs: &[&str]) {
    let (with, without) = (open(), open());
    let write = |library: &Library, names: [&str; 4]| {
        let specs = [0, 1, 2, 3].map(|n| tagged(names[n], numbers[n]));
        write_on(library, &specs, discs)
    };
    let (with_files, without_files) = (write(&with, names), write(&without, PLAIN));
    for order in every_order(4) {
        assert_eq!(
            pair_in(&with, tracks, &with_files, &order),
            pair_in(&without, tracks, &without_files, &order),
            "{names:?} (left) and no numbers (right), discs {discs:?}, order {order:?}"
        );
    }
}

/// File n gets track n in every order of the selection.
#[track_caller]
fn discs_agree(tracks: &[ImportTrackDto], names: [&str; 4], numbers: [&str; 4], discs: &[&str]) {
    let library = open();
    let specs = [0, 1, 2, 3].map(|n| tagged(names[n], numbers[n]));
    let files = write_on(&library, &specs, discs);
    let want = [0, 1, 2, 3].map(|track| sure(track, "length"));
    check_files(&library, tracks, &files, &want);
}

// Files without a disc tag come before the others then (#1061), so a tag on
// one of the first files puts them in another order than the numbers.
#[test]
fn a_disc_tag_on_some_files_of_a_whole_disc_turns_the_names_off() {
    for tracks in as_one_disc() {
        for discs in [
            ["1", "", "", ""],
            ["", "1", "", ""],
            ["", "", "1", ""],
            ["1", "1", "", ""],
            ["1", "", "1", ""],
            ["", "1", "", "1"],
            ["1/1", "1/1", "1/1", ""],
        ] {
            discs_turn_off(&tracks, COUNTED, [""; 4], &discs);
            // Some files have their number in the tag.
            discs_turn_off(&tracks, COUNTED, ["1", "", "3", ""], &discs);
        }
    }
    for discs in [["1", "", "", ""], ["", "1", "", ""], ["1", "1", "", ""]] {
        discs_turn_off(&short_record(), SIDES, [""; 4], &discs);
        discs_turn_off(&short_record(), SIDES, ["A1", "", "", "B2"], &discs);
    }
}

// Each file has a disc tag, and the first files are on the second disc.
#[test]
fn disc_tags_against_the_count_turn_the_names_off() {
    for tracks in [four(), short_record()] {
        for discs in [
            ["2", "2", "1", "1"],
            ["1", "2", "1", "2"],
            ["2", "1", "1", "1"],
        ] {
            discs_turn_off(&tracks, COUNTED, [""; 4], &discs);
        }
    }
}

#[test]
fn the_same_disc_tag_on_all_files_keeps_the_names() {
    for tracks in as_one_disc() {
        for disc in ["1", "1/1"] {
            discs_agree(&tracks, COUNTED, [""; 4], &[disc; 4]);
            discs_agree(&tracks, COUNTED, ["1", "", "3", ""], &[disc; 4]);
        }
    }
    discs_agree(&short_record(), SIDES, [""; 4], &["1"; 4]);
    // Two ways to write one disc.
    discs_agree(&four(), COUNTED, [""; 4], &["1", "01", "1/1", "1"]);
}

#[test]
fn disc_tags_that_agree_with_a_running_count_keep_the_names() {
    for tracks in as_one_disc() {
        for discs in [["1", "1", "2", "2"], ["1/2", "1/2", "2/2", "2/2"]] {
            discs_agree(&tracks, COUNTED, [""; 4], &discs);
            discs_agree(&tracks, COUNTED, ["", "2", "3", ""], &discs);
        }
    }
    for discs in [["1", "2", "2", "2"], ["1", "2", "3", "4"]] {
        discs_agree(&four(), COUNTED, [""; 4], &discs);
    }
}

// The sentence is about a whole disc. With a part the position is the track
// with the number (#1065), whatever the disc tags are.
#[test]
fn a_disc_tag_on_some_files_of_a_part_keeps_the_names() {
    let names = ["07 - Harbour", "05 - Lantern", "11 - Window", "02 - Pebble"].map(named);
    let want = [6, 4, 10, 1].map(|track| sure(track, "length"));
    for discs in [["1", "", "", ""], ["", "1", "1", ""], ["1"; 4]] {
        let library = open();
        let files = write_on(&library, &names, &discs);
        check_files(&library, &twelve(), &files, &want);
    }
}

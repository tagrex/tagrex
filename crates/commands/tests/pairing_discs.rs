//! #1060: `pair_release` on a release that states the disc of each track.
//!
//! The expected pairs come from the issue and from the guide, "Auto-match and
//! pairs to check": the disc comes from the disc tag or from a `CD1` or
//! `Disc 2` folder, before length, title and number, and a pair that only the
//! number supports waits. All artists and titles are made up.

mod pairing_harness;

use std::path::PathBuf;

use pairing_harness::{flac, mp3, track, Library};
use tagrex_commands::{ImportTrackDto, PairingDto};
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits) per file.
type Row<'a> = Option<(usize, &'a str, bool)>;

fn rows(pairing: &PairingDto) -> Vec<Row<'_>> {
    pairing
        .pairs
        .iter()
        .map(|pair| pair.as_ref().map(|p| (p.track, p.basis.as_str(), p.waits)))
        .collect()
}

/// The track alone, where the rule that made the pair is not the point.
fn settled(pairing: &PairingDto) -> Vec<Option<(usize, bool)>> {
    rows(pairing)
        .into_iter()
        .map(|row| row.map(|(track, _, waits)| (track, waits)))
        .collect()
}

fn on_disc(disc: u32, position: &str, title: &str, secs: u64) -> ImportTrackDto {
    ImportTrackDto {
        disc: Some(disc),
        ..track(position, title, secs)
    }
}

/// The same tracks from a source that states no disc.
fn without_discs(tracks: &[ImportTrackDto]) -> Vec<ImportTrackDto> {
    let mut tracks = tracks.to_vec();
    tracks.iter_mut().for_each(|track| track.disc = None);
    tracks
}

/// A file without tags in a subfolder of the album.
fn untagged(library: &Library, folder: &str, name: &str, secs: u32) -> PathBuf {
    std::fs::create_dir_all(library.dir.join(folder)).unwrap();
    library.flac(&format!("{folder}/{name}.flac"), secs, "", "")
}

const FIRST: [&str; 17] = [
    "Slow Ferry",
    "Copper Rain",
    "Glass Orchard",
    "Midnight Kiosk",
    "Fjord Signal",
    "Velvet Quarry",
    "Seven Umbrellas",
    "Black Pepper Moon",
    "Tin Roof Jazz",
    "Hologram Beach",
    "Owl Postman",
    "Crimson Dynamo",
    "Wax Museum",
    "Hidden Lagoon",
    "Broken Compass",
    "Yellow Zeppelin",
    "Quiet Exit",
];

const SECOND: [&str; 17] = [
    "Night Market",
    "Plastic Thunder",
    "Icebreaker",
    "Loose Gravel",
    "Pharaoh Disco",
    "Winter Bicycle",
    "Salt And Chrome",
    "Echo Bakery",
    "Jungle Telegram",
    "Ultramarine",
    "Dust Collector",
    "Marble Staircase",
    "Foxglove",
    "Neon Shepherd",
    "Vapour Trail Blues",
    "Kindred Atlas",
    "Last Tram",
];

// The reported case: 2 discs of 17 tracks, files without tags. The lengths of
// disc 2 are those of disc 1 in another order, so each file also fits a track
// of the other disc by its length.
#[test]
fn two_discs_of_seventeen_pair_each_on_its_own_disc() {
    let library = Library::open("disc-seventeen");
    let length = |disc: usize, n: usize| 100 + 10 * ((n + 6 * (disc - 1)) % 17) as u32;
    let mut files = Vec::new();
    let mut tracks = Vec::new();
    for (disc, titles) in [(1, FIRST), (2, SECOND)] {
        for (n, title) in titles.iter().enumerate() {
            let secs = length(disc, n);
            let name = format!("{:02} - {title}", n + 1);
            files.push(untagged(&library, &format!("cd{disc}"), &name, secs));
            let position = format!("{disc}-{}", n + 1);
            tracks.push(on_disc(disc as u32, &position, title, u64::from(secs)));
        }
    }
    let pairing = library.pair(&files, &tracks);
    let want: Vec<Row> = (0..34).map(|n| Some((n, "length", false))).collect();
    assert_eq!(rows(&pairing), want);
    assert_eq!(pairing.discs, "folders");
}

/// Two discs of three with the same lengths at the same places, and the files
/// with nothing in their names. Only the disc tells them apart.
fn alike() -> [ImportTrackDto; 6] {
    [
        on_disc(1, "1-1", "Slow Ferry", 100),
        on_disc(1, "1-2", "Copper Rain", 200),
        on_disc(1, "1-3", "Glass Orchard", 300),
        on_disc(2, "2-1", "Night Market", 100),
        on_disc(2, "2-2", "Plastic Thunder", 200),
        on_disc(2, "2-3", "Icebreaker", 300),
    ]
}

fn alike_files(library: &Library, folders: [&str; 2]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for folder in folders {
        for n in 1..=3 {
            files.push(untagged(library, folder, &format!("Track {n}"), 100 * n));
        }
    }
    files
}

#[test]
fn the_same_length_and_number_on_two_discs_pair_by_the_folder() {
    let library = Library::open("disc-alike");
    let files = alike_files(&library, ["cd1", "cd2"]);
    let pairing = library.pair(&files, &alike());
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false))).collect();
    assert_eq!(rows(&pairing), want);
    assert_eq!(pairing.discs, "folders");
}

// The folder names the disc, not the place of the disc in either list.
#[test]
fn the_order_of_the_discs_in_the_release_does_not_matter() {
    let library = Library::open("disc-order");
    let files = alike_files(&library, ["cd1", "cd2"]);
    let mut tracks = alike();
    tracks.rotate_left(3); // disc 2 first
    let want = [3, 4, 5, 0, 1, 2].map(|n| Some((n, "length", false)));
    assert_eq!(rows(&library.pair(&files, &tracks)), want);
}

#[test]
fn each_way_to_name_a_disc_folder_counts() {
    for (n, folders) in [
        ["CD1", "CD2"],
        ["Disc 1", "Disc 2"],
        ["CD 1 - Dusk", "CD 2 - Dawn"],
    ]
    .into_iter()
    .enumerate()
    {
        let library = Library::open(&format!("disc-names-{n}"));
        let mut files = alike_files(&library, folders);
        files.rotate_left(3); // disc 2 first, so the place in the list does not help
        let want = [3, 4, 5, 0, 1, 2].map(|n| Some((n, "length", false)));
        assert_eq!(rows(&library.pair(&files, &alike())), want, "{folders:?}");
    }
}

/// Every order of 3 + 3 files in which the files of each disc keep their
/// order, as indexes into the unmixed list.
fn mixes() -> Vec<Vec<usize>> {
    (0u32..64)
        .filter(|mask| mask.count_ones() == 3)
        .map(|mask| {
            let (mut first, mut second) = (0..3, 3..6);
            (0..6)
                .map(|bit| match mask & (1 << bit) {
                    0 => first.next().unwrap(),
                    _ => second.next().unwrap(),
                })
                .collect()
        })
        .collect()
}

/// Pair the files in every mix and hold each file to its pair in `want`.
fn assert_every_mix(library: &Library, files: &[PathBuf], tracks: &[ImportTrackDto], want: &[Row]) {
    let mixes = mixes();
    assert_eq!(mixes.len(), 20);
    for mix in mixes {
        let paths: Vec<PathBuf> = mix.iter().map(|&i| files[i].clone()).collect();
        let expected: Vec<Row> = mix.iter().map(|&i| want[i]).collect();
        assert_eq!(rows(&library.pair(&paths, tracks)), expected, "mix {mix:?}");
    }
}

#[test]
fn mixing_the_discs_in_the_selection_changes_no_pair() {
    let library = Library::open("disc-mixed");
    let files = alike_files(&library, ["cd1", "cd2"]);
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false))).collect();
    assert_every_mix(&library, &files, &alike(), &want);
}

// The weakest evidence depends the most on the order: without lengths and
// titles only the place of the file on its disc is left, and the pair waits.
#[test]
fn mixing_the_discs_changes_no_pair_by_number() {
    let library = Library::open("disc-mixed-number");
    let mut files = Vec::new();
    for folder in ["cd1", "cd2"] {
        for n in 1..=3 {
            files.push(untagged(&library, folder, &format!("Track {n}"), 0));
        }
    }
    let want: Vec<Row> = (0..6).map(|n| Some((n, "number", true))).collect();
    assert_every_mix(&library, &files, &alike(), &want);
}

#[test]
fn disc_tags_in_one_folder_pair_by_disc_in_every_mix() {
    let library = Library::open("disc-tags");
    let mut files = Vec::new();
    for disc in ["1", "2"] {
        for n in 1..=3u32 {
            let number = n.to_string();
            let tags = [
                (TagField::DiscNumber, disc),
                (TagField::TrackNumber, number.as_str()),
            ];
            // An MP3 and a FLAC keep the disc in different kinds of tags.
            files.push(if n == 1 {
                let name = format!("{disc}{n}.mp3");
                library.tagged(&name, AudioFormat::Mp3, &mp3(100), &tags)
            } else {
                let name = format!("{disc}{n}.flac");
                library.tagged(&name, AudioFormat::Flac, &flac(100 * n), &tags)
            });
        }
    }
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false))).collect();
    assert_every_mix(&library, &files, &alike(), &want);
    assert_eq!(library.pair(&files, &alike()).discs, "tags");
}

// Files that all say "disc 1" do not name the two discs; the folders do.
#[test]
fn disc_tags_that_name_too_few_discs_give_way_to_the_folders() {
    let library = Library::open("disc-tags-wrong");
    let mut files = Vec::new();
    for folder in ["cd1", "cd2"] {
        std::fs::create_dir_all(library.dir.join(folder)).unwrap();
        for n in 1..=3u32 {
            let (name, number) = (format!("{folder}/{n}.flac"), n.to_string());
            let tags = [
                (TagField::DiscNumber, "1"),
                (TagField::TrackNumber, number.as_str()),
            ];
            files.push(library.tagged(&name, AudioFormat::Flac, &flac(100 * n), &tags));
        }
    }
    let pairing = library.pair(&files, &alike());
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false))).collect();
    assert_eq!(rows(&pairing), want);
    assert_eq!(pairing.discs, "folders");
}

#[test]
fn the_same_title_on_two_discs_pairs_with_its_own_disc() {
    let library = Library::open("disc-intro");
    let tracks = [
        on_disc(1, "1-1", "Intro", 0),
        on_disc(1, "1-2", "Copper Rain", 0),
        on_disc(2, "2-1", "Intro", 0),
        on_disc(2, "2-2", "Night Market", 0),
    ];
    let files = [
        untagged(&library, "cd2", "01 - Intro", 0),
        untagged(&library, "cd2", "02 - Night Market", 0),
        untagged(&library, "cd1", "01 - Intro", 0),
        untagged(&library, "cd1", "02 - Copper Rain", 0),
    ];
    let want = [2, 3, 0, 1].map(|n| Some((n, "title", false)));
    assert_eq!(rows(&library.pair(&files, &tracks)), want);
}

// Length and title of track 1-1, but in the folder of disc 2. No track of disc
// 2 fits, so at most the number can offer one, and that has to wait.
#[test]
fn a_file_never_pairs_with_the_other_disc() {
    let library = Library::open("disc-other");
    let mut files = alike_files(&library, ["cd1", "cd2"]);
    files[3] = untagged(&library, "cd2", "Slow Ferry", 150);
    let mut tracks = alike();
    tracks[0].duration_secs = Some(150);
    let pairing = library.pair(&files, &tracks);
    let row = &rows(&pairing)[3];
    assert!(
        matches!(row, None | Some((3..=5, _, true))),
        "a file of cd2 got {row:?}"
    );
}

// Disc 1 has a file too many. Its length fits the free track of disc 2.
#[test]
fn a_file_too_many_does_not_go_to_a_free_track_of_the_other_disc() {
    let library = Library::open("disc-extra");
    let mut files = alike_files(&library, ["cd1", "cd2"]);
    files.pop(); // track 2-3 is free
    files.insert(3, untagged(&library, "cd1", "Track 4", 300));
    let mut want: Vec<Option<(usize, bool)>> = (0..5).map(|n| Some((n, false))).collect();
    want.insert(3, None);
    assert_eq!(settled(&library.pair(&files, &alike())), want);
}

// Without its first file, disc 2 is out of step with its numbers. The titles
// settle it, and the same lengths on disc 1 do not matter.
#[test]
fn a_missing_file_on_one_disc_moves_no_file_to_the_other() {
    let library = Library::open("disc-missing");
    let mut files = alike_files(&library, ["cd1", "cd2"]);
    files.truncate(3);
    files.insert(0, untagged(&library, "cd2", "02 - Plastic Thunder", 200));
    files.insert(1, untagged(&library, "cd2", "03 - Icebreaker", 300));
    let want = [4, 5, 0, 1, 2].map(|n| Some((n, false)));
    assert_eq!(settled(&library.pair(&files, &alike())), want);
}

#[test]
fn the_folder_of_one_disc_alone_pairs_with_that_disc() {
    let library = Library::open("disc-alone");
    let files = alike_files(&library, ["cd1", "cd2"]);
    let pairing = library.pair(&files[3..], &alike());
    let want = [3, 4, 5].map(|n| Some((n, "length", false)));
    assert_eq!(rows(&pairing), want);
}

// An ISRC names the recording, so it comes before the disc (guide, rule 1).
#[test]
fn an_isrc_still_reaches_across_the_discs() {
    let library = Library::open("disc-isrc");
    let mut files = alike_files(&library, ["cd1", "cd2"]);
    files[0] = library.tagged(
        "cd1/Track 1.flac",
        AudioFormat::Flac,
        &flac(100),
        &[(TagField::Isrc, "QZABC2600001")],
    );
    let mut tracks = alike();
    tracks[5].isrc = Some("QZABC2600001".to_string());
    let pairing = library.pair(&files, &tracks);
    assert_eq!(rows(&pairing)[0], Some((5, "isrc", false)));
}

// ---- without a stated disc, as before ----

#[test]
fn tracks_without_a_stated_disc_count_as_one_disc() {
    let library = Library::open("disc-none");
    let files = alike_files(&library, ["cd1", "cd2"]);
    // Numbered through: the place in the whole selection is the position.
    let through: Vec<ImportTrackDto> = without_discs(&alike())
        .into_iter()
        .enumerate()
        .map(|(n, track)| ImportTrackDto {
            position: (n + 1).to_string(),
            ..track
        })
        .collect();
    let pairing = library.pair(&files, &through);
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false))).collect();
    assert_eq!(rows(&pairing), want);
    assert_eq!(pairing.discs, "one");
}

// A vinyl release that states no disc has two sides to a record.
#[test]
fn vinyl_sides_without_a_stated_disc_pair_by_record() {
    let library = Library::open("disc-vinyl");
    let tracks = [
        track("A1", "Slow Ferry", 100),
        track("B1", "Copper Rain", 200),
        track("C1", "Night Market", 100),
        track("D1", "Plastic Thunder", 200),
    ];
    let mut files = Vec::new();
    for folder in ["Disc 1", "Disc 2"] {
        for n in 1..=2 {
            files.push(untagged(&library, folder, &format!("Track {n}"), 100 * n));
        }
    }
    let want = [0, 1, 2, 3].map(|n| Some((n, "length", false)));
    let pairing = library.pair(&files, &tracks);
    assert_eq!(rows(&pairing), want);
    assert_eq!(pairing.discs, "folders");
    // The two records mixed.
    let mixed = [2, 0, 3, 1].map(|n| files[n].clone());
    let want = [2, 0, 3, 1].map(|n| Some((n, "length", false)));
    assert_eq!(rows(&library.pair(&mixed, &tracks)), want);
}

// Some sources state "disc 1" on a release of one disc, others state nothing.
// The pairs are the same, whatever the files say about their disc.
#[test]
fn a_one_disc_release_pairs_the_same_with_and_without_its_disc() {
    let stated = [
        on_disc(1, "1", "Slow Ferry", 100),
        on_disc(1, "2", "Copper Rain", 200),
        on_disc(1, "3", "Glass Orchard", 300),
    ];
    let silent = without_discs(&stated);
    for (n, (folder, disc)) in [
        ("Harbour Lights", ""),
        ("Harbour Lights", "1"),
        ("Harbour Lights", "2"),
        ("CD1", ""),
        ("CD2", ""),
        ("CD2", "2"),
    ]
    .into_iter()
    .enumerate()
    {
        let library = Library::open(&format!("disc-single-{n}"));
        std::fs::create_dir_all(library.dir.join(folder)).unwrap();
        let tags = [(TagField::DiscNumber, disc)];
        let tags = if disc.is_empty() {
            &tags[..0]
        } else {
            &tags[..]
        };
        let files: Vec<PathBuf> = [(1, 100), (2, 200), (3, 0)]
            .into_iter()
            .map(|(n, secs)| {
                let name = format!("{folder}/Track {n}.flac");
                library.tagged(&name, AudioFormat::Flac, &flac(secs), tags)
            })
            .collect();
        let with = library.pair(&files, &stated);
        assert_eq!(with, library.pair(&files, &silent), "{folder:?} {disc:?}");
        if folder == "Harbour Lights" && disc != "2" {
            let want = [
                Some((0, "length", false)),
                Some((1, "length", false)),
                Some((2, "number", true)),
            ];
            assert_eq!(rows(&with), want, "{folder:?} {disc:?}");
        }
    }
}

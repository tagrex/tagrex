//! #1050: `pair_release` says for each pair if the title of the file fits the
//! title of the track it is paired with, whatever made the pair.
//!
//! Each case states the whole pair (track, basis, waits), because the flag
//! must not change the pairs. The rules are in the guide, "Auto-match and
//! pairs to check". The similarities in the comments are worked out by hand:
//! twice the shared letter pairs over all letter pairs, of the titles without
//! case, spaces and punctuation. 0.7 is close.

mod pairing_harness;

use pairing_harness::{flac, mp3, track, wav, Library};
use tagrex_commands::PairingDto;
use tagrex_core::model::{AudioFormat, TagField};

/// (track, basis, waits, title_fits) per file.
type Row<'a> = Option<(usize, &'a str, bool, bool)>;

fn rows(pairing: &PairingDto) -> Vec<Row<'_>> {
    pairing
        .pairs
        .iter()
        .map(|pair| {
            pair.as_ref()
                .map(|p| (p.track, p.basis.as_str(), p.waits, p.title_fits))
        })
        .collect()
}

/// The track that the title of each file points to, for `disagree`.
fn by_title(pairing: &PairingDto) -> Vec<Option<usize>> {
    pairing
        .pairs
        .iter()
        .map(|pair| pair.as_ref().and_then(|p| p.by_title))
        .collect()
}

const SIX: [&str; 6] = [
    "Morning Train",
    "Evening Boat",
    "Silver Lake",
    "Golden Hour",
    "Paper Moon",
    "Winter Coat",
];

// The reported case: the exact edition, all titles and all lengths equal.
#[test]
fn a_release_with_equal_titles_and_lengths_fits_by_every_title() {
    let library = Library::open("exact");
    let mut files = Vec::new();
    let mut tracks = Vec::new();
    for (n, title) in SIX.iter().enumerate() {
        let (number, secs) = ((n + 1).to_string(), 10 * (n as u32 + 1));
        files.push(library.flac(&format!("{number}.flac"), secs, &number, title));
        tracks.push(track(&number, title, u64::from(secs)));
    }
    let want: Vec<Row> = (0..6).map(|n| Some((n, "length", false, true))).collect();
    assert_eq!(rows(&library.pair(&files, &tracks)), want);

    // The reissue that states no lengths: the same tracks, by title.
    for track in &mut tracks {
        track.duration_secs = None;
    }
    let want: Vec<Row> = (0..6).map(|n| Some((n, "title", false, true))).collect();
    assert_eq!(rows(&library.pair(&files, &tracks)), want);
}

#[test]
fn a_length_pair_with_an_unrelated_title_does_not_fit() {
    let library = Library::open("length-unrelated");
    let files = [library.flac("a.flac", 10, "1", "Nothing Alike")];
    let pairing = library.pair(&files, &[track("1", "Morning Train", 10)]);
    assert_eq!(rows(&pairing), [Some((0, "length", false, false))]);
}

// The files are not in the order of the tracklist, and only one title is off:
// the flag belongs to the file and to its own track, not to the place in the
// list.
#[test]
fn each_file_is_compared_with_the_track_it_is_paired_with() {
    let library = Library::open("own-track");
    let files = [
        library.flac("a.flac", 30, "3", "Silver Lake"),
        library.flac("b.flac", 10, "1", "Morning Train"),
        library.flac("c.flac", 40, "4", "Nothing Alike"),
        library.flac("d.flac", 20, "2", "Evening Boat"),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 20),
        track("3", "Silver Lake", 30),
        track("4", "Golden Hour", 40),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((2, "length", false, true)),
            Some((0, "length", false, true)),
            Some((3, "length", false, false)),
            Some((1, "length", false, true)),
        ]
    );
}

#[test]
fn each_file_of_a_second_disc_is_compared_with_its_own_disc() {
    let library = Library::open("discs");
    let file = |name: &str, secs, disc, number, title| {
        library.tagged(
            name,
            AudioFormat::Flac,
            &flac(secs),
            &[
                (TagField::DiscNumber, disc),
                (TagField::TrackNumber, number),
                (TagField::Title, title),
            ],
        )
    };
    let files = [
        file("a.flac", 10, "2", "1", "Silver Lake"),
        file("b.flac", 20, "2", "2", "Nothing Alike"),
        file("c.flac", 10, "1", "1", "Morning Train"),
        file("d.flac", 20, "1", "2", "Evening Boat"),
    ];
    let on_disc = |disc, position, title, secs| {
        let mut listed = track(position, title, secs);
        listed.disc = Some(disc);
        listed
    };
    let tracks = [
        on_disc(1, "1", "Morning Train", 10),
        on_disc(1, "2", "Evening Boat", 20),
        on_disc(2, "1", "Silver Lake", 10),
        on_disc(2, "2", "Golden Hour", 20),
    ];
    let pairing = library.pair(&files, &tracks);
    assert_eq!(pairing.discs, "tags");
    assert_eq!(
        rows(&pairing),
        [
            Some((2, "length", false, true)),
            Some((3, "length", false, false)),
            Some((0, "length", false, true)),
            Some((1, "length", false, true)),
        ]
    );
}

#[test]
fn case_punctuation_and_diacritics_do_not_count() {
    let library = Library::open("spelling");
    let files = [
        library.flac("a.flac", 10, "1", "Déjà Vu!"),
        library.flac("b.flac", 20, "2", "don't stop"),
        library.flac("c.flac", 30, "3", "ПОСЛЕДНИЙ ПОЕЗД"),
    ];
    let tracks = [
        track("1", "DEJA VU", 10),
        track("2", "Dont Stop", 20),
        track("3", "Последний поезд", 30),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, true)),
            Some((1, "length", false, true)),
            Some((2, "length", false, true)),
        ]
    );
}

// Two different Cyrillic titles must not both shrink to nothing and "agree".
#[test]
fn an_unrelated_title_in_another_script_does_not_fit() {
    let library = Library::open("other-script");
    let files = [library.flac("a.flac", 10, "1", "Зимний сад")];
    let pairing = library.pair(&files, &[track("1", "Красная площадь", 10)]);
    assert_eq!(rows(&pairing), [Some((0, "length", false, false))]);
}

// silverlakedub (12 pairs) and silverlake (9 pairs) share 9: 18/21 = 0.86.
#[test]
fn a_length_pair_with_a_close_title_fits() {
    let library = Library::open("close");
    let files = [library.flac("a.flac", 10, "1", "Silver Lake (Dub)")];
    let pairing = library.pair(&files, &[track("1", "Silver Lake", 10)]);
    assert_eq!(rows(&pairing), [Some((0, "length", false, true))]);
}

// 7 shared of 10 and 10 is 14/20 = 0.7, which is close.
// 9 shared of 13 and 13 is 18/26 = 0.69, which is not.
#[test]
fn the_threshold_is_the_one_of_a_close_title_pair() {
    let library = Library::open("threshold");
    let files = [
        library.flac("a.flac", 10, "1", "abcdefghijk"),
        library.flac("b.flac", 20, "2", "nopqrstuvwxyza"),
    ];
    let tracks = [
        track("1", "abcdefghxyz", 10),
        track("2", "nopqrstuvwhfcm", 20),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, true)),
            Some((1, "length", false, false)),
        ]
    );
}

// The lead over the runner-up chooses a track. The flag asks only if the
// title is close to that of the paired track, so another track as close does
// not matter: 30/31 = 0.97 for both tracks here.
#[test]
fn a_title_as_close_to_a_second_track_still_fits() {
    let library = Library::open("runner-up");
    let title = "Fired Up (Twilo Edit)";
    let mut tracks = [
        track("1", "Fired Up (Twilo Edit A)", 20),
        track("2", "Fired Up (Twilo Edit B)", 60),
    ];
    let files = [library.flac("a.flac", 20, "1", title)];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [Some((0, "length", false, true))]
    );

    // No length: neither title leads, so the number decides, and waits.
    for listed in &mut tracks {
        listed.duration_secs = None;
    }
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [Some((0, "number", true, true))]
    );
}

#[test]
fn a_file_without_a_title_is_compared_by_its_name_without_the_number() {
    let library = Library::open("by-name");
    let files = [
        library.flac("01 Morning Train.flac", 10, "1", ""),
        library.flac("02 - Evening Boat.flac", 20, "2", ""),
        // The name is decomposed, the listed title is composed.
        library.flac("03. De\u{301}ja\u{300} Vu.flac", 30, "3", ""),
        library.flac("04 Nothing Alike.flac", 40, "4", ""),
        library.flac("05 Paper Moon.flac", 50, "5", "   "),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 20),
        track("3", "D\u{e9}j\u{e0} Vu", 30),
        track("4", "Golden Hour", 40),
        track("5", "Paper Moon", 50),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, true)),
            Some((1, "length", false, true)),
            Some((2, "length", false, true)),
            Some((3, "length", false, false)),
            Some((4, "length", false, true)),
        ]
    );
}

// With its number left on, the name would not be close: up (1 pair) and 12up
// (3 pairs) share 1, 2/4 = 0.5.
#[test]
fn the_number_of_the_file_name_does_not_count_against_a_short_title() {
    let library = Library::open("short-name");
    let files = [library.flac("12 Up.flac", 10, "1", "")];
    let pairing = library.pair(&files, &[track("1", "Up", 10)]);
    assert_eq!(rows(&pairing), [Some((0, "length", false, true))]);
}

#[test]
fn a_file_with_a_placeholder_title_is_compared_by_its_name() {
    let library = Library::open("placeholder-name");
    let files = [
        library.flac("01 Morning Train.flac", 10, "1", "Track 1"),
        library.flac("02 Evening Boat.flac", 20, "2", "AudioTrack 02"),
        library.flac("03 Silver Lake.flac", 30, "3", "Untitled"),
        library.flac("04 Nothing Alike.flac", 40, "4", "Track 04"),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 20),
        track("3", "Silver Lake", 30),
        track("4", "Golden Hour", 40),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, true)),
            Some((1, "length", false, true)),
            Some((2, "length", false, true)),
            Some((3, "length", false, false)),
        ]
    );
}

// The name is only for a file that has no title of its own.
#[test]
fn a_file_with_a_title_is_not_compared_by_its_name() {
    let library = Library::open("title-over-name");
    let files = [library.flac("01 Morning Train.flac", 10, "1", "Nothing Alike")];
    let pairing = library.pair(&files, &[track("1", "Morning Train", 10)]);
    assert_eq!(rows(&pairing), [Some((0, "length", false, false))]);
}

// Title and name are both placeholders. The release lists the same words, so
// a plain comparison would call them equal.
#[test]
fn a_placeholder_title_never_fits() {
    let library = Library::open("placeholder-never");
    let files = [
        library.flac("Track 1.flac", 10, "1", "Track 1"),
        library.flac("02 Untitled.flac", 20, "2", "Untitled"),
        library.flac("03 Track 3.flac", 30, "3", ""),
        library.flac("Track 4.flac", 0, "4", "Track 4"),
    ];
    let tracks = [
        track("1", "Track 1", 10),
        track("2", "Untitled", 20),
        track("3", "Track 3", 30),
        track("4", "Track 4", 0),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, false)),
            Some((1, "length", false, false)),
            Some((2, "length", false, false)),
            Some((3, "number", true, false)),
        ]
    );
}

// The release gives no title, or nothing is left of the titles without their
// punctuation. Two empty values share nothing.
#[test]
fn an_empty_title_never_fits() {
    let library = Library::open("empty-never");
    let files = [
        library.flac("a.flac", 10, "1", "Morning Train"),
        library.flac("b.flac", 20, "2", "???"),
        library.flac("Track 3.flac", 30, "3", ""),
        library.flac("d.flac", 40, "4", "???"),
    ];
    let tracks = [
        track("1", "", 10),
        track("2", "", 20),
        track("3", "", 30),
        track("4", "!!!", 40),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, false)),
            Some((1, "length", false, false)),
            Some((2, "length", false, false)),
            Some((3, "length", false, false)),
        ]
    );
}

#[test]
fn a_pair_by_number_alone_with_an_unrelated_title_does_not_fit() {
    let library = Library::open("number");
    let files = [
        library.flac("a.flac", 0, "1", "Morning Train"),
        library.flac("b.flac", 0, "2", "Nothing Alike"),
    ];
    let tracks = [
        track("1", "Morning Train", 0),
        track("2", "Something Else Entirely", 0),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "title", false, true)),
            Some((1, "number", true, false)),
        ]
    );
}

#[test]
fn every_kind_of_title_pair_fits() {
    let library = Library::open("title-pairs");
    let files = [
        library.flac("a.flac", 0, "1", "Evening Boat"),
        library.flac("b.flac", 0, "2", "Morning Train"),
        library.flac("c.flac", 0, "3", "Silver Lake (Dub)"),
        library.flac("d.flac", 0, "4", "Golden Hour"),
    ];
    let tracks = [
        track("1", "Morning Train", 0),
        track("2", "Evening Boat", 0),
        track("3", "Silver Lake", 0),
        track("4", "Golden Hour", 0),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((1, "moved-title", false, true)),
            Some((0, "moved-title", false, true)),
            Some((2, "close-title", false, true)),
            Some((3, "title", false, true)),
        ]
    );
}

#[test]
fn an_isrc_pair_fits_only_when_its_title_does() {
    let library = Library::open("isrc");
    let file = |name: &str, title, isrc| {
        library.tagged(
            name,
            AudioFormat::Flac,
            &flac(0),
            &[(TagField::Title, title), (TagField::Isrc, isrc)],
        )
    };
    let files = [
        file("a.flac", "Nothing Alike", "GBAYE1234567"),
        file("b.flac", "Evening Boat", "GBAYE1234568"),
    ];
    let with_isrc = |position, title, isrc: &str| {
        let mut listed = track(position, title, 0);
        listed.isrc = Some(isrc.to_string());
        listed
    };
    let tracks = [
        with_isrc("1", "Morning Train", "GBAYE1234567"),
        with_isrc("2", "Evening Boat", "GBAYE1234568"),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "isrc", false, false)),
            Some((1, "isrc", false, true)),
        ]
    );
}

#[test]
fn a_pair_by_length_at_another_position_does_not_fit_with_an_unrelated_title() {
    let library = Library::open("length-moved");
    let files = [library.flac("a.flac", 20, "1", "Nothing Alike")];
    // The number of the file says track 1. The pair waits, except when the length
    // of that track is more than 60 seconds off (#1069).
    for (secs, waits) in [(40, true), (81, false)] {
        let tracks = [
            track("1", "Morning Train", secs),
            track("2", "Evening Boat", 20),
        ];
        assert_eq!(
            rows(&library.pair(&files, &tracks)),
            [Some((1, "length-moved", waits, false))]
        );
    }
}

#[test]
fn a_disagreement_with_the_title_of_another_track_does_not_fit() {
    let library = Library::open("disagree");
    let files = [
        library.flac("a.flac", 10, "1", "Evening Boat"),
        library.flac("b.flac", 40, "2", "Morning Train"),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 40),
    ];
    let pairing = library.pair(&files, &tracks);
    assert_eq!(
        rows(&pairing),
        [
            Some((0, "disagree", true, false)),
            Some((1, "disagree", true, false)),
        ]
    );
    assert_eq!(by_title(&pairing), [Some(1), Some(0)]);
}

// Two mixes of one song, crossed against their lengths. silverlakedubmix
// (15 pairs) and silverlakeclubmix (16 pairs) share 13: 26/31 = 0.84, so each
// title is close to the paired track too. It still points to the other one.
#[test]
fn a_disagreement_between_two_mixes_of_one_song_does_not_fit() {
    let library = Library::open("disagree-mixes");
    let files = [
        library.flac("a.flac", 10, "1", "Silver Lake (Club Mix)"),
        library.flac("b.flac", 40, "2", "Silver Lake (Dub Mix)"),
    ];
    let tracks = [
        track("1", "Silver Lake (Dub Mix)", 10),
        track("2", "Silver Lake (Club Mix)", 40),
    ];
    let pairing = library.pair(&files, &tracks);
    assert_eq!(
        rows(&pairing),
        [
            Some((0, "disagree", true, false)),
            Some((1, "disagree", true, false)),
        ]
    );
    assert_eq!(by_title(&pairing), [Some(1), Some(0)]);

    // The same for a file that is alone, and that has the title in its name.
    let files = [library.flac("01 Silver Lake (Club Mix).flac", 10, "1", "")];
    let pairing = library.pair(&files, &tracks);
    assert_eq!(rows(&pairing), [Some((0, "disagree", true, false))]);
    assert_eq!(by_title(&pairing), [Some(1)]);
}

// Two title pairs whose lengths are crossed: each file is paired by its title,
// so the title fits although the pair waits.
#[test]
fn a_swap_pair_fits_by_its_title() {
    let library = Library::open("swap");
    for (one, two) in [
        ("Morning Train", "Evening Boat"),
        ("Silver Lake (Dub Mix)", "Silver Lake (Club Mix)"),
    ] {
        let files = [
            library.flac("a.flac", 10, "1", one),
            library.flac("b.flac", 40, "2", two),
        ];
        let tracks = [track("1", one, 40), track("2", two, 10)];
        let pairing = library.pair(&files, &tracks);
        assert_eq!(
            rows(&pairing),
            [
                Some((0, "disagree", true, true)),
                Some((1, "disagree", true, true)),
            ],
            "{one}"
        );
        assert_eq!(by_title(&pairing), [Some(0), Some(1)], "{one}");
    }
}

#[test]
fn a_missing_or_broken_file_is_compared_by_its_name() {
    let library = Library::open("unreadable");
    let files = [
        library.dir.join("01 Morning Train.flac"),
        library.raw("02 Evening Boat.flac", b"not audio"),
        library.raw("03 Nothing Alike.flac", b""),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 20),
        track("3", "Golden Hour", 30),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "title", false, true)),
            Some((1, "title", false, true)),
            Some((2, "number", true, false)),
        ]
    );
}

#[test]
fn the_title_of_each_tag_format_is_compared() {
    let library = Library::open("formats");
    let tags = |number, title| [(TagField::TrackNumber, number), (TagField::Title, title)];
    let files = [
        library.tagged(
            "a.mp3",
            AudioFormat::Mp3,
            &mp3(10),
            &tags("1", "Последний поезд"),
        ),
        library.tagged(
            "b.wav",
            AudioFormat::Wav,
            &wav(20),
            &tags("2", "Evening Boat"),
        ),
        library.flac("c.flac", 30, "3", "Silver Lake"),
        library.tagged(
            "d.mp3",
            AudioFormat::Mp3,
            &mp3(40),
            &tags("4", "Nothing Alike"),
        ),
    ];
    let tracks = [
        track("1", "Последний поезд", 10),
        track("2", "Evening Boat", 20),
        track("3", "Silver Lake", 30),
        track("4", "Golden Hour", 40),
    ];
    assert_eq!(
        rows(&library.pair(&files, &tracks)),
        [
            Some((0, "length", false, true)),
            Some((1, "length", false, true)),
            Some((2, "length", false, true)),
            Some((3, "length", false, false)),
        ]
    );
}

#[test]
fn the_interface_gets_the_flag_as_title_fits() {
    let library = Library::open("json");
    let files = [
        library.flac("a.flac", 10, "1", "Morning Train"),
        library.flac("b.flac", 20, "2", "Nothing Alike"),
        library.flac("c.flac", 0, "3", "Silver Lake"),
    ];
    let tracks = [
        track("1", "Morning Train", 10),
        track("2", "Evening Boat", 20),
    ];
    let json = serde_json::to_value(library.pair(&files, &tracks)).unwrap();
    assert_eq!(json["pairs"][0]["title_fits"], true);
    assert_eq!(json["pairs"][1]["title_fits"], false);
    assert!(json["pairs"][2].is_null(), "no track is left for this file");
}

//! #1071: whole discs with similar titles, copies and wrong numbers. The engine
//! alone, on many made-up selections in several orders. What the issue says
//! about each pair by title is checked from the titles, lengths and numbers.
//! The cases worked out by hand are in
//! `crates/commands/tests/pairing_second_copy.rs`.

use tagrex_core::pairing::{
    pair, title_similarity, Basis, PairFile, PairTrack, TitleDoubt, CLOSE_TITLE, TITLE_LEAD,
};

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % n
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for n in (1..list.len()).rev() {
            list.swap(n, self.below(n + 1));
        }
    }
}

const TITLES: [&str; 8] = [
    "Silver Lake (Mix A)",
    "Silver Lake (Mix B)",
    "Silver Lake (Mix C)",
    "Silver Lake Jam",
    "Song (Mix A)",
    "Song (Mix B)",
    "Evening Boat",
    "Paper Moon",
];

/// The track that a title clearly names: it is equal, or close with a lead over
/// the titles of all other tracks. No two tracks have one title here.
fn named(title: &str, tracks: &[PairTrack]) -> Option<usize> {
    let mut all: Vec<(f64, usize)> = tracks
        .iter()
        .enumerate()
        .map(|(n, track)| (title_similarity(title, &track.title), n))
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (best, track) = all[0];
    let second = all.get(1).map_or(0.0, |other| other.0);
    let clear = best == 1.0 || best >= CLOSE_TITLE && best - second >= TITLE_LEAD;
    clear.then_some(track)
}

#[test]
fn any_whole_disc_gives_a_title_only_to_the_file_that_the_issue_names() {
    let mut random = Random(1071);
    let (mut titled, mut copies) = (0, 0);
    for round in 0..300 {
        let count = 2 + random.below(TITLES.len() - 1);
        let mut titles = TITLES;
        random.shuffle(&mut titles);
        // More than 6 seconds apart, so no file fits two tracks.
        let mut lengths: Vec<u64> = (0..count as u64).map(|n| 200 + 8 * n).collect();
        random.shuffle(&mut lengths);
        let tracks: Vec<PairTrack> = (0..count)
            .map(|n| PairTrack {
                position: (n + 1).to_string(),
                title: titles[n].to_string(),
                secs: (random.below(4) > 0).then_some(lengths[n]),
                ..PairTrack::default()
            })
            .collect();
        // As many files as tracks, or more. Each is a file of some track.
        let mut files: Vec<PairFile> = (0..count + round % 3)
            .map(|_| {
                let own = random.below(count);
                let title = match random.below(8) {
                    0 => String::new(),
                    1 => format!("{} [Dub]", titles[own]),
                    _ => titles[own].to_string(),
                };
                let number = match random.below(3) {
                    0 => String::new(),
                    1 => (own + 1).to_string(),
                    _ => (1 + random.below(10)).to_string(),
                };
                let secs = match random.below(3) {
                    0 => None,
                    1 => Some(200 + random.below(60) as u64),
                    _ => Some(lengths[own]),
                };
                PairFile {
                    title,
                    track: number,
                    folder: "Album".to_string(),
                    secs,
                    ..PairFile::default()
                }
            })
            .collect();
        for _ in 0..3 {
            random.shuffle(&mut files);
            let pairs = pair(&files, &tracks).pairs;
            let show = || format!("round {round}\n{tracks:#?}\n{files:#?}\n{pairs:#?}");
            let holder = |track: usize| {
                let has_it =
                    |p: &Option<_>| p.is_some_and(|p: tagrex_core::pairing::Pair| p.track == track);
                pairs.iter().position(has_it)
            };
            // Equal title, closest length, number of the track, place in the list.
            let key = |file: usize, track: usize| {
                let (own, listed) = (&files[file], &tracks[track]);
                let apart = own.secs.zip(listed.secs).map(|(a, b)| a.abs_diff(b));
                let same = files.iter().filter(|other| other.track == own.track);
                let numbered = own.track == listed.position && same.count() == 1;
                (
                    title_similarity(&own.title, &listed.title) != 1.0,
                    apart.is_none(),
                    apart,
                    !numbered,
                    file,
                )
            };
            for (file, found) in pairs.iter().enumerate() {
                let by_title = found.filter(|p| matches!(p.basis, Basis::Title { .. }));
                let own = named(&files[file].title, &tracks);
                if let Some(found) = found {
                    assert_ne!(found.doubt, Some(TitleDoubt::Rival), "{}", show());
                }
                let Some(own) = own else { continue };
                if let Some(found) = by_title {
                    titled += 1;
                    assert_eq!(found.track, own, "file {file}, {}", show());
                    continue;
                }
                // The file has no pair, or one of the last rule. So its title did
                // not get the track, and another file has it with a better claim.
                if !found.is_none_or(|p| p.basis == Basis::Number) {
                    continue;
                }
                let other = holder(own);
                let other = other.unwrap_or_else(|| panic!("file {file}, {}", show()));
                let basis = pairs[other].unwrap().basis;
                let later = matches!(
                    basis,
                    Basis::Number | Basis::LengthMoved | Basis::LengthNotNumber { .. }
                );
                assert!(!later, "file {file} was before {other}, {}", show());
                if matches!(basis, Basis::Title { .. }) {
                    copies += 1;
                    let better = key(other, own) < key(file, own);
                    assert!(better, "file {other} before {file}, {}", show());
                }
            }
        }
    }
    assert!(titled > 500 && copies > 100, "{titled} and {copies}");
}

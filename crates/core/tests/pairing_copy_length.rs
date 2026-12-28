//! #1077: whole discs with very similar titles and lengths. The engine alone, on
//! many made-up selections in several orders. What the issue says about the pair
//! at the position of a file is checked from the titles and the lengths. The
//! cases worked out by hand are in
//! `crates/commands/tests/pairing_copy_length.rs`.

use tagrex_core::pairing::{pair, Basis, PairFile, PairTrack};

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

/// Each two of them are different, also without case and punctuation.
const TITLES: [&str; 8] = [
    "Silver Lake (Mix A)",
    "Silver Lake (Mix B)",
    "Silver Lake (Mix C)",
    "Silver Lake (Long Evening Mix, Part One)",
    "Silver Lake (Long Evening Mix, Part Two)",
    "Озеро (Часть 1)",
    "Озеро (Часть 2)",
    "Paper Moon",
];

#[test]
fn no_file_with_the_title_of_another_track_gets_the_one_at_its_position_silently() {
    let mut random = Random(1077);
    let (mut waiting, mut right) = (0, 0);
    for round in 0..400 {
        let count = 2 + random.below(7);
        // Some releases have one title several times.
        let tracks: Vec<PairTrack> = (0..count)
            .map(|n| PairTrack {
                position: (n + 1).to_string(),
                title: TITLES[random.below(TITLES.len())].to_string(),
                secs: (random.below(6) > 0).then(|| 300 + random.below(12) as u64),
                ..PairTrack::default()
            })
            .collect();
        // One file for each position, with its own title, that of another track
        // or none. The numbers are the positions, so the order of the list says
        // nothing about a pair at the position of a file. Its length fits its position, or is another one.
        let mut files: Vec<PairFile> = (0..count)
            .map(|n| {
                let title = match random.below(5) {
                    0 => String::new(),
                    1 | 2 => tracks[random.below(count)].title.to_uppercase(),
                    _ => tracks[n].title.clone(),
                };
                let secs = match random.below(5) {
                    0 => Some(300 + random.below(12) as u64),
                    _ => tracks[n].secs.map(|secs| secs + random.below(4) as u64),
                };
                PairFile {
                    title,
                    track: format!("{}/{count}", n + 1),
                    folder: "Album".to_string(),
                    name: format!("file {n}"),
                    path: format!("Album/file {n}.flac"),
                    secs,
                    ..PairFile::default()
                }
            })
            .collect();
        for _ in 0..4 {
            let pairs = pair(&files, &tracks).pairs;
            let show = || format!("round {round}\n{tracks:#?}\n{files:#?}\n{pairs:#?}");
            for (file, found) in files.iter().zip(&pairs) {
                let own: usize = file.track.split('/').next().unwrap().parse().unwrap();
                let own = own - 1;
                let same = |j: usize| file.title.to_uppercase() == tracks[j].title.to_uppercase();
                let named = (0..count).any(same);
                let near = |j: usize| {
                    let secs = file.secs.zip(tracks[j].secs);
                    secs.is_some_and(|(a, b)| a.abs_diff(b) <= 3)
                };
                if let Some(found) = found.filter(|found| !found.waits) {
                    let other = named && !same(found.track);
                    assert!(!other, "{} is silently wrong: {}", file.path, show());
                }
                if !near(own) {
                    continue;
                }
                // Nothing comes before the length at the position of a file.
                if named && !same(own) {
                    waiting += 1;
                    let found = found.unwrap_or_else(|| panic!("{}: {}", file.path, show()));
                    assert!(found.track == own && found.waits, "{}", show());
                    let Basis::Disagree {
                        by_length,
                        by_title,
                        ..
                    } = found.basis
                    else {
                        panic!("{}: {}", file.path, show());
                    };
                    assert!(by_length == own && same(by_title), "{}", show());
                } else if !named || (0..count).filter(|&j| same(j)).count() == 1 {
                    right += 1;
                    let found = found.unwrap_or_else(|| panic!("{}: {}", file.path, show()));
                    let sure = !found.waits && found.basis == Basis::Length;
                    assert!(sure && found.track == own, "{}: {}", file.path, show());
                }
            }
            random.shuffle(&mut files);
        }
    }
    assert!(waiting > 1000 && right > 1000, "{waiting} and {right}");
}

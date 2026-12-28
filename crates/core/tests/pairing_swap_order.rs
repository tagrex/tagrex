//! #1073: the check for two files that changed places. The engine alone, on
//! many made-up selections in several orders: a pair by title is in a swap
//! exactly when the issue says so. The cases worked out by hand are in
//! `crates/commands/tests/pairing_swap_order.rs`.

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

#[test]
fn any_two_pairs_by_title_wait_exactly_when_both_lengths_are_crossed() {
    let mut random = Random(1073);
    let (mut swaps, mut near) = (0, 0);
    for round in 0..300 {
        let count = 2 + random.below(7);
        // Few different lengths, so many files fit the track of another one.
        let spread = [6, 12, 30][round % 3];
        let mut length = || (random.below(12) > 0).then(|| 200 + random.below(spread) as u64);
        let tracks: Vec<PairTrack> = (0..count)
            .map(|n| PairTrack {
                position: (n + 1).to_string(),
                title: TITLES[n].to_string(),
                secs: length(),
                ..PairTrack::default()
            })
            .collect();
        // A file for each track, or for all but one. Its title is right, and its
        // number is on a track or on none.
        let some = count - random.below(2);
        let mut files: Vec<PairFile> = (0..some)
            .map(|n| PairFile {
                title: TITLES[n].to_string(),
                secs: (random.below(12) > 0).then(|| 200 + random.below(spread) as u64),
                folder: "Album".to_string(),
                ..PairFile::default()
            })
            .collect();
        let mut numbers: Vec<usize> = (1..=2 * count).collect();
        random.shuffle(&mut numbers);
        for (file, number) in files.iter_mut().zip(numbers) {
            file.track = number.to_string();
        }
        let mut first = None;
        for _ in 0..4 {
            random.shuffle(&mut files);
            let pairs = pair(&files, &tracks).pairs;
            let show = || format!("round {round}\n{tracks:#?}\n{files:#?}\n{pairs:#?}");
            // The files that have their track by its title.
            let by_title: Vec<(usize, usize)> = pairs
                .iter()
                .enumerate()
                .filter_map(|(i, pair)| Some((i, pair.as_ref()?)))
                .filter(|(_, pair)| {
                    matches!(
                        pair.basis,
                        Basis::Title { .. }
                            | Basis::Disagree {
                                partner: Some(_),
                                ..
                            }
                    )
                })
                .map(|(i, pair)| (i, pair.track))
                .collect();
            let fits = |i: usize, j: usize| {
                let secs = files[i].secs.zip(tracks[j].secs);
                secs.is_some_and(|(a, b)| a.abs_diff(b) <= 3)
            };
            let crossed = |(a, own): (usize, usize), (b, other): (usize, usize)| {
                a != b && fits(a, other) && fits(b, own) && !fits(a, own) && !fits(b, other)
            };
            for &one in &by_title {
                let (i, own) = one;
                let found = pairs[i].unwrap();
                let any = by_title.iter().any(|&two| crossed(one, two));
                match found.basis {
                    Basis::Disagree {
                        by_length,
                        by_title: title,
                        partner: Some(other),
                    } => {
                        swaps += 1;
                        assert_eq!(title, own, "file {i}, {}", show());
                        assert!(found.waits, "file {i}, {}", show());
                        assert!(crossed(one, (other, by_length)), "file {i}, {}", show());
                        assert!(by_title.contains(&(other, by_length)), "{}", show());
                    }
                    _ => {
                        near += usize::from(fits(i, own));
                        assert!(!any && !found.waits, "file {i}, {}", show());
                    }
                }
            }
            // The same pairs by title and the same questions in every order. A
            // file in several swaps can name only one, and which one is not
            // compared here. The other pairs are not a part of the issue.
            let mut all: Vec<_> = by_title
                .iter()
                .map(|&(i, own)| (own, files[i].title.clone(), pairs[i].unwrap().waits))
                .collect();
            all.sort();
            let want = first.get_or_insert_with(|| all.clone());
            assert_eq!(&all, want, "{}", show());
        }
    }
    assert!(swaps > 100 && near > 100, "{swaps} and {near}");
}

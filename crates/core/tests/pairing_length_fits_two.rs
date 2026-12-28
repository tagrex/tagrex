//! #1072: the pairs by length at another position. The engine alone, on many
//! made-up selections in several orders. What the issue says about each pair is
//! worked out here from the lengths and numbers. The cases worked out by hand,
//! copies, and the field `length_shared` are in
//! `crates/commands/tests/pairing_length_fits_two.rs`.

use tagrex_core::pairing::{pair, Basis, Pair, PairFile, PairTrack};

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

/// Files without a title, each with a number of its own, so no two are copies.
fn number_of(file: &PairFile) -> usize {
    file.track.parse().unwrap()
}

/// By length at another position, whatever else the basis says.
fn by_length(pair: &Pair) -> bool {
    !matches!(
        pair.basis,
        Basis::Isrc | Basis::Length | Basis::Title { .. } | Basis::Disagree { .. } | Basis::Number
    )
}

/// Hold the pairs by length to the issue, and count those that wait for it.
fn check(files: &[PairFile], tracks: &[PairTrack], pairs: &[Option<Pair>]) -> usize {
    let show = || format!("{tracks:#?}\n{files:#?}\n{pairs:#?}");
    let apart = |i: usize, j: usize| tracks[j].secs.unwrap().abs_diff(files[i].secs.unwrap());
    // Without titles only the length at the same position comes before.
    let before = |p: &Pair| p.basis == Basis::Length;
    let mut open: Vec<usize> = (0..files.len())
        .filter(|&i| !pairs[i].as_ref().is_some_and(before))
        .collect();
    let free_at_first: Vec<usize> = (0..tracks.len())
        .filter(|&j| !pairs.iter().flatten().any(|p| before(p) && p.track == j))
        .collect();
    let mut free = free_at_first.clone();
    let holder = |j: usize| {
        let has_it = |p: &Option<Pair>| p.is_some_and(|p| p.track == j && by_length(&p));
        pairs.iter().position(has_it)
    };
    let mut asked = 0;
    for turn in 0.. {
        let only: Vec<(usize, usize)> = open
            .iter()
            .filter_map(|&i| {
                let mut fits = free.iter().filter(|&&j| apart(i, j) <= 3);
                fits.next()
                    .filter(|_| fits.next().is_none())
                    .map(|&j| (i, j))
            })
            .collect();
        if only.is_empty() {
            break;
        }
        for &(_, j) in &only {
            let claims: Vec<usize> = only.iter().filter(|c| c.1 == j).map(|c| c.0).collect();
            let found = holder(j).unwrap_or_else(|| panic!("track {j}: {}", show()));
            assert!(claims.contains(&found), "track {j}: {}", show());
            // The issue does not say who gets a track that other files left.
            if turn == 0 {
                let key = |&&i: &&usize| (apart(i, j), number_of(&files[i]));
                let want = *claims.iter().min_by_key(key).unwrap();
                assert_eq!(found, want, "track {j}: {}", show());
            }
            let own = number_of(&files[found]) - 1;
            let numbered = free_at_first.contains(&own) && apart(found, own) <= 60;
            let shared = turn > 0 || claims.len() > 1;
            let found = pairs[found].unwrap();
            assert_eq!(found.waits, shared || numbered, "track {j}: {}", show());
            let by_number = matches!(found.basis, Basis::LengthNotNumber { .. });
            assert_eq!(by_number, numbered, "track {j}: {}", show());
            asked += usize::from(shared && !numbered);
        }
        open.retain(|i| !only.iter().any(|c| c.0 == *i));
        free.retain(|j| !only.iter().any(|c| c.1 == *j));
    }
    for i in open {
        let found = pairs[i].is_some_and(|p| by_length(&p));
        assert!(!found, "file {i}: {}", show());
    }
    asked
}

#[test]
fn any_selection_pairs_by_length_as_the_issue_says() {
    let mut random = Random(1072);
    let mut asked = 0;
    for round in 0..2000 {
        let count = 3 + random.below(6);
        // Close enough that a file often fits several tracks.
        let spread = [20, 40, 120][round % 3];
        let tracks: Vec<PairTrack> = (0..count)
            .map(|n| PairTrack {
                position: (n + 1).to_string(),
                title: format!("{n}{n}{n}"),
                secs: Some(200 + random.below(spread) as u64),
                ..PairTrack::default()
            })
            .collect();
        // A part of the disc, whose numbers can be on no track. On a whole disc
        // the place of a file can be its position, and the check above does not
        // know this.
        let mut numbers: Vec<usize> = (1..=2 * count).collect();
        random.shuffle(&mut numbers);
        let some = 1 + random.below(count - 1);
        let mut files: Vec<PairFile> = numbers[..some]
            .iter()
            .map(|number| PairFile {
                track: number.to_string(),
                folder: "Album".to_string(),
                secs: Some(200 + random.below(spread) as u64),
                ..PairFile::default()
            })
            .collect();
        let sorted = |files: &[PairFile]| {
            let pairs = pair(files, &tracks).pairs;
            asked += check(files, &tracks, &pairs);
            let mut all: Vec<_> = files.iter().map(number_of).zip(pairs).collect();
            all.sort_by_key(|(number, _)| *number);
            all
        };
        let mut sorted = sorted;
        let want = sorted(&files);
        for _ in 0..4 {
            random.shuffle(&mut files);
            assert_eq!(sorted(&files), want, "round {round}\n{files:#?}");
        }
    }
    assert!(asked > 1000, "{asked}");
}

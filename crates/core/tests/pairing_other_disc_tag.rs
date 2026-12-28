//! #1070: disc tags that do not name the discs of the release say nothing. The
//! engine alone, on many made-up selections: files with such tags must pair
//! like the same files in a case where the tags never counted or are right.
//! The cases with a pair worked out by hand are in
//! `crates/commands/tests/pairing_other_disc_tag.rs`.

use tagrex_core::pairing::{pair, DiscSource, PairFile, PairTrack};

struct Random(u32);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) as usize % n
    }

    fn one_of<T: Copy>(&mut self, list: &[T]) -> T {
        list[self.below(list.len())]
    }
}

const TITLES: [&str; 8] = [
    "Morning Train",
    "Copper Rain",
    "Silver Lake (Mix A)",
    "Silver Lake (Mix B)",
    "Outro Theme",
    "Golden Hour",
    "Golden Hour",
    "Winter Coat",
];

/// Up to `TITLES` tracks, numbered through, some without a length.
fn release(random: &mut Random, count: usize) -> Vec<PairTrack> {
    (0..count)
        .map(|n| PairTrack {
            position: (n + 1).to_string(),
            title: TITLES[n].to_string(),
            secs: (random.below(6) > 0).then(|| 200 + 10 * random.below(12) as u64),
            ..PairTrack::default()
        })
        .collect()
}

/// Files with right, wrong, repeated and missing numbers, titles and lengths.
fn selection(random: &mut Random, tracks: &[PairTrack], titles: bool) -> Vec<PairFile> {
    let count = 1 + random.below(tracks.len() + 1);
    (0..count)
        .map(|_| {
            let own = &tracks[random.below(tracks.len())];
            let number = (1 + random.below(9)).to_string();
            let title = match random.below(4) {
                0 if titles => own.title.clone(),
                1 if titles => "Nothing Alike".to_string(),
                _ => String::new(),
            };
            PairFile {
                title,
                track: [own.position.clone(), number, String::new()][random.below(3)].clone(),
                folder: "Album".to_string(),
                secs: match random.below(5) {
                    0 => None,
                    1 => Some(200 + 5 * random.below(24) as u64),
                    _ => own.secs.map(|secs| secs + random.below(4) as u64),
                },
                ..PairFile::default()
            }
        })
        .collect()
}

#[test]
fn any_files_of_another_disc_pair_like_files_of_disc_1() {
    let mut random = Random(1070);
    let mut paired = 0;
    for round in 0..600 {
        let count = 1 + random.below(TITLES.len());
        let tracks = release(&mut random, count);
        let mut files = selection(&mut random, &tracks, round % 2 == 0);
        // A folder of disc 1 says the same as the tag 1, one of disc 2 nothing.
        let folder = random.one_of(&["Album", "CD1", "CD2"]);
        for file in &mut files {
            file.folder = folder.to_string();
            file.disc = "1".to_string();
        }
        let want = pair(&files, &tracks).pairs;
        paired += want.iter().flatten().count();
        for disc in ["2", "2/2", "0", "7"] {
            files.iter_mut().for_each(|file| file.disc = disc.into());
            let got = pair(&files, &tracks).pairs;
            assert_eq!(got, want, "round {round}, disc {disc:?}\n{files:#?}");
        }
    }
    assert!(paired > 600, "{paired} pairs");
}

// A release that states no discs is one disc, and two disc tags never counted
// for it. With the discs stated, tags for other discs must change nothing.
#[test]
fn any_files_of_two_other_discs_pair_as_one_disc() {
    let mut random = Random(4);
    let mut paired = 0;
    for round in 0..600 {
        let count = 2 + random.below(TITLES.len() - 1);
        let silent = release(&mut random, count);
        let mut stated = silent.clone();
        for (n, track) in stated.iter_mut().enumerate() {
            track.disc = Some(if n < count.div_ceil(2) { 1 } else { 2 });
        }
        let discs = random.one_of(&[["2", "3"], ["1", "3"], ["0", "1"], ["5", "4"]]);
        let mut files = selection(&mut random, &silent, round % 2 == 0);
        files.push(files[0].clone());
        for (n, file) in files.iter_mut().enumerate() {
            // Both discs are there. The other files can also have no tag.
            let disc = match n {
                0 | 1 => discs[n],
                _ => random.one_of(&[discs[0], discs[1], ""]),
            };
            file.disc = disc.to_string();
        }
        let want = pair(&files, &silent);
        assert_eq!(want.discs, DiscSource::One);
        paired += want.pairs.iter().flatten().count();
        assert_eq!(pair(&files, &stated), want, "round {round}\n{files:#?}");
    }
    assert!(paired > 600, "{paired} pairs");
}

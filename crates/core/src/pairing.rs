//! Pairing the files of a folder with the tracks of a release.
//!
//! Every file is paired with at most one track before any tag is taken from
//! the release, because the pair decides which values a file receives. The
//! one rule over everything here: **no pair may be silently wrong**. A pair
//! the evidence does not settle (a track number alone, a length that points
//! one way while the title points another) is still made, but it is marked
//! as waiting, and the caller must let the user keep or undo it before
//! anything is staged.
//!
//! Pairing runs per disc, in this order, each step handling only what the
//! steps before it left:
//!
//! 0. **ISRC**, before everything and across discs: a file and a track that
//!    share one, and share it with nothing else on either side.
//! 1. **Disc.** The disc tags, when they name the same discs as the release
//!    (#1070), and no file whose title clearly fits a track of
//!    the whole release sits on another disc. Otherwise the subfolder
//!    (`CD1`, `Disc 2`), otherwise one disc. On a release of several discs a
//!    file without a tag or such a folder has no known disc (#1061); it
//!    leaves the discs of the others alone and is paired after step 7.
//! 2. **Rank.** Files on a disc are ranked by track number or vinyl side and
//!    number (a double-A side ranks as side B); where everything counts as one
//!    disc, by disc tag first. On a whole disc the rank, not the raw number, is
//!    a file's position. With a part of the disc selected the rank says little:
//!    there the position is the track that has the file's number, and only a
//!    file without a number keeps its rank (#1065). A file whose tag has no
//!    number takes it from its name, `07 - Harbour`, or from a placeholder title,
//!    "Track 7", when these are clear (#1067, `numbers_from_names`).
//! 3. **Length at the same position**, within [`LENGTH_TOLERANCE_SECS`],
//!    unless the title clearly fits another track: then the two disagree.
//! 4. **Title**: equal, or close (a similarity of [`CLOSE_TITLE`] with a lead
//!    of [`TITLE_LEAD`] over the runner-up). A placeholder title such as
//!    "Track 7" counts as no title. Where several tracks of the disc share the
//!    title, the length chooses between them, then the number of the file; when
//!    neither settles it, the pair waits (#1063). Several files can name one
//!    track: the closest length gets it, then the number of the track; when neither
//!    settles it, the pair waits if a part of a disc is selected (#1065). Another
//!    copy does not take the next similar title, on a whole disc too (#1071).
//! 5. **Swap check**: two title pairs whose lengths each fit the other's
//!    track, and not their own (#1073), disagree with the lengths, and both wait.
//! 6. **Length at another position**, when exactly one free track fits. On a
//!    vinyl release that pair waits, since vinyl lengths are often far off. When
//!    the title clearly fits another track, which is taken, the two disagree. When
//!    the number of the file says another free track, the pair waits too: the
//!    release may state a wrong length (#1069). When two files fit one track, or a
//!    file fits several tracks and the other files leave one of them, the length
//!    does not settle it: the closest file gets the track and waits (#1072).
//! 7. **Track number**: the free track at the file's position. Always waits.
//! 8. **Files without a known disc**, on any disc: by ISRC, by title, or else
//!    by the only free track whose length fits, and that pair waits. They have no
//!    position, so rank and number say nothing about them.
//! 9. Whatever is left stays unpaired.
//!
//! A pair by title whose lengths are more than [`FAR_LENGTH_SECS`] apart waits,
//! whichever step made it (#1063).
//!
//! The thresholds were checked by hand against three real libraries (about
//! 450 files with the right track marked for each), where these rules made no
//! silent wrong pair.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::provider::disc_from_position;

/// Two lengths this close (seconds) are the same recording for pairing.
pub const LENGTH_TOLERANCE_SECS: u64 = 3;
/// A title pair whose lengths differ by more than this (seconds) waits: it may
/// be another recording. Right pairs do differ a lot (vinyl, mixed CDs): of 243
/// checked by hand 19 were more than 10 seconds off, but only 2 more than 60.
pub const FAR_LENGTH_SECS: u64 = 60;
/// The title similarity that makes a close pair, with [`TITLE_LEAD`].
pub const CLOSE_TITLE: f64 = 0.7;
/// The title similarity that lets a file's title overrule its disc tag.
pub const CLEAR_TITLE: f64 = 0.9;
/// How far the best title must lead the runner-up on the same disc.
pub const TITLE_LEAD: f64 = 0.1;

/// One local file as pairing sees it. Tag values are the raw strings read
/// from the file; any of them may be empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PairFile {
    pub title: String,
    /// The track number tag: `"3"`, `"03/12"`, or a vinyl position `"B2"`.
    pub track: String,
    /// The disc number tag: `"2"` or `"2/3"`.
    pub disc: String,
    /// The name of the folder holding the file, for `CD1` / `Disc 2`.
    pub folder: String,
    pub secs: Option<u64>,
    pub isrc: String,
    /// The file name without its extension, for the track number in it (#1067).
    pub name: String,
    /// The title tag when it is only a placeholder, "Track 16" (#1067).
    pub placeholder: String,
    /// The whole path. It only chooses between two files that are equal in all
    /// that counts, so that the order of the list does not (#1072).
    pub path: String,
}

/// One release track as pairing sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PairTrack {
    /// The position the release lists: `"3"`, `"1-03"`, `"B2"`.
    pub position: String,
    /// The disc the release puts the track on, when it says. A vinyl release
    /// that says nothing is laid out by record, two sides to a record.
    pub disc: Option<u32>,
    pub title: String,
    pub secs: Option<u64>,
    pub isrc: String,
}

/// Why a file was paired with its track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The file and exactly one track carry the same ISRC.
    Isrc,
    /// Same position, lengths agree.
    Length,
    /// The title is equal (`close: false`) or close. `moved` when the track
    /// is not at the file's own position.
    Title { close: bool, moved: bool },
    /// The only free track whose length fits, at another position.
    LengthMoved,
    /// The same, but the number of the file says another free track, and the
    /// lengths do not rule that one out (#1069).
    LengthNotNumber { by_number: usize },
    /// The same, but the length of another file fits this track as well, or the
    /// length of this file fits another track that a file got in this step. So
    /// the length alone does not settle it (#1072).
    LengthShared,
    /// The only free track whose length fits a file without a known disc
    /// (#1061).
    LengthNoDisc,
    /// Length and title point to different tracks: at the same position, or
    /// as a swap of two title pairs (`partner` is the other file of the
    /// swap). The pair is made with one of the two tracks; the other is
    /// offered instead.
    Disagree {
        by_length: usize,
        by_title: usize,
        partner: Option<usize>,
    },
    /// Only the file's rank on the disc says so.
    Number,
}

/// Why a pair by title waits (#1063, #1065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleDoubt {
    /// Several tracks have this title, and neither the length nor the position
    /// says which one it is.
    Shared,
    /// The lengths are more than [`FAR_LENGTH_SECS`] apart.
    LengthFar,
    /// Several files name this track, and neither the length nor the number
    /// says which one it is (#1065).
    Rival,
}

/// A file's pair: the index of its track in the release, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub track: usize,
    pub basis: Basis,
    /// The user must keep or undo this pair before it is used.
    pub waits: bool,
    /// Set for a [`Basis::Title`] pair that waits.
    pub doubt: Option<TitleDoubt>,
}

/// Where the discs of the files came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscSource {
    Tags,
    Folders,
    /// The folder was taken as one disc holding the whole release.
    One,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pairing {
    /// One entry per file, in the order given.
    pub pairs: Vec<Option<Pair>>,
    pub discs: DiscSource,
    /// Whether the release lists vinyl sides (`A1`, `B2`).
    pub vinyl: bool,
}

impl Pairing {
    /// How many pairs still wait for the user.
    pub fn waiting(&self) -> usize {
        self.pairs
            .iter()
            .flatten()
            .filter(|pair| pair.waits)
            .count()
    }
}

/// Pair `files` with `tracks`. See the module documentation for the rules.
pub fn pair(files: &[PairFile], tracks: &[PairTrack]) -> Pairing {
    let titles: Vec<String> = files
        .iter()
        .map(|f| normalize(&pairing_title(&f.title)))
        .collect();
    let track_titles: Vec<String> = tracks.iter().map(|t| normalize(&t.title)).collect();
    let ctx = Context {
        files,
        tracks,
        titles: &titles,
        track_titles: &track_titles,
    };

    let track_discs = release_discs(tracks);
    let (file_discs, source) = file_discs(&ctx, &track_discs);
    let vinyl = tracks
        .iter()
        .any(|t| side_of_position(&t.position).is_some());

    let mut pairs: Vec<Option<Pair>> = vec![None; files.len()];
    let (known, strays): (Vec<usize>, Vec<usize>) =
        (0..files.len()).partition(|&i| file_discs[i].is_some());
    pair_by_isrc(files, tracks, &known, &known, &mut pairs);
    // On one of several discs the files are ranked without the disc tag: only
    // some may have it, and a tag that was set aside must not count again.
    let one_disc = source == DiscSource::One || track_discs.iter().all(|d| *d == track_discs[0]);
    let mut discs: Vec<u32> = file_discs.iter().copied().flatten().collect();
    discs.sort_unstable();
    discs.dedup();
    for disc in discs {
        let fi: Vec<usize> = (0..files.len())
            .filter(|&i| file_discs[i] == Some(disc))
            .collect();
        let ti: Vec<usize> = (0..tracks.len())
            .filter(|&j| match source {
                DiscSource::One => true,
                _ => track_discs[j] == disc,
            })
            .collect();
        let before = match source {
            DiscSource::One => 0,
            _ => track_discs.iter().filter(|&&d| d < disc).count(),
        };
        let mut numbered = files.to_vec();
        for (i, track) in numbers_from_names(&ctx, &fi, &ti, before) {
            numbered[i].track = track;
        }
        // A disc tag on only some files sorts the others in front of them. With
        // numbers from the names that would move files of a whole disc that are in
        // order, so the numbers count only when the disc tags change nothing.
        if one_disc
            && fi.len() >= ti.len()
            && ranks(&numbered, &fi, true) != ranks(&numbered, &fi, false)
        {
            numbered = files.to_vec();
        }
        let ctx = Context {
            files: &numbered,
            ..ctx
        };
        pair_disc(&ctx, &fi, &ti, before, vinyl, one_disc, &mut pairs);
    }
    let every: Vec<usize> = (0..files.len()).collect();
    pair_by_isrc(files, tracks, &strays, &every, &mut pairs);
    pair_strays(&ctx, &strays, &mut pairs);
    for (i, pair) in pairs.iter_mut().enumerate() {
        let Some(pair) = pair else { continue };
        let far = ctx
            .apart(i, pair.track)
            .is_some_and(|secs| secs > FAR_LENGTH_SECS);
        if far && !pair.waits && matches!(pair.basis, Basis::Title { .. }) {
            pair.waits = true;
            pair.doubt = Some(TitleDoubt::LengthFar);
        }
    }
    Pairing {
        pairs,
        discs: source,
        vinyl,
    }
}

/// An ISRC without the dashes and spaces some taggers write in it.
fn isrc_key(isrc: &str) -> String {
    isrc.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// An ISRC names one recording, so a file and a track that share one, and
/// share it with nothing else on either side, are a pair before any other
/// rule looks at them. `these` are the files to pair and `among` the ones the
/// code must be unique in: a file without a known disc neither takes a track
/// from one that has it nor makes its code ambiguous (#1061).
fn pair_by_isrc(
    files: &[PairFile],
    tracks: &[PairTrack],
    these: &[usize],
    among: &[usize],
    pairs: &mut [Option<Pair>],
) {
    let used: HashSet<usize> = pairs.iter().flatten().map(|p| p.track).collect();
    let file_keys: Vec<String> = files.iter().map(|f| isrc_key(&f.isrc)).collect();
    let track_keys: Vec<String> = tracks.iter().map(|t| isrc_key(&t.isrc)).collect();
    for &i in these {
        let k = &file_keys[i];
        if k.is_empty()
            || among
                .iter()
                .filter(|&&other| file_keys[other] == *k)
                .count()
                > 1
        {
            continue;
        }
        let mut hits = track_keys.iter().enumerate().filter(|(_, t)| *t == k);
        if let (Some((j, _)), None) = (hits.next(), hits.next()) {
            if used.contains(&j) {
                continue;
            }
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::Isrc,
                waits: false,
                doubt: None,
            });
        }
    }
}

#[derive(Clone, Copy)]
struct Context<'a> {
    files: &'a [PairFile],
    tracks: &'a [PairTrack],
    /// Normalised file titles, placeholders already blanked.
    titles: &'a [String],
    track_titles: &'a [String],
}

impl Context<'_> {
    fn sim(&self, i: usize, j: usize) -> f64 {
        dice(&self.titles[i], &self.track_titles[j])
    }

    /// How far apart the two lengths are, `None` when either is not known.
    fn apart(&self, i: usize, j: usize) -> Option<u64> {
        Some(self.files[i].secs?.abs_diff(self.tracks[j].secs?))
    }

    fn near(&self, i: usize, j: usize) -> bool {
        self.apart(i, j)
            .is_some_and(|secs| secs <= LENGTH_TOLERANCE_SECS)
    }

    /// The tracks among `candidates` that share the title of file `i`, when
    /// there are several, and its similarity to it: equal, or close with a lead
    /// over every other title (#1063).
    fn shared_title(&self, i: usize, candidates: &[usize]) -> Option<(Vec<usize>, f64)> {
        let best = self.best(i, candidates, &HashSet::new());
        let title = &self.track_titles[best.track?];
        let (same, others): (Vec<usize>, Vec<usize>) = candidates
            .iter()
            .partition(|&&j| self.track_titles[j] == *title);
        let rival = others.iter().map(|&j| self.sim(i, j)).fold(0.0, f64::max);
        let fits = Best {
            lead: best.score - rival,
            ..best
        };
        (same.len() > 1 && fits.close()).then_some((same, best.score))
    }

    /// The track that the title of file `i` clearly names instead of track `j`,
    /// taken or not: its title is equal, or close with a lead over the others
    /// and over `j`. Of several with this title, the one of the closest length.
    fn names_another(&self, i: usize, j: usize, candidates: &[usize]) -> Option<usize> {
        let (same, score) = self.shared_title(i, candidates).or_else(|| {
            let best = self.best(i, candidates, &HashSet::new());
            best.close().then_some((vec![best.track?], best.score))
        })?;
        let clear = score == 1.0 || score - self.sim(i, j) >= TITLE_LEAD;
        (clear && !same.contains(&j)).then(|| {
            same.into_iter()
                .min_by_key(|&k| (self.length_order(i, k), k))
        })?
    }

    /// Sorts the tracks by how well their length fits file `i`: the closest
    /// first, one that states no length last.
    fn length_order(&self, i: usize, j: usize) -> (bool, u64) {
        let apart = self.apart(i, j);
        (apart.is_none(), apart.unwrap_or(0))
    }

    /// The best title among `candidates` (skipping `used`), its similarity
    /// and its lead over the runner-up. Ties keep the earlier track.
    fn best(&self, i: usize, candidates: &[usize], used: &HashSet<usize>) -> Best {
        let mut best = Best::default();
        let mut second = 0.0;
        for &j in candidates {
            if used.contains(&j) {
                continue;
            }
            let s = self.sim(i, j);
            if s > best.score {
                second = best.score;
                best.score = s;
                best.track = Some(j);
            } else if s > second {
                second = s;
            }
        }
        best.lead = best.score - second;
        best
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Best {
    track: Option<usize>,
    score: f64,
    lead: f64,
}

impl Best {
    fn close(&self) -> bool {
        self.track.is_some()
            && (self.score == 1.0 || (self.score >= CLOSE_TITLE && self.lead >= TITLE_LEAD))
    }
}

fn pair_disc(
    ctx: &Context<'_>,
    fi: &[usize],
    ti: &[usize],
    before: usize,
    vinyl: bool,
    by_disc_tag: bool,
    pairs: &mut [Option<Pair>],
) {
    let rank = ranks(ctx.files, fi, by_disc_tag);
    let at_rank = |i: usize| rank.get(&i).and_then(|&r| ti.get(r)).copied();
    let positions = own_positions(ctx, fi, ti, before, &rank);
    // With a part of the disc selected, a file is where its number says, not at
    // its place among the selected files. Only a file without a number has
    // nothing better than that place (#1065).
    let part = fi.len() < ti.len();
    let unnumbered = |i: usize| number_key(&ctx.files[i]).is_none();
    let place = |i: usize| match part && !unnumbered(i) {
        true => positions.get(&i).copied(),
        false => at_rank(i),
    };
    // So the files with a number choose first.
    let mut by_place = fi.to_vec();
    by_place.sort_by_key(|&i| part && unnumbered(i));
    // Tracks an ISRC already paired are taken; files paired by one are done.
    let mut used: HashSet<usize> = pairs.iter().flatten().map(|p| p.track).collect();
    let none: HashSet<usize> = HashSet::new();

    // Length at the same position, unless the title clearly fits another track.
    for &i in &by_place {
        if pairs[i].is_some() {
            continue;
        }
        let Some(j) = place(i) else { continue };
        if used.contains(&j) || !ctx.near(i, j) {
            continue;
        }
        let own = ctx.sim(i, j);
        let mut best = ctx.best(i, ti, &none);
        if let Some((same, score)) = ctx.shared_title(i, ti) {
            // Another track with this title fits by length as well, or has the
            // number of the file: this place alone does not settle it.
            let own = positions.get(&i).copied();
            let other = |k: usize| {
                ctx.near(i, k)
                    || own == Some(k) && ctx.apart(i, k).is_none_or(|secs| secs <= FAR_LENGTH_SECS)
            };
            if same.contains(&j) && own != Some(j) && same.iter().any(|&k| k != j && other(k)) {
                continue;
            }
            // The tracks with this title do not count against each other.
            best.lead = TITLE_LEAD;
            best.track = if same.contains(&j) {
                Some(j)
            } else {
                same.into_iter()
                    .min_by_key(|&k| (ctx.length_order(i, k), k))
            };
            best.score = score;
        }
        // An equal title is clear, however similar the title of `j` is (#1065): the
        // file can be a second copy of the track that the title names (#1077).
        let clear = best.score - own >= TITLE_LEAD || best.score == 1.0;
        let basis = match best.track {
            Some(other) if other != j && best.close() && clear => {
                // Where only the place in the list says `j`, the title decides
                // between two tracks whose lengths both fit.
                if part && unnumbered(i) && ctx.near(i, other) {
                    continue;
                }
                Basis::Disagree {
                    by_length: j,
                    by_title: other,
                    partner: None,
                }
            }
            _ => Basis::Length,
        };
        pairs[i] = Some(Pair {
            track: j,
            basis,
            waits: matches!(basis, Basis::Disagree { .. }),
            doubt: None,
        });
        used.insert(j);
    }

    pair_shared_titles(ctx, fi, ti, &rank, &positions, &mut used, pairs);

    // Title: equal, or close with a lead. Two files can name one track, and only
    // one gets it: an equal title comes first, then the closest length, then the
    // number of the track. When these are equal the first file of the list gets it,
    // and with a part of a disc the pair waits (#1065, #1071).
    let claims: std::collections::HashMap<usize, (usize, _)> = fi
        .iter()
        .filter(|&&i| pairs[i].is_none())
        .filter_map(|&i| {
            let best = ctx.best(i, ti, &none);
            let j = best.track.filter(|_| best.close())?;
            let elsewhere = positions.get(&i) != Some(&j);
            Some((
                i,
                (j, (best.score != 1.0, ctx.length_order(i, j), elsewhere)),
            ))
        })
        .collect();
    let mut by_title = fi.to_vec();
    by_title.sort_by_key(|i| {
        let key = claims.get(i).map(|claim| claim.1);
        (key.is_none(), key)
    });
    // Another file has the same claim to the track. Two files of one length are
    // copies of one recording, and then either is right.
    let rival = |i: usize, j: usize| {
        let Some(claim) = claims.get(&i).filter(|claim| part && claim.0 == j) else {
            return false;
        };
        claims.iter().any(|(&other, theirs)| {
            let secs = ctx.files[i].secs.zip(ctx.files[other].secs);
            let copies = secs.is_some_and(|(a, b)| a.abs_diff(b) <= LENGTH_TOLERANCE_SECS);
            other != i && theirs == claim && !copies
        })
    };
    for &i in &by_title {
        if pairs[i].is_some() {
            continue;
        }
        let best = ctx.best(i, ti, &used);
        if let (Some(j), true) = (best.track, best.close()) {
            // Another file has the track that the title clearly names, so this
            // one is a copy of it, not the next similar title.
            if ctx.names_another(i, j, ti).is_some() {
                continue;
            }
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::Title {
                    close: best.score != 1.0,
                    moved: place(i) != Some(j),
                },
                waits: rival(i, j),
                doubt: rival(i, j).then_some(TitleDoubt::Rival),
            });
            used.insert(j);
        }
    }

    // Swap check: two title pairs whose lengths fit each other's track. A length
    // that fits its own track as well speaks for the titles, whichever of the two
    // files it is (#1073).
    let title_pairs: Vec<usize> = fi
        .iter()
        .copied()
        .filter(|&i| {
            matches!(
                pairs[i],
                Some(Pair {
                    basis: Basis::Title { .. },
                    ..
                })
            )
        })
        .collect();
    let mut swaps: Vec<(usize, usize)> = Vec::new();
    for (n, &a) in title_pairs.iter().enumerate() {
        for &b in &title_pairs[n + 1..] {
            let (ja, jb) = (pairs[a].unwrap().track, pairs[b].unwrap().track);
            if ctx.near(a, ja) || ctx.near(b, jb) {
                continue;
            }
            if ctx.near(a, jb) && ctx.near(b, ja) {
                swaps.push((a, b));
            }
        }
    }
    // A file can be in two swaps and names one partner. Which one it is depends on
    // the tracks, not on the order of the files (#1073).
    swaps.sort_by_key(|&(a, b)| {
        let (ja, jb) = (pairs[a].unwrap().track, pairs[b].unwrap().track);
        std::cmp::Reverse((ja.min(jb), ja.max(jb)))
    });
    for (a, b) in swaps {
        let (ja, jb) = (pairs[a].unwrap().track, pairs[b].unwrap().track);
        for (me, mine, other, theirs) in [(a, ja, b, jb), (b, jb, a, ja)] {
            pairs[me] = Some(Pair {
                track: mine,
                basis: Basis::Disagree {
                    by_length: theirs,
                    by_title: mine,
                    partner: Some(other),
                },
                waits: true,
                doubt: None,
            });
        }
    }

    // Length at another position, only when exactly one free track fits. The
    // number of the file can say another track that is free here: of two files
    // whose numbers cross, the first must not hide the question of the second.
    // Nor may the first of two files take a track that both lengths fit (#1072).
    let taken = used.clone();
    // Files that are all copies of one recording: one title, or without a title one
    // track number, and no two lengths apart. A track number of 0 is none.
    let copies = |group: &[usize]| {
        let title = &ctx.titles[group[0]];
        let number = number_key(&ctx.files[group[0]]);
        let numbered = number.is_some_and(|number| number != (0, 0));
        let alike = |&i: &usize| {
            ctx.titles[i] == *title
                && (!title.is_empty() || numbered && number_key(&ctx.files[i]) == number)
        };
        let lengths = || group.iter().filter_map(|&i| ctx.files[i].secs);
        let apart = lengths().max().zip(lengths().min()).map(|(a, b)| a - b);
        group.iter().all(alike) && apart.is_some_and(|secs| secs <= LENGTH_TOLERANCE_SECS)
    };
    loop {
        let fits = |i: usize, used: &HashSet<usize>| {
            let free = |j: &usize| !used.contains(j) && ctx.near(i, *j);
            only(ti.iter().copied().filter(free))
        };
        let claims: Vec<(usize, usize)> = fi
            .iter()
            .filter(|&&i| pairs[i].is_none())
            .filter_map(|&i| Some((i, fits(i, &used)?)))
            .collect();
        let mut groups: std::collections::HashMap<usize, Vec<usize>> = Default::default();
        for &(i, j) in &claims {
            groups.entry(j).or_default().push(i);
        }
        groups.retain(|_, group| group.len() > 1 && !copies(group));
        let rivals = |j: usize| groups.contains_key(&j);
        // First the tracks that one file claims. They can leave another file with
        // one track that fits, and that is a claim too.
        let mut settled = claims.clone();
        settled.retain(|&(_, j)| !rivals(j));
        let contested = settled.is_empty();
        if contested {
            settled = claims;
        }
        if settled.is_empty() {
            break;
        }
        settled.sort_by_key(|&(i, j)| {
            let number = number_key(&ctx.files[i]);
            let (name, path) = (&ctx.files[i].name, &ctx.files[i].path);
            (ctx.length_order(i, j), number.is_none(), number, name, path)
        });
        for (i, j) in settled {
            if used.contains(&j) {
                continue;
            }
            // The title clearly names a track that another file has already.
            let named = ctx.names_another(i, j, ti);
            let number = positions.get(&i).copied().filter(|&own| {
                own != j
                    && !taken.contains(&own)
                    && ctx.apart(i, own).is_none_or(|secs| secs <= FAR_LENGTH_SECS)
            });
            let basis = match (named, number) {
                (Some(by_title), _) => Basis::Disagree {
                    by_length: j,
                    by_title,
                    partner: None,
                },
                (None, Some(by_number)) => Basis::LengthNotNumber { by_number },
                (None, None) if contested || fits(i, &taken).is_none() => Basis::LengthShared,
                (None, None) => Basis::LengthMoved,
            };
            pairs[i] = Some(Pair {
                track: j,
                basis,
                waits: vinyl || basis != Basis::LengthMoved,
                doubt: None,
            });
            used.insert(j);
        }
    }

    // Track number: the free track at the file's position. Always waits.
    by_place.sort_by_key(|&i| part && !positions.contains_key(&i));
    for &i in &by_place {
        if pairs[i].is_some() {
            continue;
        }
        let Some(j) = place(i).or_else(|| at_rank(i)) else {
            continue;
        };
        if used.contains(&j) {
            continue;
        }
        pairs[i] = Some(Pair {
            track: j,
            basis: Basis::Number,
            waits: true,
            doubt: None,
        });
        used.insert(j);
    }
}

/// Pair the files of a disc whose title several of its tracks share (#1063).
/// The length says which track it is, then the number of the file; when
/// neither does, the closest length is taken and the pair waits. The order of
/// the files never decides.
fn pair_shared_titles(
    ctx: &Context<'_>,
    fi: &[usize],
    ti: &[usize],
    rank: &std::collections::HashMap<usize, usize>,
    positions: &std::collections::HashMap<usize, usize>,
    used: &mut HashSet<usize>,
    pairs: &mut [Option<Pair>],
) {
    let position = |i: usize| positions.get(&i).copied();
    let at_rank = |i: usize| rank.get(&i).and_then(|&r| ti.get(r)).copied();
    let mut open: Vec<(usize, Vec<usize>, f64)> = fi
        .iter()
        .filter(|&&i| pairs[i].is_none())
        .filter_map(|&i| {
            ctx.shared_title(i, ti)
                .map(|(same, score)| (i, same, score))
        })
        .collect();
    let mut give = |i: usize, j: usize, score: f64, doubt: Option<TitleDoubt>| {
        pairs[i] = Some(Pair {
            track: j,
            basis: Basis::Title {
                close: score != 1.0,
                moved: position(i) != Some(j),
            },
            waits: doubt.is_some(),
            doubt,
        });
    };

    // Two files whose length says the same track: neither gets it unasked.
    let mut contested: HashSet<usize> = HashSet::new();
    loop {
        let by_length: Vec<(usize, usize, f64)> = open
            .iter()
            .filter_map(|(i, same, score)| {
                let fits = |j: &usize| !used.contains(j) && ctx.near(*i, *j);
                only(same.iter().copied().filter(fits)).map(|j| (*i, j, *score))
            })
            .collect();
        // The number of the file says another free track with this title, and the
        // length does not rule that one out: the two disagree.
        let disagrees = |i: usize, j: usize| {
            position(i).is_some_and(|own| {
                own != j
                    && !used.contains(&own)
                    && ctx.track_titles[own] == ctx.track_titles[j]
                    && ctx.apart(i, own).is_none_or(|secs| secs <= FAR_LENGTH_SECS)
            })
        };
        // Such a file does not hold back the one that has the number of the track.
        let owned = |j: usize| {
            by_length
                .iter()
                .any(|c| c.1 == j && position(c.0) == Some(j))
        };
        let claims = |j: usize| {
            by_length
                .iter()
                .filter(|c| c.1 == j && !(owned(j) && disagrees(c.0, j)))
                .count()
        };
        contested.extend(by_length.iter().map(|c| c.1).filter(|&j| claims(j) > 1));
        let mut settled = by_length.clone();
        settled.retain(|c| !contested.contains(&c.1) && !disagrees(c.0, c.1));
        if settled.is_empty() {
            settled = open
                .iter()
                .filter_map(|(i, same, score)| {
                    let own = position(*i).filter(|j| {
                        same.contains(j) && !used.contains(j) && !contested.contains(j)
                    })?;
                    let contradicted = match ctx.apart(*i, own) {
                        Some(secs) => {
                            secs > FAR_LENGTH_SECS
                                || same
                                    .iter()
                                    .any(|&j| ctx.apart(*i, j).is_some_and(|other| other < secs))
                        }
                        None => same.iter().any(|&j| ctx.near(*i, j)),
                    };
                    let elsewhere = at_rank(*i).is_some_and(|j| {
                        j != own
                            && same.contains(&j)
                            && ctx.length_order(*i, own) >= ctx.length_order(*i, j)
                    });
                    (!contradicted && !elsewhere).then_some((*i, own, *score))
                })
                .collect();
        }
        if settled.is_empty() {
            break;
        }
        for (i, j, score) in settled {
            give(i, j, score, None);
            used.insert(j);
            open.retain(|o| o.0 != i);
        }
    }

    let mut left: Vec<_> = open
        .iter()
        .flat_map(|(i, same, score)| same.iter().map(move |&j| (*i, j, *score)))
        .collect();
    left.sort_by_key(|&(i, j, score)| {
        (
            ctx.length_order(i, j),
            position(i) != Some(j),
            j,
            // Which of two files comes first must not depend on the list.
            (std::cmp::Reverse(score.to_bits()), ctx.files[i].secs),
            number_key(&ctx.files[i]),
        )
    });
    let mut done: HashSet<usize> = HashSet::new();
    for (i, j, score) in left {
        if !used.contains(&j) && done.insert(i) {
            give(i, j, score, Some(TitleDoubt::Shared));
            used.insert(j);
        }
    }
}

/// Pair the files whose disc is not known with the tracks the discs left free
/// (#1061). A title says which track a file is; a length alone does not, on a
/// release of several discs, so that pair waits. Where two of these files
/// claim one track, what decides is the title and then the length, never the
/// order of the files.
fn pair_strays(ctx: &Context<'_>, strays: &[usize], pairs: &mut [Option<Pair>]) {
    let mut used: HashSet<usize> = pairs.iter().flatten().map(|p| p.track).collect();
    let every: Vec<usize> = (0..ctx.tracks.len()).collect();
    // A copy of a file that has its track is not another track with a similar
    // title. A file whose ISRC the release states goes to a track with that
    // code or to none, and a title that names a taken track rules the others
    // out.
    let codes: Vec<String> = ctx.tracks.iter().map(|t| isrc_key(&t.isrc)).collect();
    let code_allows = |i: usize, j: usize| {
        let code = isrc_key(&ctx.files[i].isrc);
        code.is_empty() || codes[j] == code || !codes.contains(&code)
    };
    let names_taken = |i: usize, j: Option<usize>, score: f64, used: &HashSet<usize>| {
        used.iter().any(|&u| {
            let taken = ctx.sim(i, u);
            if score == 1.0 && taken == 1.0 {
                // The same title on two discs: only the length tells them apart.
                !j.is_some_and(|j| ctx.near(i, j)) || ctx.near(i, u)
            } else {
                score != 1.0 && taken > score - TITLE_LEAD
            }
        })
    };

    // Best title first, over all files, and again after each round: a track
    // that is taken can settle what was open between two.
    loop {
        let claims: Vec<(usize, usize, f64)> = strays
            .iter()
            .filter(|&&i| pairs[i].is_none())
            .filter_map(|&i| {
                let best = ctx.best(i, &every, &used);
                // The same title can be free on two discs: the length chooses.
                let equal = |j: &usize| !used.contains(j) && ctx.sim(i, *j) == best.score;
                let track = only(every.iter().copied().filter(equal)).or_else(|| {
                    only(
                        every
                            .iter()
                            .copied()
                            .filter(|j| equal(j) && ctx.near(i, *j)),
                    )
                });
                track
                    .filter(|_| best.close() && !names_taken(i, track, best.score, &used))
                    .filter(|&j| code_allows(i, j))
                    .map(|j| (i, j, best.score))
            })
            .collect();
        let settled: Vec<(usize, usize, f64)> = claims
            .iter()
            .copied()
            .filter(|&(i, j, score)| {
                let rivals = || claims.iter().filter(move |c| c.0 != i && c.1 == j);
                rivals()
                    .all(|c| c.2 < score || (c.2 == score && ctx.near(i, j) && !ctx.near(c.0, j)))
            })
            .collect();
        if settled.is_empty() {
            break;
        }
        for (i, j, score) in settled {
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::Title {
                    close: score != 1.0,
                    moved: true,
                },
                waits: false,
                doubt: None,
            });
            used.insert(j);
        }
    }

    let claims: Vec<(usize, usize)> = strays
        .iter()
        .filter(|&&i| {
            let best = ctx.best(i, &every, &used);
            pairs[i].is_none() && (!best.close() || names_taken(i, best.track, best.score, &used))
        })
        .filter_map(|&i| {
            let fits = |j: &usize| !used.contains(j) && ctx.near(i, *j);
            only(every.iter().copied().filter(fits))
                .filter(|&j| code_allows(i, j))
                .map(|j| (i, j))
        })
        .collect();
    for &(i, j) in &claims {
        if claims.iter().filter(|c| c.1 == j).count() == 1 {
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::LengthNoDisc,
                waits: true,
                doubt: None,
            });
        }
    }
}

/// The one item of `items`, or `None` when there are none or several.
fn only(mut items: impl Iterator<Item = usize>) -> Option<usize> {
    items.next().filter(|_| items.next().is_none())
}

/// Each file's place on its disc: files with a usable number first, by disc
/// tag (`by_disc_tag`), side and number (ties keep the given order), then the rest in the
/// given order.
fn ranks(
    files: &[PairFile],
    fi: &[usize],
    by_disc_tag: bool,
) -> std::collections::HashMap<usize, usize> {
    let mut keyed: Vec<((u32, u32, u32), usize)> = fi
        .iter()
        .filter_map(|&i| rank_key(&files[i]).map(|key| (key, i)))
        .map(|((disc, side, number), i)| ((if by_disc_tag { disc } else { 0 }, side, number), i))
        .collect();
    keyed.sort();
    let mut rank = std::collections::HashMap::new();
    for (n, (_, i)) in keyed.iter().enumerate() {
        rank.insert(*i, n);
    }
    for &i in fi {
        if !rank.contains_key(&i) {
            rank.insert(i, rank.len());
        }
    }
    rank
}

/// The track each file of a disc names by its own number, for the files whose
/// title alone does not say which track it is (#1063). The place among the
/// selected files is weaker: it says nothing when a part of the disc is
/// selected, or when only the order of the list gave it. It counts for a whole
/// disc with a number of its own on every file, and only when the release
/// numbers its tracks in another way: files 1 to 8 on sides A and B, files that
/// count on over discs whose tracks start again, or the other way round. The
/// two never mix, so no track is named twice. `before` is how many tracks the
/// release has on the discs before this one.
fn own_positions(
    ctx: &Context<'_>,
    fi: &[usize],
    ti: &[usize],
    before: usize,
    rank: &std::collections::HashMap<usize, usize>,
) -> std::collections::HashMap<usize, usize> {
    let file_keys: Vec<Option<(u32, u32)>> =
        fi.iter().map(|&i| number_key(&ctx.files[i])).collect();
    // A track for which the release gives no number has the one of its place.
    let track_keys: Vec<Option<(u32, u32)>> = ti
        .iter()
        .enumerate()
        .map(|(place, &j)| match ctx.tracks[j].position.trim() {
            "" => Some((0, place as u32 + 1)),
            position => position_key(position),
        })
        .collect();
    let own = |key: &Option<(u32, u32)>| {
        key.is_some() && file_keys.iter().filter(|other| *other == key).count() == 1
    };
    // Where the numbers of the release start again, one that occurs once does so
    // by chance: the last tracks of the longer disc.
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let starts_again = track_keys.iter().flatten().any(|key| !seen.insert(*key));
    let named: std::collections::HashMap<usize, usize> = fi
        .iter()
        .zip(&file_keys)
        .filter(|(_, key)| !starts_again && own(key))
        .filter_map(|(&i, key)| {
            let place = track_keys.iter().position(|track| track == key)?;
            Some((i, ti[place]))
        })
        .collect();
    let whole = fi.len() == ti.len() && file_keys.iter().all(own);
    // From 1, or on from the disc before it.
    let count_from = |keys: &[Option<(u32, u32)>], first: usize| {
        (first..first + keys.len()).all(|number| keys.contains(&Some((0, number as u32))))
    };
    let counted_apart = [1, before + 1]
        .iter()
        .any(|&first| count_from(&file_keys, first) && !count_from(&track_keys, first));
    if !whole || (!named.is_empty() && !counted_apart) {
        return named;
    }
    fi.iter()
        .filter_map(|&i| Some((i, *ti.get(*rank.get(&i)?)?)))
        .collect()
}

/// `07`, `(07)`, `7` at the start of a name, and what follows it.
static NAME_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[(\[](?<boxed>\d{1,2})[)\]][\s_]*[-.\x{2013}\x{2014}]?|(?<marked>\d{1,2})[\s_]*[-.)\x{2013}\x{2014}]|(?<spaced>\d{1,2})[\s_])(?<rest>.*)$",
    )
    .unwrap()
});

/// A disc and a track, `1-03` or `1 - 03 Harbour`, seen after the first number.
static DISC_AND_TRACK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[\s_]*0\d(?:\D|$)|\d)").unwrap());

/// What can be one: `1 - 10 Harbour`, but also `07 - 99 Harbours`. The `7` in
/// `07 - 7th Heaven` is a part of a word.
static SECOND_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\s_]*\d{1,2}(?:[^\p{L}\d]|$)").unwrap());

/// `A1`, `(B2)` at the start of a name.
static NAME_SIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:[(\[](?<boxed>[A-Za-z]\d{1,2})[)\]]|(?<open>[A-Za-z]\d{1,2})[\s_.)\]\x{2013}\x{2014}-])(?<rest>.*)$",
    )
    .unwrap()
});

/// The number of a placeholder title. "Untitled 3" does not count tracks.
static PLACEHOLDER_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:cd |audio ?|cd audio )?track|дорожка|трек|κομμάτι|piste|pista|titel)\D*(\d+)$",
    )
    .unwrap()
});

/// The number at the start of a file name.
#[derive(Debug, Clone, Copy, PartialEq)]
enum NameNumber {
    /// A track number in a form that nothing else has.
    Clear(u32),
    /// Digits with only a space after them. They can be a part of the artist or
    /// the title, `50 Cent - Candy Shop`.
    Spaced(u32),
    /// A clear form with a second number after it: a disc and a track, or a
    /// title that starts with a number.
    Second(u32),
    /// A disc and a track.
    DiscAndTrack,
}

fn name_number(name: &str) -> Option<NameNumber> {
    let found = NAME_NUMBER.captures(name.trim())?;
    let rest = &found["rest"];
    let spaced = found.name("spaced");
    let boxed = found.name("boxed");
    let digits = spaced.or(boxed).or(found.name("marked"))?.as_str();
    if !rest.chars().any(char::is_alphanumeric) {
        return None;
    }
    let number = digits.parse().ok().filter(|number| *number > 0)?;
    // A digit right after a dash or a dot, `1-10`, is the track. After a space or
    // a bracket it can be the title.
    let apart = spaced.is_some() || boxed.is_some();
    let rest = if apart {
        format!(" {rest}")
    } else {
        rest.to_string()
    };
    Some(if DISC_AND_TRACK.is_match(&rest) {
        NameNumber::DiscAndTrack
    } else if spaced.is_some() && !digits.starts_with('0') {
        if SECOND_NUMBER.is_match(&rest) {
            return None;
        }
        NameNumber::Spaced(number)
    } else if SECOND_NUMBER.is_match(&rest) {
        NameNumber::Second(number)
    } else {
        NameNumber::Clear(number)
    })
}

/// The track number of each file of a disc whose tag has none, taken from its
/// name or from a placeholder title (#1067). A wrong number is worse than none,
/// so a form that can be a part of a title counts only when every such file has
/// a number, and no number counts when they repeat. On a whole disc the place in
/// the list is mostly right already, and there the numbers count only when every
/// such file has one and all numbers of the disc make one count: all of them
/// sides, or none. Beside numbers in tags, which can count in another way, there
/// must be a number for every track, from 1 or on from the disc before. Otherwise
/// files that were in order would move.
fn numbers_from_names(
    ctx: &Context<'_>,
    fi: &[usize],
    ti: &[usize],
    before: usize,
) -> Vec<(usize, String)> {
    let in_tag = |i: usize| number_key(&ctx.files[i]).filter(|key| *key != (0, 0));
    let open: Vec<usize> = fi
        .iter()
        .copied()
        .filter(|&i| in_tag(i).is_none())
        .collect();
    let on_release = |number: &u32| *number as usize <= ctx.tracks.len();
    let names: std::collections::HashMap<usize, NameNumber> = open
        .iter()
        .filter_map(|&i| Some((i, name_number(&ctx.files[i].name)?)))
        .collect();
    let some_clear = names
        .values()
        .any(|n| matches!(n, NameNumber::Clear(number) if on_release(number)));
    let discs = names.values().any(|n| *n == NameNumber::DiscAndTrack);
    // The number in the name, and whether its form is clear.
    let in_name = |i: usize| {
        let (number, clear) = match *names.get(&i)? {
            NameNumber::Clear(number) => (number, true),
            NameNumber::Spaced(number) => (number, false),
            NameNumber::Second(number) if some_clear && !discs => (number, true),
            _ => return None,
        };
        on_release(&number).then_some((number, clear))
    };

    let first = open.first().and_then(|&i| in_name(i));
    let every = open.iter().all(|&i| in_name(i).is_some())
        && open
            .iter()
            .any(|&i| in_name(i).map(|n| n.0) != first.map(|n| n.0));
    let number = |i: usize| -> Option<String> {
        let file = &ctx.files[i];
        if let Some((number, _)) = in_name(i).filter(|(_, clear)| *clear || every) {
            return Some(number.to_string());
        }
        if let Some(found) = NAME_SIDE.captures(file.name.trim()) {
            let side = found.name("boxed").or(found.name("open"))?.as_str();
            let key = position_key(side);
            let listed = |&j: &usize| position_key(&ctx.tracks[j].position) == key;
            if found["rest"].chars().any(char::is_alphanumeric) && ti.iter().any(listed) {
                return Some(side.to_string());
            }
        }
        [&file.placeholder, &file.name]
            .into_iter()
            .filter(|title| is_placeholder_title(title))
            .filter_map(|title| PLACEHOLDER_NUMBER.captures(title.trim())?[1].parse().ok())
            .find(|number: &u32| *number > 0 && on_release(number))
            .map(|number| number.to_string())
    };
    let found: Vec<(usize, String)> = open.iter().filter_map(|&i| Some((i, number(i)?))).collect();
    if fi.len() >= ti.len() {
        let keys: HashSet<(u32, u32)> = fi
            .iter()
            .filter_map(|&i| in_tag(i))
            .chain(found.iter().filter_map(|(_, track)| position_key(track)))
            .collect();
        let counts_from = |first: usize| {
            (first..first + ti.len()).all(|number| keys.contains(&(0, number as u32)))
        };
        let sides = keys.iter().filter(|key| key.0 > 0).count();
        let only_names = open.len() == fi.len();
        let one_count = sides == keys.len()
            || only_names && sides == 0
            || counts_from(1)
            || counts_from(before + 1);
        if found.len() < open.len() || !one_count {
            return Vec::new();
        }
    }

    let copies = |a: usize, b: usize| {
        let secs = ctx.files[a].secs.zip(ctx.files[b].secs);
        !ctx.titles[a].is_empty()
            && ctx.titles[a] == ctx.titles[b]
            && secs.is_none_or(|(a, b)| a.abs_diff(b) <= LENGTH_TOLERANCE_SECS)
    };
    let mut seen: std::collections::HashMap<(u32, u32), Vec<usize>> = Default::default();
    for &i in fi {
        if let Some(key) = in_tag(i) {
            seen.entry(key).or_default().push(i);
        }
    }
    for (i, track) in &found {
        let Some(key) = position_key(track) else {
            continue;
        };
        let same = seen.entry(key).or_default();
        if same.iter().any(|&other| !copies(*i, other)) {
            return Vec::new();
        }
        same.push(*i);
    }
    found
}

/// The side and number a file carries, without its disc.
fn number_key(file: &PairFile) -> Option<(u32, u32)> {
    rank_key(file).map(|(_, side, number)| (side, number))
}

/// The side and number of a track position: `"3"`, `"1-03"`, `"CD2-3"`,
/// `"B2"`, `"B-2"`. A disc before the number is left out, a side is not.
fn position_key(position: &str) -> Option<(u32, u32)> {
    let position = position.trim();
    let track = match position.split_once(['-', '.', '/']) {
        Some((_, track)) if disc_from_position(position).is_some() => track.to_string(),
        Some((side, track)) if side.bytes().all(|b| b.is_ascii_alphabetic()) => {
            format!("{side}{track}")
        }
        Some(_) => return None,
        None => position.to_string(),
    };
    number_key(&PairFile {
        track,
        ..PairFile::default()
    })
}

/// (disc tag, side, number) of a file, or `None` when its track tag holds
/// neither a side nor a number. A double-A side ranks as side B.
fn rank_key(file: &PairFile) -> Option<(u32, u32, u32)> {
    let track = file.track.split('/').next().unwrap_or("").trim();
    let letters = track
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    let (side, digits) = track.split_at(letters);
    if letters > 2
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (side.is_empty() && digits.is_empty())
    {
        return None;
    }
    let side = match side.to_ascii_uppercase().as_str() {
        "" => 0,
        "AA" => 2,
        s => u32::from(s.as_bytes()[0] - b'A' + 1),
    };
    let number = digits.parse::<u32>().unwrap_or(0);
    Some((leading_number(&file.disc).unwrap_or(0), side, number))
}

/// The disc each release track sits on. A track without a stated disc sits on
/// disc 1, unless it names a vinyl side: then on its record, sides ranked by
/// first appearance, two to a record (TagRex's default vinyl numbering).
fn release_discs(tracks: &[PairTrack]) -> Vec<u32> {
    let mut sides: Vec<String> = Vec::new();
    tracks
        .iter()
        .map(|t| {
            if let Some(disc) = t.disc {
                return disc;
            }
            match side_of_position(&t.position) {
                Some(side) => {
                    let rank = sides.iter().position(|s| *s == side).unwrap_or_else(|| {
                        sides.push(side);
                        sides.len() - 1
                    });
                    rank as u32 / 2 + 1
                }
                None => 1,
            }
        })
        .collect()
}

/// The side a vinyl position names: `"A1"` -> `A`, `"AA2"` -> `AA`, the
/// reverse `"1A"` -> `A`. `None` for a plain number or anything else.
fn side_of_position(position: &str) -> Option<String> {
    let p = position.trim();
    let letters = p.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if (1..=3).contains(&letters) {
        let (side, digits) = p.split_at(letters);
        let first = side.as_bytes()[0].to_ascii_uppercase();
        if side.bytes().all(|b| b.to_ascii_uppercase() == first)
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(side.to_ascii_uppercase());
        }
        return None;
    }
    let (digits, side) = p.split_at(p.len().saturating_sub(1));
    if !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && side.bytes().all(|b| b.is_ascii_alphabetic())
        && !side.is_empty()
    {
        return Some(side.to_ascii_uppercase());
    }
    None
}

/// The disc of each file, `None` when it is not known, and where the discs came
/// from.
fn file_discs(ctx: &Context<'_>, track_discs: &[u32]) -> (Vec<Option<u32>>, DiscSource) {
    let files = ctx.files;
    let tags: Vec<Option<u32>> = files.iter().map(|f| leading_number(&f.disc)).collect();
    let mut release: Vec<u32> = track_discs.to_vec();
    release.sort_unstable();
    release.dedup();
    let folders: Vec<Option<u32>> = files
        .iter()
        .map(|f| disc_of_folder(&f.folder).filter(|d| release.contains(d)))
        .collect();
    // One file without a disc must not turn the discs of the others off
    // (#1061). With one disc in the release there is nothing to mix up.
    let known = |discs: &[Option<u32>]| {
        if release.len() > 1 {
            discs.iter().any(Option::is_some)
        } else {
            !discs.is_empty() && discs.iter().all(Option::is_some)
        }
    };

    // Where the folders say more than the tags do, tags that contradict their
    // own folders are not the ones to trust. A file outside the disc folders
    // has no say in it.
    let each = || tags.iter().zip(&folders);
    let against_folder = each().any(|(tag, dir)| tag.is_none() && dir.is_some())
        && each().any(|(tag, dir)| tag.is_some() && dir.is_some() && tag != dir);

    if known(&tags) && !against_folder {
        let mut named: Vec<u32> = tags.iter().copied().flatten().collect();
        named.sort_unstable();
        named.dedup();
        let every: Vec<usize> = (0..ctx.tracks.len()).collect();
        let none = HashSet::new();
        let consistent = named == release
            && (0..files.len()).filter(|&i| tags[i].is_some()).all(|i| {
                let best = ctx.best(i, &every, &none);
                match best.track {
                    Some(j) if best.score >= CLEAR_TITLE && best.lead >= TITLE_LEAD => {
                        Some(track_discs[j]) == tags[i]
                    }
                    _ => true,
                }
            });
        if consistent {
            let discs = tags.iter().zip(&folders).map(|(tag, dir)| tag.or(*dir));
            return (discs.collect(), DiscSource::Tags);
        }
    }

    if known(&folders) {
        return (folders, DiscSource::Folders);
    }
    (vec![Some(1); files.len()], DiscSource::One)
}

static DISC_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:cd|disc|disk)\s*[-_.#]?\s*(\d{1,2})(?:\D.*)?$").unwrap()
});

/// The disc a folder name like `CD1`, `Disc 2` or `CD 3 - Mixed` names.
fn disc_of_folder(folder: &str) -> Option<u32> {
    DISC_FOLDER
        .captures(folder)
        .and_then(|c| c[1].parse::<u32>().ok())
        .filter(|d| *d > 0)
}

/// The number at the start of a tag value: `"2/3"` -> 2. `None` when empty or
/// not a number.
fn leading_number(value: &str) -> Option<u32> {
    let head = value.split('/').next().unwrap_or("").trim();
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse().ok()
}

static TITLE_PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:cd |audio ?|cd audio )?track[\s\-_/#.]*(?:no\.? ?)?\d*|unknown(?: track| title)?|untitled(?: track)?[\s\-_]*\d*|(?:дорожка|трек|κομμάτι|piste|pista|titel) ?\d+)$",
    )
    .unwrap()
});

/// Whether a title is what a ripper or player writes when it knows nothing:
/// "Track 7", "AudioTrack 04", "Untitled - 2". Only the whole value counts,
/// so "A Track Called Jack" is a title.
pub fn is_placeholder_title(title: &str) -> bool {
    TITLE_PLACEHOLDER.is_match(title.trim())
}

/// The title pairing compares: a placeholder counts as no title.
fn pairing_title(title: &str) -> String {
    if is_placeholder_title(title) {
        String::new()
    } else {
        title.to_string()
    }
}

/// A title with case, punctuation and diacritics removed. Letters and digits
/// of every script are kept, so Cyrillic and Greek compare like Latin.
pub fn normalize(value: &str) -> String {
    value
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Bigram (Dice) similarity of two normalised values, 0 to 1. Empty values
/// share nothing.
pub fn dice(x: &str, y: &str) -> f64 {
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    if x == y {
        return 1.0;
    }
    let x: Vec<char> = x.chars().collect();
    let y: Vec<char> = y.chars().collect();
    let mut grams: std::collections::HashMap<(char, char), u32> = std::collections::HashMap::new();
    for w in x.windows(2) {
        *grams.entry((w[0], w[1])).or_default() += 1;
    }
    let mut shared = 0u32;
    for w in y.windows(2) {
        if let Some(n) = grams.get_mut(&(w[0], w[1])) {
            if *n > 0 {
                *n -= 1;
                shared += 1;
            }
        }
    }
    let total = (x.len().saturating_sub(1)).max(1) + (y.len().saturating_sub(1)).max(1);
    2.0 * f64::from(shared) / total as f64
}

/// Similarity of two raw titles, 0 to 1.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    dice(&normalize(a), &normalize(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_gives_its_track_number() {
        use NameNumber::{Clear, DiscAndTrack, Second, Spaced};
        for (name, number) in [
            ("07 Harbour", Some(Clear(7))),
            ("07_harbour", Some(Clear(7))),
            ("07-Harbour", Some(Clear(7))),
            ("7. Harbour", Some(Clear(7))),
            ("7) Harbour", Some(Clear(7))),
            ("7 - Harbour", Some(Clear(7))),
            ("7 \u{2013} Harbour", Some(Clear(7))),
            ("11-Harbour", Some(Clear(11))),
            ("(07) Harbour", Some(Clear(7))),
            ("(07)_harbour", Some(Clear(7))),
            ("[7] Harbour", Some(Clear(7))),
            ("07 - 1999", Some(Clear(7))),
            ("07 - 7th Heaven", Some(Clear(7))),
            ("11 Harbour", Some(Spaced(11))),
            ("50 Cent - Candy Shop", Some(Spaced(50))),
            ("7 - 99 Harbours", Some(Second(7))),
            ("(05) 99 Harbours", Some(Second(5))),
            ("04 - 4.55 AM", Some(Second(4))),
            ("01 10 Harbour", Some(Second(1))),
            ("01_10_harbour", Some(Second(1))),
            ("1 - 10 - Harbour", Some(Second(1))),
            ("1-03 Harbour", Some(DiscAndTrack)),
            ("1-10 Harbour", Some(DiscAndTrack)),
            ("1.03 Harbour", Some(DiscAndTrack)),
            ("1_03 Harbour", Some(DiscAndTrack)),
            ("01 03 Harbour", Some(DiscAndTrack)),
            ("1 - 03 - Harbour", Some(DiscAndTrack)),
            ("01 03", Some(DiscAndTrack)),
            ("1 - 03", Some(DiscAndTrack)),
            ("1 10 Harbour", None),
            ("Harbour", None),
            ("1999", None),
            ("07", None),
            ("(07)", None),
            ("07 -", None),
            ("101 Harbour", None),
            ("1999 - Harbour", None),
            ("00 - Harbour", None),
            ("CD1-03 Harbour", None),
            ("4ever", None),
            ("7th Heaven", None),
            ("10cc", None),
            ("2+2", None),
        ] {
            assert_eq!(name_number(name), number, "{name}");
        }
    }
}

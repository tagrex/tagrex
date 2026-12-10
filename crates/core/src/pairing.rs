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
//! 1. **Disc.** The disc tags, when every file has one, they name as many
//!    discs as the release has discs with tracks, and no file whose title
//!    clearly fits a track of the whole release sits on another disc.
//!    Otherwise the subfolder (`CD1`, `Disc 2`), otherwise one disc.
//! 2. **Rank.** Files on a disc are ranked by disc tag, then by track number
//!    or vinyl side and number (a double-A side ranks as side B). The rank,
//!    not the raw number, is a file's position.
//! 3. **Length at the same position**, within [`LENGTH_TOLERANCE_SECS`],
//!    unless the title clearly fits another track: then the two disagree.
//! 4. **Title**: equal, or close (a similarity of [`CLOSE_TITLE`] with a lead
//!    of [`TITLE_LEAD`] over the runner-up). A placeholder title such as
//!    "Track 7" counts as no title.
//! 5. **Swap check**: two title pairs whose lengths each fit the other's
//!    track disagree with the lengths, and both wait.
//! 6. **Length at another position**, when exactly one free track fits. On a
//!    vinyl release that pair waits, since vinyl lengths are often far off.
//! 7. **Track number**: the free track at the file's rank. Always waits.
//! 8. Whatever is left stays unpaired.
//!
//! The thresholds were checked by hand against three real libraries (about
//! 450 files with the right track marked for each), where these rules made no
//! silent wrong pair.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

/// Two lengths this close (seconds) are the same recording for pairing.
pub const LENGTH_TOLERANCE_SECS: u64 = 3;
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

/// A file's pair: the index of its track in the release, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub track: usize,
    pub basis: Basis,
    /// The user must keep or undo this pair before it is used.
    pub waits: bool,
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
    pair_by_isrc(files, tracks, &mut pairs);
    let mut discs: Vec<u32> = file_discs.clone();
    discs.sort_unstable();
    discs.dedup();
    for disc in discs {
        let fi: Vec<usize> = (0..files.len())
            .filter(|&i| file_discs[i] == disc)
            .collect();
        let ti: Vec<usize> = (0..tracks.len())
            .filter(|&j| match source {
                DiscSource::One => true,
                _ => track_discs[j] == disc,
            })
            .collect();
        pair_disc(&ctx, &fi, &ti, vinyl, &mut pairs);
    }
    Pairing {
        pairs,
        discs: source,
        vinyl,
    }
}

/// An ISRC names one recording, so a file and a track that share one, and
/// share it with nothing else on either side, are a pair before any other
/// rule looks at them.
fn pair_by_isrc(files: &[PairFile], tracks: &[PairTrack], pairs: &mut [Option<Pair>]) {
    let key = |isrc: &str| -> String {
        isrc.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect()
    };
    let file_keys: Vec<String> = files.iter().map(|f| key(&f.isrc)).collect();
    let track_keys: Vec<String> = tracks.iter().map(|t| key(&t.isrc)).collect();
    for (i, k) in file_keys.iter().enumerate() {
        if k.is_empty() || file_keys.iter().filter(|other| *other == k).count() > 1 {
            continue;
        }
        let mut hits = track_keys.iter().enumerate().filter(|(_, t)| *t == k);
        if let (Some((j, _)), None) = (hits.next(), hits.next()) {
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::Isrc,
                waits: false,
            });
        }
    }
}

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

    fn near(&self, i: usize, j: usize) -> bool {
        match (self.files[i].secs, self.tracks[j].secs) {
            (Some(a), Some(b)) => a.abs_diff(b) <= LENGTH_TOLERANCE_SECS,
            _ => false,
        }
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
    vinyl: bool,
    pairs: &mut [Option<Pair>],
) {
    let rank = ranks(ctx.files, fi);
    let at_rank = |i: usize| rank.get(&i).and_then(|&r| ti.get(r)).copied();
    // Tracks an ISRC already paired are taken; files paired by one are done.
    let mut used: HashSet<usize> = pairs.iter().flatten().map(|p| p.track).collect();
    let none: HashSet<usize> = HashSet::new();

    // Length at the same position, unless the title clearly fits another track.
    for &i in fi {
        if pairs[i].is_some() {
            continue;
        }
        let Some(j) = at_rank(i) else { continue };
        if used.contains(&j) || !ctx.near(i, j) {
            continue;
        }
        let own = ctx.sim(i, j);
        let best = ctx.best(i, ti, &none);
        let basis = match best.track {
            Some(other) if other != j && best.close() && best.score - own >= TITLE_LEAD => {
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
        });
        used.insert(j);
    }

    // Title: equal, or close with a lead.
    for &i in fi {
        if pairs[i].is_some() {
            continue;
        }
        let best = ctx.best(i, ti, &used);
        if let (Some(j), true) = (best.track, best.close()) {
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::Title {
                    close: best.score != 1.0,
                    moved: at_rank(i) != Some(j),
                },
                waits: false,
            });
            used.insert(j);
        }
    }

    // Swap check: two title pairs whose lengths fit each other's track.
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
            if ctx.tracks[ja].secs.is_none() || ctx.tracks[jb].secs.is_none() || ctx.near(a, ja) {
                continue;
            }
            if ctx.near(a, jb) && ctx.near(b, ja) {
                swaps.push((a, b));
            }
        }
    }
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
            });
        }
    }

    // Length at another position, only when exactly one free track fits.
    for &i in fi {
        if pairs[i].is_some() {
            continue;
        }
        let mut fits = ti
            .iter()
            .copied()
            .filter(|&j| !used.contains(&j) && ctx.near(i, j));
        if let (Some(j), None) = (fits.next(), fits.next()) {
            pairs[i] = Some(Pair {
                track: j,
                basis: Basis::LengthMoved,
                waits: vinyl,
            });
            used.insert(j);
        }
    }

    // Track number: the free track at the file's rank. Always waits.
    for &i in fi {
        if pairs[i].is_some() {
            continue;
        }
        let Some(j) = at_rank(i) else { continue };
        if used.contains(&j) {
            continue;
        }
        pairs[i] = Some(Pair {
            track: j,
            basis: Basis::Number,
            waits: true,
        });
        used.insert(j);
    }
}

/// Each file's place on its disc: files with a usable number first, by disc
/// tag, side and number (ties keep the given order), then the rest in the
/// given order.
fn ranks(files: &[PairFile], fi: &[usize]) -> std::collections::HashMap<usize, usize> {
    let mut keyed: Vec<((u32, u32, u32), usize)> = fi
        .iter()
        .filter_map(|&i| rank_key(&files[i]).map(|key| (key, i)))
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

/// The disc of each file and where it came from.
fn file_discs(ctx: &Context<'_>, track_discs: &[u32]) -> (Vec<u32>, DiscSource) {
    let files = ctx.files;
    let tags: Vec<Option<u32>> = files.iter().map(|f| leading_number(&f.disc)).collect();
    let mut release: Vec<u32> = track_discs.to_vec();
    release.sort_unstable();
    release.dedup();

    if tags.iter().all(Option::is_some) && !files.is_empty() {
        let tags: Vec<u32> = tags.into_iter().flatten().collect();
        let mut named = tags.clone();
        named.sort_unstable();
        named.dedup();
        let every: Vec<usize> = (0..ctx.tracks.len()).collect();
        let none = HashSet::new();
        let consistent = named.len() == release.len()
            && (0..files.len()).all(|i| {
                let best = ctx.best(i, &every, &none);
                match best.track {
                    Some(j) if best.score >= CLEAR_TITLE && best.lead >= TITLE_LEAD => {
                        track_discs[j] == tags[i]
                    }
                    _ => true,
                }
            });
        if consistent {
            return (tags, DiscSource::Tags);
        }
    }

    let folders: Vec<Option<u32>> = files.iter().map(|f| disc_of_folder(&f.folder)).collect();
    if !files.is_empty()
        && folders
            .iter()
            .all(|d| d.is_some_and(|d| release.contains(&d)))
    {
        return (folders.into_iter().flatten().collect(), DiscSource::Folders);
    }
    (vec![1; files.len()], DiscSource::One)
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

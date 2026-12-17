//! Lyrics in files next to the audio (#1036): finding the `.lrc` or `.txt` of
//! a track, and turning an LRC file into plain text.
//!
//! The `LYRICS` field holds unsynchronised lyrics, so the timestamps of an LRC
//! file are taken out rather than written into the tag as text. What is left is
//! read the way a player shows it: a line with several timestamps is sung
//! several times, so it appears once for each.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use unicode_normalization::UnicodeNormalization;

/// The files next to a track that can hold its lyrics, the preferred one first:
/// an `.lrc` is always lyrics, a `.txt` can be anything.
const EXTENSIONS: [&str; 2] = ["lrc", "txt"];

/// A file larger than this is no lyrics (a log, a book): it is not read.
const MAX_BYTES: u64 = 1024 * 1024;

/// A line timestamp with the white space around it: `[01:02]`, `[01:02.3]`,
/// `[01:02.34]`, `[01:02.345]`, `[01:02:34]`.
static LINE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").expect("a valid pattern")
});

/// A timestamp inside a line: `<01:02.34>` of the enhanced format, and the same
/// in square brackets, which some files use for words and for the end of a line.
static WORD_TIME: LazyLock<Regex> = LazyLock::new(|| {
    let time = r"\d{1,3}:\d{1,2}(?:[.:]\d{1,3})?";
    Regex::new(&format!(r"\s*(?:<{time}>|\[{time}\])\s*")).expect("a valid pattern")
});

/// A line that holds an ID tag. The names are listed, because a line like
/// `[Chorus: Both]` has the same shape and is part of the lyrics.
static ID_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*\[(?:ar|ti|al|au|lr|by|re|ve|tool|offset|length|la|id|#)\s*:.*\]\s*$")
        .expect("a valid pattern")
});

/// Lyrics read from the file next to a track.
pub(crate) struct FoundLyrics {
    pub text: String,
    /// Whether the file had timestamps that are not in `text`.
    pub times_removed: bool,
    /// Whether a file that comes before this one was not read, so `text` may
    /// not be the lyrics the user meant.
    pub passed_unread: bool,
}

/// What the files next to a track came to.
pub(crate) enum Lyrics {
    Found(FoundLyrics),
    /// No file, or only files without text.
    Missing,
    /// No text, and a file that was not read: over [`MAX_BYTES`], or the system
    /// refused it.
    Unread,
}

/// The lyrics files of the folders one preview has looked in, listed once per
/// folder.
#[derive(Default)]
pub(crate) struct LyricsFiles {
    /// Per folder, the files with one of [`EXTENSIONS`] by their stem in
    /// [`one_spelling`], each with its place in that list.
    folders: HashMap<PathBuf, HashMap<String, Vec<(usize, PathBuf)>>>,
}

impl LyricsFiles {
    /// The lyrics next to `track`: the first of its `.lrc` and `.txt` that has
    /// text in it.
    pub(crate) fn read_for(&mut self, track: &Path) -> Lyrics {
        let (Some(folder), Some(stem)) = (track.parent(), track.file_stem()) else {
            return Lyrics::Missing;
        };
        let files = self
            .folders
            .entry(folder.to_path_buf())
            .or_insert_with(|| list(folder));
        let mut found: Vec<&(usize, PathBuf)> = files
            .get(&one_spelling(stem))
            .map(|found| found.iter().collect())
            .unwrap_or_default();
        // A file spelled as the track is comes before one that only reads alike.
        found.sort_by_key(|(kind, path)| (*kind, path.file_stem() != Some(stem)));
        let mut unread = false;
        for (kind, path) in found {
            match read(path, EXTENSIONS[*kind] == "lrc") {
                Lyrics::Found(lyrics) => {
                    return Lyrics::Found(FoundLyrics {
                        passed_unread: unread,
                        ..lyrics
                    })
                }
                Lyrics::Unread => unread = true,
                Lyrics::Missing => {}
            }
        }
        if unread {
            Lyrics::Unread
        } else {
            Lyrics::Missing
        }
    }
}

/// A file name in one Unicode spelling: `ö` can be one character or an `o` with
/// a mark, and a Mac takes the two for one name.
pub(crate) fn one_spelling(name: &OsStr) -> String {
    name.to_string_lossy().nfc().collect()
}

fn list(folder: &Path) -> HashMap<String, Vec<(usize, PathBuf)>> {
    let mut files: HashMap<String, Vec<(usize, PathBuf)>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return files;
    };
    for entry in entries.flatten() {
        let path = folder.join(entry.file_name());
        let kind = path.extension().and_then(OsStr::to_str).and_then(|ext| {
            EXTENSIONS
                .iter()
                .position(|known| known.eq_ignore_ascii_case(ext))
        });
        if let (Some(kind), Some(stem)) = (kind, path.file_stem()) {
            files
                .entry(one_spelling(stem))
                .or_default()
                .push((kind, path));
        }
    }
    for found in files.values_mut() {
        found.sort();
    }
    files
}

fn read(path: &Path, lrc: bool) -> Lyrics {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        // A link to nothing.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Lyrics::Missing,
        Err(_) => return Lyrics::Unread,
    };
    if !metadata.is_file() {
        return Lyrics::Missing;
    }
    if metadata.len() > MAX_BYTES {
        return Lyrics::Unread;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Lyrics::Unread;
    };
    let text = with_line_feeds(&tagrex_core::model::decode_text_file(&bytes));
    let (text, times_removed) = if lrc {
        plain_text(&text)
    } else {
        (text, false)
    };
    let text = without_outer_blank_lines(&text);
    if text.is_empty() {
        return Lyrics::Missing;
    }
    Lyrics::Found(FoundLyrics {
        text,
        times_removed,
        passed_unread: false,
    })
}

/// `text` with every line break, `\r\n` and a lone `\r` included, as `\n`.
pub(crate) fn with_line_feeds(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn without_outer_blank_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let has_text = |line: &&str| !line.trim().is_empty();
    match (
        lines.iter().position(has_text),
        lines.iter().rposition(has_text),
    ) {
        (Some(first), Some(last)) => lines[first..=last].join("\n"),
        _ => String::new(),
    }
}

/// The text of an LRC file without its timestamps and ID tags, and whether it
/// had any timestamps.
fn plain_text(lrc: &str) -> (String, bool) {
    let mut lines: Vec<(u64, String)> = Vec::new();
    let mut timed = false;
    let mut repeated = false;
    // Where a line without a time belongs: after the line before it, the first
    // time that one is sung.
    let mut after = 0;
    // Without the empty end of the file, which has no time either and would be
    // sorted into the song.
    for line in without_outer_blank_lines(lrc).split('\n') {
        if ID_TAG.is_match(line) {
            continue;
        }
        let mut rest = line;
        let mut times = Vec::new();
        while let Some(found) = LINE_TIME.captures(rest) {
            times.push(milliseconds(&found));
            rest = &rest[found[0].len()..];
        }
        timed |= !times.is_empty();
        if !times.is_empty() && ID_TAG.is_match(rest) {
            continue;
        }
        let words = WORD_TIME.replace_all(rest, |found: &Captures| {
            // Between two words the space stays, inside one there is none.
            if found[0].contains(char::is_whitespace) {
                " "
            } else {
                ""
            }
        });
        timed |= WORD_TIME.is_match(rest);
        repeated |= times.len() > 1;
        if times.is_empty() && !WORD_TIME.is_match(rest) {
            lines.push((after, rest.to_string()));
            continue;
        }
        let text = words.trim();
        match times.iter().min() {
            Some(first) => after = *first,
            None => lines.push((after, text.to_string())),
        }
        for time in times {
            lines.push((time, text.to_string()));
        }
    }
    // Only a file that writes a repeated line once needs the order of the
    // times; any other is already in the order it is sung.
    if repeated {
        lines.sort_by_key(|(time, _)| *time);
    }
    let text = lines
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n");
    (text, timed)
}

fn milliseconds(time: &Captures) -> u64 {
    let number = |at: usize| {
        time.get(at)
            .and_then(|part| part.as_str().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let digits = time.get(3).map_or(0, |part| part.as_str().len());
    let fraction = number(3) * [1, 100, 10, 1][digits];
    (number(1) * 60 + number(2)) * 1000 + fraction
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_lrc_file_is_read_without_its_times_and_id_tags() {
        let (text, timed) = plain_text(
            "[ar:Someone]\n[Ti: A song]\n[offset:+250]\n[00:01.00]One\n[00:02.5] Two\n[00:03]\n\
             [00:04:10]Three\n[Chorus: Both]\n[00:05.123]Four",
        );
        assert!(timed);
        assert_eq!(text, "One\nTwo\n\nThree\n[Chorus: Both]\nFour");
    }

    #[test]
    fn a_line_with_several_times_is_sung_at_each_of_them() {
        let (text, _) = plain_text("[00:10.00][00:30.00]Chorus\n[00:05.00]One\n[00:20.00]Two\n\n");
        assert_eq!(text, "One\nChorus\nTwo\nChorus");
    }

    #[test]
    fn a_line_without_a_time_stays_after_the_line_before_it() {
        let (text, _) =
            plain_text("[00:05.00]One\n\n[00:10.00][00:30.00]Chorus\n\n[00:20.00]Two\n");
        assert_eq!(text, "One\n\nChorus\n\nTwo\nChorus");
        let (text, _) = plain_text(
            "[00:05.00]One\n[Chorus]\n[00:30.00][00:10.00]Refrain\n[Verse 2]\n[00:20.00]Two",
        );
        assert_eq!(text, "One\n[Chorus]\nRefrain\n[Verse 2]\nTwo\nRefrain");
    }

    #[test]
    fn times_in_brackets_inside_a_line_are_removed_too() {
        let (text, timed) = plain_text(
            "[00:00.00][ar:Someone]\n[00:10.00]One[00:12.00]\n[00:13.00]One [00:13.50]two\n\
             Three [x2] [4 times]",
        );
        assert!(timed);
        assert_eq!(text, "One\nOne two\nThree [x2] [4 times]");
    }

    #[test]
    fn a_file_without_repeats_keeps_its_own_order() {
        let (text, _) = plain_text("[00:20.00]One\n[00:10.00]Two");
        assert_eq!(text, "One\nTwo");
    }

    #[test]
    fn word_times_leave_the_words_as_they_were() {
        let (text, timed) =
            plain_text("[00:01.00] <00:01.00> Hel<00:01.20>lo <00:01.50> world\n<00:02.00>x");
        assert!(timed);
        assert_eq!(text, "Hello world\nx");
    }

    #[test]
    fn an_lrc_file_without_times_is_plain_text() {
        assert_eq!(
            plain_text("  One\n[Verse]\nTwo"),
            ("  One\n[Verse]\nTwo".to_string(), false)
        );
    }
}

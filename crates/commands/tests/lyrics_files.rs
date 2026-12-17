//! #1036: lyrics read from `.lrc` and `.txt` files next to the audio, and
//! written to `.txt` files.
//!
//! Each test names the criterion of the issue it covers (`c1` to `c12`). What
//! the app did is read from the disk: the lyrics of a written file by the
//! fixture of the core tests, which does not use the app, and the whole tree
//! of the library before and after an export.
//!
//! The legacy code page is process-wide, so the libraries of this binary take
//! turns (`lyrics_harness`).

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use lyrics_fixture::*;
use lyrics_harness::*;
use tagrex_commands::{builtin_action_groups, LyricsExportDto, PlanDto};
use tagrex_core::model::{TagEngine, TagField};

const NO_FILE: &str = "plan.noLyricsFile";
const TIMES_REMOVED: &str = "plan.lyricsTimesRemoved";

fn import(library: &Library, paths: &[PathBuf]) -> PlanDto {
    let before = library.tree();
    let plan = library.app.preview_import_lyrics(paths).unwrap();
    assert_eq!(
        plan.message.as_ref().map(|message| message.code.as_str()),
        Some("plan.importLyrics")
    );
    assert!(
        differing(&before, &library.tree()).is_empty(),
        "the preview wrote to the library"
    );
    // The import is about the lyrics: no rename, no cover, no other field.
    for change in &plan.changes {
        assert_eq!(change.rename_to, None);
        assert_eq!(change.cover_change, None);
        assert!(change.block_changes.is_empty());
        let fields: Vec<&str> = change
            .tag_changes
            .iter()
            .map(|edit| edit.field.as_str())
            .collect();
        assert_eq!(fields, [LYRICS], "{}", change.path);
    }
    plan
}

/// The text the import stages for a new audio file with one file next to it,
/// and the plan. `name` is the name of that file; the audio has its stem.
fn import_one(library: &Library, name: &str, bytes: &[u8]) -> (Option<String>, PlanDto) {
    let audio = Path::new(name).with_extension("flac");
    let path = library.song(&audio.to_string_lossy(), None);
    library.file(name, bytes);
    let plan = import(library, std::slice::from_ref(&path));
    (proposed(&plan, &path, LYRICS), plan)
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

fn keys(paths: &[&PathBuf]) -> Vec<String> {
    sorted(paths.iter().map(|path| key(path)).collect())
}

/// `preset` from the presets that ship with the app.
fn shipped(preset: &str) -> tagrex_commands::ActionGroupDto {
    builtin_action_groups()
        .into_iter()
        .find(|group| group.name == preset)
        .unwrap()
}

// ---------------------------------------------------------------------------
// Criterion 1: which file is read
// ---------------------------------------------------------------------------

#[test]
fn c1_the_text_lands_in_every_format_and_undo_and_redo_work() {
    let mut library = Library::open("formats");
    let text = "Первая строка\n\nSecond line, ünïcode";
    // Half of the files have lyrics of their own, half have none; half get
    // their text from an `.lrc` file, half from a `.txt` file.
    let files: Vec<PathBuf> = ALL
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let old = (index % 2 == 0).then_some("Old line\r\n\r\nSecond");
            let path = library.song(&format!("{kind:?}.{}", kind.extension()), old);
            if index % 4 < 2 {
                library.file(
                    &format!("{kind:?}.lrc"),
                    "[00:01.00]Первая строка\r\n[00:02.00]\r\n[00:03.00]Second line, ünïcode\r\n"
                        .as_bytes(),
                );
            } else {
                library.file(&format!("{kind:?}.txt"), text.as_bytes());
            }
            path
        })
        .collect();
    let shown_before: Vec<Option<String>> = files.iter().map(|path| shown(path)).collect();
    let said_before: Vec<Vec<String>> = files.iter().map(|path| in_file(path)).collect();

    let plan = import(&library, &files);
    assert_eq!(plan.changes.len(), files.len());
    assert_eq!(notes(&plan).get(NO_FILE), None);
    let batch = library.apply(&plan);
    let check_applied = |at: &str| {
        for path in &files {
            let at = format!("{at}: {}", path.display());
            assert_eq!(in_file(path), [text], "{at}");
            assert_eq!(shown(path).as_deref(), Some(text), "{at}");
            assert_eq!(
                field(path, &TagField::Title).as_deref(),
                Some("Seed Title"),
                "{at}"
            );
        }
    };
    check_applied("applied");

    // In a new session, with only the journal on disk.
    library.restart();
    library.app.undo(batch.id).unwrap();
    for ((path, shown_before), said_before) in files.iter().zip(&shown_before).zip(&said_before) {
        assert_eq!(&shown(path), shown_before, "{}", path.display());
        assert_eq!(&in_file(path), said_before, "{}", path.display());
    }
    library.app.redo_with(&mut |_| {}).unwrap().unwrap();
    check_applied("redone");
}

#[test]
fn c1_the_case_of_the_extension_does_not_matter() {
    let library = Library::open("extension-case");
    for (index, ext) in ["lrc", "LRC", "Lrc", "txt", "TXT", "tXt"]
        .iter()
        .enumerate()
    {
        let (text, _) = import_one(&library, &format!("Song {index}.{ext}"), b"Some words");
        assert_eq!(text.as_deref(), Some("Some words"), ".{ext}");
    }
}

/// The name is everything before the last dot, in any script.
#[test]
fn c1_names_with_dots_and_names_in_other_scripts_find_their_file() {
    let library = Library::open("names");
    for (index, stem) in [
        "01. Song",
        "Vol. 2",
        "a.b.c",
        "Song.flac",
        "Песня о друге",
        "映画 🎵",
        "100% [live] (2)",
    ]
    .iter()
    .enumerate()
    {
        let path = library.song(&format!("{index}/{stem}.flac"), None);
        library.file(&format!("{index}/{stem}.txt"), stem.as_bytes());
        // What a cut at the first dot would find.
        let cut = stem.split('.').next().unwrap();
        if cut != *stem {
            library.file(&format!("{index}/{cut}.lrc"), b"wrong");
        }
        let plan = import(&library, std::slice::from_ref(&path));
        assert_eq!(
            proposed(&plan, &path, LYRICS).as_deref(),
            Some(*stem),
            "{stem}"
        );
    }
}

#[test]
fn c1_only_a_file_with_the_same_name_in_the_same_folder_is_read() {
    let library = Library::open("same-folder");
    let path = library.song("Album/Song.flac", Some("Own lyrics"));
    for name in [
        "Song.txt",
        "Album/Lyrics/Song.txt",
        "Album/Song 2.txt",
        "Album/Song.flac.txt",
        "Album/Son.lrc",
        "Album/Song.txt.bak",
        "Album/Song.text",
        "Album/Song",
        "Album/lyrics.txt",
    ] {
        library.file(name, b"wrong");
    }
    let plan = import(&library, std::slice::from_ref(&path));
    assert_eq!(plan.changes, []);
    assert_eq!(notes(&plan)[NO_FILE], Some(1));
}

#[test]
fn c1_only_the_selected_files_are_planned() {
    let library = Library::open("selection");
    let selected = library.song("One.flac", None);
    library.file("One.txt", b"one");
    library.song("Two.flac", None);
    library.file("Two.txt", b"two");
    let plan = import(&library, std::slice::from_ref(&selected));
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(proposed(&plan, &selected, LYRICS).as_deref(), Some("one"));
}

/// `Song.flac` and `Song.mp3` both have `Song.txt` as the file of their name.
#[test]
fn c1_two_audio_files_with_one_name_both_get_the_text() {
    let library = Library::open("import-shared");
    let files = [
        library.song("Song.flac", None),
        library.song("Song.mp3", Some("Old")),
    ];
    library.file("Song.txt", b"Shared words");
    let plan = import(&library, &files);
    for path in &files {
        assert_eq!(
            proposed(&plan, path, LYRICS).as_deref(),
            Some("Shared words")
        );
    }
}

// ---------------------------------------------------------------------------
// Criterion 2: both files
// ---------------------------------------------------------------------------

#[test]
fn c2_the_lrc_file_wins_over_the_txt_file() {
    let library = Library::open("both");
    let path = library.song("Song.flac", None);
    library.file("Song.txt", b"from txt");
    library.file("Song.LRC", b"[00:01.00]from lrc");
    let plan = import(&library, std::slice::from_ref(&path));
    assert_eq!(proposed(&plan, &path, LYRICS).as_deref(), Some("from lrc"));
}

#[test]
fn c2_an_lrc_file_without_text_gives_way_to_the_txt_file() {
    let library = Library::open("both-empty-lrc");
    let cases: [(&str, &[u8]); 6] = [
        ("empty", b""),
        ("line breaks", b"\r\n\r\n"),
        ("spaces", b"   \n\t\n"),
        ("only a byte order mark", b"\xEF\xBB\xBF"),
        ("only ID tags", b"[ar:Someone]\n[ti:Song]\n[offset:+100]\n"),
        ("only timestamps", b"[00:01.00]\n[00:02.00]\n"),
    ];
    for (what, lrc) in cases {
        let path = library.song(&format!("{what}.flac"), None);
        library.file(&format!("{what}.lrc"), lrc);
        library.file(&format!("{what}.txt"), b"from txt");
        let plan = import(&library, std::slice::from_ref(&path));
        assert_eq!(
            proposed(&plan, &path, LYRICS).as_deref(),
            Some("from txt"),
            "{what}"
        );
        // The text that is staged never had a timestamp.
        assert!(notes(&plan).is_empty(), "{what}: {:?}", plan.notes);
    }
}

/// A folder or a dead link with the name of the `.lrc` file is no file to read.
#[test]
fn c2_a_folder_or_a_dead_link_named_like_the_lrc_file_gives_way_to_the_txt_file() {
    let library = Library::open("both-not-a-file");
    let folder = library.song("Folder.flac", None);
    std::fs::create_dir(library.dir.join("Folder.lrc")).unwrap();
    library.file("Folder.txt", b"from txt");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut files = vec![folder];
    #[cfg(unix)]
    {
        files.push(library.song("Link.flac", None));
        std::os::unix::fs::symlink(
            library.dir.join("missing.lrc"),
            library.dir.join("Link.lrc"),
        )
        .unwrap();
        library.file("Link.txt", b"from txt");
    }
    let plan = import(&library, &files);
    for path in &files {
        assert_eq!(
            proposed(&plan, path, LYRICS).as_deref(),
            Some("from txt"),
            "{}",
            path.display()
        );
    }
}

// ---------------------------------------------------------------------------
// Criterion 3: files without lyrics next to them
// ---------------------------------------------------------------------------

#[test]
fn c3_files_without_a_text_are_left_out_counted_and_never_cleared() {
    let mut library = Library::open("nothing-to-read");
    let mut files = vec![library.song("No file.flac", Some("Own lyrics"))];
    let cases: [(&str, &[u8]); 8] = [
        ("a.txt", b""),
        ("b.lrc", b""),
        ("c.txt", b"\n\r\n\n"),
        ("d.txt", b" \t \n  "),
        ("e.txt", b"\xEF\xBB\xBF"),
        ("f.txt", b"\xFF\xFE"),
        ("g.lrc", b"[ar:Someone]\n[ti:Song]\n"),
        ("h.lrc", b"[00:01.00]\n[00:02.50]\n"),
    ];
    for (name, bytes) in cases {
        let audio = Path::new(name).with_extension("mp3");
        files.push(library.song(&audio.to_string_lossy(), Some("Own lyrics")));
        library.file(name, bytes);
    }
    // Both files there, and no text in either.
    files.push(library.song("i.flac", Some("Own lyrics")));
    library.file("i.lrc", b"");
    library.file("i.txt", b"");
    let left_out = files.len() as u64;
    let with_text = library.song("With text.flac", Some("Own lyrics"));
    library.file("With text.txt", b"New lyrics");
    files.push(with_text.clone());

    let plan = import(&library, &files);
    assert_eq!(
        plan.changes
            .iter()
            .map(|change| change.path.clone())
            .collect::<Vec<_>>(),
        [key(&with_text)]
    );
    assert_eq!(notes(&plan)[NO_FILE], Some(left_out));
    assert_eq!(notes(&plan).get(TIMES_REMOVED), None);
    library.apply(&plan);
    for path in &files {
        let expected = if *path == with_text {
            "New lyrics"
        } else {
            "Own lyrics"
        };
        assert_eq!(in_file(path), [expected], "{}", path.display());
    }
}

#[test]
fn c3_there_is_no_note_when_every_file_has_its_text() {
    let library = Library::open("no-note");
    let (text, plan) = import_one(&library, "Song.txt", b"Words");
    assert_eq!(text.as_deref(), Some("Words"));
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
}

// ---------------------------------------------------------------------------
// Criterion 4: an `.lrc` file as plain text
// ---------------------------------------------------------------------------

#[test]
fn c4_every_form_of_a_line_timestamp_is_removed() {
    let library = Library::open("timestamps");
    for (index, time) in [
        "[00:12]",
        "[00:12.3]",
        "[00:12.34]",
        "[00:12.345]",
        "[00:12:34]",
        "[59:59.99]",
    ]
    .iter()
    .enumerate()
    {
        let (text, plan) = import_one(
            &library,
            &format!("{index}.lrc"),
            format!("{time}One line\n{time}Another: 10:30").as_bytes(),
        );
        assert_eq!(text.as_deref(), Some("One line\nAnother: 10:30"), "{time}");
        assert_eq!(notes(&plan)[TIMES_REMOVED], Some(1), "{time}");
    }
}

#[test]
fn c4_word_timestamps_are_removed_and_other_angle_brackets_stay() {
    let library = Library::open("word-times");
    let (text, plan) = import_one(
        &library,
        "Song.lrc",
        b"[00:01.00]<00:01.00>I <00:01.50><3 <00:02.00>you<00:02.50>\n[00:03.00]<i>Softly</i>",
    );
    assert_eq!(text.as_deref(), Some("I <3 you\n<i>Softly</i>"));
    assert_eq!(notes(&plan)[TIMES_REMOVED], Some(1));
}

#[test]
fn c4_lines_with_an_id_tag_are_removed_in_any_case() {
    let library = Library::open("id-tags");
    for name in [
        "ar", "ti", "al", "au", "lr", "by", "re", "ve", "tool", "offset", "length", "la", "id", "#",
    ] {
        let capitalized = name[..1].to_uppercase() + &name[1..];
        for (index, spelled) in [name.to_string(), name.to_uppercase(), capitalized]
            .iter()
            .enumerate()
        {
            let lrc = format!(
                "[{spelled}:a value]\n[00:01.00]First\n[{spelled}: 12:30]\n[00:02.00]Second\n[{spelled}:]\n"
            );
            let safe = name.replace('#', "hash");
            let (text, _) = import_one(&library, &format!("{safe} {index}.lrc"), lrc.as_bytes());
            assert_eq!(text.as_deref(), Some("First\nSecond"), "[{spelled}:]");
        }
    }
}

/// The whole line goes, also when the value has brackets of its own.
#[test]
fn c4_an_id_tag_with_brackets_in_its_value_is_removed_whole() {
    let library = Library::open("id-tag-brackets");
    let (text, _) = import_one(
        &library,
        "Song.lrc",
        b"[ti:Song [Live]]\n[al:Best Of [Disc 1] [Remaster]]\n[00:01.00]First",
    );
    assert_eq!(text.as_deref(), Some("First"));
}

#[test]
fn c4_other_text_in_brackets_stays() {
    let library = Library::open("brackets");
    let kept = [
        "[Chorus]",
        "[Chorus: Both]",
        "[Verse 1]",
        "[x2]",
        "[La la la]",
        // Each starts with the name of an ID tag, and is another word.
        "[Arr: Strings]",
        "[All: Hey]",
        "[Bye: Anna]",
        "[Artist: Someone]",
        "[Lane: 3]",
        "Hey [ar] you",
        "(00:12) not a time",
        "[12:30 at night]",
    ];
    let plain = kept.join("\n");
    let (text, plan) = import_one(&library, "Plain.lrc", plain.as_bytes());
    assert_eq!(text.as_deref(), Some(plain.as_str()));
    assert_eq!(notes(&plan).get(TIMES_REMOVED), None, "no time was there");

    // And after a timestamp.
    let timed: Vec<String> = kept
        .iter()
        .enumerate()
        .map(|(index, line)| format!("[00:{index:02}.00]{line}"))
        .collect();
    let (text, _) = import_one(&library, "Timed.lrc", timed.join("\n").as_bytes());
    assert_eq!(text.as_deref(), Some(plain.as_str()));
}

#[test]
fn c4_a_line_with_several_times_is_repeated_in_the_order_of_the_times() {
    let library = Library::open("repeats");
    let (text, plan) = import_one(
        &library,
        "Song.lrc",
        b"[ti:Song]\n\
          [00:01.00]First verse\n\
          [00:50.00][00:20.00][01:20.00]Chorus\n\
          [00:21.00][00:51.00][01:21.00]Chorus, line two\n\
          [00:30.00]Second verse\n\
          [01:00.00]Third verse\n",
    );
    assert_eq!(
        text.as_deref(),
        Some(
            "First verse\n\
             Chorus\nChorus, line two\n\
             Second verse\n\
             Chorus\nChorus, line two\n\
             Third verse\n\
             Chorus\nChorus, line two"
        )
    );
    assert_eq!(notes(&plan)[TIMES_REMOVED], Some(1), "files, not lines");
}

/// `.5` is half a second and `.45` is less, whatever the number of digits, and
/// the hundredths after a colon are hundredths too.
#[test]
fn c4_times_with_a_different_number_of_digits_sort_by_their_value() {
    let library = Library::open("digits");
    let (text, _) = import_one(
        &library,
        "Song.lrc",
        b"[00:10.5]four\n\
          [00:10.45]three\n\
          [00:10.050]two\n\
          [00:10]one\n\
          [00:10:75]five\n\
          [00:10.800][00:09.99]both ends\n",
    );
    assert_eq!(
        text.as_deref(),
        Some("both ends\none\ntwo\nthree\nfour\nfive\nboth ends")
    );
}

/// A line and its translation often have one time. They keep their order.
#[test]
fn c4_lines_with_the_same_time_keep_the_order_of_the_file() {
    let library = Library::open("equal-times");
    let (text, _) = import_one(
        &library,
        "Song.lrc",
        "[00:30.00][00:10.00]Zwei\n[00:10.00][00:30.00]Two\n[00:20.00]Break\n".as_bytes(),
    );
    assert_eq!(text.as_deref(), Some("Zwei\nTwo\nBreak\nZwei\nTwo"));
}

/// The issue does not say where a line without a time goes once the others are
/// sorted, but it is text of the song and cannot get lost.
#[test]
fn c4_a_line_without_a_time_is_not_lost_among_repeated_lines() {
    let library = Library::open("untimed");
    let (text, _) = import_one(
        &library,
        "Song.lrc",
        b"[00:30.00][00:10.00]Chorus\nno time here\n[00:20.00]Verse\n",
    );
    let text = text.unwrap();
    let mut lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    lines.sort();
    assert_eq!(lines, ["Chorus", "Chorus", "Verse", "no time here"]);
}

#[test]
fn c4_a_time_without_text_is_an_empty_line() {
    let library = Library::open("empty-timed");
    let (text, _) = import_one(
        &library,
        "Song.lrc",
        b"[00:00.00]\n[00:01.00]First\n[00:02.00]\n[00:03.00]Second\n[00:04.00]\n[00:05.00]\n[00:06.00]Third\n[00:07.00]\n",
    );
    assert_eq!(text.as_deref(), Some("First\n\nSecond\n\n\nThird"));
}

#[test]
fn c4_the_note_counts_the_files_that_had_times() {
    let library = Library::open("times-note");
    let mut files = Vec::new();
    for (name, text) in [
        ("line.lrc", "[00:01.00]a"),
        ("word.lrc", "<00:01.00>a"),
        ("plain.lrc", "a"),
        ("tags only.lrc", "[ar:Someone]\na"),
        ("text.txt", "[00:01.00]a"),
    ] {
        let audio = Path::new(name).with_extension("flac");
        files.push(library.song(&audio.to_string_lossy(), None));
        library.file(name, text.as_bytes());
    }
    let plan = import(&library, &files);
    assert_eq!(plan.changes.len(), files.len());
    assert_eq!(notes(&plan)[TIMES_REMOVED], Some(2));
    assert_eq!(notes(&plan).get(NO_FILE), None);
}

// ---------------------------------------------------------------------------
// Criterion 5: a `.txt` file as it is
// ---------------------------------------------------------------------------

#[test]
fn c5_a_txt_file_is_staged_as_it_is() {
    let mut library = Library::open("txt");
    // What an `.lrc` file would lose, and white space at the ends of lines,
    // the first and the last one included.
    let text = "  [ar:Someone]\n[00:12.00]Line <00:12.50>word\n\n\tTabbed  \n[Chorus]\nlast  ";
    let (staged, plan) = import_one(&library, "Song.txt", text.as_bytes());
    assert_eq!(staged.as_deref(), Some(text));
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
    library.apply(&plan);
    assert_eq!(in_file(&library.dir.join("Song.flac")), [text]);
}

// ---------------------------------------------------------------------------
// Criterion 6: the encoding
// ---------------------------------------------------------------------------

fn utf16_be(text: &str) -> Vec<u8> {
    [0xFE, 0xFF]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
        .collect()
}

#[test]
fn c6_utf8_and_utf16_files_are_read_with_their_byte_order_mark_left_out() {
    let library = Library::open("unicode");
    let text = "Привет, мир\r\nün 映画 🎵";
    let lrc = "[ar:Кто-то]\r\n[00:01.00]Привет, мир\r\n[00:02.00]ün 映画 🎵\r\n";
    for (index, (what, encode)) in [
        (
            "UTF-8",
            (|t: &str| t.as_bytes().to_vec()) as fn(&str) -> Vec<u8>,
        ),
        ("UTF-8 with a mark", |t| {
            [b"\xEF\xBB\xBF", t.as_bytes()].concat()
        }),
        ("UTF-16 LE", utf16),
        ("UTF-16 BE", utf16_be),
    ]
    .into_iter()
    .enumerate()
    {
        for (ext, source) in [("txt", text), ("lrc", lrc)] {
            let (staged, _) =
                import_one(&library, &format!("{index} {ext}.{ext}"), &encode(source));
            assert_eq!(
                staged.as_deref(),
                Some("Привет, мир\nün 映画 🎵"),
                "{what}, .{ext}"
            );
        }
    }
}

#[test]
fn c6_other_bytes_are_read_in_the_code_page_of_the_settings() {
    let mut library = Library::open_in_code_page("cp1251", "windows-1251");
    let (staged, _) = import_one(&library, "text.txt", &cp1251("Привет,\r\nмир"));
    assert_eq!(staged.as_deref(), Some("Привет,\nмир"));
    let (staged, plan) = import_one(
        &library,
        "timed.lrc",
        &cp1251("[ar:Кто-то]\r\n[00:01.00]Привет,\r\n[00:02.00]мир\r\n"),
    );
    assert_eq!(staged.as_deref(), Some("Привет,\nмир"));
    // Valid UTF-8 is UTF-8, whatever the setting says.
    let (staged, _) = import_one(&library, "utf8.txt", "Привет, é".as_bytes());
    assert_eq!(staged.as_deref(), Some("Привет, é"));

    // What is written is Unicode: it reads the same without the setting.
    library.apply(&plan);
    tagrex_core::model::set_legacy_code_page("");
    let path = library.dir.join("timed.flac");
    assert_eq!(in_file(&path), ["Привет,\nмир"]);
}

#[test]
fn c6_a_code_page_with_two_byte_characters_works_too() {
    let library = Library::open_in_code_page("shift-jis", "shift_jis");
    // "映画" in Shift_JIS.
    let (staged, _) = import_one(&library, "text.txt", &[0x89, 0x66, 0x89, 0xE6]);
    assert_eq!(staged.as_deref(), Some("映画"));
}

#[test]
fn c6_without_a_code_page_other_bytes_are_western_text() {
    let library = Library::open("western");
    // "Café déjà vu, niño" in Latin-1, which is the same in windows-1252.
    let (staged, _) = import_one(&library, "text.txt", b"Caf\xE9 d\xE9j\xE0 vu,\r\nni\xF1o");
    assert_eq!(staged.as_deref(), Some("Café déjà vu,\nniño"));
}

// ---------------------------------------------------------------------------
// Criterion 7: line breaks and empty lines
// ---------------------------------------------------------------------------

#[test]
fn c7_line_breaks_become_one_kind_and_only_the_outer_empty_lines_go() {
    let library = Library::open("breaks");
    let expected = "First\n\n\nSecond\nThird";
    for (name, text) in [
        ("lf.txt", "\n\nFirst\n\n\nSecond\nThird\n\n"),
        ("crlf.txt", "\r\n\r\nFirst\r\n\r\n\r\nSecond\r\nThird\r\n"),
        ("mixed.txt", "First\r\n\n\r\nSecond\nThird"),
        ("cr.txt", "\rFirst\r\r\rSecond\rThird\r"),
        (
            "crlf.lrc",
            "\r\n[00:01.00]First\r\n\r\n\r\n[00:02.00]Second\r\n[00:03.00]Third\r\n\r\n",
        ),
    ] {
        let name = format!("{} {name}", name.replace('.', "-"));
        let (staged, _) = import_one(&library, &name, text.as_bytes());
        assert_eq!(staged.as_deref(), Some(expected), "{name}");
    }
}

#[test]
fn c7_a_file_that_already_has_the_text_is_not_in_the_plan() {
    let library = Library::open("same-text");
    let mut files = Vec::new();
    for (index, (own, side)) in [
        ("First\n\nSecond", "First\n\nSecond"),
        ("First\r\n\r\nSecond", "First\n\nSecond\n"),
        ("First\n\nSecond", "\r\nFirst\r\n\r\nSecond\r\n"),
    ]
    .iter()
    .enumerate()
    {
        for ext in ["flac", "mp3"] {
            files.push(library.song(&format!("{index} {ext}.{ext}"), Some(own)));
            library.file(&format!("{index} {ext}.txt"), side.as_bytes());
        }
    }
    // One that differs, so that the plan is not empty for another reason.
    let other = library.song("other.flac", Some("First Second"));
    library.file("other.txt", b"First\nSecond");
    files.push(other.clone());

    let plan = import(&library, &files);
    let planned: Vec<&str> = plan.changes.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(planned, [key(&other)]);
    // They have a file with text next to them.
    assert_eq!(notes(&plan).get(NO_FILE), None);
}

// ---------------------------------------------------------------------------
// Criterion 8: the preview, Apply, Undo and locks
// ---------------------------------------------------------------------------

/// The diff shows what is in the file now, and Apply writes what it showed,
/// also when the file next to the audio has changed or gone since.
#[test]
fn c8_apply_writes_what_the_preview_showed() {
    let mut library = Library::open("staged");
    let path = library.song("Song.mp3", Some("Old\r\nlyrics"));
    let side = library.file("Song.txt", b"New lyrics");
    let gone = library.song("Gone.flac", None);
    let gone_side = library.file("Gone.txt", b"Gone lyrics");
    let plan = import(&library, &[path.clone(), gone.clone()]);
    let edit = &plan
        .changes
        .iter()
        .find(|change| change.path == key(&path))
        .unwrap()
        .tag_changes[0];
    assert_eq!(edit.old.as_deref(), Some("Old\r\nlyrics"));
    assert_eq!(edit.new.as_deref(), Some("New lyrics"));
    assert!(!edit.invalid);

    std::fs::write(&side, b"Changed since").unwrap();
    std::fs::remove_file(&gone_side).unwrap();
    library.apply(&plan);
    assert_eq!(in_file(&path), ["New lyrics"]);
    assert_eq!(in_file(&gone), ["Gone lyrics"]);
    assert_eq!(std::fs::read(&side).unwrap(), b"Changed since");
    let history = library.app.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        history[0].message.as_ref().map(|m| m.code.as_str()),
        Some("plan.importLyrics")
    );
}

/// Undo gives back the `USLT` frames of an MP3 whole, the language and the
/// description included, and the files next to the audio stay as they are.
#[test]
fn c8_undo_gives_back_the_frames_and_leaves_the_text_files() {
    let mut library = Library::open("undo-frames");
    let frames = [
        id3_frame(4, b"TIT2", &text_utf16("Seed Title")),
        id3_frame(4, b"USLT", &uslt_utf16(b"eng", "", "English line")),
        id3_frame(
            4,
            b"USLT",
            &uslt_utf16(b"deu", "Strophe", "Alte\r\n\r\nZeile"),
        ),
        id3_frame(4, b"SYLT", &sylt_body()),
    ];
    let path = library.file("Song.mp3", &id3_file(Kind::Mp3, &id3_tag(4, &frames)));
    library.file("Song.lrc", b"[00:01.00]New line");
    let read = |path: &Path| std::fs::read(path).unwrap();
    let before = uslt_frames(&read(&path), as_latin1);
    let tree_before = library.tree();

    let plan = import(&library, std::slice::from_ref(&path));
    let batch = library.apply(&plan);
    assert!(in_file(&path).contains(&"New line".to_string()));
    assert_eq!(frame_bodies(&read(&path), "SYLT"), [sylt_body()]);
    assert_eq!(
        differing(&tree_before, &library.tree()),
        ["Song.mp3"],
        "the import changed another file"
    );
    library.restart();
    library.app.undo(batch.id).unwrap();
    assert_eq!(uslt_frames(&read(&path), as_latin1), before);
    assert_eq!(frame_bodies(&read(&path), "SYLT"), [sylt_body()]);
    assert_eq!(split_id3(&read(&path)).unwrap().1, mpeg_audio());
}

#[test]
fn c8_a_locked_lyrics_field_is_kept_and_reported() {
    let library = Library::open("locked");
    let files = [
        library.song("One.flac", Some("Own one")),
        library.song("Two.mp3", None),
        library.song("No file.flac", Some("Own")),
    ];
    library.file("One.txt", b"New one");
    library.file("Two.lrc", b"[00:01.00]New two");
    library.app.set_locked_fields(&[LYRICS.to_string()]);
    let plan = import(&library, &files);
    assert_eq!(plan.changes, []);
    let skipped: Vec<(&str, usize)> = plan
        .locked_skipped
        .iter()
        .map(|skip| (skip.field.as_str(), skip.files))
        .collect();
    assert_eq!(skipped, [(LYRICS, 2)]);
    assert_eq!(notes(&plan)[NO_FILE], Some(1));
}

/// A preset ticked for the import runs over the staged plan. "Standard values"
/// would put the song on one line; it is a rule on "All tags", and those leave
/// the lyrics alone (#1035, criterion 6).
#[test]
fn c8_standard_values_over_the_staged_import_leaves_the_text() {
    let mut library = Library::open("standard-values");
    let (staged, plan) = import_one(&library, "Song.txt", b"One  line\n\nAnother");
    assert_eq!(staged.as_deref(), Some("One  line\n\nAnother"));
    let revised = library
        .app
        .preview_transform_over_plan(&plan, &[shipped("Standard values")])
        .unwrap();
    library.apply(&revised);
    assert_eq!(
        in_file(&library.dir.join("Song.flac")),
        ["One  line\n\nAnother"]
    );
}

#[test]
fn c8_a_cancelled_import_leaves_every_file_as_it_was() {
    let mut library = Library::open("cancel");
    let files: Vec<PathBuf> = [Kind::Mp3, Kind::Flac, Kind::M4a, Kind::WavPack, Kind::Mka]
        .iter()
        .map(|kind| {
            library.file(&format!("{kind:?}.txt"), b"New lyrics");
            library.song(&format!("{kind:?}.{}", kind.extension()), Some("Old"))
        })
        .collect();
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    let plan = import(&library, &files);
    assert_eq!(plan.changes.len(), files.len());
    let cancel = AtomicBool::new(false);
    let outcome = library.app.apply_with(
        &plan,
        &mut |_| {
            if files
                .iter()
                .zip(&before)
                .any(|(path, before)| std::fs::read(path).unwrap() != *before)
            {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &cancel,
    );
    assert!(outcome.is_err(), "the cancel came too late");
    for path in &files {
        assert_eq!(in_file(path), ["Old"], "{}", path.display());
    }
    assert!(library.app.history().unwrap().is_empty());
}

/// A file outside the open library can never be written by an import.
#[test]
fn c8_a_file_outside_the_library_is_not_written() {
    let mut library = Library::open("import-outside");
    let outside = library.base.join("outside/Song.flac");
    put(&outside, &song_bytes(&outside, Some("Own lyrics")));
    put(&outside.with_extension("txt"), b"New lyrics");
    let before = tree(&library.base.join("outside"));
    if let Ok(plan) = library
        .app
        .preview_import_lyrics(std::slice::from_ref(&outside))
    {
        let _ = library.app.apply(&plan);
    }
    assert_eq!(tree(&library.base.join("outside")), before);
}

// ---------------------------------------------------------------------------
// Criterion 9: the export
// ---------------------------------------------------------------------------

/// Run an export and check what holds for every one of them (criterion 12):
/// nothing but `.txt` files is new or different in the library, every file it
/// says it wrote is there, and a file it did not name did not change.
fn export(library: &Library, paths: &[PathBuf], overwrite: bool) -> LyricsExportDto {
    let before = library.tree();
    let report = library.app.export_lyrics(paths, overwrite).unwrap();
    let changed = differing(&before, &library.tree());
    let written: Vec<String> = report
        .written
        .iter()
        .map(|path| {
            assert!(
                Path::new(path).is_file(),
                "{path} is reported and not there"
            );
            assert!(path.ends_with(".txt"), "{path} is no .txt file");
            let inside = Path::new(path).strip_prefix(&library.dir);
            inside
                .unwrap_or_else(|_| panic!("{path} is not inside the library"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    for name in &changed {
        assert!(
            written.contains(name),
            "{name} changed and is not reported: {report:?}"
        );
    }
    report
}

#[track_caller]
fn assert_only_written(report: &LyricsExportDto, written: &[&PathBuf]) {
    assert_eq!(sorted(report.written.clone()), keys(written));
    assert!(report.conflicts.is_empty(), "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
}

#[test]
fn c9_the_lyrics_of_every_format_go_to_a_txt_file_in_utf8() {
    let library = Library::open("export-formats");
    let mut files = Vec::new();
    let mut targets = Vec::new();
    for kind in ALL {
        let lyrics = format!("{kind:?}: Привет 映画 🎵\n\n  ünï  \nlast");
        let path = library.song(&format!("{kind:?}.{}", kind.extension()), Some(&lyrics));
        targets.push((path.with_extension("txt"), lyrics));
        files.push(path);
    }
    let report = export(&library, &files, false);
    assert_only_written(
        &report,
        &targets.iter().map(|(path, _)| path).collect::<Vec<_>>(),
    );
    assert!(report.skipped_no_lyrics.is_empty() && report.same_name.is_empty());
    for (target, lyrics) in &targets {
        assert_eq!(
            String::from_utf8(std::fs::read(target).unwrap()).as_deref(),
            Ok(lyrics.as_str()),
            "{}",
            target.display()
        );
    }
}

/// Each of `names` is in the path of a failure, and each failure says why. The
/// issue does not say whether that path is the audio or the `.txt` file.
#[track_caller]
fn assert_failed(report: &LyricsExportDto, names: &[&str]) {
    for name in names {
        assert!(
            report.failed.iter().any(|f| f.path.contains(name)),
            "{name} is not reported: {report:?}"
        );
    }
    assert!(report.failed.iter().all(|f| !f.message.is_empty()));
}

/// The name is the name of the audio with another extension: only the part
/// after the last dot changes.
#[test]
fn c9_the_txt_file_has_the_name_of_the_audio_and_its_folder() {
    let library = Library::open("export-names");
    let mut files = Vec::new();
    let mut targets = Vec::new();
    for stem in [
        "01. Song",
        "Vol. 2",
        "a.b.c",
        "Sub/Folder/Песня о друге",
        "映画 🎵",
        "100% [live] (2)",
    ] {
        files.push(library.song(&format!("{stem}.flac"), Some(stem)));
        targets.push((library.dir.join(format!("{stem}.txt")), stem));
    }
    files.push(library.song("Loud.FLAC", Some("Loud")));
    targets.push((library.dir.join("Loud.txt"), "Loud"));
    let report = export(&library, &files, false);
    assert_only_written(
        &report,
        &targets.iter().map(|(path, _)| path).collect::<Vec<_>>(),
    );
    for (target, lyrics) in &targets {
        assert_eq!(std::fs::read(target).unwrap(), lyrics.as_bytes());
    }
}

/// A file without lyrics is skipped and reported, gets no empty `.txt` file,
/// and the `.txt` file it has is not in the way of anything.
#[test]
fn c9_files_without_lyrics_are_skipped_and_reported() {
    let library = Library::open("export-no-lyrics");
    let bare = library.song("Bare.flac", None);
    let kept = library.song("Kept.mp3", None);
    let kept_text = library.file("Kept.txt", b"notes of the user");
    let with = library.song("With.flac", Some("Words"));
    let files = [bare.clone(), kept.clone(), with.clone()];
    for overwrite in [false, true] {
        let report = export(&library, &files, overwrite);
        assert_only_written(&report, &[&with.with_extension("txt")]);
        assert_eq!(
            sorted(report.skipped_no_lyrics.clone()),
            keys(&[&bare, &kept])
        );
        assert!(!bare.with_extension("txt").exists());
        assert_eq!(std::fs::read(&kept_text).unwrap(), b"notes of the user");
        std::fs::remove_file(with.with_extension("txt")).unwrap();
    }
}

/// Lyrics stored in cp1251 come out as UTF-8, as the app shows them.
#[test]
fn c9_lyrics_in_the_legacy_code_page_are_written_as_utf8() {
    let library = Library::open_in_code_page("export-cp1251", "windows-1251");
    let frames = [id3_frame(
        4,
        b"USLT",
        &uslt_latin1_raw(b"rus", "", &cp1251("Группа крови")),
    )];
    let path = library.file("Song.mp3", &id3_file(Kind::Mp3, &id3_tag(4, &frames)));
    let report = export(&library, std::slice::from_ref(&path), false);
    let target = path.with_extension("txt");
    assert_only_written(&report, &[&target]);
    assert_eq!(std::fs::read(&target).unwrap(), "Группа крови".as_bytes());
}

/// An export takes what is in the file now, also right after an Apply, and an
/// import of what it wrote finds nothing to change.
#[test]
fn c9_an_exported_text_imports_as_the_same_lyrics() {
    let mut library = Library::open("round-trip");
    let path = library.song("Song.mp3", Some("Old"));
    let plan = library
        .app
        .preview_tag_edits(&[edit(&path, LYRICS, "  Первая\r\n\r\nSecond [00:01.00]  ")])
        .unwrap();
    library.apply(&plan);
    let report = export(&library, std::slice::from_ref(&path), false);
    assert_only_written(&report, &[&path.with_extension("txt")]);
    let plan = import(&library, std::slice::from_ref(&path));
    assert_eq!(plan.changes, []);
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
}

/// One file that does not read does not stop the others, and is reported.
#[test]
fn c9_a_file_that_does_not_read_is_reported_and_the_others_are_written() {
    let library = Library::open("export-broken");
    let broken = library.file("Broken.flac", b"this is no audio file");
    assert!(TagEngine::read(&broken).is_err());
    let missing = library.dir.join("Missing.flac");
    let good = library.song("Good.flac", Some("Words"));
    let report = export(
        &library,
        &[broken.clone(), missing.clone(), good.clone()],
        false,
    );
    assert_eq!(report.written, [key(&good.with_extension("txt"))]);
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert_failed(&report, &["Broken", "Missing"]);
}

// ---------------------------------------------------------------------------
// Criterion 10: files that are already there
// ---------------------------------------------------------------------------

#[test]
fn c10_nothing_at_all_is_written_until_the_replacement_is_confirmed() {
    let library = Library::open("conflict");
    let free = library.song("Free.flac", Some("Free words"));
    let taken = library.song("Sub/Taken.flac", Some("New"));
    let long = b"notes of the user, longer than the new text";
    let taken_text = library.file("Sub/Taken.txt", long);
    let also_taken = library.song("Also.mp3", Some("Same words"));
    let also_text = library.file("Also.txt", b"Same words");
    let timed = library.file("Free.lrc", b"[00:01.00]Timed");
    // The free one first and last: an export that checks as it goes would
    // have written one of them.
    let last = library.song("Zero.flac", Some("Last words"));
    let files = [free.clone(), taken, also_taken, last.clone()];
    let before = library.tree();

    let report = export(&library, &files, false);
    assert!(report.written.is_empty(), "{report:?}");
    assert_eq!(
        sorted(report.conflicts.clone()),
        keys(&[&taken_text, &also_text])
    );
    assert!(differing(&before, &library.tree()).is_empty());

    let report = export(&library, &files, true);
    assert_only_written(
        &report,
        &[
            &free.with_extension("txt"),
            &taken_text,
            &also_text,
            &last.with_extension("txt"),
        ],
    );
    assert_eq!(std::fs::read(&taken_text).unwrap(), b"New");
    assert_eq!(std::fs::read(&also_text).unwrap(), b"Same words");
    assert_eq!(std::fs::read(&timed).unwrap(), b"[00:01.00]Timed");
}

/// On a disk that does not tell case apart, `Song.TXT` is the file that
/// `Song.txt` would replace. On one that does, it is another file. Either way
/// its text stays until the user confirms.
#[test]
fn c10_a_txt_file_in_another_case_is_not_replaced_silently() {
    let library = Library::open("conflict-case");
    let path = library.song("Song.flac", Some("New"));
    let upper = library.file("Song.TXT", b"notes of the user");
    let one_file = library.dir.join("Song.txt").exists();
    let report = library
        .app
        .export_lyrics(std::slice::from_ref(&path), false)
        .unwrap();
    assert_eq!(std::fs::read(&upper).unwrap(), b"notes of the user");
    assert_eq!(report.conflicts.len(), usize::from(one_file), "{report:?}");
    assert_eq!(report.written.len(), usize::from(!one_file), "{report:?}");
}

/// A folder with the name of the `.txt` file is never removed or replaced. It
/// is reported, and it does not stop the other files.
#[test]
fn c10_a_folder_with_the_name_stays_and_is_reported() {
    let library = Library::open("conflict-folder");
    let path = library.song("Song.flac", Some("Words"));
    let inner = library.file("Song.txt/inner.txt", b"keep");
    let empty = library.song("Empty.flac", Some("Words"));
    std::fs::create_dir(library.dir.join("Empty.txt")).unwrap();
    let good = library.song("Zero.flac", Some("Good"));
    let files = [path.clone(), empty, good.clone()];
    let before = library.tree();

    let report = export(&library, &files, false);
    assert!(
        !(report.conflicts.is_empty() && report.failed.is_empty()),
        "it passed silently: {report:?}"
    );
    let good_text = good.with_extension("txt");
    if good_text.exists() {
        std::fs::remove_file(&good_text).unwrap();
    }
    assert!(differing(&before, &library.tree()).is_empty());

    let report = export(&library, &files, true);
    assert_eq!(report.written, [key(&good_text)]);
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert_failed(&report, &["Song", "Empty"]);
    assert_eq!(std::fs::read(&inner).unwrap(), b"keep");
    assert!(library.dir.join("Empty.txt").is_dir());
}

/// A folder that cannot be written to is reported, and the others are written.
#[cfg(unix)]
#[test]
fn c10_a_read_only_folder_is_reported_and_the_others_are_written() {
    use std::os::unix::fs::PermissionsExt;
    let library = Library::open("read-only");
    let shut = library.song("Shut/Song.flac", Some("Words"));
    let good = library.song("Good.flac", Some("Good"));
    let folder = library.dir.join("Shut");
    let mode = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o555);
    // A user who can write anyway (root) cannot test this.
    let probe = folder.join("probe");
    let can_write = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    let report = library
        .app
        .export_lyrics(&[shut.clone(), good.clone()], false);
    mode(0o755);
    if can_write {
        eprintln!("skipped: this user can write to a read-only folder");
        return;
    }
    let report = report.unwrap();
    assert_eq!(report.written, [key(&good.with_extension("txt"))]);
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert_failed(&report, &["Shut"]);
    assert!(!shut.with_extension("txt").exists());
}

// ---------------------------------------------------------------------------
// Criterion 11: two audio files with one name
// ---------------------------------------------------------------------------

#[test]
fn c11_the_same_lyrics_under_one_name_are_written_once() {
    let library = Library::open("shared-same");
    let files = [
        library.song("Song.flac", Some("Words")),
        library.song("Song.mp3", Some("Words")),
    ];
    let target = library.dir.join("Song.txt");
    let report = export(&library, &files, false);
    assert_only_written(&report, &[&target]);
    assert!(report.same_name.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"Words");

    // Now the file is there. It is named once.
    let report = export(&library, &files, false);
    assert_eq!(report.conflicts, [key(&target)]);
    assert!(report.written.is_empty());
}

#[test]
fn c11_of_different_lyrics_the_first_selected_is_written_and_the_other_reported() {
    let library = Library::open("shared-different");
    let flac = library.song("Song.flac", Some("From flac"));
    let mp3 = library.song("Song.mp3", Some("From mp3"));
    let target = library.dir.join("Song.txt");
    for (files, text, other) in [
        ([flac.clone(), mp3.clone()], "From flac", &mp3),
        ([mp3.clone(), flac.clone()], "From mp3", &flac),
    ] {
        let report = export(&library, &files, false);
        assert_only_written(&report, &[&target]);
        assert_eq!(report.same_name, [key(other)]);
        assert_eq!(std::fs::read(&target).unwrap(), text.as_bytes());

        // The same when the replacement is confirmed: the second file does not
        // replace what the first has just written.
        let report = export(&library, &files, true);
        assert_only_written(&report, &[&target]);
        assert_eq!(report.same_name, [key(other)]);
        assert_eq!(std::fs::read(&target).unwrap(), text.as_bytes());
        std::fs::remove_file(&target).unwrap();
    }
}

#[test]
fn c11_three_files_with_one_name_report_only_those_that_differ() {
    let library = Library::open("shared-three");
    let first = library.song("Song.flac", Some("Words"));
    let same = library.song("Song.mp3", Some("Words"));
    let differs = library.song("Song.m4a", Some("Other words"));
    let target = library.dir.join("Song.txt");
    let report = export(&library, &[first, same, differs.clone()], false);
    assert_only_written(&report, &[&target]);
    assert_eq!(report.same_name, [key(&differs)]);
    assert_eq!(std::fs::read(&target).unwrap(), b"Words");
}

/// A file without lyrics does not take the name from the one that has them.
#[test]
fn c11_a_file_without_lyrics_does_not_count_as_the_first() {
    let library = Library::open("shared-none");
    let bare = library.song("Song.flac", None);
    let with = library.song("Song.mp3", Some("Words"));
    let target = library.dir.join("Song.txt");
    let report = export(&library, &[bare.clone(), with], false);
    assert_only_written(&report, &[&target]);
    assert_eq!(report.skipped_no_lyrics, [key(&bare)]);
    assert!(report.same_name.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"Words");
}

#[test]
fn c11_one_name_in_two_folders_is_two_files() {
    let library = Library::open("shared-folders");
    let one = library.song("One/Song.flac", Some("Words one"));
    let two = library.song("Two/Song.flac", Some("Words two"));
    let report = export(&library, &[one.clone(), two.clone()], false);
    let (one, two) = (one.with_extension("txt"), two.with_extension("txt"));
    assert_only_written(&report, &[&one, &two]);
    assert!(report.same_name.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(&one).unwrap(), b"Words one");
    assert_eq!(std::fs::read(&two).unwrap(), b"Words two");
}

/// `Song.flac` and `song.mp3` have one `.txt` file on a disk that does not
/// tell case apart, and two on one that does. No lyrics may get lost without a
/// word on either.
#[test]
fn c11_names_that_differ_only_in_case_do_not_replace_each_other() {
    let library = Library::open("shared-case");
    let first = library.song("Song.flac", Some("From flac"));
    let second = library.song("song.mp3", Some("From mp3"));
    let report = library
        .app
        .export_lyrics(&[first.clone(), second.clone()], false)
        .unwrap();
    assert_eq!(
        std::fs::read(first.with_extension("txt")).unwrap(),
        b"From flac"
    );
    let texts = library
        .tree()
        .keys()
        .filter(|name| name.ends_with(".txt"))
        .count();
    if texts == 2 {
        assert_eq!(
            std::fs::read(second.with_extension("txt")).unwrap(),
            b"From mp3"
        );
        assert!(report.same_name.is_empty(), "{report:?}");
    } else {
        assert_eq!(report.written.len(), 1, "{report:?}");
        assert_eq!(report.same_name, [key(&second)]);
    }
}

// ---------------------------------------------------------------------------
// Criterion 12: only `.txt` files inside the library
// ---------------------------------------------------------------------------

#[test]
fn c12_a_file_outside_the_library_gets_no_txt_file() {
    let library = Library::open("export-outside");
    let outside = library.base.join("outside");
    let new = outside.join("New.flac");
    put(&new, &song_bytes(&new, Some("Words")));
    let taken = outside.join("Taken.flac");
    put(&taken, &song_bytes(&taken, Some("Words")));
    put(&outside.join("Taken.txt"), b"keep");
    let before = tree(&outside);
    // The same folder by way of the library.
    let dotted = library.dir.join("../outside/New.flac");
    for path in [&new, &taken, &dotted] {
        for overwrite in [false, true] {
            let outcome = library
                .app
                .export_lyrics(std::slice::from_ref(path), overwrite);
            assert_eq!(tree(&outside), before, "{}", path.display());
            if let Ok(report) = outcome {
                assert!(report.written.is_empty(), "{report:?}");
                assert!(
                    !(report.failed.is_empty() && report.conflicts.is_empty()),
                    "it passed silently: {report:?}"
                );
            }
        }
    }
    assert!(library.tree().is_empty());
}

/// A link with the name of the `.txt` file is not a way out of the library,
/// and not a way to another text in it either.
#[cfg(unix)]
#[test]
fn c12_a_link_with_the_name_is_never_written_through() {
    use std::os::unix::fs::symlink;
    let library = Library::open("export-link");
    let outside = library.base.join("outside");
    put(&outside.join("there.txt"), b"outside text");
    let inner = library.file("Notes/inner.txt", b"inner text");
    let mut files = Vec::new();
    for (name, target) in [
        ("There", outside.join("there.txt")),
        ("Dead", outside.join("new.txt")),
        ("Inner", inner.clone()),
    ] {
        files.push(library.song(&format!("{name}.flac"), Some("Words")));
        symlink(target, library.dir.join(format!("{name}.txt"))).unwrap();
    }
    let outside_before = tree(&outside);
    let before = library.tree();

    let report = library.app.export_lyrics(&files, false);
    assert!(differing(&before, &library.tree()).is_empty(), "{report:?}");
    assert_eq!(tree(&outside), outside_before);
    if let Ok(report) = report {
        assert!(report.written.is_empty(), "{report:?}");
        assert!(
            !(report.failed.is_empty() && report.conflicts.is_empty()),
            "it passed silently: {report:?}"
        );
    }

    let report = library.app.export_lyrics(&files, true);
    assert_eq!(tree(&outside), outside_before, "{report:?}");
    assert_eq!(std::fs::read(&inner).unwrap(), b"inner text");
    // Reported as failed, or the link itself replaced by a file: never both
    // left as it was and reported as written.
    if let Ok(report) = report {
        for path in &files {
            let target = path.with_extension("txt");
            let meta = std::fs::symlink_metadata(&target).unwrap();
            let written = report.written.contains(&key(&target));
            assert_eq!(meta.is_file(), written, "{}: {report:?}", target.display());
            if !written {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                assert!(
                    report
                        .failed
                        .iter()
                        .any(|failure| failure.path.contains(&stem)),
                    "{stem} passed silently: {report:?}"
                );
            }
        }
    }
}

/// A folder of the library that is a link to a folder outside it is outside.
#[cfg(unix)]
#[test]
fn c12_a_linked_folder_is_not_a_way_out_of_the_library() {
    let library = Library::open("export-linked-folder");
    let outside = library.base.join("outside");
    let real = outside.join("Song.flac");
    put(&real, &song_bytes(&real, Some("Words")));
    std::os::unix::fs::symlink(&outside, library.dir.join("Linked")).unwrap();
    let before = tree(&outside);
    let path = library.dir.join("Linked/Song.flac");
    for overwrite in [false, true] {
        let outcome = library
            .app
            .export_lyrics(std::slice::from_ref(&path), overwrite);
        assert_eq!(tree(&outside), before);
        if let Ok(report) = outcome {
            assert!(report.written.is_empty(), "{report:?}");
            assert!(!report.failed.is_empty(), "{report:?}");
        }
    }
}

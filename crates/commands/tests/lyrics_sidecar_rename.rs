//! #1036, criterion 13: a lyrics file next to the audio still moves with the
//! audio on a rename and on a move into folders, and comes back with Undo.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::path::Path;

use lyrics_harness::*;

const LRC: &[u8] = b"[ti:Seed Title]\r\n[00:01.00]Line\r\n";
/// cp1251, so a copy that decodes and writes the text again is noticed.
const TXT: &[u8] = &[0xCA, 0xE8, 0xED, 0xEE, b'\r', b'\n'];

#[test]
fn a_rename_carries_the_lrc_and_the_txt_file_and_undo_brings_them_back() {
    let mut library = Library::open("rename");
    let path = library.song("01. Song.flac", Some("Lyrics"));
    library.file("01. Song.LRC", LRC);
    library.file("01. Song.txt", TXT);
    let other = library.song("Other.flac", None);
    library.file("Other.txt", b"other");
    let before = library.tree();

    let plan = library
        .app
        .preview_rename("%title% (new)", std::slice::from_ref(&path))
        .unwrap();
    let batch = library.apply(&plan);
    let after = library.tree();
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        [
            "Other.flac",
            "Other.txt",
            "Seed Title (new).LRC",
            "Seed Title (new).flac",
            "Seed Title (new).txt",
        ]
    );
    assert_eq!(after["Seed Title (new).LRC"], Entry::File(LRC.to_vec()));
    assert_eq!(after["Seed Title (new).txt"], Entry::File(TXT.to_vec()));
    assert_eq!(after["Other.txt"], Entry::File(b"other".to_vec()));
    assert!(other.is_file());

    library.app.undo(batch.id).unwrap();
    assert_eq!(library.tree(), before);
}

#[test]
fn a_move_into_folders_carries_the_lrc_and_the_txt_file() {
    let mut library = Library::open("move");
    let path = library.song("Song.mp3", None);
    library.file("Song.lrc", LRC);
    library.file("Song.txt", TXT);
    let before = library.tree();
    let plan = library
        .app
        .preview_rename("Sorted/%title%", std::slice::from_ref(&path))
        .unwrap();
    let batch = library.apply(&plan);
    let after = library.tree();
    for (name, bytes) in [("Seed Title.lrc", LRC), ("Seed Title.txt", TXT)] {
        // The tree names a file with the path separator of the system.
        let name = key(&Path::new("Sorted").join(name));
        assert_eq!(
            after.get(&name),
            Some(&Entry::File(bytes.to_vec())),
            "{name} is not as it was, the library has {:?}",
            after.keys()
        );
    }
    assert!(!after.contains_key("Song.lrc") && !after.contains_key("Song.txt"));
    library.app.undo(batch.id).unwrap();
    let mut undone = library.tree();
    undone.remove("Sorted");
    assert_eq!(undone, before);
}

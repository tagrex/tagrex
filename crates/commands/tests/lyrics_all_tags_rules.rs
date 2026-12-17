//! #1035, criterion 6: a rule whose target is "All tags" does not change
//! `LYRICS`, in every place that runs presets (EDITOR, a staged plan,
//! GENERATOR over the files), and a rule whose target is `custom:LYRICS` does.
//!
//! What is in the files is read back by the fixture of the core tests, which
//! does not use the app.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
mod lyrics_harness;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::collections::BTreeMap;
use std::path::PathBuf;

use lyrics_fixture::*;
use lyrics_harness::*;
use tagrex_commands::{builtin_action_groups, ActionGroupDto, TransformRuleDto};
use tagrex_core::model::TagField;

/// Lyrics that every shipped preset on "All tags" would change: a run of white
/// space, line breaks, an underscore, a dash, lower case, Cyrillic, and a
/// number in brackets at the end.
const SONG: &str = "the  first_line - one\n\n  привет, второй\r\nthe last line (2)";

fn rule(scope: Option<&str>, from: &str, to: &str) -> TransformRuleDto {
    TransformRuleDto {
        kind: "replace".to_string(),
        from: from.to_string(),
        to: to.to_string(),
        regex: false,
        whole_word: false,
        case_sensitive: true,
        style: String::new(),
        enabled: true,
        scope: scope.map(str::to_string),
        small_words: None,
    }
}

fn group(scope: &str, rules: Vec<TransformRuleDto>) -> ActionGroupDto {
    ActionGroupDto {
        name: "test".to_string(),
        scope: scope.to_string(),
        rules,
        note: String::new(),
    }
}

/// A rule on "All tags" that shows in the title of every fixture file, so a
/// test can tell that the rules ran: `Seed Title` becomes `Sown Title`.
fn sow() -> ActionGroupDto {
    group("tags", vec![rule(None, "Seed", "Sown")])
}

/// The shipped presets whose target is "All tags".
fn all_tags_presets() -> Vec<ActionGroupDto> {
    let presets: Vec<ActionGroupDto> = builtin_action_groups()
        .into_iter()
        .filter(|preset| preset.scope == "tags")
        .collect();
    assert!(
        presets
            .iter()
            .any(|preset| preset.name == "Standard values"),
        "the preset the issue names is gone"
    );
    presets
}

/// The same preset, aimed at the lyrics instead.
fn aimed_at_lyrics(preset: &ActionGroupDto) -> ActionGroupDto {
    ActionGroupDto {
        scope: LYRICS.to_string(),
        ..preset.clone()
    }
}

fn values(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

// ---------------------------------------------------------------------------
// EDITOR: the values typed into the fields
// ---------------------------------------------------------------------------

#[test]
fn editor_all_tags_presets_leave_typed_lyrics_alone() {
    let library = Library::open("editor-presets");
    for preset in all_tags_presets() {
        let typed = values(&[("title", "Seed Title"), (LYRICS, SONG)]);
        let groups = [preset.clone(), sow()];
        let cleaned = library.app.transform_field_values(&groups, &typed).unwrap();
        assert_eq!(cleaned[LYRICS], SONG, "{}", preset.name);
        assert_eq!(cleaned["title"], "Sown Title", "{}", preset.name);
    }
}

#[test]
fn editor_a_rule_on_the_lyrics_changes_them_and_nothing_else() {
    let library = Library::open("editor-target");
    let typed = values(&[("title", "first Title"), (LYRICS, "first\n\nfirst last")]);

    // The target of the group, and the target of one rule in an "All tags"
    // group (#250).
    for groups in [
        [group(LYRICS, vec![rule(None, "first", "FIRST")])],
        [group("tags", vec![rule(Some(LYRICS), "first", "FIRST")])],
    ] {
        let cleaned = library.app.transform_field_values(&groups, &typed).unwrap();
        assert_eq!(cleaned[LYRICS], "FIRST\n\nFIRST last", "{groups:?}");
        assert_eq!(cleaned["title"], "first Title", "{groups:?}");
    }
}

/// The target of a rule wins over the target of its group (#250), so an "All
/// tags" rule keeps off the lyrics also in a group aimed at them.
#[test]
fn editor_an_all_tags_rule_in_a_group_on_the_lyrics_leaves_them_alone() {
    let library = Library::open("editor-override");
    let typed = values(&[("title", "first last"), (LYRICS, "first last")]);
    let groups = [group(
        LYRICS,
        vec![
            rule(Some("tags"), "first", "FIRST"),
            rule(None, "last", "LAST"),
        ],
    )];
    let cleaned = library.app.transform_field_values(&groups, &typed).unwrap();
    assert_eq!(cleaned[LYRICS], "first LAST");
    assert_eq!(cleaned["title"], "FIRST last");
}

/// Every shipped preset does change this text when it is aimed at the lyrics:
/// otherwise the tests that they leave it alone show nothing.
#[test]
fn a_preset_aimed_at_the_lyrics_changes_them() {
    let library = Library::open("editor-aimed");
    for preset in all_tags_presets() {
        let typed = values(&[(LYRICS, SONG)]);
        let groups = [aimed_at_lyrics(&preset)];
        let cleaned = library.app.transform_field_values(&groups, &typed).unwrap();
        assert_ne!(cleaned[LYRICS], SONG, "{}", preset.name);
    }
}

// ---------------------------------------------------------------------------
// A staged plan
// ---------------------------------------------------------------------------

#[test]
fn staged_all_tags_presets_leave_staged_lyrics_alone() {
    let mut library = Library::open("staged-presets");
    let path = library.song("track.flac", Some("Old lyrics"));
    let plan = library
        .app
        .preview_tag_edits(&[edit(&path, "title", "Seed Two"), edit(&path, LYRICS, SONG)])
        .unwrap();

    let mut groups = all_tags_presets();
    groups.push(sow());
    let revised = library
        .app
        .preview_transform_over_plan(&plan, &groups)
        .unwrap();
    assert_eq!(proposed(&revised, &path, LYRICS).as_deref(), Some(SONG));
    assert_eq!(
        proposed(&revised, &path, "title").as_deref(),
        Some("Sown Two")
    );

    let batch = library.apply(&revised);
    assert_eq!(in_file(&path), [SONG]);
    assert_eq!(field(&path, &TagField::Title).as_deref(), Some("Sown Two"));
    library.app.undo(batch.id).unwrap();
    assert_eq!(in_file(&path), ["Old lyrics"]);
    assert_eq!(
        field(&path, &TagField::Title).as_deref(),
        Some("Seed Title")
    );
}

/// A preset with a rule that sets a field (#850) runs over the plan and the
/// file's own values together. The lyrics stay as they are then too, both the
/// staged ones and the ones only the file has.
#[test]
fn staged_all_tags_rules_beside_a_field_rule_leave_the_lyrics_alone() {
    let mut library = Library::open("staged-field-rule");
    let staged = library.song("staged.flac", None);
    let on_disk = library.song("on-disk.flac", Some(SONG));
    let plan = library
        .app
        .preview_tag_edits(&[
            edit(&staged, "title", "Seed Two"),
            edit(&staged, LYRICS, SONG),
            edit(&on_disk, "title", "Seed Three"),
        ])
        .unwrap();

    let set_album = TransformRuleDto {
        kind: "format".to_string(),
        ..rule(Some("album"), "", "%title%")
    };
    let mut groups = vec![group("tags", vec![set_album])];
    groups.extend(all_tags_presets());
    groups.push(sow());
    let revised = library
        .app
        .preview_transform_over_plan(&plan, &groups)
        .unwrap();
    assert_eq!(proposed(&revised, &staged, LYRICS).as_deref(), Some(SONG));
    assert_eq!(proposed(&revised, &on_disk, LYRICS), None);
    for (path, title) in [(&staged, "Sown Two"), (&on_disk, "Sown Three")] {
        assert_eq!(proposed(&revised, path, "title").as_deref(), Some(title));
        assert_eq!(proposed(&revised, path, "album").as_deref(), Some(title));
    }

    library.apply(&revised);
    assert_eq!(in_file(&staged), [SONG]);
    assert_eq!(in_file(&on_disk), [SONG]);
}

#[test]
fn staged_a_rule_on_the_lyrics_changes_them() {
    let mut library = Library::open("staged-target");
    let path = library.song("track.flac", None);
    let plan = library
        .app
        .preview_tag_edits(&[
            edit(&path, "title", "first Title"),
            edit(&path, LYRICS, "first\n\nlast"),
        ])
        .unwrap();
    let groups = [group("tags", vec![rule(Some(LYRICS), "first", "FIRST")])];
    let revised = library
        .app
        .preview_transform_over_plan(&plan, &groups)
        .unwrap();
    library.apply(&revised);
    assert_eq!(in_file(&path), ["FIRST\n\nlast"]);
    assert_eq!(
        field(&path, &TagField::Title).as_deref(),
        Some("first Title")
    );
}

// ---------------------------------------------------------------------------
// GENERATOR over the files
// ---------------------------------------------------------------------------

/// A file of each format, with the lyrics in its standard place.
fn one_of_each(library: &Library) -> Vec<PathBuf> {
    ALL.iter()
        .map(|kind| {
            library.song(
                &format!("{kind:?} track.{}", kind.extension()),
                Some("first  line\n\nlast  line"),
            )
        })
        .collect()
}

#[test]
fn generator_all_tags_presets_leave_the_lyrics_of_every_format_alone() {
    let mut library = Library::open("files-presets");
    let files = one_of_each(&library);
    let before: Vec<_> = files
        .iter()
        .map(|path| standard_lyrics_items(kind_of(path), &std::fs::read(path).unwrap()))
        .collect();
    let mut groups = all_tags_presets();
    groups.push(sow());

    let plan = library
        .app
        .preview_transform_groups(&files, &groups)
        .unwrap();
    for path in &files {
        assert_eq!(proposed(&plan, path, LYRICS), None, "{}", path.display());
        assert_eq!(
            proposed(&plan, path, "title").as_deref(),
            Some("Sown Title"),
            "{}",
            path.display()
        );
    }
    library.apply(&plan);
    for (path, before) in files.iter().zip(&before) {
        assert_eq!(
            field(path, &TagField::Title).as_deref(),
            Some("Sown Title"),
            "{}",
            path.display()
        );
        let after = standard_lyrics_items(kind_of(path), &std::fs::read(path).unwrap());
        assert_eq!(&after, before, "{}", path.display());
    }
}

#[test]
fn generator_a_rule_on_the_lyrics_changes_them_in_every_format_and_undoes() {
    let mut library = Library::open("files-target");
    let files = one_of_each(&library);
    let groups = [group("tags", vec![rule(Some(LYRICS), "first", "FIRST")])];
    let plan = library
        .app
        .preview_transform_groups(&files, &groups)
        .unwrap();
    let batch = library.apply(&plan);
    for path in &files {
        assert_eq!(
            in_file(path),
            ["FIRST  line\n\nlast  line"],
            "{}",
            path.display()
        );
        assert_eq!(
            field(path, &TagField::Title).as_deref(),
            Some("Seed Title"),
            "{}",
            path.display()
        );
    }
    library.app.undo(batch.id).unwrap();
    for path in &files {
        assert_eq!(
            in_file(path),
            ["first  line\n\nlast  line"],
            "{}",
            path.display()
        );
    }
}

/// A file whose only untidy value is its lyrics is not in the plan at all.
#[test]
fn generator_standard_values_does_not_plan_a_file_for_its_lyrics() {
    let library = Library::open("files-nothing");
    let path = library.song("track.mp3", Some(SONG));
    let standard: Vec<ActionGroupDto> = all_tags_presets()
        .into_iter()
        .filter(|preset| preset.name == "Standard values")
        .collect();
    let plan = library
        .app
        .preview_transform_groups(std::slice::from_ref(&path), &standard)
        .unwrap();
    assert_eq!(plan.changes, []);
    let plan = library
        .app
        .preview_transform(std::slice::from_ref(&path), &standard[0].rules, "tags")
        .unwrap();
    assert_eq!(plan.changes, []);
}

/// One chain run over the files, outside a preset: the target is an argument.
#[test]
fn generator_a_single_chain_keeps_to_the_same_targets() {
    let library = Library::open("files-chain");
    let path = library.song("track.flac", Some("Seed\n\nSeed"));
    let paths = std::slice::from_ref(&path);
    let rules = [rule(None, "Seed", "Sown")];

    let all = library
        .app
        .preview_transform(paths, &rules, "tags")
        .unwrap();
    assert_eq!(proposed(&all, &path, LYRICS), None);
    assert_eq!(
        proposed(&all, &path, "title").as_deref(),
        Some("Sown Title")
    );

    let one = library
        .app
        .preview_transform(paths, &rules, LYRICS)
        .unwrap();
    assert_eq!(
        proposed(&one, &path, LYRICS).as_deref(),
        Some("Sown\n\nSown")
    );
    assert_eq!(proposed(&one, &path, "title"), None);
}

/// GENERATOR lays the values of its other blocks over the file before the
/// presets run (#788). Lyrics among them are lyrics still.
#[test]
fn generator_all_tags_rules_leave_lyrics_laid_over_the_file_alone() {
    let library = Library::open("files-base");
    let path = library.song("track.flac", None);
    let mut groups = all_tags_presets();
    groups.push(sow());
    let plan = library
        .app
        .preview_transform_groups_over(
            std::slice::from_ref(&path),
            &groups,
            &[edit(&path, LYRICS, SONG)],
        )
        .unwrap();
    assert_eq!(proposed(&plan, &path, LYRICS).as_deref(), Some(SONG));
    assert_eq!(
        proposed(&plan, &path, "title").as_deref(),
        Some("Sown Title")
    );
}

/// Rules run in order, and a rule on the lyrics between two on "All tags" is
/// the only one that reaches them.
#[test]
fn generator_targets_hold_for_each_rule_of_a_mixed_preset() {
    let library = Library::open("files-mixed");
    let path = library.song("track.flac", Some("Seed one\nSeed two"));
    let groups = [group(
        "tags",
        vec![
            rule(None, "Seed", "Sown"),
            rule(Some(LYRICS), "two", "three"),
            rule(None, "Title", "Name"),
            rule(None, "three", "wrong"),
        ],
    )];
    let plan = library
        .app
        .preview_transform_groups(std::slice::from_ref(&path), &groups)
        .unwrap();
    assert_eq!(
        proposed(&plan, &path, LYRICS).as_deref(),
        Some("Seed one\nSeed three")
    );
    assert_eq!(
        proposed(&plan, &path, "title").as_deref(),
        Some("Sown Name")
    );
}

/// Only the lyrics are left out: "All tags" still reaches another custom
/// field, one with a lyrics-like name included (#1034, criterion 8, keeps
/// `UNSYNCEDLYRICS` a custom field of its own).
#[test]
fn all_tags_still_reaches_the_other_custom_fields() {
    let library = Library::open("files-custom");
    let path = library.file(
        "track.flac",
        &file_with_lyrics(
            Kind::Flac,
            Some("Seed lyrics"),
            &[
                Extra::User("SEEDNOTE", "Seed note".to_string()),
                Extra::User("UNSYNCEDLYRICS", "Seed other".to_string()),
            ],
        ),
    );
    let plan = library
        .app
        .preview_transform_groups(std::slice::from_ref(&path), &[sow()])
        .unwrap();
    assert_eq!(
        proposed(&plan, &path, "custom:SEEDNOTE").as_deref(),
        Some("Sown note")
    );
    assert_eq!(
        proposed(&plan, &path, "custom:UNSYNCEDLYRICS").as_deref(),
        Some("Sown other")
    );
    assert_eq!(proposed(&plan, &path, LYRICS), None);
}

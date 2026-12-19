//! #1042: the rules ticked for RENAMER also run on the new name of the open
//! folder, as they do on a folder that a mask makes. The numbers in the test
//! comments are the acceptance criteria of the issue.

#[path = "../../core/tests/lyrics_fixture/mod.rs"]
mod lyrics_fixture;
#[path = "../../core/tests/mka_fixture/mod.rs"]
mod mka_fixture;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use lyrics_fixture::{file_with_lyrics, Kind, ALL};
use tagrex_commands::{
    builtin_action_groups, ActionGroupDto, App, AppError, FolderRenameRefusal, PlanDto,
    SettingsDto, TransformRuleDto,
};
use tagrex_core::model::{TagEngine, TagField};

// ---------------------------------------------------------------------------
// A release folder on disk
// ---------------------------------------------------------------------------

/// A parent folder with one release folder in it. The journal is in the parent,
/// outside the folder that the tests open.
struct Shelf {
    parent: PathBuf,
    folder: PathBuf,
}

impl Shelf {
    fn new(test: &str, folder: &str) -> Self {
        let base = mka_fixture::temp_path("folder-rules", test);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // Resolved: the temporary folder of macOS is behind a link.
        let parent = std::fs::canonicalize(&base).unwrap();
        let folder = parent.join(folder);
        std::fs::create_dir(&folder).unwrap();
        Self { parent, folder }
    }

    /// A shelf whose one release has `album`, for the mask `%album%`.
    fn with_album(test: &str, album: &str) -> Self {
        let shelf = Self::new(test, "incoming");
        shelf.song(&["01.flac"], &[(TagField::Album, album)]);
        shelf
    }

    /// An audio file at `parts` under the folder, of the kind that its
    /// extension says, with the title `Seed Title` and `tags`.
    fn song(&self, parts: &[&str], tags: &[(TagField, &str)]) -> PathBuf {
        let path = parts
            .iter()
            .fold(self.folder.clone(), |dir, part| dir.join(part));
        let ext = path.extension().unwrap().to_string_lossy().to_lowercase();
        let kind = *ALL.iter().find(|kind| kind.extension() == ext).unwrap();
        self.song_of(kind, &path, tags)
    }

    fn song_of(&self, kind: Kind, path: &Path, tags: &[(TagField, &str)]) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file_with_lyrics(kind, None, &[])).unwrap();
        let mut file = TagEngine::read(path).unwrap();
        for (field, value) in tags {
            file.tags.insert(field.clone(), value.to_string());
        }
        TagEngine::write(&file).unwrap();
        path.to_path_buf()
    }

    fn open(&self) -> App {
        self.open_at(&self.folder)
    }

    fn open_at(&self, folder: &Path) -> App {
        App::open(folder.to_path_buf(), &self.parent.join("journal.sqlite")).unwrap()
    }

    /// The names next to the folder and the folder itself, as the disk spells
    /// them, without the files of the journal.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.parent)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| !name.contains(".sqlite"))
            .collect();
        names.sort();
        names
    }

    /// Whether two names that differ only in case are one name here.
    fn folds_case(&self) -> bool {
        let probe = self.parent.join("case-probe");
        std::fs::write(&probe, b"").unwrap();
        let folds = self.parent.join("CASE-PROBE").exists();
        std::fs::remove_file(&probe).unwrap();
        folds
    }
}

impl Drop for Shelf {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.parent);
    }
}

/// Every file under `root` with its bytes and every folder, by the path from
/// `root` in parts.
fn tree(root: &Path) -> BTreeMap<Vec<String>, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<Vec<String>, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let key = parts_below(root, &path);
            if path.is_dir() {
                out.insert(key, None);
                walk(root, &path, out);
            } else {
                out.insert(key, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn parts_below(root: &Path, path: &Path) -> Vec<String> {
    path.strip_prefix(root)
        .unwrap_or_else(|_| panic!("{} is not under {}", path.display(), root.display()))
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_string_lossy().into_owned(),
            other => panic!("{other:?} in {}", path.display()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

fn rule(kind: &str) -> TransformRuleDto {
    TransformRuleDto {
        kind: kind.to_string(),
        from: String::new(),
        to: String::new(),
        regex: false,
        whole_word: false,
        case_sensitive: false,
        style: String::new(),
        enabled: true,
        scope: None,
        small_words: None,
    }
}

fn case(style: &str) -> TransformRuleDto {
    TransformRuleDto {
        style: style.to_string(),
        ..rule("case")
    }
}

fn replace(from: &str, to: &str) -> TransformRuleDto {
    TransformRuleDto {
        from: from.to_string(),
        to: to.to_string(),
        case_sensitive: true,
        ..rule("replace")
    }
}

fn regex(from: &str, to: &str) -> TransformRuleDto {
    TransformRuleDto {
        regex: true,
        ..replace(from, to)
    }
}

fn aimed(scope: &str, rule: TransformRuleDto) -> TransformRuleDto {
    TransformRuleDto {
        scope: Some(scope.to_string()),
        ..rule
    }
}

fn disabled(rule: TransformRuleDto) -> TransformRuleDto {
    TransformRuleDto {
        enabled: false,
        ..rule
    }
}

fn preset(scope: &str, rules: Vec<TransformRuleDto>) -> ActionGroupDto {
    ActionGroupDto {
        name: "Test".to_string(),
        scope: scope.to_string(),
        rules,
        note: String::new(),
    }
}

/// One preset for the file name with one rule.
fn on_name(rule: TransformRuleDto) -> ActionGroupDto {
    preset("filename", vec![rule])
}

fn shipped(name: &str) -> ActionGroupDto {
    builtin_action_groups()
        .into_iter()
        .find(|group| group.name == name)
        .unwrap_or_else(|| panic!("no shipped preset {name}"))
}

// ---------------------------------------------------------------------------
// What a preview says
// ---------------------------------------------------------------------------

/// The new name in a folder rename that was built. Also checks that the folder
/// stays in its parent and that each file is under the new name.
fn new_name(app: &App, plan: &PlanDto) -> String {
    let folder = plan.folder_rename.as_ref().expect("a folder rename");
    let from = app.library_root();
    assert_eq!(Path::new(&folder.from), from);
    let to = Path::new(&folder.to);
    assert_eq!(to.parent(), from.parent(), "the folder stays in its parent");
    for change in &plan.changes {
        let target = Path::new(change.rename_to.as_ref().expect("a new path"));
        assert_eq!(
            parts_below(to, target),
            parts_below(from, Path::new(&change.path)),
            "the path in the folder does not change"
        );
    }
    to.file_name().unwrap().to_string_lossy().into_owned()
}

fn renamed(app: &App, mask: &str, groups: &[ActionGroupDto]) -> String {
    let plan = app
        .preview_folder_rename(mask, groups)
        .unwrap_or_else(|err| panic!("{mask} is refused: {err}"));
    new_name(app, &plan)
}

fn refused(app: &App, mask: &str, groups: &[ActionGroupDto]) -> FolderRenameRefusal {
    match app.preview_folder_rename(mask, groups) {
        Err(AppError::FolderRename(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The name of the folder that a reorganize makes from the same mask, with the
/// same rules, the way the interface runs them.
fn reorganized(app: &App, mask: &str, paths: &[PathBuf], groups: &[ActionGroupDto]) -> String {
    let moved = app
        .preview_move(&format!("{mask}/%title%"), paths, None, false, false)
        .unwrap();
    assert_eq!(moved.changes.len(), paths.len(), "the move takes each file");
    let cleaned = app.preview_transform_over_plan(&moved, groups).unwrap();
    let target = cleaned.changes[0].rename_to.as_ref().unwrap();
    let parts = parts_below(app.library_root(), Path::new(target));
    assert_eq!(parts.len(), 2, "one folder and the file: {target}");
    parts[0].clone()
}

const SPRING: &str = "%artist% - %album% (%catalognumber%) (%year%)";

/// The tags of the release in the issue.
fn spring_tags() -> Vec<(TagField, &'static str)> {
    vec![
        (TagField::Artist, "Mr Spring"),
        (TagField::Album, "Voyager 1.56"),
        (TagField::CatalogNumber, "FESCD 43"),
        (TagField::Year, "1998"),
    ]
}

// ---------------------------------------------------------------------------
// 1. The rules run, in order, as on a folder that a mask makes
// ---------------------------------------------------------------------------

/// 1: the example of the issue, with the two shipped presets for file names.
#[test]
fn the_release_of_the_issue_gets_the_name_that_a_mask_folder_gets() {
    let shelf = Shelf::new("issue", "incoming");
    let path = shelf.song(&["01.flac"], &spring_tags());
    let app = shelf.open();
    let groups = [shipped("Lower case"), shipped("FTP format")];
    let wanted = "mr_spring_-_voyager_156_(fescd_43)_(1998)";
    assert_eq!(reorganized(&app, SPRING, &[path], &groups), wanted);
    assert_eq!(renamed(&app, SPRING, &groups), wanted);
}

/// 1: presets run in their order, and the rules of one preset in theirs. Each
/// pair gives another name when it runs the other way round.
#[test]
fn the_rules_run_in_the_order_of_the_presets_and_of_the_rules() {
    let shelf = Shelf::with_album("order", "Alpha Beta");
    let app = shelf.open();
    let to_beta = || replace("Alpha", "Beta");
    let to_gamma = || replace("Beta", "Gamma");

    let name = |groups: &[ActionGroupDto]| renamed(&app, "%album%", groups);
    assert_eq!(
        name(&[on_name(to_beta()), on_name(to_gamma())]),
        "Gamma Gamma"
    );
    assert_eq!(
        name(&[on_name(to_gamma()), on_name(to_beta())]),
        "Beta Gamma"
    );
    assert_eq!(
        name(&[preset("filename", vec![to_beta(), to_gamma()])]),
        "Gamma Gamma"
    );
    assert_eq!(
        name(&[preset("filename", vec![to_gamma(), to_beta()])]),
        "Beta Gamma"
    );
}

/// 1: a disabled rule does not run, and does not stop the ones around it.
#[test]
fn a_disabled_rule_does_not_run_on_the_folder_name() {
    let shelf = Shelf::with_album("disabled", "Alpha Beta");
    let app = shelf.open();
    let group = preset(
        "filename",
        vec![
            replace(" ", "_"),
            disabled(case("lower")),
            replace("Beta", "Gamma"),
        ],
    );
    assert_eq!(renamed(&app, "%album%", &[group]), "Alpha_Gamma");
}

/// 1: the target is the target of the rule, which can differ from the one of
/// its preset.
#[test]
fn the_target_of_the_rule_decides_and_not_the_target_of_the_preset() {
    let shelf = Shelf::with_album("target", "Alpha Beta");
    let app = shelf.open();
    let groups = [
        preset(
            "tags",
            vec![replace("Alpha", "One"), aimed("filename", case("upper"))],
        ),
        preset(
            "filename",
            vec![aimed("tags", case("lower")), replace(" ", "_")],
        ),
    ];
    assert_eq!(renamed(&app, "%album%", &groups), "ALPHA_BETA");
}

/// 1: the same result as a reorganize, name by name and chain by chain. The
/// pairs reach every rule kind, the safe names between two presets, and the
/// guard.
#[test]
fn each_name_is_the_one_that_a_reorganize_gives_the_folder() {
    let albums = [
        "Mr Spring - Voyager 1.56 (FESCD 43) (1998)",
        "AC: DC? *Live* <1998>",
        "Bj\u{f6}rk \u{2013} D\u{e9}but",
        "\u{41f}\u{451}\u{442}\u{440} \u{438} \u{412}\u{43e}\u{43b}\u{43a}",
        "\u{6771}\u{4eac} 1.5",
        "DJ Con",
        "8A",
        "AC/DC",
    ];
    let chains: Vec<(&str, Vec<ActionGroupDto>)> = vec![
        ("no preset", vec![]),
        ("lower", vec![on_name(case("lower"))]),
        ("upper", vec![on_name(case("upper"))]),
        ("title", vec![on_name(case("title"))]),
        ("sentence", vec![on_name(case("sentence"))]),
        ("diacritics", vec![on_name(rule("diacritics"))]),
        ("transliterate", vec![on_name(rule("transliterate"))]),
        ("untransliterate", vec![on_name(rule("untransliterate"))]),
        (
            "key",
            vec![on_name(TransformRuleDto {
                style: "camelot0".to_string(),
                ..rule("key")
            })],
        ),
        ("the shipped presets", builtin_action_groups()),
        (
            "a whole word",
            vec![on_name(TransformRuleDto {
                whole_word: true,
                case_sensitive: false,
                ..replace("dj", "Disc Jockey")
            })],
        ),
        ("a name to make safe", vec![on_name(regex("$", ": a|b?."))]),
        (
            "a character that the safe name drops before the next preset",
            vec![on_name(regex("$", " x?")), on_name(replace("?", "Q"))],
        ),
        (
            "a character that the safe name changes before the next preset",
            vec![on_name(replace(" ", ":")), on_name(replace("-", "+"))],
        ),
        ("a space at the start", vec![on_name(regex("^", " "))]),
        ("a space at the end", vec![on_name(regex("$", "  "))]),
        ("a device name", vec![on_name(regex("^DJ ", ""))]),
        (
            "only dropped characters",
            vec![on_name(regex("^.*$", "?*"))],
        ),
        ("a control character", vec![on_name(regex(" ", "\t"))]),
        (
            "ignored, then the next preset",
            vec![on_name(regex("^.*$", "")), on_name(case("upper"))],
        ),
        (
            "a name that is too long",
            vec![on_name(regex("$", &" long".repeat(80)))],
        ),
    ];
    for album in albums {
        let shelf = Shelf::new("same-as-reorganize", "incoming");
        let path = shelf.song(&["01.flac"], &[(TagField::Album, album)]);
        let app = shelf.open();
        for portable_names in [true, false] {
            app.apply_settings(&SettingsDto {
                portable_names,
                ..SettingsDto::default()
            });
            for (label, groups) in &chains {
                assert_eq!(
                    renamed(&app, "%album%", groups),
                    reorganized(&app, "%album%", std::slice::from_ref(&path), groups),
                    "{album:?}, {label}, safe file names {portable_names}"
                );
            }
        }
    }
}

/// 1, 9: one release in every format that TagRex writes tags to.
#[test]
fn a_folder_with_every_format_gets_one_name() {
    let shelf = Shelf::new("formats", "incoming");
    for kind in ALL {
        let name = format!("{kind:?}.{}", kind.extension());
        shelf.song(
            &[&name],
            &[
                (TagField::Artist, "Bj\u{f6}rk"),
                (TagField::Album, "\u{41f}\u{451}\u{442}\u{440} 1.5"),
            ],
        );
    }
    let mut app = shelf.open();
    let groups = [shipped("FTP format"), shipped("Lower case")];
    let before = tree(&shelf.folder);

    let plan = app
        .preview_folder_rename("%artist% - %album%", &groups)
        .unwrap();
    assert_eq!(plan.changes.len(), ALL.len());
    assert_eq!(new_name(&app, &plan), "bjork_-_pyotr_15");

    app.apply(&plan).unwrap();
    assert_eq!(shelf.names(), ["bjork_-_pyotr_15"]);
    assert_eq!(tree(&shelf.parent.join("bjork_-_pyotr_15")), before);
}

// ---------------------------------------------------------------------------
// 2. A folder name has no extension
// ---------------------------------------------------------------------------

/// 2: a rule for the file name also acts after the last dot.
#[test]
fn a_rule_acts_on_the_part_after_the_last_dot() {
    for (album, rule, wanted) in [
        ("Voyager 1.56", replace("56", "57"), "Voyager 1.57"),
        ("Voyager 1.56", regex("6$", "!"), "Voyager 1.5!"),
        ("Voyager 1.56", replace(".", ""), "Voyager 156"),
        ("Voyager.FLAC", case("lower"), "voyager.flac"),
        ("St. Germain", case("upper"), "ST. GERMAIN"),
    ] {
        let shelf = Shelf::with_album("last-dot", album);
        assert_eq!(
            renamed(&shelf.open(), "%album%", &[on_name(rule)]),
            wanted,
            "{album}"
        );
    }
}

/// 2: rules for the extension, for all tags and for one field leave the name
/// alone, also when the name looks as if it had an extension.
#[test]
fn rules_for_the_extension_and_for_tags_do_not_change_the_folder_name() {
    let shelf = Shelf::with_album("other-targets", "Voyager.FLAC");
    let app = shelf.open();
    for group in [
        shipped("File extension"),
        preset("fileext", vec![regex("^.*$", "mp3")]),
        shipped("No dash"),
        preset("tags", vec![case("upper")]),
        preset("album", vec![case("upper")]),
        preset("filename", vec![aimed("album", replace("Voyager", "X"))]),
        // The field rules, which set, remove and read whole fields.
        preset(
            "album",
            vec![TransformRuleDto {
                to: "%title%".to_string(),
                ..rule("format")
            }],
        ),
        preset(
            "tags",
            vec![TransformRuleDto {
                from: "album".to_string(),
                ..rule("remove_fields")
            }],
        ),
    ] {
        let plan = app
            .preview_folder_rename("%album%", std::slice::from_ref(&group))
            .unwrap();
        assert_eq!(new_name(&app, &plan), "Voyager.FLAC", "{group:?}");
        assert!(
            plan.changes
                .iter()
                .all(|change| change.tag_changes.is_empty()),
            "a folder rename changes no tag: {group:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. The guard
// ---------------------------------------------------------------------------

/// 3: a result that is not one name is ignored, and the presets after it go on
/// from the name that was there before.
#[test]
fn a_rule_that_does_not_leave_one_name_is_ignored() {
    let shelf = Shelf::with_album("guard", "Alpha Beta");
    let app = shelf.open();
    for bad in [
        regex("^.*$", ""),
        regex("^.*$", "   "),
        regex("^.*$", "."),
        regex("^.*$", ".."),
        replace(" ", "/"),
        replace(" ", "\\"),
        regex("^", "/"),
        regex("$", "/"),
        regex("^", "../"),
    ] {
        let label = format!("{:?} to {:?}", bad.from, bad.to);
        assert_eq!(
            renamed(&app, "%album%", &[on_name(bad.clone())]),
            "Alpha Beta",
            "{label}"
        );
        assert_eq!(
            renamed(
                &app,
                "%album%",
                &[
                    on_name(replace("Beta", "Gamma")),
                    on_name(bad),
                    on_name(case("lower")),
                ]
            ),
            "alpha gamma",
            "{label} between two other presets"
        );
    }
}

// ---------------------------------------------------------------------------
// 4. A safe name
// ---------------------------------------------------------------------------

/// 4: what a rule puts into the name is made safe as the guide says.
#[test]
fn the_name_is_safe_after_the_rules() {
    for (album, rule, wanted) in [
        ("AC DC", replace("AC ", "AC: "), "AC - DC"),
        ("What", regex("$", "?*"), "What"),
        ("A B", replace(" ", "|"), "A_B"),
        ("A B", replace(" ", "<"), "A_B"),
        ("Live", regex("$", "."), "Live"),
        ("Live", regex("$", " "), "Live"),
        ("DJ Con", replace("DJ ", ""), "Con_"),
    ] {
        let shelf = Shelf::with_album("safe", album);
        let label = format!("{album:?}: {:?} to {:?}", rule.from, rule.to);
        assert_eq!(
            renamed(&shelf.open(), "%album%", &[on_name(rule)]),
            wanted,
            "{label}"
        );
    }
}

/// 4: with **Safe file names** off the characters stay where the system allows
/// them. Windows always replaces them.
#[test]
fn the_safe_names_setting_also_decides_about_the_rules() {
    let shelf = Shelf::with_album("safe-off", "AC DC");
    let app = shelf.open();
    app.apply_settings(&SettingsDto {
        portable_names: false,
        ..SettingsDto::default()
    });
    let wanted = if cfg!(windows) { "AC - DC" } else { "AC: DC?" };
    let groups = [on_name(replace("AC ", "AC: ")), on_name(regex("$", "?"))];
    assert_eq!(renamed(&app, "%album%", &groups), wanted);
}

/// 4: a name that a rule makes longer than 255 bytes is shortened, on the
/// border of a character.
#[test]
fn a_name_that_a_rule_makes_too_long_is_shortened() {
    let shelf = Shelf::with_album("long", "Alpha");
    let groups = [on_name(regex("$", &"\u{416}".repeat(300)))];
    let name = renamed(&shelf.open(), "%album%", &groups);
    assert!(name.len() <= 255, "{} bytes", name.len());
    assert!(name.len() > 250, "{} bytes", name.len());
    let rest = name.strip_prefix("Alpha").unwrap();
    assert!(rest.chars().all(|c| c == '\u{416}'), "{name}");
}

// ---------------------------------------------------------------------------
// 5. The checks use the final name
// ---------------------------------------------------------------------------

/// 5: the mask gives another name, but the rules give the one that is there.
#[test]
fn the_name_that_the_folder_has_after_the_rules_is_refused() {
    let shelf = Shelf::new("same", "Mr_Spring");
    shelf.song(&["01.flac"], &[(TagField::Album, "Mr Spring")]);
    let app = shelf.open();
    let groups = [on_name(replace(" ", "_"))];
    assert_eq!(refused(&app, "%album%", &groups), FolderRenameRefusal::Same);
    // The safe name is part of the final name.
    let groups = [on_name(replace(" ", "_")), on_name(regex("$", "."))];
    assert_eq!(refused(&app, "%album%", &groups), FolderRenameRefusal::Same);
}

/// 5: a folder or a file that has the final name is in the way, and the message
/// gives the final name.
#[test]
fn a_final_name_that_is_taken_is_refused_with_that_name() {
    for folder_in_the_way in [true, false] {
        let shelf = Shelf::with_album("taken", "Mr Spring");
        let taken = shelf.parent.join("Mr_Spring");
        if folder_in_the_way {
            std::fs::create_dir(&taken).unwrap();
        } else {
            std::fs::write(&taken, b"a file").unwrap();
        }
        let app = shelf.open();
        let error = app
            .preview_folder_rename("%album%", &[on_name(replace(" ", "_"))])
            .unwrap_err();
        assert!(error.to_string().contains("Mr_Spring"), "{error}");
        match error {
            AppError::FolderRename(refusal) => assert_eq!(
                refusal,
                FolderRenameRefusal::Exists {
                    name: "Mr_Spring".to_string()
                }
            ),
            other => panic!("{other:?}"),
        }
    }
}

/// 5: an entry next to the folder is in the way also as a link that leads
/// nowhere.
#[cfg(unix)]
#[test]
fn a_final_name_that_a_broken_link_has_is_refused() {
    let shelf = Shelf::with_album("taken-link", "Mr Spring");
    std::os::unix::fs::symlink("nowhere", shelf.parent.join("Mr_Spring")).unwrap();
    assert_eq!(
        refused(&shelf.open(), "%album%", &[on_name(replace(" ", "_"))]),
        FolderRenameRefusal::Exists {
            name: "Mr_Spring".to_string()
        }
    );
}

/// 5: only the name before the rules is taken.
#[test]
fn a_taken_name_that_the_rules_change_is_not_refused() {
    let shelf = Shelf::with_album("rendered-taken", "Mr Spring");
    std::fs::create_dir(shelf.parent.join("Mr Spring")).unwrap();
    let mut app = shelf.open();
    let plan = app
        .preview_folder_rename("%album%", &[on_name(replace(" ", "_"))])
        .unwrap();
    assert_eq!(new_name(&app, &plan), "Mr_Spring");
    app.apply(&plan).unwrap();
    assert_eq!(shelf.names(), ["Mr Spring", "Mr_Spring"]);
    assert!(shelf.parent.join("Mr_Spring").join("01.flac").is_file());
    assert!(tree(&shelf.parent.join("Mr Spring")).is_empty());
}

/// 5: the mask gives the name that the folder has, the rules give another one.
#[test]
fn the_current_name_that_the_rules_change_is_not_refused() {
    let shelf = Shelf::new("rendered-current", "Mr Spring");
    shelf.song(&["01.flac"], &[(TagField::Album, "Mr Spring")]);
    let app = shelf.open();
    assert_eq!(
        refused(&app, "%album%", &[]),
        FolderRenameRefusal::Same,
        "without the rules"
    );
    assert_eq!(
        renamed(&app, "%album%", &[on_name(replace(" ", "_"))]),
        "Mr_Spring"
    );
}

/// 5, 9: the rules change only the case. Where the system folds case, the entry
/// that is there is the folder itself.
#[test]
fn a_change_of_case_only_is_applied_and_undone() {
    let shelf = Shelf::new("case-only", "Mr Spring");
    shelf.song(&["Disc 1", "01.flac"], &[(TagField::Album, "Mr Spring")]);
    let before = tree(&shelf.folder);
    let mut app = shelf.open();
    let plan = app
        .preview_folder_rename("%album%", &[on_name(case("lower"))])
        .unwrap();
    assert_eq!(new_name(&app, &plan), "mr spring");

    let batch = app.apply(&plan).unwrap();
    assert_eq!(shelf.names(), ["mr spring"]);
    assert_eq!(tree(&shelf.parent.join("mr spring")), before);

    app.undo(batch.id).unwrap();
    assert_eq!(shelf.names(), ["Mr Spring"]);
    assert_eq!(tree(&shelf.folder), before);
}

/// 5: a different folder whose name differs from the final one only in case is
/// in the way where the system folds case, and only there.
#[test]
fn another_folder_that_differs_only_in_case_is_in_the_way_where_case_folds() {
    let shelf = Shelf::with_album("case-sibling", "Mr Spring");
    std::fs::create_dir(shelf.parent.join("MR SPRING")).unwrap();
    let app = shelf.open();
    let groups = [on_name(case("lower"))];
    if shelf.folds_case() {
        assert_eq!(
            refused(&app, "%album%", &groups),
            FolderRenameRefusal::Exists {
                name: "mr spring".to_string()
            }
        );
    } else {
        assert_eq!(renamed(&app, "%album%", &groups), "mr spring");
    }
}

// ---------------------------------------------------------------------------
// 6. The files agree on the final name
// ---------------------------------------------------------------------------

/// 6: what differs is gone after the rules.
#[test]
fn files_that_agree_after_the_rules_give_one_name() {
    for (first, second, groups, wanted) in [
        (
            "Voyager (CD1)",
            "Voyager (CD2)",
            vec![on_name(regex(r"\s*\(CD\d\)$", ""))],
            "Voyager",
        ),
        (
            "Voyager",
            "VOYAGER",
            vec![on_name(case("lower"))],
            "voyager",
        ),
        (
            "D\u{e9}but",
            "Debut",
            vec![on_name(rule("diacritics"))],
            "Debut",
        ),
        (
            "Mr. Spring",
            "Mr Spring",
            vec![shipped("FTP format"), shipped("Lower case")],
            "mr_spring",
        ),
    ] {
        let shelf = Shelf::new("agree", "incoming");
        shelf.song(&["01.flac"], &[(TagField::Album, first)]);
        shelf.song(&["Disc 2", "01.mp3"], &[(TagField::Album, second)]);
        let app = shelf.open();
        assert!(
            matches!(
                refused(&app, "%album%", &[]),
                FolderRenameRefusal::Disagree { .. }
            ),
            "without the rules"
        );
        let plan = app.preview_folder_rename("%album%", &groups).unwrap();
        assert_eq!(new_name(&app, &plan), wanted);
        assert_eq!(plan.changes.len(), 2);
    }
}

/// 6: the safe name is the final name, so a difference that only the safe names
/// remove is no difference either.
#[test]
fn files_that_agree_after_the_rules_and_the_safe_names_give_one_name() {
    let shelf = Shelf::new("agree-safe", "incoming");
    shelf.song(&["01.flac"], &[(TagField::Album, "AC: DC")]);
    shelf.song(&["02.flac"], &[(TagField::Album, "AC - DC")]);
    assert_eq!(
        renamed(&shelf.open(), "%album%", &[on_name(case("lower"))]),
        "ac - dc"
    );
}

/// 6: files that still differ are refused, and both names are the final ones.
#[test]
fn files_that_differ_after_the_rules_are_refused_with_the_final_names() {
    let shelf = Shelf::new("disagree", "incoming");
    shelf.song(&["01.flac"], &[(TagField::Album, "Mr Spring")]);
    shelf.song(&["02.flac"], &[(TagField::Album, "Mr Autumn")]);
    let app = shelf.open();
    let groups = [on_name(replace(" ", "_")), on_name(case("lower"))];
    let FolderRenameRefusal::Disagree { first, second } = refused(&app, "%album%", &groups) else {
        panic!("another refusal");
    };
    let mut names = [first, second];
    names.sort();
    assert_eq!(names, ["mr_autumn", "mr_spring"]);
}

/// 6: one file whose name a rule empties keeps its name, so the two files do not
/// agree: the rule is ignored for that name only.
#[test]
fn a_rule_that_is_ignored_for_one_file_still_runs_for_the_other() {
    let shelf = Shelf::new("guard-one", "incoming");
    shelf.song(&["01.flac"], &[(TagField::Album, "Live")]);
    shelf.song(&["02.flac"], &[(TagField::Album, "Live Alpha")]);
    let app = shelf.open();
    let groups = [on_name(regex("^Live ?", ""))];
    let FolderRenameRefusal::Disagree { first, second } = refused(&app, "%album%", &groups) else {
        panic!("another refusal");
    };
    let mut names = [first, second];
    names.sort();
    assert_eq!(names, ["Alpha", "Live"]);
}

// ---------------------------------------------------------------------------
// 7. The other refusals stay
// ---------------------------------------------------------------------------

/// 7: a placeholder that is empty in one file, with rules that would give a
/// name.
#[test]
fn an_empty_placeholder_is_refused_with_the_rules() {
    let shelf = Shelf::new("missing", "incoming");
    shelf.song(
        &["01.flac"],
        &[(TagField::Album, "Alpha"), (TagField::CatalogNumber, "A 1")],
    );
    shelf.song(&["02.flac"], &[(TagField::Album, "Alpha")]);
    let app = shelf.open();
    for groups in [vec![], vec![on_name(regex("^.*$", "Alpha"))]] {
        assert_eq!(
            refused(&app, "%album% (%catalognumber%)", &groups),
            FolderRenameRefusal::Missing {
                field: "catalognumber".to_string()
            }
        );
    }
}

/// 7: a rule cannot turn a path into a name.
#[test]
fn a_mask_that_gives_a_path_is_refused_also_when_a_rule_removes_the_separator() {
    let shelf = Shelf::new("path", "incoming");
    shelf.song(
        &["01.flac"],
        &[(TagField::Artist, "Alpha"), (TagField::Album, "Beta")],
    );
    let app = shelf.open();
    for mask in ["%artist%/%album%", "%artist%\\%album%", "../%album%"] {
        for groups in [
            vec![],
            vec![on_name(regex(r"[/\\]", "_"))],
            vec![on_name(regex("^.*$", "Name"))],
        ] {
            assert_eq!(
                refused(&app, mask, &groups),
                FolderRenameRefusal::NotAName,
                "{mask}"
            );
        }
    }
}

/// 7: a mask that gives nothing, or `..`, gives no name, and a rule does not
/// make one, as a reorganize leaves such a file out before the rules run.
#[test]
fn a_mask_that_gives_no_name_is_refused_also_when_a_rule_would_fill_it() {
    let shelf = Shelf::with_album("nothing", "Alpha");
    let app = shelf.open();
    for mask in ["[%catalognumber%]", ".."] {
        for groups in [vec![], vec![on_name(regex("^.*$", "Name"))]] {
            assert_eq!(
                refused(&app, mask, &groups),
                FolderRenameRefusal::NotAName,
                "{mask}"
            );
        }
    }
}

/// 7: a folder without audio files has no tags to take the name from.
#[test]
fn a_folder_without_files_is_refused_with_the_rules() {
    let shelf = Shelf::new("no-files", "incoming");
    std::fs::write(shelf.folder.join("front.jpg"), b"jpeg").unwrap();
    let app = shelf.open();
    for groups in [vec![], vec![on_name(case("lower"))]] {
        assert_eq!(
            refused(&app, "Name", &groups),
            FolderRenameRefusal::NoTracks
        );
    }
}

/// 7: a drop of files has no one folder.
#[test]
fn a_drop_of_files_is_refused_with_the_rules() {
    let shelf = Shelf::new("drop", "incoming");
    let path = shelf.song(&["01.flac"], &[(TagField::Album, "Alpha")]);
    let app = App::open_file_set(
        shelf.folder.clone(),
        vec![path],
        &shelf.parent.join("journal.sqlite"),
    )
    .unwrap();
    for groups in [vec![], vec![on_name(case("lower"))]] {
        assert_eq!(
            refused(&app, "%album%", &groups),
            FolderRenameRefusal::FileSet
        );
    }
}

// ---------------------------------------------------------------------------
// 8, 9. What the plan lists, Apply and Undo
// ---------------------------------------------------------------------------

/// A release with files in subfolders, files that TagRex does not list, and a
/// subfolder that has the name of the release.
fn deep_shelf(test: &str) -> Shelf {
    let shelf = Shelf::new(test, "Mr Spring");
    let tags = spring_tags();
    shelf.song(&["01 Track One.flac"], &tags);
    shelf.song(&["CD 1", "02 Track Two.mp3"], &tags);
    shelf.song(&["CD 1", "Bonus Disc", "03 Track Three.m4a"], &tags);
    shelf.song(&["Mr Spring", "04 \u{41f}\u{451}\u{442}\u{440}.ogg"], &tags);
    let upper = shelf.folder.join("05 LOUD.FLAC");
    shelf.song_of(Kind::Flac, &upper, &tags);
    std::fs::create_dir_all(shelf.folder.join("Scans Of It")).unwrap();
    std::fs::write(
        shelf.folder.join("Scans Of It").join("Front Cover.JPG"),
        b"j",
    )
    .unwrap();
    std::fs::write(shelf.folder.join("01 Track One.lrc"), b"[00:01.00]a").unwrap();
    std::fs::create_dir(shelf.folder.join("Empty One")).unwrap();
    shelf
}

const SPRING_FTP: &str = "mr_spring_-_voyager_156_(fescd_43)_(1998)";

fn ftp_rules() -> [ActionGroupDto; 3] {
    [
        shipped("FTP format"),
        shipped("Lower case"),
        shipped("File extension"),
    ]
}

/// 8: the rules would change each of these names, and change none.
#[test]
fn the_rules_do_not_change_the_names_in_the_folder() {
    let shelf = deep_shelf("inside");
    let app = shelf.open();
    let plan = app.preview_folder_rename(SPRING, &ftp_rules()).unwrap();
    assert_eq!(new_name(&app, &plan), SPRING_FTP);

    let to = shelf.parent.join(SPRING_FTP);
    let mut listed: Vec<Vec<String>> = plan
        .changes
        .iter()
        .map(|change| parts_below(&to, Path::new(change.rename_to.as_ref().unwrap())))
        .collect();
    listed.sort();
    let mut wanted: Vec<Vec<String>> = vec![
        vec!["01 Track One.flac".into()],
        vec!["05 LOUD.FLAC".into()],
        vec!["CD 1".into(), "02 Track Two.mp3".into()],
        vec![
            "CD 1".into(),
            "Bonus Disc".into(),
            "03 Track Three.m4a".into(),
        ],
        vec![
            "Mr Spring".into(),
            "04 \u{41f}\u{451}\u{442}\u{440}.ogg".into(),
        ],
    ];
    wanted.sort();
    assert_eq!(listed, wanted);
    for change in &plan.changes {
        assert!(change.tag_changes.is_empty() && change.cover_change.is_none());
        assert!(!change.copy);
    }
    assert!(
        plan.description
            .starts_with(&format!("Rename folder Mr Spring to {SPRING_FTP}")),
        "{}",
        plan.description
    );
}

/// 9: Apply gives the folder the previewed name and changes nothing in it or
/// next to it. Undo gives everything back, and Redo does it again.
#[test]
fn apply_renames_to_the_previewed_name_and_undo_gives_the_old_one_back() {
    let shelf = deep_shelf("apply");
    std::fs::create_dir(shelf.parent.join("Other Release")).unwrap();
    std::fs::write(shelf.parent.join("Other Release").join("A B.txt"), b"x").unwrap();
    let before = tree(&shelf.folder);
    let mut app = shelf.open();

    let plan = app.preview_folder_rename(SPRING, &ftp_rules()).unwrap();
    assert_eq!(shelf.names(), ["Mr Spring", "Other Release"], "a preview");
    let to = shelf.parent.join(new_name(&app, &plan));

    let batch = app.apply(&plan).unwrap();
    assert_eq!(shelf.names(), ["Other Release", SPRING_FTP]);
    assert_eq!(app.library_root(), to);
    assert_eq!(tree(&to), before);

    app.undo(batch.id).unwrap();
    assert_eq!(shelf.names(), ["Mr Spring", "Other Release"]);
    assert_eq!(app.library_root(), shelf.folder);
    assert_eq!(tree(&shelf.folder), before);

    app.redo_with(&mut |_| {}).unwrap();
    assert_eq!(shelf.names(), ["Other Release", SPRING_FTP]);
    assert_eq!(tree(&to), before);
    assert_eq!(
        tree(&shelf.parent.join("Other Release")),
        BTreeMap::from([(vec!["A B.txt".to_string()], Some(b"x".to_vec()))])
    );
}

/// 9: Undo in a new session, with only the journal on disk.
#[test]
fn undo_gives_the_old_name_back_after_a_restart() {
    let shelf = deep_shelf("restart");
    let before = tree(&shelf.folder);
    let batch = {
        let mut app = shelf.open();
        let plan = app.preview_folder_rename(SPRING, &ftp_rules()).unwrap();
        app.apply(&plan).unwrap()
    };
    let mut app = shelf.open_at(&shelf.parent.join(SPRING_FTP));
    app.undo(batch.id).unwrap();
    assert_eq!(shelf.names(), ["Mr Spring"]);
    assert_eq!(app.library_root(), shelf.folder);
    assert_eq!(tree(&shelf.folder), before);
}

/// 9: the final name is taken between the preview and Apply. Nothing moves, and
/// what took the name stays.
#[test]
fn apply_does_not_replace_a_folder_that_took_the_name_after_the_preview() {
    let shelf = deep_shelf("race");
    let before = tree(&shelf.folder);
    let mut app = shelf.open();
    let plan = app.preview_folder_rename(SPRING, &ftp_rules()).unwrap();
    let to = shelf.parent.join(new_name(&app, &plan));
    std::fs::create_dir(&to).unwrap();
    std::fs::write(to.join("mine.txt"), b"mine").unwrap();

    assert!(app.apply(&plan).is_err());
    assert_eq!(shelf.names(), ["Mr Spring", SPRING_FTP]);
    assert_eq!(app.library_root(), shelf.folder);
    assert_eq!(tree(&shelf.folder), before);
    assert_eq!(
        tree(&to),
        BTreeMap::from([(vec!["mine.txt".to_string()], Some(b"mine".to_vec()))])
    );
}

// ---------------------------------------------------------------------------
// 10. Without rules
// ---------------------------------------------------------------------------

/// 10: no rules, and presets that have no rule to run on the name.
#[test]
fn without_rules_the_name_is_the_one_that_the_mask_gives() {
    let shelf = Shelf::new("no-rules", "incoming");
    shelf.song(&["01 Track One.flac"], &spring_tags());
    shelf.song(&["CD 1", "02 Track Two.mp3"], &spring_tags());
    let before = tree(&shelf.folder);
    let mut app = shelf.open();
    let wanted = "Mr Spring - Voyager 1.56 (FESCD 43) (1998)";
    for groups in [
        vec![],
        vec![preset("filename", vec![])],
        vec![on_name(disabled(case("lower")))],
        vec![shipped("Standard values"), shipped("File extension")],
    ] {
        assert_eq!(renamed(&app, SPRING, &groups), wanted, "{groups:?}");
    }

    let plan = app.preview_folder_rename(SPRING, &[]).unwrap();
    assert_eq!(
        plan.description,
        format!("Rename folder incoming to {wanted}")
    );
    let batch = app.apply(&plan).unwrap();
    assert_eq!(shelf.names(), [wanted]);
    assert_eq!(tree(&shelf.parent.join(wanted)), before);
    app.undo(batch.id).unwrap();
    assert_eq!(shelf.names(), ["incoming"]);
    assert_eq!(tree(&shelf.folder), before);
}

/// 10: the checks of the name without rules.
#[test]
fn without_rules_the_refusals_are_the_same() {
    let shelf = Shelf::new("no-rules-refusals", "incoming");
    shelf.song(&["01.flac"], &[(TagField::Album, "Mr Spring")]);
    shelf.song(&["02.flac"], &[(TagField::Album, "Mr Autumn")]);
    std::fs::create_dir(shelf.parent.join("Taken")).unwrap();
    let app = shelf.open();
    let FolderRenameRefusal::Disagree { first, second } = refused(&app, "%album%", &[]) else {
        panic!("another refusal");
    };
    let mut names = [first, second];
    names.sort();
    assert_eq!(names, ["Mr Autumn", "Mr Spring"]);
    assert_eq!(refused(&app, "incoming", &[]), FolderRenameRefusal::Same);
    assert_eq!(
        refused(&app, "Taken", &[]),
        FolderRenameRefusal::Exists {
            name: "Taken".to_string()
        }
    );
    assert_eq!(renamed(&app, "AC: DC?", &[]), "AC - DC");
}

// ---------------------------------------------------------------------------
// 11. A malformed rule
// ---------------------------------------------------------------------------

/// 11: an error and not a plan, wherever the malformed rule is: alone, after a
/// good rule, or aimed at something other than the name.
#[test]
fn a_malformed_rule_is_an_error_and_nothing_is_staged() {
    let shelf = Shelf::with_album("malformed", "Alpha Beta");
    let before = tree(&shelf.folder);
    let app = shelf.open();
    let unclosed = || regex("(unclosed", "x");
    for groups in [
        vec![on_name(unclosed())],
        vec![on_name(case("lower")), on_name(unclosed())],
        vec![preset("filename", vec![case("lower"), unclosed()])],
        vec![preset("tags", vec![unclosed()])],
        vec![preset("fileext", vec![unclosed()])],
    ] {
        let result = app.preview_folder_rename("%album%", &groups);
        assert!(
            matches!(result, Err(AppError::Transform(_))),
            "{groups:?} gave {result:?}"
        );
    }
    for malformed in [rule("no such rule"), case("no such style")] {
        let result = app.preview_folder_rename("%album%", &[on_name(malformed.clone())]);
        assert!(
            matches!(result, Err(AppError::UnknownTransform(_))),
            "{malformed:?} gave {result:?}"
        );
    }
    let bad_mask = TransformRuleDto {
        to: "%no such field%".to_string(),
        ..rule("format")
    };
    let result = app.preview_folder_rename("%album%", &[preset("album", vec![bad_mask])]);
    assert!(
        matches!(result, Err(ref error) if !matches!(error, AppError::FolderRename(_))),
        "{result:?}"
    );
    assert_eq!(shelf.names(), ["incoming"]);
    assert_eq!(tree(&shelf.folder), before);
    assert!(app.history().unwrap().is_empty());
}

/// 11 with the guide: a disabled rule contributes nothing, so a malformed one
/// that is off is no error.
#[test]
fn a_malformed_rule_that_is_disabled_is_no_error() {
    let shelf = Shelf::with_album("malformed-off", "Alpha Beta");
    let group = preset(
        "filename",
        vec![disabled(regex("(unclosed", "x")), case("lower")],
    );
    assert_eq!(renamed(&shelf.open(), "%album%", &[group]), "alpha beta");
}

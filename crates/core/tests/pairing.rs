//! Pairing files with release tracks (`tagrex_core::pairing`).
//!
//! Two kinds of cases, in one JSON shape:
//!
//! - `tests/fixtures/pairing/*.json`: small made-up folders, one per rule,
//!   each saying what every file must pair with. They run everywhere.
//! - Real folders with the right track marked by hand, which stay on the
//!   machine of whoever marked them (they describe a private music
//!   collection). Point `TAGREX_PAIRING_DATA` at such a file to score the
//!   rules against it; without it that test does nothing.
//!
//! A case: `{ "name", "files": [{ "title", "track", "disc", "folder",
//! "secs" }], "tracks": [{ "position", "disc", "title", "secs" }] }` plus
//! either `"expect"` (made-up cases: per file `null` or `{ "track", "basis",
//! "waits" }`) or `"truth"` (real cases: per file the right track index,
//! `-1` for a file not on the release, `-2` when nobody can tell, `100 + j`
//! for a second copy of track `j`, right when paired with `j` or left alone).

use std::path::{Path, PathBuf};

use serde_json::Value;
use tagrex_core::pairing::{pair, Basis, Pair, PairFile, PairTrack};

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn secs(value: &Value) -> Option<u64> {
    value.get("secs").and_then(Value::as_u64)
}

fn files_of(case: &Value) -> Vec<PairFile> {
    case["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| PairFile {
            title: text(f, "title"),
            track: text(f, "track"),
            disc: text(f, "disc"),
            folder: text(f, "folder"),
            secs: secs(f),
            isrc: text(f, "isrc"),
            name: text(f, "name"),
            placeholder: text(f, "placeholder"),
        })
        .collect()
}

fn tracks_of(case: &Value) -> Vec<PairTrack> {
    case["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| PairTrack {
            position: text(t, "position"),
            disc: t.get("disc").and_then(Value::as_u64).map(|d| d as u32),
            title: text(t, "title"),
            secs: secs(t),
            isrc: text(t, "isrc"),
        })
        .collect()
}

fn basis_name(basis: &Basis) -> &'static str {
    match basis {
        Basis::Isrc => "isrc",
        Basis::Length => "length",
        Basis::Title {
            close: false,
            moved: false,
        } => "title",
        Basis::Title {
            close: true,
            moved: false,
        } => "close-title",
        Basis::Title { moved: true, .. } => "moved-title",
        Basis::LengthMoved | Basis::LengthNoDisc | Basis::LengthNotNumber { .. } => "length-moved",
        Basis::Disagree { .. } => "disagree",
        Basis::Number => "number",
    }
}

fn describe(pair: &Option<Pair>) -> String {
    match pair {
        None => "unpaired".to_string(),
        Some(p) => format!(
            "track {} by {}{}",
            p.track,
            basis_name(&p.basis),
            if p.waits { ", waits" } else { "" }
        ),
    }
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pairing")
}

#[test]
fn made_up_folders_pair_as_each_rule_says() {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(fixture_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    entries.sort();
    assert!(!entries.is_empty(), "no pairing fixtures found");
    let mut failures = Vec::new();
    for path in entries {
        let case: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let name = text(&case, "name");
        let pairing = pair(&files_of(&case), &tracks_of(&case));
        for (i, want) in case["expect"].as_array().unwrap().iter().enumerate() {
            let got = &pairing.pairs[i];
            let ok = match (want.is_null(), got) {
                (true, None) => true,
                (false, Some(p)) => {
                    want["track"].as_u64() == Some(p.track as u64)
                        && want["basis"].as_str() == Some(basis_name(&p.basis))
                        && want["waits"].as_bool() == Some(p.waits)
                }
                _ => false,
            };
            if !ok {
                failures.push(format!(
                    "{name}: file {i}: want {want}, got {}",
                    describe(got)
                ));
            }
        }
        if let Some(discs) = case.get("discs").and_then(Value::as_str) {
            let got = format!("{:?}", pairing.discs).to_lowercase();
            if got != discs {
                failures.push(format!("{name}: discs from {got}, want {discs}"));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Score {
    files: u32,
    right: u32,
    unpaired_ok: u32,
    silent_wrong: u32,
    asked_wrong: u32,
    missed: u32,
    unknown: u32,
    waits: u32,
}

/// Scores the rules against real folders kept outside the repository. Set
/// `TAGREX_PAIRING_DATA` to a JSON file `{ "sets": [{ "label", "cases",
/// "expect"? }] }`; `expect` holds the totals the set must give, with the
/// keys of [`Score`]. Run with `--nocapture` to see every miss.
#[test]
fn real_folders_never_pair_wrongly_without_asking() {
    let Ok(path) = std::env::var("TAGREX_PAIRING_DATA") else {
        return;
    };
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut failures = Vec::new();
    for set in data["sets"].as_array().unwrap() {
        let label = text(set, "label");
        let mut score = Score::default();
        let mut notes = Vec::new();
        for case in set["cases"].as_array().unwrap() {
            let name = text(case, "name");
            let tracks = tracks_of(case);
            let pairing = pair(&files_of(case), &tracks);
            for (i, truth) in case["truth"].as_array().unwrap().iter().enumerate() {
                score.files += 1;
                let got = &pairing.pairs[i];
                let mut truth = truth.as_i64().unwrap();
                let copy = truth >= 100;
                if copy {
                    truth -= 100;
                }
                if got.is_some_and(|p| p.waits) {
                    score.waits += 1;
                }
                let title = text(&case["files"][i], "title");
                if truth == -2 {
                    score.unknown += 1;
                    continue;
                }
                match got {
                    None if truth == -1 || copy => score.unpaired_ok += 1,
                    None => {
                        score.missed += 1;
                        notes.push(format!("  missed {name} #{} {title:?}", i + 1));
                    }
                    Some(p) if p.track as i64 == truth => {
                        score.right += 1;
                        if p.waits {
                            notes.push(format!(
                                "  asks (right) {name} #{} {title:?}: {}",
                                i + 1,
                                describe(got)
                            ));
                        }
                    }
                    Some(p) => {
                        if p.waits {
                            score.asked_wrong += 1;
                        } else {
                            score.silent_wrong += 1;
                        }
                        notes.push(format!(
                            "  {} {name} #{} {title:?} -> {} {:?} ({})",
                            if p.waits {
                                "asks, WRONG"
                            } else {
                                "SILENT WRONG"
                            },
                            i + 1,
                            tracks[p.track].position,
                            tracks[p.track].title,
                            describe(got)
                        ));
                    }
                }
            }
        }
        println!("== {label}: {score:?}\n{}", notes.join("\n"));
        if score.silent_wrong > 0 {
            failures.push(format!(
                "{label}: {} silent wrong pairs",
                score.silent_wrong
            ));
        }
        if let Some(expect) = set.get("expect") {
            let field = |k: &str| expect.get(k).and_then(Value::as_u64).map(|n| n as u32);
            let checks = [
                ("right", score.right),
                ("unpaired_ok", score.unpaired_ok),
                ("silent_wrong", score.silent_wrong),
                ("asked_wrong", score.asked_wrong),
                ("missed", score.missed),
                ("unknown", score.unknown),
                ("waits", score.waits),
            ];
            for (key, got) in checks {
                if let Some(want) = field(key) {
                    if want != got {
                        failures.push(format!("{label}: {key} {got}, want {want}"));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

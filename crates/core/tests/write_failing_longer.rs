//! #1093, criterion 6: errors that last longer, errors in more than one batch, and
//! the time that a write takes on a disk on which nothing works any more. The way to
//! make the system calls fail is that of `write_failing_steps.rs`.
//!
//! "An error passes after a short time" is up to 2 seconds. The tests wait for many
//! files at the same time, each file on one thread.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod failing_calls;
mod low_room_writes;
mod lyrics_fixture;
mod mka_fixture;
mod mka_room_fixture;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use failing_calls::calls::{self, Fault, Then};
use failing_calls::*;
use low_room_writes::*;
use lyrics_fixture::*;
use mka_fixture as mka;
use tagrex_core::journal::{BatchId, UndoJournal, VecJournal};
use tagrex_core::model::{TagEngine, TagField};
use tagrex_core::plan::{ChangePlan, Executor, FileChange, PlanError};

fn apply(
    folder: &Folder,
    change: FileChange,
    journal: &mut VecJournal,
) -> Result<BatchId, PlanError> {
    let plan: ChangePlan = plan(vec![change]);
    Executor::apply(&plan, journal, std::slice::from_ref(&folder.0)).map(|batch| batch.id)
}

/// An apply with `fault`: it is done, or the file is as before, the error does not say
/// that something is not back, and no batch stays.
fn check_apply(batch: &Batch, fault: Fault, wrong: &mut Vec<String>) {
    let failed = batch.apply_with(fault, wrong);
    let mut add = |what: &str| wrong.push(format!("{}, {fault:?}: {what}", batch.write.name));
    if !failed {
        add("no call failed");
    }
}

/// The error lasts for `time`, from each of the steps on.
fn an_error_that_lasts(time: Duration, writes: Vec<Write>) {
    all_at_once(writes, |write| {
        let batch = Batch::new(write);
        let mut wrong = Vec::new();
        for step in some_steps(batch.steps) {
            check_apply(
                &batch,
                Fault::Step(step, Then::NothingFor(time)),
                &mut wrong,
            );
        }
        wrong
    });
}

#[test]
fn c6_an_error_of_700_ms_leaves_the_file() {
    an_error_that_lasts(Duration::from_millis(700), writes());
}

#[test]
fn c6_an_error_of_1800_ms_leaves_the_file() {
    let fields = |write: &Write| matches!(write.action, Action::Fields | Action::Images);
    let some = writes().into_iter().filter(fields).collect();
    an_error_that_lasts(Duration::from_millis(1800), some);
}

/// The same when the request to store the file is what fails for a time.
#[test]
fn c5_c6_a_store_error_that_passes_leaves_the_file() {
    all_at_once(writes(), |write| {
        let batch = Batch::new(write);
        let mut wrong = Vec::new();
        let time = Duration::from_millis(700);
        check_apply(&batch, Fault::SyncFor(time), &mut wrong);
        wrong
    });
}

/// Fields and images in one change, as an import writes them: one step fails, and
/// then everything works, or one cut fails too.
#[test]
fn c6_an_import_with_a_step_that_fails_leaves_the_file() {
    all_at_once(imports(), |write| {
        let batch = Batch::new(write);
        let mut wrong = Vec::new();
        for step in 0..batch.steps {
            for then in [Then::Works, Then::OneCutFails] {
                check_apply(&batch, Fault::Step(step, then), &mut wrong);
            }
        }
        wrong
    });
}

/// Whether the undo of `write` is one write into the file: only fields or only images
/// change, and the format has no second tag.
fn is_one_write(write: &Write, kind: Kind) -> bool {
    let one = matches!(
        write.action,
        Action::Fields | Action::Images | Action::NoImages
    );
    one && !ID3V2_KINDS.contains(&kind)
}

/// The audio of a file of `kind` that is whole, in pieces that no write splits.
fn audio(kind: Kind, file: &[u8]) -> Vec<Vec<u8>> {
    let find = |name: &[u8]| {
        let at = file.windows(name.len()).position(|part| part == name);
        at.unwrap_or_else(|| panic!("{kind:?}: no {name:?}"))
    };
    let chunk = |name: &[u8; 4], little: bool| {
        let at = find(name) + 4;
        let size: [u8; 4] = file[at..at + 4].try_into().unwrap();
        let size = if little {
            u32::from_le_bytes(size)
        } else {
            u32::from_be_bytes(size)
        };
        file[at + 4..][..size as usize].to_vec()
    };
    match kind {
        Kind::Mp3 => vec![mpeg_audio()],
        Kind::Aac => vec![adts_audio()],
        Kind::Aiff => vec![chunk(b"SSND", false)],
        Kind::Wav => vec![chunk(b"data", true)],
        Kind::Flac => {
            // Behind the metadata blocks: a flag for the last one, then 24 bits of size.
            let mut at = 4;
            loop {
                let last = file[at] & 0x80 != 0;
                let size = u32::from_be_bytes([0, file[at + 1], file[at + 2], file[at + 3]]);
                at += 4 + size as usize;
                if last {
                    return vec![file[at..].to_vec()];
                }
            }
        }
        // The packets behind the headers, of which the second one has the comments.
        Kind::Ogg | Kind::Opus => ogg_packets(file).split_off(2),
        Kind::M4a => {
            let at = find(b"mdat");
            let size = u32::from_be_bytes(file[at - 4..at].try_into().unwrap());
            vec![file[at - 4..at - 4 + size as usize].to_vec()]
        }
        Kind::WavPack | Kind::Ape | Kind::Mpc => vec![file[..find(b"APETAGEX")].to_vec()],
        Kind::Mka => {
            let (_, segment) = mka::header_and_segment(file, "audio");
            let clusters = segment.all(mka::id::CLUSTER).into_iter();
            clusters
                .map(|cluster| cluster.body(file).to_vec())
                .collect()
        }
    }
}

/// Whether `file` has the audio of `whole`, a file that is not damaged.
fn has_audio(kind: Kind, whole: &[u8], file: &[u8]) -> bool {
    let expected = audio(kind, whole);
    assert!(expected.iter().any(|piece| !piece.is_empty()), "{kind:?}");
    if matches!(kind, Kind::Ogg | Kind::Opus) {
        return std::panic::catch_unwind(|| audio(kind, file)).is_ok_and(|now| now == expected);
    }
    let has = |piece: &Vec<u8>| file.windows(piece.len()).any(|part| part == piece);
    expected.iter().all(has)
}

/// The check above sees one other byte in the audio.
#[test]
fn damaged_audio_is_seen() {
    for kind in ALL {
        let good = song(kind);
        assert!(has_audio(kind, &good, &good), "{kind:?}");
        let piece = audio(kind, &good).pop().unwrap();
        let mut pieces = good.windows(piece.len());
        let at = pieces.rposition(|part| part == piece).unwrap();
        let mut bad = good.clone();
        bad[at + piece.len() - 1] ^= 0xFF;
        assert!(!has_audio(kind, &good, &bad), "{kind:?}");
    }
}

/// Undo batch `id` with `fault`. An undo can stop inside a file, and then the next one
/// finishes it without a question. The file is never damaged on the way: it can be
/// read, has all its audio, and each field and the images are the old or the new ones.
/// When its undo is one write, it has the bytes from before or from after it.
fn check_undo(
    batch: &Batch,
    journal: &mut VecJournal,
    id: BatchId,
    fault: Fault,
    after: &[Vec<u8>; 2],
) -> Vec<String> {
    let mut wrong = Vec::new();
    let name = &batch.write.name;
    let kind = ALL
        .into_iter()
        .find(|kind| name.starts_with(&format!("{kind:?}:")));
    let kind = kind.unwrap();
    let mut add = |what: String| wrong.push(format!("{name}, {fault:?}: {what}"));
    let roots = std::slice::from_ref(&batch.folder.0);
    let is = |now: &[Vec<u8>; 2], one: &[Vec<u8>; 2]| {
        // The first file has no fault, so it can be undone already.
        let first = [now[0].clone(), one[1].clone()];
        batch.same(now, &first)
    };
    let before = batch.bytes();
    let (result, _, failed) = calls::with(&batch.path, fault, || {
        Executor::undo(journal, id, roots).map(drop)
    });
    if !failed {
        add("no call failed".to_string());
    }
    let now = batch.bytes();
    if now[0] != before[0] && now[0] != after[0] {
        add("the first file has other bytes".to_string());
    }
    if let Err(error) = result {
        let whole = is(&now, &before) || is(&now, after);
        if !whole && is_one_write(&batch.write, kind) {
            add(format!(
                "{error}, and the file has {} (as before the undo), {} (as after it)",
                difference(&before[1], &now[1]),
                difference(&after[1], &now[1])
            ));
        }
        if !has_audio(kind, &after[1], &now[1]) {
            add(format!("{error}, and the audio is not complete"));
        }
        let read = [&before, &now, after].map(|bytes| batch.read(&bytes[1]));
        let [Some((new, new_images)), now, Some((old, old_images))] = read else {
            panic!("{name}: the file cannot be read without a fault");
        };
        match now {
            None => add(format!("{error}, and the file cannot be read")),
            Some((tags, images)) => {
                for field in new.keys().chain(old.keys()).chain(tags.keys()) {
                    let value = tags.get(field);
                    if value != new.get(field) && value != old.get(field) {
                        add(format!("{error}, and {field:?} is {value:?}"));
                    }
                }
                if images != new_images && images != old_images {
                    add(format!("{error}, and it has {} other images", images.len()));
                }
            }
        }
        if !journal
            .batches()
            .unwrap()
            .iter()
            .any(|batch| batch.id == id)
        {
            add(format!("{error}, and the batch is gone"));
            return wrong;
        }
        if let Err(again) = Executor::undo(journal, id, roots) {
            add(format!("{error}, and the next undo: {again}"));
            return wrong;
        }
    }
    let now = batch.bytes();
    if !batch.same(&now, after) {
        add(format!("in the end {}", difference(&after[1], &now[1])));
    }
    wrong
}

/// The undo of an import has more than one write into one file, so it can stop between
/// them.
#[test]
fn c6_the_undo_of_an_import_with_a_step_that_fails_can_be_finished() {
    all_at_once(imports(), |write| {
        let batch = Batch::new(write);
        let mut wrong = Vec::new();
        let start = |fault| {
            batch.put(&batch.original);
            let mut journal = VecJournal::new();
            batch.apply(&mut journal).unwrap();
            let id = journal.batches().unwrap()[0].id;
            (journal, id, fault)
        };
        // How many steps the undo has, and what it makes.
        let (mut journal, ..) = start(Fault::None);
        let (done, calls, _) = calls::with(&batch.path, Fault::None, || batch.undo(&mut journal));
        done.unwrap();
        let after = batch.bytes();
        let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
        for step in 0..steps.count() {
            let (mut journal, id, fault) = start(Fault::Step(step, Then::Works));
            wrong.extend(check_undo(&batch, &mut journal, id, fault, &after));
        }
        wrong
    });
}

/// Batch 1 of `batch`, then batch 2 with `fault`, which cannot be put back, and the
/// undo of batch 2. Gives batch 1.
fn after_a_second_batch(batch: &Batch, fault: Fault) -> Result<(VecJournal, BatchId), String> {
    batch.put(&batch.original);
    let mut journal = VecJournal::new();
    batch.apply(&mut journal)?;
    let first = journal.batches().unwrap()[0].id;
    let tags = TagEngine::read(&batch.path).unwrap().tags;
    let long = "Third comment ".repeat(1000);
    let change = |name: TagField, new: &str| {
        field(name.clone(), tags.get(&name).map(String::as_str), Some(new))
    };
    let second = FileChange {
        path: batch.path.clone(),
        tag_changes: vec![
            change(TagField::Title, "Third title"),
            change(TagField::Comment, long.trim_end()),
        ],
        ..FileChange::default()
    };
    let (result, _, _) = calls::with(&batch.path, fault, || {
        apply(&batch.folder, second, &mut journal)
    });
    match result {
        Err(PlanError::RollbackIncomplete { .. }) => {}
        Err(error) => return Err(format!("the second batch: {error}")),
        Ok(_) => return Err("the second batch: a success".to_string()),
    }
    let batches = journal.batches().unwrap();
    let second = batches.iter().find(|batch| batch.id != first);
    let second = second.ok_or("the second batch is gone")?.id;
    Executor::undo(&mut journal, second, std::slice::from_ref(&batch.folder.0))
        .map_err(|error| format!("the undo of the second batch: {error}"))?;
    Ok((journal, first))
}

/// After [`after_a_second_batch`] the undo of batch 1 gets an error that passes.
fn check_first_undo(batch: &Batch, second: Fault) -> Result<Vec<String>, String> {
    let mut wrong = Vec::new();
    // Without an error first: the steps of the last undo, and what it makes.
    let (mut journal, first) = after_a_second_batch(batch, second)?;
    let roots = std::slice::from_ref(&batch.folder.0);
    let (done, calls, _) = calls::with(&batch.path, Fault::None, || {
        Executor::undo(&mut journal, first, roots).map(drop)
    });
    done.map_err(|error| format!("the last undo: {error}"))?;
    let after = batch.bytes();
    if batch.read(&after[1]) != batch.read(&batch.original[1]) {
        let name = &batch.write.name;
        wrong.push(format!("{name}, {second:?}: other tags after both undos"));
    }
    let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
    for step in some_steps(steps.count()) {
        let fault = Fault::Step(step, Then::NothingFor(Duration::from_millis(30)));
        let (mut journal, first) = after_a_second_batch(batch, second)?;
        wrong.extend(check_undo(batch, &mut journal, first, fault, &after));
    }
    Ok(wrong)
}

/// What one batch leaves behind for the next ones: the second batch cannot be put
/// back for sure and is undone, and then the undo of the first one gets an error that
/// passes. All of it is on one thread, as in the app.
#[test]
fn c6_a_batch_that_was_not_put_back_does_not_change_a_later_undo() {
    all_at_once(writes(), |write| {
        let batch = Batch::new(write);
        check_first_undo(&batch, Fault::Sync { always: true })
            .unwrap_or_else(|error| vec![format!("{}: {error}", batch.write.name)])
    });
}

/// The same when the file really has other bytes after the second batch, because no
/// cut works. The undo of that batch is not possible for each file then, so this
/// takes the first step after which it is.
#[test]
fn c6_a_batch_that_left_other_bytes_does_not_change_a_later_undo() {
    let done = AtomicUsize::new(0);
    let fields = |write: &Write| write.action == Action::Fields;
    all_at_once(writes().into_iter().filter(fields).collect(), |write| {
        let batch = Batch::new(write);
        for step in some_steps(12) {
            let second = Fault::Step(step, Then::NoCutWorks);
            if let Ok(wrong) = check_first_undo(&batch, second) {
                println!("{}: {second:?}", batch.write.name);
                done.fetch_add(1, Relaxed);
                return wrong;
            }
        }
        Vec::new()
    });
    assert!(done.into_inner() > 0, "no second batch left other bytes");
}

// ---------------------------------------------------------------------------
// The time on a disk on which nothing works any more
// ---------------------------------------------------------------------------

/// An MKA with so many clusters, each with its `Position`, right after the tags. No
/// `SeekHead` can point at tags behind the clusters, so longer tags move the audio.
fn mka_without_room(clusters: usize) -> Vec<u8> {
    let head = mka::standard_head(Some("Song Title"), Some(1000.0));
    let first = head.len() + 1;
    let children = mka_room_fixture::settle(|starts| {
        let start = |at: usize| starts.get(at).map_or(0, |start| *start as u64);
        let mut children = head.clone();
        children.push(mka_room_fixture::positions_tags());
        for n in 0..clusters {
            let at = first + n;
            let before = (n > 0).then(|| start(at) - start(at - 1));
            children.push(mka_room_fixture::positioned_cluster(n, start(at), before));
        }
        children
    });
    mka::mka(&children)
}

fn first_cluster(path: &Path) -> usize {
    let bytes = std::fs::read(path).unwrap();
    mka::find_id(&bytes, mka::id::CLUSTER)
}

/// How long the apply takes when nothing works from the step on that `at` gives for
/// the number of steps.
fn time_of_a_dead_disk(clusters: usize, at: impl Fn(usize) -> usize) -> Duration {
    let folder = Folder::new(&format!("dead-disk-{clusters}"));
    let bytes = mka_without_room(clusters);
    let path = folder.file("Песня.mka", &bytes);
    let before = first_cluster(&path);
    let mut journal = VecJournal::new();
    let change = Action::Fields.change(&path);
    let (done, calls, _) = calls::with(&path, Fault::None, || {
        apply(&folder, change.clone(), &mut journal)
    });
    done.unwrap();
    assert!(first_cluster(&path) > before, "the audio did not move");
    let steps = calls.iter().filter(|call| **call != calls::Call::Sync);
    let step = at(steps.count());

    std::fs::write(&path, &bytes).unwrap();
    let mut journal = VecJournal::new();
    let fault = Fault::Step(step, Then::Nothing);
    let started = Instant::now();
    let (result, _, failed) = calls::with(&path, fault, || apply(&folder, change, &mut journal));
    let time = started.elapsed();
    assert!(failed && result.is_err(), "{clusters} clusters: {result:?}");
    time
}

/// Each step that puts a cluster back fails. The app cannot wait for each of them.
#[test]
fn c6_a_dead_disk_does_not_hold_up_an_mka_with_many_clusters() {
    for (what, at) in [
        ("the second step", (|_| 1) as fn(usize) -> usize),
        ("the middle", |steps| steps / 2),
    ] {
        let [few, many, more] = [4, 40, 160].map(|clusters| time_of_a_dead_disk(clusters, at));
        println!("from {what} on: {few:?}, {many:?}, {more:?}");
        let limit = Duration::from_secs(5);
        assert!(many < limit, "from {what} on, 40 clusters: {many:?}");
        assert!(more < limit, "from {what} on, 160 clusters: {more:?}");
        let grown = more.saturating_sub(few);
        let slack = Duration::from_secs(2);
        assert!(
            grown < slack,
            "from {what} on: {few:?} for 4, {more:?} for 160"
        );
    }
}

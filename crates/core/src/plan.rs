//! The transactional change pipeline — the heart of TagRex.
//!
//! ```text
//! source of changes --> plan --> preview --> apply --> undo journal
//! ```
//!
//! Everything else (masks, transforms, online providers) is just a producer
//! of plans. **No module writes tags or renames files directly; all writes go
//! through [`Executor`].** This is an invariant, not a preference.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::journal::{
    AppliedAudio, AppliedBatch, AppliedCovers, AppliedFile, AppliedValue, BatchId, CopyStamp,
    FileLyricsFrame, FileOlderTag, FileRevision, JournalError, LeftOlderTag, StoredItems,
    UndoJournal,
};
use crate::model::{
    former_custom_field_at, is_matroska, is_storable_custom_name_at, new_image_bytes, CoverArt,
    Id3v2Revision, TagBlockContent, TagBlockKind, TagEngine, TagField, TagIoError, TrackFile,
    LYRICS,
};
use crate::room::{self, Planned};

/// A change to a single tag field: `old` is what preview shows as "current",
/// `new` is what will be written. `None` means the field is absent/removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub field: TagField,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// A change to the file's embedded images (#56). Both sides are the WHOLE set:
/// `old` is what the file carries and what undo writes back, `new` is what
/// replaces it, and an empty side means no images at all.
///
/// A snapshot rather than a list of per-image operations, because an embedded
/// picture has no stable identity to address. Adding, replacing, removing,
/// reordering and retyping all become the same change, its undo is trivially
/// the other side, and the staleness check stays one comparison.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CoverChange {
    pub old: Vec<CoverArt>,
    pub new: Vec<CoverArt>,
}

/// A change to one whole tag block (#47, #205). Both sides are the WHOLE block,
/// the way [`CoverChange`]'s are the whole image set: `old` is what the file
/// carries and what undo writes back, `new` is what replaces it, and `None` on
/// either side means no block of that kind at all.
///
/// One shape for three operations, because they are the same write with
/// different ends: stripping a block is `new: None`, giving a file a block it
/// lacked is `old: None`, and rewriting one in place — a different ID3v2
/// revision, say — is both sides present. A conversion between two kinds is two
/// of these, one per kind, which is why this is per-kind rather than a
/// from/to pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockChange {
    pub kind: TagBlockKind,
    /// Which ID3v2 revision to write, for the ID3v2 block only. `None` follows
    /// the app-wide preference (#79), which is what a removal's undo and an
    /// ordinary write both want; a conversion sets it deliberately.
    pub revision: Option<Id3v2Revision>,
    /// The revision the block was in, so undo puts that back rather than
    /// whatever the app-wide preference happens to say. A revision is part of
    /// what the block *was*, and an undo that quietly leaves a 2.3 file as 2.4
    /// has not undone anything the user can see.
    pub old_revision: Option<Id3v2Revision>,
    /// The ID3v2 block as it was, in bytes, so undo puts it back frame for
    /// frame instead of rebuilding it from `old` (#206); likewise the Vorbis
    /// comment block, comment for comment (#669). `None` for every other kind,
    /// and for a change that creates a block rather than replacing one.
    ///
    /// Pictures are not in here — they are in `old` — so restoring takes both.
    pub old_bytes: Option<Vec<u8>>,
    pub old: Option<TagBlockContent>,
    pub new: Option<TagBlockContent>,
    /// Whether this rewrites the Latin-1 text of the ID3v2 block in Unicode
    /// (#698). The block says the same before and after, so both sides are the
    /// same content, and only `old_bytes` can put the old spelling back.
    pub text_to_unicode: bool,
}

impl BlockChange {
    /// Strip a block, keeping what it held so undo can rebuild it.
    pub fn removal(kind: TagBlockKind, removed: TagBlockContent) -> Self {
        Self {
            kind,
            revision: None,
            old_revision: None,
            old_bytes: None,
            old: Some(removed),
            new: None,
            text_to_unicode: false,
        }
    }

    /// Whether this only changes which revision the ID3v2 block is written in,
    /// leaving its contents alone — the 2.3 <-> 2.4 switch (#205).
    ///
    /// Worth telling apart because it can be done without rebuilding the block,
    /// and so without losing the frames a rebuild cannot carry.
    fn is_revision_only(&self) -> bool {
        self.kind == TagBlockKind::Id3v2
            && !self.text_to_unicode
            && self.old.is_some()
            && self.old == self.new
    }

    /// Whether undoing this change would put the block back whole.
    ///
    /// True when the bytes of the old block were kept (#206), which makes the
    /// restore frame-for-frame whatever the kind; otherwise it falls back to
    /// what a rebuild from the model's view can manage, which is ID3v1 alone —
    /// see [`TagBlockContent::exact`]. The preview says so before the change is
    /// staged, which is the only warning the user gets.
    pub fn exact(&self) -> bool {
        self.old_bytes.is_some() || TagBlockContent::exact(self.kind)
    }
}

/// All changes planned for one file.
#[derive(Debug, Clone, Default)]
pub struct FileChange {
    pub path: PathBuf,
    pub tag_changes: Vec<FieldChange>,
    /// Planned cover-art change, if any.
    pub cover_change: Option<CoverChange>,
    /// Whole-block changes for this file (#47, #205). A list because a file can
    /// carry several blocks and one operation can touch more than one of them —
    /// a conversion writes the target block and drops the source in the same
    /// change, and undoing half of that would be worse than not offering it.
    pub block_changes: Vec<BlockChange>,
    /// Planned rename, if any.
    pub rename_to: Option<PathBuf>,
    /// Whether `rename_to` is a COPY rather than a move (#153). The source is
    /// left exactly as it is — which is what makes copy the safe half of writing
    /// outside the library — so a copy change's tag and cover changes are
    /// written to the *copy*, never to the original. Undo removes the copy.
    pub copy: bool,
    /// Sidecar files that travel with this file's rename/move (#58): each a
    /// `(from, to)` pair. Detected at preview time and journaled with the plan so
    /// they move together and are restored together on undo. Empty when the file
    /// isn't renamed or the feature is off.
    pub sidecar_renames: Vec<(PathBuf, PathBuf)>,
}

/// The open folder renamed as a whole (#841): `from` becomes `to`, a sibling
/// under the same parent. One directory rename, so everything in the folder
/// goes with it, files the library does not list included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRename {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// A complete, previewable plan of changes over a set of files.
#[derive(Debug, Clone, Default)]
pub struct ChangePlan {
    /// Human-readable summary, inherited from the [`PlanSource`] that built
    /// the plan, and carried into the journal so history shows what a batch
    /// was (see [`AppliedBatch::description`]).
    pub description: String,
    /// The same description as a code and its values, encoded by the layer that
    /// knows what the encoding means (#268).
    ///
    /// Opaque here on purpose: the journal has to persist it so History can be
    /// rendered in whatever language is chosen *later*, but nothing in this
    /// crate reads it, and giving the core a serialization format for it would
    /// buy a dependency for a string it only ever stores and hands back.
    /// `None` for a plan built before this existed.
    pub message: Option<String>,
    pub changes: Vec<FileChange>,
    /// Whether to remove the folders a move empties (#153). Off by default, so
    /// a plain rename never prunes anything; the reorganize operation turns it
    /// on. Only directories this batch actually emptied are removed, and undo
    /// puts them back — see [`AppliedBatch::removed_dirs`].
    pub prune_empty_dirs: bool,
    /// Set when the plan renames the open folder itself (#841). Its changes are
    /// then only what that does to each listed file's path, for the preview:
    /// the executor renames the folder once instead of moving them one by one,
    /// and refuses a plan whose changes do anything else.
    pub folder_rename: Option<FolderRename>,
}

impl ChangePlan {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn file_count(&self) -> usize {
        self.changes.len()
    }
}

/// Anything that can produce a plan: a mask rename, a filename-to-tags
/// import, a provider release import, a transform chain over selected fields.
pub trait PlanSource {
    /// Human-readable description for the preview header and the journal.
    fn describe(&self) -> String;

    /// Build a plan against the current state of `files`. Must be pure:
    /// no I/O side effects, no writes.
    fn build_plan(&self, files: &[TrackFile]) -> Result<ChangePlan, PlanError>;
}

/// The only component allowed to write. Applies a plan and records the
/// applied batch in the journal so it can be rolled back — including after
/// an application restart.
///
/// Within a single file, tag writes happen before the rename: once a file is
/// renamed, the plan's path no longer points at it, so keeping the move last
/// means every tag write uses the original path and a failure mid-move leaves
/// the file at its old path with new tags — a recoverable state. Tag writing
/// and renaming are still separate *user* operations, each with its own tab in
/// the UI as taggers conventionally present them; a plan can carry either or
/// both.
pub struct Executor;

impl Executor {
    /// Apply a plan's tag changes and renames to disk, then record the batch
    /// so it can be rolled back.
    ///
    /// Every source path and every rename target is confined to `allowed_roots`:
    /// a plan touching a path that resolves outside all of them is rejected
    /// wholesale before anything is written. The entire plan is validated up
    /// front (root containment + staleness + rename collisions) so a bad file
    /// cannot leave the batch half-applied. A write that fails at run time
    /// anyway (a locked file, a share dropping out) is rolled back, best-effort,
    /// before the error is returned, so the library is left as it was (#441).
    ///
    /// There is more than one root because a reorganize can file tracks into a
    /// folder outside the open library (#153). That second root is not inferred
    /// from the plan — which would make the containment check circular — it is a
    /// destination the user picked, handed down from the caller and recorded on
    /// the batch so undo is still authorized for it after a restart.
    pub fn apply(
        plan: &ChangePlan,
        journal: &mut dyn UndoJournal,
        allowed_roots: &[PathBuf],
    ) -> Result<AppliedBatch, PlanError> {
        Self::apply_with(
            plan,
            journal,
            allowed_roots,
            &mut |_| {},
            &AtomicBool::new(false),
        )
    }

    /// [`Executor::apply`] that reports how far it has got and can be stopped
    /// (#437). `progress` is called before each step of the write phase;
    /// `cancel` is read between steps, never inside one, so a cancelled batch
    /// cannot leave a half-written file behind. A cancel is rolled back exactly
    /// like a failure and comes back as [`PlanError::Cancelled`], with nothing
    /// changed and nothing journaled. Once every file is written the batch is
    /// committed whatever the flag says.
    pub fn apply_with(
        plan: &ChangePlan,
        journal: &mut dyn UndoJournal,
        allowed_roots: &[PathBuf],
        progress: &mut dyn FnMut(&ApplyProgress),
        cancel: &AtomicBool,
    ) -> Result<AppliedBatch, PlanError> {
        let roots = canonical_roots(allowed_roots)?;
        if let Some(folder) = &plan.folder_rename {
            return Self::apply_folder_rename(plan, folder, journal, &roots, progress, cancel);
        }

        // Pre-flight: validate the WHOLE plan before touching disk. Rename
        // targets are collected so two files can't be planned onto the same
        // destination.
        let total = plan.changes.len() + count_steps(plan);
        let mut planned_targets = HashSet::new();
        for (index, change) in plan.changes.iter().enumerate() {
            // Reading every file to check it is not stale is the long part of a
            // big apply on a slow disk, and it writes nothing, so a cancel here
            // has nothing to put back (#437).
            if cancel.load(Ordering::SeqCst) {
                return Err(PlanError::Cancelled);
            }
            progress(&ApplyProgress {
                done: index,
                total,
                path: change.path.clone(),
            });
            ensure_within_roots(&change.path, &roots)?;
            ensure_not_stale(change)?;
            ensure_storable_custom_names(change)?;
            if let Some(target) = effective_rename(change) {
                let canonical_target = resolve_target_within_roots(target, &roots)?;
                // The planned spelling, not the canonical one: canonicalizing a
                // name the file system folds can hand back the file's own.
                ensure_target_free(&change.path, target, change.copy)?;
                if !planned_targets.insert(canonical_target.clone()) {
                    return Err(PlanError::RenameCollision(canonical_target));
                }
            }
            // Sidecars (#58) obey the same rules: source inside a root, target
            // inside a root, and never overwrite an existing file or another
            // planned destination.
            for (from, to) in &change.sidecar_renames {
                ensure_within_roots(from, &roots)?;
                let canonical_target = resolve_target_within_roots(to, &roots)?;
                ensure_target_free(from, to, change.copy)?;
                if !planned_targets.insert(canonical_target.clone()) {
                    return Err(PlanError::RenameCollision(canonical_target));
                }
            }
        }

        room::start_batch();
        let writes = plan.changes.iter().filter(|change| writes_in_place(change));
        room::ensure_all(writes.map(|change| Planned {
            at: match change.copy {
                true => effective_rename(change).unwrap_or(&change.path),
                false => &change.path,
            },
            now: &change.path,
            images: image_bytes_of(change, Direction::Apply),
            writes: writes_of(change),
        }))?;

        // Everything below touches disk. A failure part-way must not leave the
        // library half-applied with nothing in the journal for Undo to find
        // (#441), so what was done is tracked and put back before the error goes
        // up. Rollback is best-effort: it tries every step and keeps going.
        //
        // A rollback needs a process to run it, though. So the batch is in the
        // journal before the first write, marked interrupted (#659): should the
        // process stop part-way, the next start finds it there to undo. A
        // journal that cannot record it means nothing is written at all.
        let mut batch = AppliedBatch {
            // Placeholder: the journal assigns the real id on record so ids
            // stay unique across restarts.
            id: BatchId(0),
            description: plan.description.clone(),
            message: plan.message.clone(),
            applied_at: now_unix_secs(),
            plan: plan.clone(),
            created_dirs: Vec::new(),
            removed_dirs: Vec::new(),
            allowed_roots: roots.clone(),
            copy_stamps: Vec::new(),
            applied_values: Vec::new(),
            applied_covers: Vec::new(),
            applied_files: Vec::new(),
            applied_audio: Vec::new(),
            original_stamps: original_stamps(plan),
            interrupted: true,
            id3v2_revisions: id3v2_revisions(plan),
            stored_items: stored_items(plan),
            id3v1_tags: older_tags(plan),
            lyrics_frames: lyrics_frames(plan),
            portable_lyrics: true,
        };
        batch.id = journal.record(&batch)?;

        let mut written = Written::new(plan.changes.len());
        written.revisions.clone_from(&batch.id3v2_revisions);
        written.stored_items.clone_from(&batch.stored_items);
        written.older_tags.clone_from(&batch.id3v1_tags);
        written.lyrics_frames.clone_from(&batch.lyrics_frames);
        let mut steps = Steps::new(total, progress, cancel);
        steps.done = plan.changes.len();
        let removed_dirs = match Self::write_phase(plan, &roots, &mut written, &mut steps) {
            Ok(removed_dirs) => removed_dirs,
            Err(error) => {
                let error = written.roll_back_after(plan, &[], error);
                if !matches!(error, PlanError::RollbackIncomplete { .. }) {
                    let _ = journal.rollback(batch.id);
                } else {
                    batch.created_dirs.clone_from(&written.created_dirs);
                    batch.applied_values = applied_values(plan);
                    batch.applied_covers = applied_covers(plan);
                    batch.copy_stamps = copy_stamps(plan);
                    let _ = journal.retain_interrupted(batch.id, &batch);
                }
                return Err(error);
            }
        };
        batch.created_dirs = std::mem::take(&mut written.created_dirs);
        batch.removed_dirs = removed_dirs;
        batch.id3v1_tags = finished_older_tags(plan, &batch.id3v1_tags);
        batch.copy_stamps = copy_stamps(plan);
        batch.applied_values = applied_values(plan);
        batch.applied_covers = applied_covers(plan);
        batch.applied_files = applied_files(plan);
        batch.applied_audio = std::mem::take(&mut written.audio);
        batch.interrupted = false;
        if let Err(error) = journal.finish(batch.id, &batch) {
            written.created_dirs.clone_from(&batch.created_dirs);
            let error = written.roll_back_after(plan, &batch.removed_dirs, error.into());
            if !matches!(error, PlanError::RollbackIncomplete { .. }) {
                let _ = journal.rollback(batch.id);
            } else {
                batch.interrupted = true;
                batch.applied_values = applied_values(plan);
                batch.applied_covers = applied_covers(plan);
                batch.copy_stamps = copy_stamps(plan);
                let _ = journal.retain_interrupted(batch.id, &batch);
            }
            return Err(error);
        }
        Ok(batch)
    }

    /// [`Executor::apply_with`] for a plan that renames the open folder (#841).
    ///
    /// The folder must be one of the roots itself, and the new name a sibling
    /// that is free, so the rename cannot reach anywhere else; each change must
    /// be nothing but the path that rename gives its file. Journaled before the
    /// rename like any batch (#659), and dropped from the journal again if the
    /// rename fails, since a failed rename has changed nothing.
    fn apply_folder_rename(
        plan: &ChangePlan,
        folder: &FolderRename,
        journal: &mut dyn UndoJournal,
        roots: &[PathBuf],
        progress: &mut dyn FnMut(&ApplyProgress),
        cancel: &AtomicBool,
    ) -> Result<AppliedBatch, PlanError> {
        let canonical = std::fs::canonicalize(&folder.from).map_err(PlanError::Io)?;
        if !canonical.is_dir() || !roots.contains(&canonical) {
            return Err(PlanError::OutsideRoot(folder.from.clone()));
        }
        ensure_sibling(folder)?;
        ensure_target_free(&folder.from, &folder.to, false)?;
        for change in &plan.changes {
            let moved = change
                .path
                .strip_prefix(&folder.from)
                .map(|rest| folder.to.join(rest))
                .map_err(|_| PlanError::OutsideRoot(change.path.clone()))?;
            let only_moved = change.tag_changes.is_empty()
                && change.cover_change.is_none()
                && change.block_changes.is_empty()
                && change.sidecar_renames.is_empty()
                && !change.copy
                && change.rename_to.as_deref() == Some(moved.as_path());
            if !only_moved {
                return Err(PlanError::OutsideRoot(change.path.clone()));
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(PlanError::Cancelled);
        }
        progress(&ApplyProgress {
            done: 0,
            total: 1,
            path: folder.from.clone(),
        });

        let mut batch = AppliedBatch {
            id: BatchId(0),
            description: plan.description.clone(),
            message: plan.message.clone(),
            applied_at: now_unix_secs(),
            plan: plan.clone(),
            created_dirs: Vec::new(),
            removed_dirs: Vec::new(),
            allowed_roots: roots.to_vec(),
            copy_stamps: Vec::new(),
            applied_values: Vec::new(),
            applied_covers: Vec::new(),
            applied_files: Vec::new(),
            applied_audio: Vec::new(),
            original_stamps: Vec::new(),
            interrupted: true,
            id3v2_revisions: Vec::new(),
            stored_items: Vec::new(),
            id3v1_tags: Vec::new(),
            lyrics_frames: Vec::new(),
            portable_lyrics: true,
        };
        batch.id = journal.record(&batch)?;
        if let Err(error) = std::fs::rename(&folder.from, &folder.to) {
            let _ = journal.rollback(batch.id);
            return Err(PlanError::Io(error));
        }
        batch.interrupted = false;
        if let Err(error) = journal.finish(batch.id, &batch) {
            if std::fs::rename(&folder.to, &folder.from).is_ok() {
                let _ = journal.rollback(batch.id);
            }
            return Err(error.into());
        }
        Ok(batch)
    }

    /// [`Executor::undo_with_mode`] for a batch that renamed the open folder
    /// (#841): the folder goes back to its old name. The folder under its new
    /// name has to sit inside a root, which it does while it is open, and the
    /// old name has to be free again. Already back under the old name, as an
    /// interrupted batch whose rename never happened is, means nothing to do.
    fn undo_folder_rename(
        journal: &mut dyn UndoJournal,
        batch: &AppliedBatch,
        folder: &FolderRename,
        roots: &[PathBuf],
        progress: &mut dyn FnMut(&ApplyProgress),
    ) -> Result<UndoReport, PlanError> {
        let mut report = UndoReport::default();
        ensure_sibling(folder)?;
        let undone =
            folder.from.is_dir() && (!folder.to.exists() || folds_onto(&folder.from, &folder.to));
        if !undone {
            ensure_within_roots(&folder.to, roots)?;
            ensure_target_free(&folder.to, &folder.from, false)?;
            progress(&ApplyProgress {
                done: 0,
                total: 1,
                path: folder.to.clone(),
            });
            std::fs::rename(&folder.to, &folder.from).map_err(PlanError::Io)?;
            report.renamed = batch
                .plan
                .changes
                .iter()
                .filter_map(|change| Some((effective_rename(change)?, &change.path)))
                .map(|(target, path)| (target.to_path_buf(), path.clone()))
                .collect();
        }
        match journal.rollback(batch.id) {
            Ok(()) => Ok(report),
            // The folder has its old name already.
            Err(cause) if !undone => {
                Err(undo_incomplete(cause.into(), report.renamed, &batch.plan))
            }
            Err(cause) => Err(cause.into()),
        }
    }

    /// The write half of [`Executor::apply`]: tags, then moves and copies, then
    /// sidecars, then the tags of copies. Progress is recorded in `written` as it
    /// goes — before each step is attempted, so a step that fails half-way is
    /// still covered by the rollback. Returns the directories pruned afterwards.
    fn write_phase(
        plan: &ChangePlan,
        roots: &[PathBuf],
        written: &mut Written,
        steps: &mut Steps,
    ) -> Result<Vec<PathBuf>, PlanError> {
        // Tags first, at each file's original path — but only for the changes
        // that move. A copy must not touch its source at all (#153), so its tag
        // changes wait and are written to the copy below.
        for (index, change) in plan.changes.iter().enumerate() {
            if change.copy || !writes_in_place(change) {
                continue;
            }
            steps.begin(&change.path)?;
            written.half_done = copy_to_put_back(&change.path)?.map(|bytes| (index, bytes));
            written.tag_steps[index] = 1;
            write_tag_changes(&change.path, change, &[], Direction::Apply)?;
            written.tag_steps[index] = 2;
            apply_cover_change(&change.path, change, Direction::Apply)?;
            written.tag_steps[index] = 3;
            write_blocks(&change.path, change, Direction::Apply)?;
            written.half_done = None;
            written.audio.extend(applied_audio(change));
            steps.done();
        }
        // ...then the moves and copies, creating any folders the targets need.
        // Directories are created here rather than in the pre-flight so a
        // validation failure can't leave empty folders behind.
        for (index, change) in plan.changes.iter().enumerate() {
            if let Some(target) = effective_rename(change) {
                steps.begin(&change.path)?;
                if let Some(parent) = target.parent() {
                    written.created_dirs.extend(create_dirs_recording(parent)?);
                }
                // Checked before the transfer is recorded: a file found there is
                // not this batch's, and rolling back must not move it (#605).
                ensure_target_free(&change.path, target, change.copy)?;
                written.transferred.push(index);
                transfer(&change.path, target, change.copy)?;
                steps.done();
            }
        }
        // Sidecars follow their file, the same way (#58), after the main
        // transfers so their target directories already exist.
        for change in &plan.changes {
            for (from, to) in &change.sidecar_renames {
                if let Some(parent) = to.parent() {
                    written.created_dirs.extend(create_dirs_recording(parent)?);
                }
                ensure_target_free(from, to, change.copy)?;
                written
                    .sidecars
                    .push((from.clone(), to.clone(), change.copy));
                transfer(from, to, change.copy)?;
            }
        }
        // Now that the source is a copy of its own, the copy gets the tag
        // changes the source was spared.
        for change in &plan.changes {
            if !change.copy {
                continue;
            }
            let Some(target) = effective_rename(change) else {
                continue;
            };
            if !writes_in_place(change) {
                continue;
            }
            steps.begin(target)?;
            write_tag_changes(target, change, &[], Direction::Apply)?;
            apply_cover_change(target, change, Direction::Apply)?;
            write_blocks(target, change, Direction::Apply)?;
            steps.done();
        }

        // A move can leave the folder it emptied behind (#153). Removing those
        // is opt-in per plan, and only ever the directories THIS batch emptied —
        // recorded so undo can put them back.
        Ok(if plan.prune_empty_dirs {
            prune_emptied_dirs(plan, roots, &written.created_dirs)
        } else {
            Vec::new()
        })
    }

    /// Roll a previously applied batch back: move every renamed file back to
    /// its original path, remove every copy it made, restore every field's
    /// `old` value, then remove the batch from the journal.
    ///
    /// Renames are reversed *before* tag restoration, mirroring apply in
    /// reverse: the file lives at its rename target now, so it has to move
    /// back before the original-path tag write can find it.
    ///
    /// Containment works the same way as apply, over `allowed_roots` *plus the
    /// roots the batch itself recorded*. That second part is what lets a
    /// reorganize into a folder outside the library be undone in a later
    /// session (#153), when the caller no longer knows about that folder: the
    /// destination was confirmed by the user when the batch was applied, and
    /// the journal is where that authorization lives. Undo can still only move
    /// files back along paths the journal recorded, so this widens what undo
    /// may touch without widening what a plan may reach.
    pub fn undo(
        journal: &mut dyn UndoJournal,
        batch_id: BatchId,
        allowed_roots: &[PathBuf],
    ) -> Result<UndoReport, PlanError> {
        Self::undo_with(journal, batch_id, allowed_roots, &mut |_| {})
    }

    /// [`Executor::undo`] that reports how far it has got (#448), the same way
    /// [`Executor::apply_with`] does. There is no cancel: stopping half-way would
    /// leave the batch partly undone, which is the state #441 removed for apply.
    pub fn undo_with(
        journal: &mut dyn UndoJournal,
        batch_id: BatchId,
        allowed_roots: &[PathBuf],
        progress: &mut dyn FnMut(&ApplyProgress),
    ) -> Result<UndoReport, PlanError> {
        Self::undo_with_mode(journal, batch_id, allowed_roots, UndoMode::Strict, progress)
    }

    /// [`Executor::undo_with`] told what to do about a field changed after the
    /// batch was applied (#658). [`UndoMode::Strict`] refuses, which is what the
    /// interface asks first. A refusal had no way past it when the later edit
    /// came from another program, since there is no later batch to undo and the
    /// history is a stack; the other two modes are that way past, chosen by the
    /// person: keep the newer values and undo the rest, or put every old value
    /// back over them.
    pub fn undo_with_mode(
        journal: &mut dyn UndoJournal,
        batch_id: BatchId,
        allowed_roots: &[PathBuf],
        mode: UndoMode,
        progress: &mut dyn FnMut(&ApplyProgress),
    ) -> Result<UndoReport, PlanError> {
        let options = UndoOptions {
            mode,
            ..UndoOptions::default()
        };
        Self::undo_with_options(journal, batch_id, allowed_roots, options, progress)
    }

    /// [`Executor::undo_with_mode`] told also what to do about a file that is no
    /// longer there (#1078). By default it refuses and names the file. With
    /// [`UndoOptions::skip_missing`] it undoes the files that are there, and the
    /// batch leaves the journal: without that way past, a deleted file blocked its
    /// batch and every older one.
    pub fn undo_with_options(
        journal: &mut dyn UndoJournal,
        batch_id: BatchId,
        allowed_roots: &[PathBuf],
        options: UndoOptions,
        progress: &mut dyn FnMut(&ApplyProgress),
    ) -> Result<UndoReport, PlanError> {
        room::start_batch();
        let mode = options.mode;
        let mut report = UndoReport::default();
        let batch = journal
            .batch(batch_id)?
            .ok_or(PlanError::Journal(JournalError::UnknownBatch(batch_id)))?;
        let batch = with_portable_lyrics(batch);

        let mut roots = canonical_roots(allowed_roots)?;
        for root in &batch.allowed_roots {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        if let Some(folder) = &batch.plan.folder_rename {
            return Self::undo_folder_rename(journal, &batch, folder, &roots, progress);
        }

        report.missing = missing_files(&batch);
        let missing: HashSet<PathBuf> = report.missing.iter().cloned().collect();
        if let (Some(first), false) = (report.missing.first(), options.skip_missing) {
            return Err(match nothing_left(&batch.plan, &missing) {
                true => PlanError::AllFilesMissing(first.clone()),
                false => PlanError::FileMissing(first.clone()),
            });
        }

        // Validate before touching disk: the file's current location (rename
        // target if it was renamed, else its path) and the restore
        // destination must both sit within a root.
        // A transfer that is already undone — by an earlier attempt that stopped
        // half-way (#604) — has nothing left to check or do.
        for change in &batch.plan.changes {
            match effective_rename(change) {
                _ if is_missing(change, &missing) => {}
                Some(target) if is_untransferred(target, &change.path, change.copy) => {
                    resolve_target_within_roots(&change.path, &roots)?;
                }
                Some(target) => {
                    ensure_within_roots(target, &roots)?;
                    resolve_target_within_roots(&change.path, &roots)?;
                    ensure_untransfer_safe(target, &change.path, change.copy, &batch.copy_stamps)?;
                }
                None => ensure_within_roots(&change.path, &roots)?,
            }
            // A sidecar currently lives at its `to`; it must go back to `from`,
            // and both must sit within a root (#58).
            for (from, to) in &change.sidecar_renames {
                if is_sidecar_missing(change, from, to, &missing) {
                    continue;
                }
                if is_untransferred(to, from, change.copy) {
                    resolve_target_within_roots(from, &roots)?;
                    continue;
                }
                ensure_within_roots(to, &roots)?;
                resolve_target_within_roots(from, &roots)?;
                ensure_untransfer_safe(to, from, change.copy, &batch.copy_stamps)?;
            }
        }

        let changed = changed_since_applied(&batch, &missing)?;
        match mode {
            UndoMode::Strict => {
                let first = changed.fields.first().map(|(_, kept)| &kept.path);
                let first = first.or(changed.covers.first().map(|(_, path)| path));
                if let Some(path) = first.or(changed.strangers.first().map(|(_, path)| path)) {
                    return Err(PlanError::ChangedSinceApplied(path.clone()));
                }
            }
            UndoMode::KeepChanged => {
                // Named where the file is once undone: a rename goes back first.
                report.kept = changed
                    .fields
                    .iter()
                    .map(|(index, kept)| KeptField {
                        path: batch.plan.changes[*index].path.clone(),
                        field: kept.field.clone(),
                    })
                    .collect();
                report.kept_covers = changed
                    .covers
                    .iter()
                    .map(|(index, _)| batch.plan.changes[*index].path.clone())
                    .collect();
                // Nothing is written into such a file, so all of its change is kept.
                for (index, _) in &changed.strangers {
                    let change = &batch.plan.changes[*index];
                    let path = &change.path;
                    let fields = change.tag_changes.iter().map(|field_change| KeptField {
                        path: path.clone(),
                        field: field_change.field.clone(),
                    });
                    report.kept.extend(fields);
                    if change.cover_change.is_some() {
                        report.kept_covers.push(path.clone());
                    }
                    if !change.block_changes.is_empty() {
                        report.kept_blocks.push(path.clone());
                    }
                }
            }
            // It writes into these files too, so one that cannot be read refuses the undo
            // before anything moves.
            UndoMode::Overwrite => {
                for (index, path) in &changed.strangers {
                    TagEngine::read(path)?;
                    if batch.plan.changes[*index].cover_change.is_some() {
                        TagEngine::read_covers(path)?;
                    }
                }
            }
        }

        let changes = batch.plan.changes.iter().enumerate();
        let writes = changes.filter(|(index, change)| {
            let is_left = is_missing(change, &missing) || changed.leaves_alone(*index, mode);
            !change.copy && writes_in_place(change) && !is_left
        });
        let extra_writes = extra_writes_of(&batch);
        room::ensure_all(writes.map(|(_, change)| {
            let renamed = effective_rename(change).filter(|target| target.exists());
            Planned {
                at: &change.path,
                now: renamed.unwrap_or(&change.path),
                images: image_bytes_of(change, Direction::Undo),
                writes: writes_of(change) + extra_writes.get(&*change.path).copied().unwrap_or(0),
            }
        }))?;

        // Put back the folders the batch emptied, before anything moves: a file
        // has to have a directory to move back into (#153). Not before the checks
        // above: a refusal leaves no folder behind (#1078).
        for dir in &batch.removed_dirs {
            if resolve_target_within_roots(dir, &roots).is_ok() {
                std::fs::create_dir_all(dir).map_err(PlanError::Io)?;
            }
        }

        // The fingerprints go before the files change, and come back below when the
        // undo stops. If the program ends half-way, there is none for a file that is
        // half put back, and its fields and images are compared as they always were.
        if !batch.applied_files.is_empty() {
            let _ = journal.set_applied_files(batch.id, &[]);
        }

        // From here on files change. An error after the first change says so and names
        // the files that have their old name back, so the table does not show paths
        // that are gone (#1076).
        let mut reached = Reached::default();
        match Self::undo_phase(
            journal,
            &batch,
            &roots,
            &missing,
            &changed,
            mode,
            &mut report,
            &mut reached,
            progress,
        ) {
            Ok(()) => Ok(report),
            Err(cause) => {
                let files = files_after_stop(&batch, &changed, &reached);
                let _ = journal.set_applied_files(batch.id, &files);
                let _ =
                    journal.update_older_tags(batch.id, &unwritten_older_tags(&batch, &reached));
                Err(match reached.began {
                    true => undo_incomplete(cause, report.renamed, &batch.plan),
                    false => cause,
                })
            }
        }
    }

    /// The write half of an undo. `report` gets each file as it is renamed back, and
    /// `reached` says how far it got.
    #[allow(clippy::too_many_arguments)]
    fn undo_phase(
        journal: &mut dyn UndoJournal,
        batch: &AppliedBatch,
        roots: &[PathBuf],
        missing: &HashSet<PathBuf>,
        changed: &Changed,
        mode: UndoMode,
        report: &mut UndoReport,
        reached: &mut Reached,
        progress: &mut dyn FnMut(&ApplyProgress),
    ) -> Result<(), PlanError> {
        // Reverse the transfers first, so tag restoration finds each file back
        // at its original path. Undoing a copy means removing the copy — the
        // source was never touched, so there is nothing else to put back.
        let never = AtomicBool::new(false);
        let mut steps = Steps::new(count_undo_steps(&batch.plan), progress, &never);
        let originals = stamps_by_path(&batch.original_stamps);
        for change in &batch.plan.changes {
            if let Some(target) = effective_rename(change) {
                steps.begin(target)?;
                if !is_missing(change, missing)
                    && !is_untransferred(target, &change.path, change.copy)
                {
                    if change.copy && !is_original(batch, &originals, change, target) {
                        return Err(PlanError::FileMissing(change.path.clone()));
                    }
                    untransfer(target, &change.path, change.copy)?;
                    reached.began = true;
                    if !change.copy {
                        let renamed = (target.to_path_buf(), change.path.clone());
                        report.renamed.push(renamed);
                    }
                }
                steps.done();
            }
            for (from, to) in &change.sidecar_renames {
                steps.begin(to)?;
                if !is_sidecar_missing(change, from, to, missing)
                    && !is_untransferred(to, from, change.copy)
                {
                    untransfer(to, from, change.copy)?;
                    reached.began = true;
                }
                steps.done();
            }
        }
        let left_alone = |index, change: &FileChange| {
            is_missing(change, missing) || changed.leaves_alone(index, mode)
        };
        let older_tags = older_tags_in_undo(batch, left_alone);
        if older_tags != batch.id3v1_tags {
            let _ = journal.update_older_tags(batch.id, &older_tags);
        }
        let older_tags = OlderTags::new(&older_tags);
        for (index, change) in batch.plan.changes.iter().enumerate() {
            // A copy's tag changes were written to the copy, which no longer
            // exists; the source still holds its original values.
            if change.copy || !writes_in_place(change) {
                continue;
            }
            steps.begin(&change.path)?;
            if left_alone(index, change) {
                steps.done();
                continue;
            }
            // A write that fails can leave its file half done, or as it was.
            let before = CopyStamp::of(&change.path);
            let written = put_back_in_place(batch, change, index, changed, mode, &older_tags);
            if written.is_ok() || before.is_none() || CopyStamp::of(&change.path) != before {
                reached.began = true;
                reached.written.insert(index);
            }
            written?;
            if !changed.keeps_part(index, mode) {
                reached.put_back.insert(index);
            }
            steps.done();
        }

        // Finally remove the folders this batch created, deepest first. Only
        // empty ones go: if the user has since put something in there, the
        // directory stays and rollback is still considered successful.
        for dir in batch.created_dirs.iter().rev() {
            if ensure_within_roots(dir, roots).is_ok() {
                std::fs::remove_dir(dir).ok();
            }
        }

        journal.rollback(batch.id)?;
        Ok(())
    }
}

/// Put back what the batch wrote into the file of `change`, which has its old name
/// again: blocks, fields, images and the ID3v1 tag.
fn put_back_in_place(
    batch: &AppliedBatch,
    change: &FileChange,
    index: usize,
    changed: &Changed,
    mode: UndoMode,
    older_tags: &OlderTags,
) -> Result<(), PlanError> {
    // Blocks come back before the field and image values are restored,
    // mirroring apply in reverse. It matters when the block that was
    // stripped is the one the app reads from: put it back first and the
    // restoring writes land on the same block they were taken from.
    write_blocks(&change.path, change, Direction::Undo)?;
    let restorable = without_kept_fields(change, index, &changed.fields, mode);
    put_back_lyrics_frame(&change.path, &restorable, &batch.lyrics_frames)?;
    let older = older_tags.of(&change.path);
    write_tag_changes(&change.path, &restorable, older, Direction::Undo)?;
    restore_stored_items(&change.path, &restorable, &batch.stored_items)?;
    // Images changed since are kept like fields (#922).
    let keep_covers =
        mode == UndoMode::KeepChanged && changed.covers.iter().any(|(at, _)| *at == index);
    if !keep_covers {
        apply_cover_change(&change.path, change, Direction::Undo)?;
    }
    restore_revision(&change.path, &batch.id3v2_revisions)?;
    let unfinished = batch.interrupted;
    put_back_older_blocks(&change.path, change, &restorable, older_tags, unfinished)?;
    Ok(())
}

/// How far the write half of an undo got.
#[derive(Default)]
struct Reached {
    /// Something on the disk is not as it was.
    began: bool,
    /// The changes whose file it wrote into, at least in part.
    written: HashSet<usize>,
    /// The changes whose file has everything back that the batch wrote into it.
    put_back: HashSet<usize>,
}

/// The fingerprints for the next try of an undo that stopped (#1081). A file that has
/// its old name back gets a new one, also when only a part of its tags is back: the
/// next undo has to know it, and finish it without a question.
fn files_after_stop(
    batch: &AppliedBatch,
    changed: &Changed,
    reached: &Reached,
) -> Vec<AppliedFile> {
    let recorded = applied_by_path(batch);
    let mut files = Vec::new();
    for (index, change) in batch.plan.changes.iter().enumerate() {
        let target = effective_rename(change).filter(|_| !change.copy && writes_in_place(change));
        let Some(target) = target else {
            continue;
        };
        // What stands there is not known to be the file of the batch, except if this
        // undo wrote into it because the person chose so.
        let stranger = changed.is_stranger(index) && !reached.written.contains(&index);
        if stranger || !is_untransferred(target, &change.path, false) {
            files.extend(recorded.get(target).map(|&file| file.clone()));
        } else if let Some(now) = fingerprint(&change.path) {
            files.push(AppliedFile {
                path: target.to_path_buf(),
                put_back: changed.settled.contains(&index) || reached.put_back.contains(&index),
                ..now
            });
        }
    }
    files
}

/// What an undo does where the files are not as the batch left them. The default
/// refuses and writes nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UndoOptions {
    /// What to do with a field changed since.
    pub mode: UndoMode,
    /// Undo the other files when some are no longer there (#1078). The
    /// [`UndoReport`] names the files left out.
    pub skip_missing: bool,
}

/// The file that an undo of `change` cannot do without: where the batch left the
/// file, or the original of a copy, because the undo removes the copy (#1080).
fn needed_file(change: &FileChange) -> &Path {
    match change.copy {
        true => &change.path,
        false => effective_rename(change).unwrap_or(&change.path),
    }
}

/// The error of an undo that stopped after it had changed files (#1076).
fn undo_incomplete(
    cause: PlanError,
    renamed: Vec<(PathBuf, PathBuf)>,
    plan: &ChangePlan,
) -> PlanError {
    let paths = |change: &FileChange| [Some(change.path.clone()), change.rename_to.clone()];
    PlanError::UndoIncomplete {
        cause: Box::new(cause),
        renamed,
        touched: plan.changes.iter().flat_map(paths).flatten().collect(),
    }
}

/// Whether an undo without the `missing` files has nothing to do: neither a file
/// to put back nor a copy to remove.
fn nothing_left(plan: &ChangePlan, missing: &HashSet<PathBuf>) -> bool {
    plan.changes.iter().all(|change| {
        let gone = |at: &Path| change.copy && !at.exists();
        let mut sidecars = change.sidecar_renames.iter();
        (is_missing(change, missing) || effective_rename(change).is_some_and(gone))
            && sidecars.all(|(from, to)| is_sidecar_missing(change, from, to, missing) || gone(to))
    })
}

fn is_missing(change: &FileChange, missing: &HashSet<PathBuf>) -> bool {
    missing.contains(needed_file(change))
}

/// [`is_missing`] for a sidecar file of `change`. The copy of one also stays when
/// the copy of its track does.
fn is_sidecar_missing(
    change: &FileChange,
    from: &Path,
    to: &Path,
    missing: &HashSet<PathBuf>,
) -> bool {
    match change.copy {
        true => is_missing(change, missing) || missing.contains(from),
        false => missing.contains(to),
    }
}

/// Whether the file that `copy` was made from is still at `original`. A link that
/// leads to the copy is not: without the copy it leads nowhere.
fn has_original(original: &Path, copy: &Path) -> bool {
    let is_file = std::fs::metadata(original).is_ok_and(|metadata| metadata.is_file());
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    is_file && real(original) != real(copy)
}

/// Whether the file at the old path of `change` is the one that `copy` was made from
/// (#1082). An edit of its tags leaves its audio as it is; another file that was saved
/// there has other audio. The audio is read only when the file is not as it was before
/// the copy.
fn is_original(
    batch: &AppliedBatch,
    stamps: &HashMap<&Path, &CopyStamp>,
    change: &FileChange,
    copy: &Path,
) -> bool {
    let original = &change.path;
    if !has_original(original, copy) {
        return false;
    }
    match stamps.get(original.as_path()) {
        Some(&stamp) if CopyStamp::of(original).as_ref() == Some(stamp) => true,
        // The apply that made it did not finish, so the copy can be a part of the file.
        None if batch.interrupted => true,
        _ => crate::audio::is_same(original, copy).unwrap_or(false),
    }
}

fn stamps_by_path(stamps: &[CopyStamp]) -> HashMap<&Path, &CopyStamp> {
    let stamps = stamps.iter();
    stamps.map(|stamp| (stamp.path.as_path(), stamp)).collect()
}

/// The files of an applied batch that are neither where the batch left them nor
/// back at their old path (#1078), tracks and sidecar files alike. A file that is
/// there but cannot be read is not one of them. Of a copy it is the original, while
/// the copy is there: the undo would remove the last file (#1080). A different file in
/// its place is not the original (#1082).
fn missing_files(batch: &AppliedBatch) -> Vec<PathBuf> {
    let gone = |path: &Path| {
        std::fs::symlink_metadata(path).is_err_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            )
        })
    };
    let mut missing = Vec::new();
    let originals = stamps_by_path(&batch.original_stamps);
    for change in &batch.plan.changes {
        let track = effective_rename(change).unwrap_or(&change.path);
        if change.copy {
            if track != change.path
                && track.exists()
                && !is_original(batch, &originals, change, track)
            {
                missing.push(change.path.clone());
            }
        } else if gone(track) && gone(&change.path) {
            missing.push(track.to_path_buf());
        }
        for (from, to) in &change.sidecar_renames {
            if change.copy {
                if from != to && to.exists() && !has_original(from, to) {
                    missing.push(from.clone());
                }
            } else if gone(to) && gone(from) {
                missing.push(to.clone());
            }
        }
    }
    missing
}

/// What [`Executor::undo_with_mode`] does with a field that no longer reads as
/// the batch left it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UndoMode {
    /// Refuse the undo and write nothing (#658). What is asked first.
    #[default]
    Strict,
    /// Leave each such field as it now is and undo everything else; the
    /// [`UndoReport`] names the fields left.
    KeepChanged,
    /// Put every old value back, over the later edits too.
    Overwrite,
}

/// What an undo did. The kept values are empty unless it ran as
/// [`UndoMode::KeepChanged`] over fields changed after the batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub kept: Vec<KeptField>,
    /// Files whose images an undo kept as it found them (#922), where the file
    /// is once undone.
    pub kept_covers: Vec<PathBuf>,
    /// Files whose tag blocks an undo did not put back, because the file is not as
    /// the batch left it (#1081).
    pub kept_blocks: Vec<PathBuf>,
    /// The files that this undo gave their old path back, each with its path
    /// before and after (#1075). A file that was back already is not one of them.
    pub renamed: Vec<(PathBuf, PathBuf)>,
    /// The files that this undo left out because they are no longer there
    /// (#1078), each at the path where the batch left it. Of a copy that stayed it is
    /// the original (#1080).
    pub missing: Vec<PathBuf>,
}

/// One field an undo kept: where the file was when the undo looked, and which
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptField {
    pub path: PathBuf,
    pub field: TagField,
}

fn without_kept_fields(
    change: &FileChange,
    index: usize,
    changed: &[(usize, KeptField)],
    mode: UndoMode,
) -> FileChange {
    let mut restorable = FileChange {
        path: change.path.clone(),
        tag_changes: change.tag_changes.clone(),
        ..FileChange::default()
    };
    if mode == UndoMode::KeepChanged {
        restorable.tag_changes.retain(|field_change| {
            !changed
                .iter()
                .any(|(at, kept)| *at == index && kept.field == field_change.field)
        });
    }
    restorable
}

/// How far a running [`Executor::apply_with`] has got (#437). `total` counts the
/// preflight reads plus write steps (tags of a file, a move or copy, a sidecar),
/// `done` those finished before `path`'s step, which is about to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyProgress {
    pub done: usize,
    pub total: usize,
    pub path: PathBuf,
}

/// Counts the steps of the write phase and is the one place it asks whether to
/// go on: before every step, never inside one.
struct Steps<'a> {
    total: usize,
    done: usize,
    progress: &'a mut dyn FnMut(&ApplyProgress),
    cancel: &'a AtomicBool,
}

impl<'a> Steps<'a> {
    fn new(
        total: usize,
        progress: &'a mut dyn FnMut(&ApplyProgress),
        cancel: &'a AtomicBool,
    ) -> Self {
        Self {
            total,
            done: 0,
            progress,
            cancel,
        }
    }

    /// Called before a step: stops the batch if cancelled, else reports it.
    fn begin(&mut self, path: &Path) -> Result<(), PlanError> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(PlanError::Cancelled);
        }
        (self.progress)(&ApplyProgress {
            done: self.done,
            total: self.total,
            path: path.to_path_buf(),
        });
        Ok(())
    }

    fn done(&mut self) {
        self.done += 1;
    }
}

/// Whether the change writes tag fields, images or blocks into the file.
fn writes_in_place(change: &FileChange) -> bool {
    !change.tag_changes.is_empty()
        || change.cover_change.is_some()
        || !change.block_changes.is_empty()
}

/// How many writes `change` makes into its file: one for the fields, one for the images,
/// and one for each block.
fn writes_of(change: &FileChange) -> u64 {
    let fields = u64::from(!change.tag_changes.is_empty());
    let images = u64::from(change.cover_change.is_some());
    fields + images + change.block_changes.len() as u64
}

/// How many writes an undo of `batch` can make into each file beside those of
/// [`writes_of`]: what the values of the fields do not say goes back on its own.
fn extra_writes_of(batch: &AppliedBatch) -> HashMap<&Path, u64> {
    let older = batch.id3v1_tags.iter().map(|file| &file.path);
    let items = batch.stored_items.iter().map(|file| &file.path);
    let lyrics = batch.lyrics_frames.iter().map(|file| &file.path);
    let mut writes = HashMap::new();
    for path in older.chain(items).chain(lyrics) {
        *writes.entry(path.as_path()).or_default() += 1;
    }
    writes
}

/// The size of the images that `change` puts into its file and that are not there yet,
/// for the room it needs (#1093).
fn image_bytes_of(change: &FileChange, direction: Direction) -> u64 {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    if let Some(covers) = &change.cover_change {
        old.extend(&covers.old);
        new.extend(&covers.new);
    }
    for block in &change.block_changes {
        old.extend(block.old.iter().flat_map(|it| &it.covers));
        new.extend(block.new.iter().flat_map(|it| &it.covers));
    }
    match direction {
        Direction::Apply => new_image_bytes(new, &old),
        Direction::Undo => new_image_bytes(old, &new),
    }
}

/// The steps [`Executor::write_phase`] will take, counted the way it takes them.
fn count_steps(plan: &ChangePlan) -> usize {
    plan.changes
        .iter()
        .map(|change| {
            let in_place = usize::from(writes_in_place(change));
            let moves = usize::from(effective_rename(change).is_some());
            // A copy's tags are written to the copy, a move's to the original:
            // one in-place step either way, but only a copy needs a target.
            let in_place = if change.copy && moves == 0 {
                0
            } else {
                in_place
            };
            in_place + moves + change.sidecar_renames.len()
        })
        .sum()
}

/// The steps [`Executor::undo_with`] will take: each transfer and sidecar put
/// back, then each file whose fields, images or blocks are restored.
fn count_undo_steps(plan: &ChangePlan) -> usize {
    plan.changes
        .iter()
        .map(|change| {
            let restores = usize::from(!change.copy && writes_in_place(change));
            restores
                + usize::from(effective_rename(change).is_some())
                + change.sidecar_renames.len()
        })
        .sum()
}

/// The bytes of the file at `path` before the writes of a change, to put them back when
/// one of the writes fails (#1093). `None` for a large Matroska file: its writer does not
/// hold the file either, and puts back what it changed.
fn copy_to_put_back(path: &Path) -> Result<Option<Vec<u8>>, PlanError> {
    const LARGEST: u64 = 256 << 20;
    let size = std::fs::metadata(path).map_err(PlanError::Io)?.len();
    if size > LARGEST && is_matroska(path)? {
        return Ok(None);
    }
    std::fs::read(path).map(Some).map_err(PlanError::Io)
}

/// What a partially failed [`Executor::apply`] has done to disk so far, so it
/// can be put back (#441). Mirrors [`Executor::undo`], over only the steps that
/// were reached.
struct Written {
    /// Per change: how far its in-place writes got. 0 = untouched, 1 = tag
    /// fields attempted, 2 = + images attempted, 3 = + blocks attempted.
    tag_steps: Vec<u8>,
    /// Indices of changes whose move or copy was attempted.
    transferred: Vec<usize>,
    /// Sidecar (from, to, copy) transfers that were attempted.
    sidecars: Vec<(PathBuf, PathBuf, bool)>,
    created_dirs: Vec<PathBuf>,
    /// The ID3v2 revision of each file before the batch, as journaled (#666).
    revisions: Vec<FileRevision>,
    /// The items of the fields undo cannot rebuild from the old value (#853).
    stored_items: Vec<StoredItems>,
    /// The ID3v1 tag of each file before the batch, as journaled (#1030).
    older_tags: Vec<FileOlderTag>,
    /// The `USLT` frame of each file's lyrics before the batch (#1034).
    lyrics_frames: Vec<FileLyricsFrame>,
    /// The audio of each file that is written (#1083).
    audio: Vec<AppliedAudio>,
    /// The change whose writes are not all done yet, and the bytes its file had before
    /// them, see [`copy_to_put_back`].
    half_done: Option<(usize, Vec<u8>)>,
}

impl Written {
    fn new(changes: usize) -> Self {
        Self {
            tag_steps: vec![0; changes],
            transferred: Vec::new(),
            sidecars: Vec::new(),
            created_dirs: Vec::new(),
            revisions: Vec::new(),
            stored_items: Vec::new(),
            older_tags: Vec::new(),
            lyrics_frames: Vec::new(),
            audio: Vec::new(),
            half_done: None,
        }
    }

    /// Roll back, then pair `cause` with whatever the rollback could not undo
    /// (#442): `cause` itself when everything is back, otherwise
    /// [`PlanError::RollbackIncomplete`], so the user is told the library needs a
    /// look instead of only that the write failed.
    fn roll_back_after(
        &self,
        plan: &ChangePlan,
        removed_dirs: &[PathBuf],
        cause: PlanError,
    ) -> PlanError {
        let mut failed = self.roll_back(plan, removed_dirs);
        if failed.is_empty() {
            return cause;
        }
        PlanError::RollbackIncomplete {
            cause: Box::new(cause),
            count: failed.len(),
            first: failed.swap_remove(0),
        }
    }

    /// Reverse what was done, in the order undo uses: restore pruned folders,
    /// move or remove transfers, restore blocks/fields/images, drop created
    /// folders. Every step is attempted and its error ignored: the caller is
    /// already returning the failure that started this. Whether something is
    /// back is decided by looking at the disk afterwards, not by the result of
    /// the undo call — the step that failed usually fails to undo too, having
    /// done nothing to undo. Returns the paths that are still not as they were.
    fn roll_back(&self, plan: &ChangePlan, removed_dirs: &[PathBuf]) -> Vec<PathBuf> {
        let mut failed = Vec::new();
        // First of all: this file can be damaged, and only this copy can put it right. The
        // write that failed left it as it was, or as an earlier write of the change made
        // it. Another write could fail too, or change more (#1093).
        if let Some((index, bytes)) = &self.half_done {
            let path = &plan.changes[*index].path;
            if room::put_back(path, bytes).is_err() {
                failed.push(path.clone());
            }
        }
        let _puts_back = room::PutsBack::new();
        let older_tags = OlderTags::new(&self.older_tags);
        for dir in removed_dirs {
            let _ = std::fs::create_dir_all(dir);
            if !dir.is_dir() {
                failed.push(dir.clone());
            }
        }
        for (from, to, copy) in self.sidecars.iter().rev() {
            let _ = untransfer(to, from, *copy);
            if !is_untransferred(to, from, *copy) {
                failed.push(from.clone());
            }
        }
        for &index in self.transferred.iter().rev() {
            let change = &plan.changes[index];
            if let Some(target) = effective_rename(change) {
                let _ = untransfer(target, &change.path, change.copy);
                if !is_untransferred(target, &change.path, change.copy) {
                    failed.push(change.path.clone());
                }
            }
        }
        // How long files took that could not be put back. On a disk where nothing works any
        // more, each of hundreds of files would take seconds.
        const ENOUGH: std::time::Duration = std::time::Duration::from_secs(5);
        let mut in_vain = std::time::Duration::ZERO;
        for (index, change) in plan.changes.iter().enumerate() {
            let steps = self.tag_steps[index];
            let is_half_done = self.half_done.as_ref().is_some_and(|it| it.0 == index);
            if change.copy || steps == 0 || is_half_done {
                continue;
            }
            // This file is complete, with its new values, and stays so when it cannot be put
            // back, or not without a risk: the batch then stays in the history, and its
            // undo does it when there is room (#1093).
            let images = image_bytes_of(change, Direction::Undo);
            if in_vain > ENOUGH || room::is_short(&change.path, images) {
                failed.push(change.path.clone());
                continue;
            }
            let start = std::time::Instant::now();
            let copy = copy_to_put_back(&change.path).ok().flatten();
            if !self.put_back_values(change, steps, &older_tags) {
                if let Some(copy) = copy {
                    let _ = room::put_back(&change.path, &copy);
                }
                in_vain += start.elapsed();
                failed.push(change.path.clone());
            }
        }
        for dir in self.created_dirs.iter().rev() {
            let _ = std::fs::remove_dir(dir);
        }
        failed
    }

    /// Undo the first `steps` kinds of writes into the file of `change`, and say whether it
    /// has everything back.
    fn put_back_values(&self, change: &FileChange, steps: u8, older_tags: &OlderTags) -> bool {
        let path = &change.path;
        let patience = room::Patience::for_a_file();
        // Each step is tried, also when one before it failed.
        let mut undone = Vec::new();
        if steps >= 3 {
            undone.push(write_blocks(path, change, Direction::Undo));
        }
        undone.push(put_back_lyrics_frame(path, change, &self.lyrics_frames));
        undone.push(write_tag_changes(path, change, &[], Direction::Undo));
        undone.push(restore_stored_items(path, change, &self.stored_items));
        if steps >= 2 {
            undone.push(apply_cover_change(path, change, Direction::Undo));
        }
        undone.push(restore_revision(path, &self.revisions));
        undone.push(put_back_older_blocks(
            path, change, change, older_tags, true,
        ));
        drop(patience);
        // The file holds the values the plan recorded as `old` again, or it
        // does not. Nor does it while an ID3v1 tag it had is missing
        // (#1030): the fields read from the other tags all the same, and
        // the journal, the one copy of the tag, goes with a clean rollback.
        undone.iter().all(Result::is_ok)
            && ensure_not_stale(change).is_ok()
            && !lost_older_tag(path, older_tags)
            && !room::is_not_back(path)
    }
}

/// Whether one [`transfer`] is undone: a move is back at `original` with nothing
/// left at `target`, a copy is gone from `target`.
fn is_untransferred(target: &Path, original: &Path, copy: bool) -> bool {
    if copy {
        !target.exists()
    } else {
        original.exists() && (!target.exists() || folds_onto(original, target))
    }
}

/// Whether `to` reaches the file at `from` only because the file system folds
/// the name (#707): one directory entry, spelled another way. Being the same
/// file is not enough, as two hard links are that under two real names, and a
/// rename from one onto the other does nothing. What tells them apart is whether
/// `to` is spelled so in its folder. Only asked once both paths are found to
/// exist, so the listing is not a cost a normal rename pays.
fn folds_onto(from: &Path, to: &Path) -> bool {
    same_file::is_same_file(from, to).unwrap_or(false) && !is_listed(to)
}

/// Whether `path`'s folder lists an entry with exactly its name. A folder that
/// cannot be listed counts as listing it, the answer that refuses a move.
fn is_listed(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    match std::fs::read_dir(parent) {
        Ok(mut entries) => {
            entries.any(|entry| entry.map_or(true, |entry| entry.file_name() == name))
        }
        Err(_) => true,
    }
}

/// Which side of a [`FieldChange`] to write: `new` when applying, `old` when
/// undoing. Both directions share one write path so they can't diverge.
#[derive(Clone, Copy)]
enum Direction {
    Apply,
    Undo,
}

/// Canonicalize every allowed root, dropping the ones that no longer resolve.
/// A root that has been deleted or renamed since it was chosen simply stops
/// authorizing anything, which fails safe; only when NONE of them resolve is
/// this an error, since then nothing could be written anyway.
fn canonical_roots(allowed_roots: &[PathBuf]) -> Result<Vec<PathBuf>, PlanError> {
    let mut roots = Vec::with_capacity(allowed_roots.len());
    let mut first_error = None;
    for root in allowed_roots {
        match std::fs::canonicalize(root) {
            Ok(canonical) => {
                if !roots.contains(&canonical) {
                    roots.push(canonical);
                }
            }
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    match first_error {
        Some(error) if roots.is_empty() => Err(PlanError::Io(error)),
        _ => Ok(roots),
    }
}

/// A transfer never replaces a file (#605). The pre-flight already refused
/// targets that exist, but it compares paths as strings: on a case-insensitive
/// file system `Track.mp3` and `track.mp3` (or the NFC and NFD spelling of one
/// name) are the same file, so the second of two such moves would land on the
/// first. Checked again right before each transfer, where the file system has
/// the last word. The one file allowed to be there already is the one being
/// moved: a case-only rename of a single file (#707).
fn ensure_target_free(from: &Path, to: &Path, copy: bool) -> Result<(), PlanError> {
    match std::fs::symlink_metadata(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PlanError::Io(error)),
        Ok(_) if !copy && (from == to || folds_onto(from, to)) => Ok(()),
        Ok(_) => Err(PlanError::RenameCollision(to.to_path_buf())),
    }
}

/// Whether undoing one transfer only touches what the batch made (#604).
///
/// A move goes back only onto a free path: a file put at the original path
/// since is not the batch's to replace (the file itself is fine, which is what a
/// case-only rename looks like). A copy is removed only while the file at its
/// path is still the copy as the batch left it; a batch recorded before stamps
/// existed has none, and its copies are removed as before.
fn ensure_untransfer_safe(
    target: &Path,
    original: &Path,
    copy: bool,
    stamps: &[CopyStamp],
) -> Result<(), PlanError> {
    if copy {
        let Some(stamp) = stamps.iter().find(|stamp| stamp.path == target) else {
            return Ok(());
        };
        if CopyStamp::of(target).as_ref() == Some(stamp) {
            Ok(())
        } else {
            Err(PlanError::Stale(target.to_path_buf()))
        }
    } else {
        ensure_target_free(target, original, false)
    }
}

/// The ID3v2 revision of every file `plan` writes in place, read before it is
/// written (#666). A file with no ID3v2 block, or one that cannot be read, gets
/// nothing, and keeps whatever revision undo writes.
fn id3v2_revisions(plan: &ChangePlan) -> Vec<FileRevision> {
    plan.changes
        .iter()
        .filter(|change| !change.copy && writes_in_place(change))
        .filter_map(|change| {
            let revision = TagEngine::id3v2_revision(&change.path).ok()??;
            Some(FileRevision {
                path: change.path.clone(),
                revision,
            })
        })
        .collect()
}

/// The fields of every file `plan` writes in place that undo could not put back
/// from their old value, item for item as they are stored (#853). Read before
/// the write; a file that cannot be read gets nothing.
fn stored_items(plan: &ChangePlan) -> Vec<StoredItems> {
    let mut stored = Vec::new();
    for change in plan.changes.iter().filter(|change| !change.copy) {
        for field_change in &change.tag_changes {
            let Some(old) = &field_change.old else {
                continue;
            };
            if let Ok(Some(items)) =
                TagEngine::stored_items_lost_on_write(&change.path, &field_change.field, old)
            {
                stored.push(StoredItems {
                    path: change.path.clone(),
                    field: field_change.field.clone(),
                    items,
                });
            }
        }
    }
    stored
}

/// Write the journaled items back over the fields of `change`, which undo has
/// just restored from their old values (#853). A field [`UndoMode::KeepChanged`]
/// kept is not among them and stays as it is. Whether a field reads as its old
/// value is no test of having been restored: two equal genres read as one
/// (#660), which is just what the split leaves.
fn restore_stored_items(
    path: &Path,
    change: &FileChange,
    stored: &[StoredItems],
) -> Result<(), PlanError> {
    for stored in stored.iter().filter(|stored| {
        stored.path == path
            && change.tag_changes.iter().any(|field_change| {
                field_change.field == stored.field && field_change.old.is_some()
            })
    }) {
        TagEngine::write_stored_items(path, &stored.field, &stored.items)?;
    }
    Ok(())
}

/// `batch`, when it was journaled before #1034, with its custom fields under
/// the names they read as now ([`former_custom_field_at`]). It names the
/// lyrics `USLT`, `©lyr` or `Lyrics`, which read as `LYRICS` now: its undo
/// found the field changed since, or wrote the old value under the name that
/// no longer wins over the new one. And its `LYRICS` on an MP3 was a `TXXX`,
/// which undo would otherwise have written over the `USLT` lyrics.
pub fn with_portable_lyrics(mut batch: AppliedBatch) -> AppliedBatch {
    if batch.portable_lyrics {
        return batch;
    }
    let portable = |path: &Path, field: &mut TagField| {
        if let TagField::Custom(name) = field {
            if let Some(now) = former_custom_field_at(path, name) {
                *field = TagField::Custom(now);
            }
        }
    };
    for change in &mut batch.plan.changes {
        for field_change in &mut change.tag_changes {
            portable(&change.path, &mut field_change.field);
        }
    }
    for applied in &mut batch.applied_values {
        portable(&applied.path, &mut applied.field);
    }
    batch
}

/// The old lyrics a change writes, when it changes them and they were there
/// (#1034).
fn old_lyrics(change: &FileChange) -> Option<&str> {
    change
        .tag_changes
        .iter()
        .find(|field_change| {
            matches!(&field_change.field, TagField::Custom(name) if name.eq_ignore_ascii_case(LYRICS))
        })
        .and_then(|field_change| field_change.old.as_deref())
        .filter(|old| !old.is_empty())
}

/// The `USLT` frame of every file `plan` writes in place whose lyrics it
/// changes, as it is before the write (#1034): its language and description,
/// which the model has no room for. Files with no such frame get nothing.
fn lyrics_frames(plan: &ChangePlan) -> Vec<FileLyricsFrame> {
    plan.changes
        .iter()
        .filter(|change| !change.copy && writes_in_place(change) && old_lyrics(change).is_some())
        .filter_map(|change| {
            let (language, description) = TagEngine::lyrics_frame(&change.path).ok()??;
            Some(FileLyricsFrame {
                path: change.path.clone(),
                language,
                description,
            })
        })
        .collect()
}

/// Put the journaled `USLT` frame of `path` back with the old lyrics of
/// `change`, before the write that restores the old values (#1034). That write
/// fills the frame the lyrics field shows, which is then this one again. A
/// change [`UndoMode::KeepChanged`] left the lyrics alone in has no old lyrics
/// here and is left as it is.
fn put_back_lyrics_frame(
    path: &Path,
    change: &FileChange,
    frames: &[FileLyricsFrame],
) -> Result<(), PlanError> {
    let Some(old) = old_lyrics(change) else {
        return Ok(());
    };
    if let Some(frame) = frames.iter().find(|frame| frame.path == path) {
        TagEngine::put_lyrics_frame(path, frame.language, &frame.description, old)?;
    }
    Ok(())
}

/// The older tags of every file `plan` writes in place, as they are before the write
/// (#1030, #1088). A file with no such tag, or that cannot be read, gets nothing. A write
/// of any field can rewrite the whole tag from the values of the model, so an apply that
/// fails needs it for each file (#1084). One that finishes drops those it does not need.
fn older_tags(plan: &ChangePlan) -> Vec<FileOlderTag> {
    let mut older = Vec::new();
    for change in &plan.changes {
        if change.copy || !writes_in_place(change) {
            continue;
        }
        let with_blocks = !change.block_changes.is_empty() && !change.tag_changes.is_empty();
        // A write of fields leaves the pictures of a tag in the file.
        let only_fields = change.cover_change.is_none() && change.block_changes.is_empty();
        for (kind, mut tag) in TagEngine::older_tags(&change.path).unwrap_or_default() {
            if only_fields {
                tag = TagEngine::older_tag_without_pictures(kind, &tag);
            }
            let before =
                with_blocks.then(|| TagEngine::id3v2_fields_beside(&change.path, kind).ok());
            older.push(FileOlderTag {
                path: change.path.clone(),
                kind,
                tag,
                before: before.flatten(),
                left: None,
                in_undo: false,
            });
        }
    }
    older
}

/// Of `tags`, journaled before the write, those the undo needs: of the files the write
/// took the tag from (#1030), and of those whose fields it wrote, because each such write
/// gives the tag the values of the ID3v2 tag (#1087). The latter with both tags as they
/// are now: an undo must not put back a tag that something else removed later. One that
/// cannot be read is kept as a removed one: undo adds the tag only to a file with none.
fn finished_older_tags(plan: &ChangePlan, tags: &[FileOlderTag]) -> Vec<FileOlderTag> {
    let changes: HashMap<&Path, &FileChange> = plan
        .changes
        .iter()
        .map(|change| (change.path.as_path(), change))
        .collect();
    tags.iter()
        .filter_map(|file| {
            let change = changes.get(file.path.as_path())?;
            let now = effective_rename(change).unwrap_or(&change.path);
            let tag = TagEngine::older_tag(now, file.kind).ok().flatten();
            if tag.is_some() && change.tag_changes.is_empty() {
                return None;
            }
            let left = tag.map(|tag| LeftOlderTag {
                tag: TagEngine::older_tag_without_pictures(file.kind, &tag),
                fields: TagEngine::id3v2_fields_beside(now, file.kind).unwrap_or_default(),
            });
            Some(FileOlderTag {
                left,
                ..file.clone()
            })
        })
        .collect()
}

/// The older tags of `batch` for an undo that is about to write into the files, which
/// have their old names again (#1087). Its first write changes the tag of a file, or
/// removes one that has no value left, so what the file says now is noted here: the tag
/// is there, and these fields of it, which the batch did not write, were edited later.
fn older_tags_in_undo(
    batch: &AppliedBatch,
    left_alone: impl Fn(usize, &FileChange) -> bool,
) -> Vec<FileOlderTag> {
    let changes = batch.plan.changes.iter().enumerate();
    let changes = changes.filter(|(index, change)| !change.copy && !left_alone(*index, change));
    let changes: HashMap<&Path, &FileChange> = changes
        .map(|(_, change)| (change.path.as_path(), change))
        .collect();
    let mut tags = batch.id3v1_tags.clone();
    for file in &mut tags {
        let (Some(change), Some(left)) = (changes.get(file.path.as_path()), &file.left) else {
            continue;
        };
        // An earlier try noted it, and has written into the file since.
        if file.in_undo {
            continue;
        }
        if let Ok(Some(now)) = TagEngine::older_tag(&file.path, file.kind) {
            let written = change.tag_changes.iter().map(|change| &change.field);
            let written: Vec<&TagField> = written.collect();
            let (path, kind) = (&file.path, file.kind);
            let left = (left.tag.as_slice(), &left.fields);
            file.tag = TagEngine::with_later_values(path, kind, &file.tag, left, &now, &written);
            file.in_undo = true;
        }
    }
    tags
}

/// The older tags of `batch` as they were before an undo that stopped, for the files that
/// it did not write into (#1087).
fn unwritten_older_tags(batch: &AppliedBatch, reached: &Reached) -> Vec<FileOlderTag> {
    let changes = batch.plan.changes.iter().enumerate();
    let written: HashSet<&Path> = changes
        .filter(|(index, _)| reached.written.contains(index))
        .map(|(_, change)| change.path.as_path())
        .collect();
    let tags = batch.id3v1_tags.iter();
    tags.filter(|file| file.left.is_some() && !written.contains(file.path.as_path()))
        .cloned()
        .collect()
}

/// Whether an undo of `change` puts a block of `kind` back.
fn removes_block(change: &FileChange, kind: TagBlockKind) -> bool {
    let mut blocks = change.block_changes.iter();
    blocks.any(|block| block.kind == kind && block.old.is_some())
}

/// The journaled older tags by path, looked up once per file of a batch that can hold a
/// whole library.
#[derive(Default)]
struct OlderTags<'a>(HashMap<&'a Path, Vec<&'a FileOlderTag>>);

impl<'a> OlderTags<'a> {
    fn new(tags: &'a [FileOlderTag]) -> Self {
        let mut by_path: HashMap<&Path, Vec<&FileOlderTag>> = HashMap::new();
        for file in tags {
            by_path.entry(&file.path).or_default().push(file);
        }
        Self(by_path)
    }

    fn of(&self, path: &Path) -> &[&'a FileOlderTag] {
        self.0.get(path).map_or(&[], Vec::as_slice)
    }

    fn id3v1(&self, path: &Path) -> Option<&'a FileOlderTag> {
        let mut tags = self.of(path).iter();
        tags.find(|file| file.kind == TagBlockKind::Id3v1).copied()
    }
}

/// Whether `path` had an older tag that `tags` journaled and has none now (#1030).
fn lost_older_tag(path: &Path, tags: &OlderTags) -> bool {
    let mut tags = tags.of(path).iter();
    tags.any(|file| !matches!(TagEngine::older_tag(path, file.kind), Ok(Some(_))))
}

/// Put back the older tags of `change` once undo has restored its fields and images. The
/// blocks that the batch removed are back already, for the writes to land on the right
/// block, but a write of the fields keeps them in step with the ID3v2 tag (#1085). After
/// an apply that did not finish, `unfinished`, the older tags of every file are in `tags`,
/// and go back as they were also where only fields changed (#1084).
fn put_back_older_blocks(
    path: &Path,
    change: &FileChange,
    restorable: &FileChange,
    tags: &OlderTags,
    unfinished: bool,
) -> Result<(), PlanError> {
    let tag = tags.id3v1(path).map(|file| file.tag.as_slice());
    let has_ape = |file: &&FileOlderTag| file.kind == TagBlockKind::Ape;
    // The ID3v1 tag is the last thing in the file, so it is the last one written.
    for kind in [TagBlockKind::Ape, TagBlockKind::Id3v1] {
        if kind == TagBlockKind::Ape && tags.of(path).iter().any(has_ape) {
            continue;
        }
        let mut blocks = change.block_changes.iter();
        let block = blocks.find(|block_change| block_change.kind == kind);
        if let Some(old) = block.and_then(|block_change| block_change.old.as_ref()) {
            TagEngine::put_back_older_block(path, kind, old, tag)?;
        }
    }
    for file in tags.of(path) {
        if file.kind == TagBlockKind::Id3v1 {
            continue;
        }
        if unfinished {
            TagEngine::restore_older_tag(path, file.kind, &file.tag)?;
        } else {
            put_back_second_tag(change, restorable, file)?;
        }
    }
    if unfinished && tag.is_some() {
        let unread = TagBlockContent::default();
        TagEngine::put_back_older_block(path, TagBlockKind::Id3v1, &unread, tag)?;
    }
    put_back_id3v1(path, change, restorable, tags)
}

/// Put back `file`, the APE tag, the RIFF INFO list or the AIFF text of the file of
/// `change`, by the rules of [`put_back_id3v1`] (#1088).
fn put_back_second_tag(
    change: &FileChange,
    restorable: &FileChange,
    file: &FileOlderTag,
) -> Result<(), PlanError> {
    let removed = removes_block(change, file.kind);
    if restorable.tag_changes.is_empty() && !removed {
        return Ok(());
    }
    let known = match &file.left {
        Some(left) if file.in_undo => [Some(&left.fields), file.before.as_ref()],
        _ if removed => [None, None],
        None if TagEngine::older_tag(&file.path, file.kind)?.is_none() => [None, None],
        _ => return Ok(()),
    };
    let restored = restorable.tag_changes.iter().map(|change| &change.field);
    let restored: Vec<&TagField> = restored.collect();
    let kept = kept_fields(change, restorable);
    TagEngine::put_back_older_tag(&file.path, file.kind, &file.tag, &known, &restored, &kept)?;
    Ok(())
}

/// The fields of `change` that are not in `restorable`, the part of it that undo restores.
fn kept_fields(change: &FileChange, restorable: &FileChange) -> Vec<TagField> {
    let is_restored = |field_change: &&FieldChange| {
        let mut restored = restorable.tag_changes.iter();
        restored.any(|restored| restored.field == field_change.field)
    };
    let kept = change.tag_changes.iter();
    let kept = kept.filter(|field_change| !is_restored(field_change));
    kept.map(|field_change| field_change.field.clone())
        .collect()
}

/// Put back the ID3v1 tag journaled for `path` once undo has restored the
/// fields of `restorable`, the part of `change` it restores (#1030), when the
/// file has none now: the write being undone removed it, and the restoring
/// writes never add one. The fields of `change` undo kept as they are take
/// their current value in it. Nothing when undo restores no field of the file,
/// and no ID3v1 block (#1085). A tag that the write only changed goes back in the place
/// of the one that is there, and not into a file that has none any more (#1087).
fn put_back_id3v1(
    path: &Path,
    change: &FileChange,
    restorable: &FileChange,
    tags: &OlderTags,
) -> Result<(), PlanError> {
    let removed = removes_block(change, TagBlockKind::Id3v1);
    if restorable.tag_changes.is_empty() && !removed {
        return Ok(());
    }
    // A batch from before #1085 kept the block, but not its bytes.
    let back = match tags.id3v1(path) {
        None if removed => TagEngine::id3v1_tag(path)?,
        file => file.map(|file| file.tag.clone()),
    };
    let Some(tag) = back else {
        return Ok(());
    };
    let kept = kept_fields(change, restorable);
    let file = tags.id3v1(path).filter(|_| !removed);
    let Some((file, left)) = file.and_then(|file| Some((file, file.left.as_ref()?))) else {
        TagEngine::put_back_id3v1(path, &tag, &kept)?;
        return Ok(());
    };
    // A tag that was gone before the undo stays gone.
    if file.in_undo {
        let known = [Some(&left.fields), file.before.as_ref()];
        let restored = restorable.tag_changes.iter().map(|change| &change.field);
        let restored: Vec<&TagField> = restored.collect();
        TagEngine::put_back_older_tag(path, file.kind, &tag, &known, &restored, &kept)?;
    }
    Ok(())
}

/// Put `path` back in the ID3v2 revision journaled for it (#666). The writes
/// that restore its values save in the revision the app is set to, which need
/// not be the one the file was in. A 2.2 file stays as they left it: the backend
/// does not write 2.2.
fn restore_revision(path: &Path, revisions: &[FileRevision]) -> Result<(), PlanError> {
    let Some(recorded) = revisions
        .iter()
        .find(|file| file.path == path)
        .map(|file| file.revision)
    else {
        return Ok(());
    };
    if !Id3v2Revision::WRITABLE.contains(&recorded) {
        return Ok(());
    }
    if TagEngine::id3v2_revision(path)?.is_some_and(|current| current != recorded) {
        TagEngine::set_id3v2_revision(path, recorded)?;
    }
    Ok(())
}

/// What each changed field of every file `plan` wrote in place reads as, once
/// the batch is written (#658). A file that cannot be read gets nothing, and is
/// undone unchecked. A copy is not here: undo removes it, under its stamp.
fn applied_values(plan: &ChangePlan) -> Vec<AppliedValue> {
    let mut values = Vec::new();
    for change in &plan.changes {
        if change.copy || change.tag_changes.is_empty() {
            continue;
        }
        let path = effective_rename(change).unwrap_or(&change.path);
        let Ok(current) = TagEngine::read(path) else {
            continue;
        };
        values.extend(change.tag_changes.iter().map(|field_change| AppliedValue {
            path: path.to_path_buf(),
            field: field_change.field.clone(),
            value: current.tags.get(&field_change.field).cloned(),
        }));
    }
    values
}

/// The fingerprint of every file that `plan` wrote and renamed, read once the batch
/// is written (#1081).
fn applied_files(plan: &ChangePlan) -> Vec<AppliedFile> {
    let written = plan.changes.iter();
    let written = written.filter(|change| !change.copy && writes_in_place(change));
    written
        .filter_map(effective_rename)
        .filter_map(fingerprint)
        .collect()
}

/// The audio of the file of `change`, which was just written and still has its old
/// name (#1083). A file in which none is found gets nothing, and is undone as a batch
/// from before this existed.
fn applied_audio(change: &FileChange) -> Option<AppliedAudio> {
    let digest = crate::audio::digest(&change.path).ok()??;
    let stamp = CopyStamp::of(&change.path)?;
    let path = effective_rename(change).unwrap_or(&change.path);
    Some(AppliedAudio {
        path: path.to_path_buf(),
        digest,
        len: stamp.len,
        modified_ns: stamp.modified_ns,
    })
}

/// Whether the file at the path of `applied` was not written since the batch.
fn is_untouched(applied: &AppliedAudio) -> bool {
    CopyStamp::of(&applied.path)
        .is_some_and(|now| now.len == applied.len && now.modified_ns == applied.modified_ns)
}

/// What each file that `plan` copies looks like before the copy (#1082).
fn original_stamps(plan: &ChangePlan) -> Vec<CopyStamp> {
    let copies = plan.changes.iter().filter(|change| change.copy);
    copies
        .filter_map(|change| CopyStamp::of(&change.path))
        .collect()
}

fn applied_by_path(batch: &AppliedBatch) -> HashMap<&Path, &AppliedFile> {
    let files = batch.applied_files.iter();
    files.map(|file| (file.path.as_path(), file)).collect()
}

/// How much of each end of a file [`fingerprint`] reads.
const DIGEST_END: u64 = 64 * 1024;
/// How many samples it takes between the ends, and the size of each.
const DIGEST_SAMPLES: u64 = 16;
const DIGEST_SAMPLE: u64 = 4 * 1024;

/// A fingerprint of the file at `path` (#1081). A batch takes it for every file that
/// it writes and renames, so it does not read a large file as a whole: it takes the
/// length, both ends, where the tags are, and samples between them. What these do not
/// see, the time of the file does. `None` for a file that cannot be read.
fn fingerprint(path: &Path) -> Option<AppliedFile> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let stamp = CopyStamp::of(path)?;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(stamp.len.to_le_bytes());
    let mut part = |from: u64, len: u64| -> std::io::Result<()> {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(from))?;
        (&mut file).take(len).read_to_end(&mut bytes)?;
        hasher.update(&bytes);
        Ok(())
    };
    part(0, DIGEST_END).ok()?;
    if let Some(between) = stamp.len.checked_sub(2 * DIGEST_END) {
        for sample in 1..=DIGEST_SAMPLES {
            let from = DIGEST_END + between / (DIGEST_SAMPLES + 1) * sample;
            part(from, DIGEST_SAMPLE).ok()?;
        }
    }
    part(stamp.len.saturating_sub(DIGEST_END), DIGEST_END).ok()?;
    Some(AppliedFile {
        path: path.to_path_buf(),
        digest: hex(&hasher.finalize()),
        whole: stamp.len <= 2 * DIGEST_END,
        modified_ns: stamp.modified_ns,
        put_back: false,
    })
}

/// Whether `now` is the file that `applied` was taken from. Equal content is enough
/// where the fingerprint read all of it. Of a larger file the time has to agree too:
/// a rename keeps it. A move to another volume can round it: on NTFS and SMB to 100 ns,
/// on exFAT to 10 ms, on FAT to 2 s.
fn is_same_file(applied: &AppliedFile, now: &AppliedFile) -> bool {
    let apart = applied.modified_ns.abs_diff(now.modified_ns);
    let rounded = (now.modified_ns % 100 == 0 && apart < 100)
        || (now.modified_ns % 10_000_000 == 0 && apart <= 2_000_000_000);
    applied.digest == now.digest && (now.whole || applied.modified_ns == now.modified_ns || rounded)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The images each file of `plan` holds once it is written (#922), for the
/// changes that set them. A file that cannot be read gets none, and is undone
/// unchecked.
fn applied_covers(plan: &ChangePlan) -> Vec<AppliedCovers> {
    let mut covers = Vec::new();
    for change in &plan.changes {
        if change.copy || change.cover_change.is_none() {
            continue;
        }
        let path = effective_rename(change).unwrap_or(&change.path);
        let Ok(current) = TagEngine::read_covers(path) else {
            continue;
        };
        covers.push(AppliedCovers {
            path: path.to_path_buf(),
            digest: covers_digest(&current),
        });
    }
    covers
}

/// A fingerprint of a set of images in order (#922): kind, type, description
/// and bytes of each, every part prefixed with its length so no two sets share
/// one. Stable across builds, since it is kept in the journal.
fn covers_digest(covers: &[CoverArt]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let mut part = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    for cover in covers {
        part(cover.kind.to_storage_key().as_bytes());
        part(cover.mime.as_bytes());
        part(cover.description.as_bytes());
        part(&cover.data);
    }
    hex(&hasher.finalize())
}

/// What of a batch no longer reads as the batch left it: fields with the index
/// of their change (#658), and the index and current path of each file whose
/// images changed (#922).
#[derive(Default)]
struct Changed {
    fields: Vec<(usize, KeptField)>,
    covers: Vec<(usize, PathBuf)>,
    /// Files that are not the file of the batch, with where they are now: one at the
    /// old name that is not as the batch left its file (#1081), edited since or another
    /// one, and one with other audio (#1083). In the order of the plan.
    strangers: Vec<(usize, PathBuf)>,
    /// Changes whose file reads as before the batch already.
    settled: HashSet<usize>,
}

impl Changed {
    /// Whether the undo writes nothing into the file of the change at `index`.
    fn leaves_alone(&self, index: usize, mode: UndoMode) -> bool {
        self.settled.contains(&index) || (mode == UndoMode::KeepChanged && self.is_stranger(index))
    }

    /// Whether the undo leaves a newer value in the file of the change at `index`.
    fn keeps_part(&self, index: usize, mode: UndoMode) -> bool {
        // Both are in the order of the plan, as `strangers` is.
        let field = self.fields.binary_search_by_key(&index, |(at, _)| *at);
        let cover = self.covers.binary_search_by_key(&index, |(at, _)| *at);
        mode == UndoMode::KeepChanged && (field.is_ok() || cover.is_ok())
    }

    fn is_stranger(&self, index: usize) -> bool {
        let found = self.strangers.binary_search_by_key(&index, |(at, _)| *at);
        found.is_ok()
    }
}

/// What an undo finds at the old name of a file that the batch renamed (#1081).
enum Found {
    /// The file as the batch left it, or nothing that says otherwise.
    Batch,
    /// A file with nothing to put back.
    Settled,
    Stranger,
}

/// Tell the file of `change`, back at its old name already, from another one that
/// was saved there.
fn found_at_old_name(
    batch: &AppliedBatch,
    change: &FileChange,
    recorded: &HashMap<&Path, &AppliedFile>,
    older_tags: &OlderTags,
) -> Found {
    // The apply that wrote it did not finish, so it can be in any state.
    if batch.interrupted || !writes_in_place(change) {
        return Found::Batch;
    }
    let Some(target) = effective_rename(change) else {
        return Found::Batch;
    };
    match recorded.get(target) {
        Some(applied) => {
            if fingerprint(&change.path).is_some_and(|now| is_same_file(applied, &now)) {
                match applied.put_back {
                    true => Found::Settled,
                    false => Found::Batch,
                }
            } else if reads_as_before(change, &change.path, older_tags).unwrap_or(false) {
                // An undo that stopped before the older tags has these to do (#1087).
                let mut own = older_tags.of(&change.path).iter();
                let is_back = older_tags_are_back(change, &change.path, older_tags);
                match own.any(|file| file.in_undo) && !is_back.unwrap_or(true) {
                    true => Found::Batch,
                    false => Found::Settled,
                }
            } else {
                Found::Stranger
            }
        }
        // Recorded before such a file had a fingerprint. Its fields and images are still
        // compared, but nothing says whose tag blocks these are.
        None if change.block_changes.is_empty() => Found::Batch,
        // An undo that ended half-way leaves the older tags for last (#1087).
        None if reads_as_before(change, &change.path, older_tags).unwrap_or(false)
            && older_tags_are_back(change, &change.path, older_tags).unwrap_or(false) =>
        {
            Found::Settled
        }
        None if blocks_read_as_before(change, &change.path).unwrap_or(false) => Found::Batch,
        None => Found::Stranger,
    }
}

/// Whether everything `change` wrote reads as it was before the batch, in the file
/// at `path`.
fn reads_as_before(
    change: &FileChange,
    path: &Path,
    older_tags: &OlderTags,
) -> Result<bool, PlanError> {
    if !change.tag_changes.is_empty() {
        let current = TagEngine::read(path)?;
        let mut fields = change.tag_changes.iter();
        if fields.any(|field| current.tags.get(&field.field) != field.old.as_ref()) {
            return Ok(false);
        }
        for file in older_tags.of(&change.path) {
            if file.left.is_none() && TagEngine::older_tag(path, file.kind)?.is_none() {
                return Ok(false);
            }
        }
    }
    if let Some(cover_change) = &change.cover_change {
        if TagEngine::read_covers(path)? != cover_change.old {
            return Ok(false);
        }
    }
    blocks_read_as_before(change, path)
}

/// Whether the file of the batch at `path` has everything back that the batch wrote,
/// and not only the values: an undo that stopped after the fields has more to do.
fn is_put_back(
    batch: &AppliedBatch,
    change: &FileChange,
    path: &Path,
    older_tags: &OlderTags,
) -> Result<bool, PlanError> {
    // Nothing compares what these two hold beside the value.
    if batch
        .stored_items
        .iter()
        .any(|file| file.path == change.path)
        || batch
            .lyrics_frames
            .iter()
            .any(|file| file.path == change.path)
    {
        return Ok(false);
    }
    if !reads_as_before(change, path, older_tags)? {
        return Ok(false);
    }
    for file in older_tags.of(&change.path) {
        if file.left.is_none() && TagEngine::is_older_tag(path, file.kind, &file.tag)? != Some(true)
        {
            return Ok(false);
        }
    }
    if !older_tags_are_back(change, path, older_tags)? {
        return Ok(false);
    }
    let mut revisions = batch.id3v2_revisions.iter();
    match revisions.find(|file| file.path == change.path) {
        Some(file) => Ok(TagEngine::id3v2_revision(path)? == Some(file.revision)),
        None => Ok(true),
    }
}

/// Whether the older tags that the batch only changed are as an undo leaves them, in the
/// file at `path` (#1087). One that was gone before the undo does not come back.
fn older_tags_are_back(
    change: &FileChange,
    path: &Path,
    older_tags: &OlderTags,
) -> Result<bool, PlanError> {
    for file in older_tags.of(&change.path) {
        let is_back = match TagEngine::is_older_tag(path, file.kind, &file.tag)? {
            _ if file.left.is_none() => true,
            Some(is_back) => is_back,
            None => !file.in_undo,
        };
        if !is_back {
            return Ok(false);
        }
    }
    Ok(true)
}

fn blocks_read_as_before(change: &FileChange, path: &Path) -> Result<bool, PlanError> {
    for block_change in &change.block_changes {
        if TagEngine::read_block(path, block_change.kind)? != block_change.old {
            return Ok(false);
        }
        // The content of such a block is the same before and after.
        if block_change.text_to_unicode {
            return Ok(false);
        }
        if block_change.is_revision_only()
            && TagEngine::id3v2_revision(path)? != block_change.old_revision
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Every field of `batch` that no longer reads as the batch left it (#658),
/// with the index of its change in the plan: a field must still read as the
/// batch wrote it, or as its `old` value already, where an earlier undo stopped
/// part-way (#604). The images a change set are held to the same rule (#922).
/// Read for every file before any is touched, so a refusal built on it writes
/// nothing. The `missing` files are not read.
fn changed_since_applied(
    batch: &AppliedBatch,
    missing: &HashSet<PathBuf>,
) -> Result<Changed, PlanError> {
    let mut changed = Changed::default();
    let mut recorded: HashMap<&Path, Vec<&AppliedValue>> = HashMap::new();
    for applied in &batch.applied_values {
        recorded.entry(&applied.path).or_default().push(applied);
    }
    let recorded_covers: HashMap<&Path, &str> = batch
        .applied_covers
        .iter()
        .map(|applied| (applied.path.as_path(), applied.digest.as_str()))
        .collect();
    let recorded_files = applied_by_path(batch);
    let recorded_audio = batch.applied_audio.iter();
    let recorded_audio: HashMap<&Path, &AppliedAudio> = recorded_audio
        .map(|applied| (applied.path.as_path(), applied))
        .collect();
    let older_tags = OlderTags::new(&batch.id3v1_tags);
    for (index, change) in batch.plan.changes.iter().enumerate() {
        if change.copy || is_missing(change, missing) {
            continue;
        }
        let path = effective_rename(change).unwrap_or(&change.path);
        let is_back = |target| is_untransferred(target, &change.path, false);
        let is_back = effective_rename(change).is_some_and(is_back);
        if is_back {
            match found_at_old_name(batch, change, &recorded_files, &older_tags) {
                Found::Batch => {}
                Found::Settled => {
                    changed.settled.insert(index);
                    continue;
                }
                Found::Stranger => {
                    changed.strangers.push((index, change.path.clone()));
                    continue;
                }
            }
        } else if let Some(applied) = recorded_audio.get(path).filter(|file| !is_untouched(file)) {
            let now = crate::audio::digest(path);
            // A file that cannot be opened gives its error below.
            if now.is_ok_and(|now| now.as_ref() != Some(&applied.digest)) {
                if reads_as_before(change, path, &older_tags).unwrap_or(false) {
                    changed.settled.insert(index);
                } else {
                    changed.strangers.push((index, path.to_path_buf()));
                }
                continue;
            }
            if is_put_back(batch, change, path, &older_tags).unwrap_or(false) {
                changed.settled.insert(index);
                continue;
            }
        }
        let values = recorded.get(path);
        let covers = change
            .cover_change
            .as_ref()
            .zip(recorded_covers.get(path).copied());
        // Where the file is now: back at its own path when an earlier undo
        // already moved it there.
        let now_at = if is_back { &change.path } else { path };
        if values.is_none() && covers.is_none() {
            // Nothing to compare, but a file that cannot be opened refuses the undo
            // before anything is written.
            if writes_in_place(change) {
                std::fs::File::open(now_at).map_err(PlanError::Io)?;
            }
            continue;
        }
        if let Some((cover_change, digest)) = covers {
            let now = TagEngine::read_covers(now_at)?;
            if covers_digest(&now) != digest && now != cover_change.old {
                changed.covers.push((index, now_at.to_path_buf()));
            }
        }
        let Some(values) = values else {
            continue;
        };
        let current = TagEngine::read(now_at)?;
        for applied in values {
            let now = current.tags.get(&applied.field);
            let old = change
                .tag_changes
                .iter()
                .find(|field_change| field_change.field == applied.field)
                .and_then(|field_change| field_change.old.as_ref());
            if now != applied.value.as_ref() && now != old {
                changed.fields.push((
                    index,
                    KeptField {
                        path: now_at.to_path_buf(),
                        field: applied.field.clone(),
                    },
                ));
            }
        }
    }
    Ok(changed)
}

/// The stamp of every copy `plan` made, read once the batch is written (#604).
/// A copy whose stamp cannot be read gets none, and is undone unchecked.
fn copy_stamps(plan: &ChangePlan) -> Vec<CopyStamp> {
    let mut stamps = Vec::new();
    for change in plan.changes.iter().filter(|change| change.copy) {
        let targets = effective_rename(change)
            .into_iter()
            .chain(change.sidecar_renames.iter().map(|(_, to)| to.as_path()));
        stamps.extend(targets.filter_map(CopyStamp::of));
    }
    stamps
}

/// Move or copy one file. The one place the two differ, so nothing above has to
/// branch on it twice.
fn transfer(from: &Path, to: &Path, copy: bool) -> Result<(), PlanError> {
    if copy {
        std::fs::copy(from, to).map(|_| ()).map_err(PlanError::Io)
    } else {
        move_file(from, to)
    }
}

/// Move one file: a rename, or where `to` is on another volume, which a rename
/// cannot reach, a copy followed by removing the original (#910).
fn move_file(from: &Path, to: &Path) -> Result<(), PlanError> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            move_across_volumes(from, to).map_err(PlanError::Io)
        }
        Err(error) => Err(PlanError::Io(error)),
    }
}

/// The copy-then-remove half of [`move_file`]. The copy is written under a
/// temporary name next to `to` and renamed into place only once complete, so an
/// interruption never leaves a half-written file under the real name. It keeps
/// the original's modification time, as a rename would. The original is removed
/// last; where that fails, the copy is taken away again, so the file is in one
/// place, not two.
fn move_across_volumes(from: &Path, to: &Path) -> std::io::Result<()> {
    let name = to
        .file_name()
        .ok_or_else(|| std::io::Error::other("move target has no file name"))?;
    let mut part_name = std::ffi::OsString::from(".");
    part_name.push(name);
    part_name.push(format!(".{}.tagrex-part", std::process::id()));
    let part = to.with_file_name(part_name);
    if std::fs::symlink_metadata(&part).is_ok() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
    }
    let copied = (|| {
        std::fs::copy(from, &part)?;
        let source = std::fs::metadata(from)?;
        let mut times = std::fs::FileTimes::new().set_modified(source.modified()?);
        if let Ok(accessed) = source.accessed() {
            times = times.set_accessed(accessed);
        }
        // A read-only original gives a read-only copy, which cannot be opened
        // for writing; the times can still be set through a read handle where
        // the platform allows, and a copy without them is still the file.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .or_else(|_| std::fs::File::open(&part))?;
        let _ = file.set_times(times);
        file.sync_all()?;
        drop(file);
        std::fs::rename(&part, to)
    })();
    if let Err(error) = copied {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    if let Err(error) = std::fs::remove_file(from) {
        let _ = std::fs::remove_file(to);
        return Err(error);
    }
    Ok(())
}

/// Reverse one [`transfer`]: a move goes back, a copy is removed.
fn untransfer(target: &Path, original: &Path, copy: bool) -> Result<(), PlanError> {
    if copy {
        // It was there when the undo started, but this removes a file for good.
        if target.exists() && !has_original(original, target) {
            return Err(PlanError::FileMissing(original.to_path_buf()));
        }
        // The copy may already be gone (deleted by hand between apply and
        // undo); that is the state undo wanted, not a failure.
        match std::fs::remove_file(target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(PlanError::Io(error)),
        }
    } else {
        move_file(target, original)
    }
}

/// Remove the directories this batch's moves emptied (#153), deepest first, and
/// report them so undo can put them back.
///
/// Only a directory that is empty *now*, sits inside an allowed root, and is not
/// one this same batch just created. Walking up from each source folder means a
/// move that empties `Artist/Album` also clears `Artist` when nothing else is
/// left in it — which is the point, since an unsorted folder is usually a tree.
/// Anything that fails to remove is simply left alone: a folder that still holds
/// something the plan never touched is not this batch's to delete.
fn prune_emptied_dirs(plan: &ChangePlan, roots: &[PathBuf], created: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for change in &plan.changes {
        if change.copy || effective_rename(change).is_none() {
            continue;
        }
        // The file's own folder, and every folder a file travelling with it came
        // out of (#161): carrying a `Scans/` subfolder away empties it, and an
        // empty subfolder left behind would keep its parent from being pruned.
        let sources = std::iter::once(change.path.as_path()).chain(
            change
                .sidecar_renames
                .iter()
                .map(|(from, _)| from.as_path()),
        );
        for source in sources {
            let mut dir = source.parent();
            while let Some(current) = dir {
                let owned = current.to_path_buf();
                // A root is the boundary, not something to remove.
                if roots.contains(&owned) {
                    break;
                }
                if ensure_within_roots(current, roots).is_err() {
                    break;
                }
                if !candidates.contains(&owned) {
                    candidates.push(owned);
                }
                dir = current.parent();
            }
        }
    }
    // Deepest first, so a parent is only considered once its child is gone.
    candidates.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));

    let mut removed = Vec::new();
    for dir in candidates {
        if created.contains(&dir) {
            continue;
        }
        // A folder the batch emptied of everything the user keeps may still
        // hold the OS's own bookkeeping (#404) — a `.DS_Store` Finder wrote
        // while it was open. That is not content, and it is not carried either,
        // so it goes with the folder instead of keeping it from being tidied.
        if clear_os_junk(&dir) && std::fs::remove_dir(&dir).is_ok() {
            removed.push(dir);
        }
    }
    removed
}

/// Whether `path` is a file the OS writes into folders for its own bookkeeping
/// (#404): Finder's `.DS_Store` and AppleDouble `._*` companions, Windows'
/// `Thumbs.db`, `ehthumbs.db` and `desktop.ini`. None of it is the user's —
/// each is rewritten by the OS on demand — so a move neither carries it nor
/// lets it keep an emptied folder from being removed.
pub fn is_os_junk(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name == ".DS_Store"
        || name.starts_with("._")
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case("ehthumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

/// Delete `dir`'s OS bookkeeping files if that is all it holds, recursing into
/// subfolders that hold nothing else either, and report whether `dir` is empty
/// now. A folder with anything real in it is left exactly as it was.
fn clear_os_junk(dir: &Path) -> bool {
    fn only_junk(dir: &Path) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().all(|entry| {
            let path = entry.path();
            if path.is_dir() {
                only_junk(&path)
            } else {
                is_os_junk(&path)
            }
        })
    }
    if !only_junk(dir) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            std::fs::remove_dir_all(&path).ok();
        } else {
            std::fs::remove_file(&path).ok();
        }
    }
    true
}

/// Resolve `path` (following symlinks, collapsing `..`) and require the result
/// to sit inside one of `roots`. This is what stops a crafted mask literal like
/// `../../etc` from steering a write outside the scanned library. Requires the
/// path to exist, since it canonicalizes the file itself.
fn ensure_within_roots(path: &Path, roots: &[PathBuf]) -> Result<(), PlanError> {
    let canonical = std::fs::canonicalize(path).map_err(PlanError::Io)?;
    if roots.iter().any(|root| canonical.starts_with(root)) {
        Ok(())
    } else {
        Err(PlanError::OutsideRoot(canonical))
    }
}

/// A rename destination that doesn't exist yet can't be canonicalized directly.
/// Resolve it against its nearest *existing* ancestor — which may be several
/// levels up when the target lands in folders that still have to be created —
/// and require that ancestor to sit inside one of `roots`. Returns the resolved
/// absolute target path.
///
/// Canonicalizing the existing part is what makes the containment check
/// meaningful: it collapses `..` and follows symlinks, so a crafted mask can't
/// steer a move outside the library by way of a path that only looks contained.
fn resolve_target_within_roots(target: &Path, roots: &[PathBuf]) -> Result<PathBuf, PlanError> {
    let mut existing = target
        .parent()
        .ok_or_else(|| PlanError::OutsideRoot(target.to_path_buf()))?;
    let mut trailing: Vec<&std::ffi::OsStr> = Vec::new();
    // `target`'s own file name is always part of the not-yet-existing tail.
    trailing.push(
        target
            .file_name()
            .ok_or_else(|| PlanError::OutsideRoot(target.to_path_buf()))?,
    );
    while !existing.exists() {
        let name = existing
            .file_name()
            .ok_or_else(|| PlanError::OutsideRoot(target.to_path_buf()))?;
        trailing.push(name);
        existing = existing
            .parent()
            .ok_or_else(|| PlanError::OutsideRoot(target.to_path_buf()))?;
    }

    let canonical = std::fs::canonicalize(existing).map_err(PlanError::Io)?;
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(PlanError::OutsideRoot(target.to_path_buf()));
    }
    let mut resolved = canonical;
    for name in trailing.iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

/// A folder rename only renames (#841): the new name sits in the same parent
/// as the old one, and is a name rather than a path.
fn ensure_sibling(folder: &FolderRename) -> Result<(), PlanError> {
    let parent = folder.from.parent();
    let renames = parent.is_some()
        && folder.to.parent() == parent
        && folder.to.file_name().is_some()
        && folder.from.file_name().is_some()
        && folder.to.file_name() != folder.from.file_name();
    if renames {
        Ok(())
    } else {
        Err(PlanError::OutsideRoot(folder.to.clone()))
    }
}

/// Create `dir` and any missing ancestors, returning the directories actually
/// created, shallowest first. Recording exactly what was created lets undo
/// remove those and only those — a directory that already existed is never
/// touched, even if the rollback leaves it empty.
fn create_dirs_recording(dir: &Path) -> Result<Vec<PathBuf>, PlanError> {
    let mut missing = Vec::new();
    let mut current = Some(dir);
    while let Some(path) = current {
        if path.exists() {
            break;
        }
        missing.push(path.to_path_buf());
        current = path.parent();
    }
    missing.reverse();
    for path in &missing {
        std::fs::create_dir(path).map_err(PlanError::Io)?;
    }
    Ok(missing)
}

/// The rename this change actually performs, if any: `rename_to` unless it's
/// a no-op (equal to the current path).
fn effective_rename(change: &FileChange) -> Option<&Path> {
    change
        .rename_to
        .as_deref()
        .filter(|target| *target != change.path)
}

/// Guard against TOCTOU: if the file's current on-disk value for any changed
/// field no longer matches what the plan recorded as `old`, the plan was
/// built against a stale snapshot and must not be applied.
fn ensure_not_stale(change: &FileChange) -> Result<(), PlanError> {
    let current = TagEngine::read(&change.path)?;
    for field_change in &change.tag_changes {
        let on_disk = current.tags.get(&field_change.field);
        if on_disk != field_change.old.as_ref() {
            return Err(PlanError::Stale(change.path.clone()));
        }
    }
    if let Some(cover_change) = &change.cover_change {
        if TagEngine::read_covers(&change.path)? != cover_change.old {
            return Err(PlanError::Stale(change.path.clone()));
        }
    }
    // A block that has changed — or is already gone — since the plan was built
    // would be journaled with a snapshot undo could not put back (#47).
    for block_change in &change.block_changes {
        if TagEngine::read_block(&change.path, block_change.kind)? != block_change.old {
            return Err(PlanError::Stale(change.path.clone()));
        }
    }
    Ok(())
}

/// Refuse a change that sets a custom field under a name the file's tag type
/// cannot store. The backend skips such a name without an error, so the write
/// would report success and the value be gone on the next read. Clearing one
/// (`new` empty or `None`) is always fine. The preview already flags these
/// ([`is_writable_value_at`](crate::model::is_writable_value_at)); this keeps
/// any other plan source from getting one past it.
fn ensure_storable_custom_names(change: &FileChange) -> Result<(), PlanError> {
    for field_change in &change.tag_changes {
        let (TagField::Custom(name), Some(new)) = (&field_change.field, &field_change.new) else {
            continue;
        };
        if !new.is_empty() && !is_storable_custom_name_at(&change.path, name) {
            return Err(PlanError::TagIo(TagIoError::Malformed(format!(
                "the field name {name:?} cannot be stored in {}",
                change.path.display()
            ))));
        }
    }
    Ok(())
}

/// Write this change's blocks (#47, #205). Last of the per-file writes, so the
/// field and image writes above still land on the block they were planned
/// against even when that block is the one going away.
///
/// A conversion's two halves are ordered: every block being written goes first,
/// then the ones being dropped. The other order would leave a file with no tag
/// block at all between the two writes, and a crash in that gap would lose
/// everything rather than half of it.
fn write_blocks(path: &Path, change: &FileChange, direction: Direction) -> Result<(), PlanError> {
    let target = |block_change: &BlockChange| match direction {
        Direction::Apply => block_change.new.clone(),
        Direction::Undo => block_change.old.clone(),
    };
    let revision = |block_change: &BlockChange| match direction {
        Direction::Apply => block_change.revision,
        Direction::Undo => block_change.old_revision,
    };
    for block_change in &change.block_changes {
        // A revision switch keeps the block as it is and only restamps the
        // header, so it never goes through the rebuild — see
        // [`TagEngine::set_id3v2_revision`] for why that matters.
        if block_change.is_revision_only() {
            if let Some(revision) = revision(block_change) {
                TagEngine::set_id3v2_revision(path, revision)?;
                continue;
            }
        }
        // The same reason, with the frames the rewrite leaves alone. Undo goes on
        // below, to the bytes.
        if block_change.text_to_unicode && matches!(direction, Direction::Apply) {
            TagEngine::id3v2_text_to_unicode(path)?;
            continue;
        }
        if let Some(content) = target(block_change) {
            // Undo puts an ID3v2 block back from its bytes when they were kept
            // (#206), so the frames the model cannot express come back too.
            // Apply never has bytes to write: it is producing a block, not
            // putting one back.
            match (direction, &block_change.old_bytes) {
                (Direction::Undo, Some(bytes)) if block_change.kind == TagBlockKind::Id3v2 => {
                    TagEngine::restore_id3v2_bytes(
                        path,
                        bytes,
                        &content.covers,
                        block_change.old_revision,
                    )?;
                }
                (Direction::Undo, Some(bytes))
                    if block_change.kind == TagBlockKind::VorbisComments =>
                {
                    TagEngine::restore_vorbis_bytes(path, bytes, &content.covers)?;
                }
                (Direction::Undo, Some(bytes)) if block_change.kind == TagBlockKind::Matroska => {
                    TagEngine::restore_matroska_bytes(path, bytes)?;
                }
                _ => {
                    TagEngine::write_block(
                        path,
                        block_change.kind,
                        revision(block_change),
                        &content,
                    )?;
                }
            }
        }
    }
    for block_change in &change.block_changes {
        if target(block_change).is_none() {
            TagEngine::remove_block(path, block_change.kind)?;
        }
    }
    Ok(())
}

/// Write the `new` image set (or the `old` one on undo). No-op when the change
/// carries no cover change; an empty target set removes every image.
fn apply_cover_change(
    path: &Path,
    change: &FileChange,
    direction: Direction,
) -> Result<(), PlanError> {
    let Some(cover_change) = &change.cover_change else {
        return Ok(());
    };
    match direction {
        Direction::Apply => TagEngine::write_covers(path, &cover_change.new)?,
        Direction::Undo => TagEngine::restore_covers(path, &cover_change.old)?,
    }
    Ok(())
}

/// Write the fields of `change`. `older` are the tags beside the ID3v2 tag that the batch
/// journaled, for an undo.
fn write_tag_changes(
    path: &Path,
    change: &FileChange,
    older: &[&FileOlderTag],
    direction: Direction,
) -> Result<(), PlanError> {
    if change.tag_changes.is_empty() {
        return Ok(());
    }
    let mut track = TagEngine::read(path)?;
    // A batch that cleared the last field leaves a file that reads from its second tag.
    // What only that tag says does not belong in the ID3v2 tag that comes back (#1091).
    for file in older.iter().filter(|file| file.kind != TagBlockKind::Id3v1) {
        if let Some(left) = &file.left {
            TagEngine::retain_id3v2_fields(path, file.kind, &mut track.tags, &left.fields)?;
        }
    }
    for field_change in &change.tag_changes {
        let value = match direction {
            Direction::Apply => &field_change.new,
            Direction::Undo => &field_change.old,
        };
        match value {
            Some(value) => {
                track.tags.insert(field_change.field.clone(), value.clone());
            }
            None => {
                track.tags.remove(&field_change.field);
            }
        }
    }
    TagEngine::write(&track)?;
    Ok(())
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Error)]
pub enum PlanError {
    #[error("file changed on disk since the plan was built: {0}")]
    Stale(PathBuf),
    #[error("rename target already exists: {0}")]
    RenameCollision(PathBuf),
    /// Undo found a field that has changed since the batch was applied (#658),
    /// and would have written the old value over that later edit.
    #[error("file changed since the batch was applied: {0}")]
    ChangedSinceApplied(PathBuf),
    /// Undo found that a file of the batch is no longer there (#1078). Nothing was
    /// written.
    #[error("file is no longer there: {0}")]
    FileMissing(PathBuf),
    /// The same when no file of the batch is there, so there is nothing that an undo
    /// could do. They can be deleted, or on a drive that is not connected.
    #[error("file is no longer there: {0}")]
    AllFilesMissing(PathBuf),
    /// An undo stopped after it had begun to write (#1076). It reads as its cause;
    /// `renamed` are the files that have their old name back, as in
    /// [`UndoReport::renamed`], and `touched` every path of the batch, before and
    /// after a rename. The batch stays in the journal.
    #[error("{cause}")]
    UndoIncomplete {
        cause: Box<PlanError>,
        renamed: Vec<(PathBuf, PathBuf)>,
        touched: Vec<PathBuf>,
    },
    #[error("path resolves outside the allowed root: {0}")]
    OutsideRoot(PathBuf),
    #[error("journal error: {0}")]
    Journal(#[from] JournalError),
    #[error("tag I/O error: {0}")]
    TagIo(#[from] crate::model::TagIoError),
    #[error("I/O error: {0}")]
    Io(#[source] std::io::Error),
    /// The apply was cancelled between two files and rolled back (#437).
    #[error("apply cancelled")]
    Cancelled,
    /// A failed apply could not be fully rolled back (#442): `count` files,
    /// folders or sidecars are not as they were, `first` being the first.
    #[error("{cause}; {count} item(s) could not be put back, the first: {}", .first.display())]
    RollbackIncomplete {
        cause: Box<PlanError>,
        count: usize,
        first: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1093: only an image that the file does not have yet needs room.
    #[test]
    fn an_image_that_stays_in_the_file_needs_no_room() {
        let image = |byte: u8, len: usize, description: &str| CoverArt {
            mime: "image/jpeg".to_string(),
            data: vec![byte; len],
            kind: crate::model::CoverKind::Front,
            description: description.to_string(),
        };
        let change = FileChange {
            cover_change: Some(CoverChange {
                old: vec![image(1, 1000, ""), image(2, 500, "")],
                new: vec![image(1, 1000, "other"), image(3, 70, "")],
            }),
            ..FileChange::default()
        };
        assert_eq!(image_bytes_of(&change, Direction::Apply), 70);
        assert_eq!(image_bytes_of(&change, Direction::Undo), 500);
    }

    fn change_for(path: &Path, artist: &str) -> FileChange {
        FileChange {
            path: path.to_path_buf(),
            tag_changes: vec![FieldChange {
                field: TagField::Artist,
                old: None,
                new: Some(artist.to_string()),
            }],
            ..FileChange::default()
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tagrex-plan-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file the plan reached but that is no longer there cannot be put back:
    /// the rollback has to say so.
    #[test]
    fn a_rollback_that_cannot_restore_a_file_reports_it() {
        let dir = temp_dir("incomplete");
        let gone = dir.join("gone.flac");
        let plan = ChangePlan {
            changes: vec![change_for(&gone, "A")],
            ..ChangePlan::default()
        };
        let mut written = Written::new(1);
        written.tag_steps[0] = 3;

        let error = written.roll_back_after(&plan, &[], PlanError::Io(std::io::Error::other("x")));

        match error {
            PlanError::RollbackIncomplete { count, first, .. } => {
                assert_eq!(count, 1);
                assert_eq!(first, gone);
            }
            other => panic!("expected RollbackIncomplete, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A volume with coarser times gives a file back with a rounded one (#1081).
    #[test]
    fn a_large_file_is_known_by_a_rounded_time() {
        let file = |modified_ns| AppliedFile {
            path: PathBuf::from("a.wav"),
            digest: "same".to_string(),
            whole: false,
            modified_ns,
            put_back: false,
        };
        let applied = file(1_798_467_922_760_226_863);
        for same in [
            1_798_467_922_760_226_863,
            1_798_467_922_760_226_800,
            1_798_467_922_760_000_000,
            1_798_467_922_000_000_000,
        ] {
            assert!(is_same_file(&applied, &file(same)), "{same}");
        }
        for other in [
            1_798_467_922_760_226_700,
            1_798_467_922_760_226_864,
            1_798_467_925_000_000_000,
        ] {
            assert!(!is_same_file(&applied, &file(other)), "{other}");
        }
    }

    /// Nothing was reached, so there is nothing to put back and nothing to report.
    #[test]
    fn an_untouched_plan_rolls_back_silently() {
        let dir = temp_dir("untouched");
        let plan = ChangePlan {
            changes: vec![change_for(&dir.join("never.flac"), "A")],
            ..ChangePlan::default()
        };
        let written = Written::new(1);

        let error = written.roll_back_after(&plan, &[], PlanError::Io(std::io::Error::other("x")));

        assert!(matches!(error, PlanError::Io(_)));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A move to another volume copies the file under its final name, keeps its
    /// modification time, removes the original and leaves no temporary file
    /// behind (#910).
    #[test]
    fn a_move_across_volumes_copies_then_removes_the_original() {
        let dir = temp_dir("across-volumes");
        let from = dir.join("track.mp3");
        let into = dir.join("Tagged");
        std::fs::create_dir_all(&into).unwrap();
        let to = into.join("Artist - Title.mp3");
        std::fs::write(&from, b"audio bytes").unwrap();
        let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(modified)
            .unwrap();

        move_across_volumes(&from, &to).unwrap();

        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"audio bytes");
        assert_eq!(
            std::fs::metadata(&to).unwrap().modified().unwrap(),
            modified
        );
        let left: Vec<_> = std::fs::read_dir(&into)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("Artist - Title.mp3")]);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A copy that cannot be made leaves the original where it was and nothing
    /// at the target (#910).
    #[test]
    fn a_failed_move_across_volumes_keeps_the_original() {
        let dir = temp_dir("across-volumes-failed");
        let from = dir.join("track.mp3");
        std::fs::write(&from, b"audio bytes").unwrap();
        let to = dir.join("missing-folder").join("track.mp3");

        assert!(move_across_volumes(&from, &to).is_err());

        assert_eq!(std::fs::read(&from).unwrap(), b"audio bytes");
        assert!(!to.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A transfer onto an existing file is refused, unless that file is the one
    /// being moved (#605).
    #[test]
    fn a_transfer_target_must_be_free_or_the_file_itself() {
        let dir = temp_dir("target-free");
        let from = dir.join("a.flac");
        let other = dir.join("b.flac");
        std::fs::write(&from, b"a").unwrap();
        std::fs::write(&other, b"b").unwrap();

        assert!(ensure_target_free(&from, &dir.join("free.flac"), false).is_ok());
        assert!(ensure_target_free(&from, &dir.join("free.flac"), true).is_ok());
        assert!(matches!(
            ensure_target_free(&from, &other, false),
            Err(PlanError::RenameCollision(_))
        ));
        assert!(matches!(
            ensure_target_free(&from, &other, true),
            Err(PlanError::RenameCollision(_))
        ));
        // A move onto itself is a rename in place; a copy onto itself would
        // truncate the source.
        assert!(ensure_target_free(&from, &from, false).is_ok());
        assert!(matches!(
            ensure_target_free(&from, &from, true),
            Err(PlanError::RenameCollision(_))
        ));
        // A second name of the same file is a name of its own: renaming onto
        // it would do nothing and report success (#707).
        let link = dir.join("link.flac");
        std::fs::hard_link(&from, &link).unwrap();
        assert!(matches!(
            ensure_target_free(&from, &link, false),
            Err(PlanError::RenameCollision(_))
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}

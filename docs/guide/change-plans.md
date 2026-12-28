# Change plans, Apply and Undo

This is the mechanism the whole app is built around. Every mode proposes changes
the same way, and they all pass through the same gate, so learning it once covers
everything.

## The cycle

1. **You ask for something** — edit tags across a selection, run a transform,
   preview a rename, import a release, embed a cover.
2. **TagRex builds a change plan** and draws it into the file table as a diff.
   Nothing has been written.
3. **You review it**, and untick any row you disagree with.
4. **Apply** writes it, as one transactional batch, recorded in the undo journal.
5. **Undo** rolls the whole batch back if you were wrong.

Steps 2–4 look identical no matter which mode produced the plan. A rename, a tag
edit and a cover embed are all just plans.

Two edits skip the plan, because what you typed is already on screen: a single
cell typed in the table, and **Write and next** in EDITOR. TagRex writes a cell
when you press Enter or leave it. Each one still lands in the undo journal as a
batch of its own, so **Undo** takes it back like anything else.

## Reading the diff

While a plan is staged, the table shows it in place:

- **Changed cells show their new value.** Rows the plan doesn't touch stay as
  they were, so the change stands out against its context rather than against an
  empty screen.
- **A changed field without a column still shows.** Each field the plan changes
  that the table has no column for, including custom fields such as a release
  id, gets a temporary column at the end of the table, with its header in
  italics. It goes away when the plan is applied or discarded and is never
  added to your column layout.
- **Show old values** in the floating bar reveals the struck-through previous
  value under each changed cell. It is off by default because most of the time
  you want to read what you are about to get, not what you already have.
- **The checkbox column is the apply scope, not the selection.** While a diff is
  staged, the column's meaning switches: ticked rows will be applied, unticked
  rows will not. Space toggles the focused row.
- **The count in the bar** is how many files Apply will touch, not how many the
  plan covers — untick rows and it goes down.
- Rows are inert while a diff is under review: you cannot start editing cells in
  the middle of deciding about a plan.

If the plan turns out to be empty — the rules changed nothing on this selection —
the table simply stays as it was and a message says so. That is a real answer,
not a failure.

## Apply

**Apply** writes the ticked rows. It goes through a transactional executor and is
recorded in the journal as a single batch, so it undoes as a unit: a
reorganize that renamed four hundred files is one entry, not four hundred.

**Discard** throws the plan away; so do ⌘⌫ (Ctrl+Backspace) and Esc. Esc
closes an open menu or popover first, and leaves the plan alone while you are
typing in a field. If the plan came from staged EDITOR edits or a
release import, Discard also drops those staged values — the plan owned them. Any other kind of plan just disappears, leaving what it was built from
untouched.

## Undo

The undo arrow at the start of the table's toolbar rolls back the most recent applied batch for the
current library.

- **It is a stack, not a single step.** Each undo takes the newest remaining
  batch and removes it from the journal, so pressing it repeatedly walks back
  through your session.
- **Redo applies the undone batch again.** Use the arrow beside Undo, or ⇧⌘Z
  (Ctrl+Shift+Z). The batch becomes a new one, and you can undo it like any other.
  Redo refuses a file that changed after the undo. The batches to redo are kept
  only until you make a new change, open another folder or close TagRex.
- **It survives restarts.** The journal is a SQLite database on disk, so closing
  TagRex and reopening the same library leaves the history intact.
- **It is scoped to the library you have open.** The journal is shared across
  every library you have ever opened, but only batches whose files sit under the
  current root are offered — otherwise undo would promise something it cannot
  deliver for files outside the open folder.
- **Renames and moves undo completely**, including removing directories the move
  had to create, and including sidecar files that travelled with the track.
- **An edit made since is never overwritten without asking.** If a file was
  edited after the batch was applied (by a later batch, or by another program),
  undo stops and asks: **Undo the untouched** keeps the newer values and undoes
  everything else, then names each field it kept, and is what Return picks;
  **Undo all, overwrite later edits** puts every old value back over the later
  edit; **Don't undo** leaves the files as they are. The same question comes when
  another file is where the file of the batch was. TagRex compares the audio, so an edit
  of the tags does not make a file a different one. **Undo the untouched** does not write
  into that file.
- **A missing file does not block the undo.** If a file of the batch was deleted, or
  moved with another program, undo stops and asks. **Undo the others** undoes the
  files that are there and names the missing ones. The batch then leaves the history,
  and you cannot redo it. **Don't undo** changes nothing: put the file back, and the
  same undo works in full. The undo of a copy removes the copy, so a copy whose
  original is gone counts as such a file, and **Undo the others** leaves it where it
  is. The same applies when a different file is at the path of the original. If nothing
  of the batch can be undone, for example because its drive is not connected, TagRex
  offers only to remove the batch from the history.
- **A damaged journal does not lock you out.** If the journal file cannot be
  read (a crash or a full disk part-way through a write), it is set aside next to
  where it was, as `journal.sqlite.corrupt-…`, and a fresh one is started. The
  folder opens as usual; a message says the earlier history can no longer be
  undone and where the damaged file was kept.

The journal lives with the rest of the app's data — see
[Settings › Where things are stored](settings.md#where-things-are-stored).

## What the gate does not cover

These operations write immediately, without a plan, because they do not touch
your audio files:

- **Export** in [EXPORTER](duplicates-and-export.md) writes a playlist, a CUE
  sheet, CSV, HTML, XML or a report into the library folder.
- **Export** in the cover-art well writes the embedded cover next to each file
  as an image.
- The artwork button on a release card saves the images of the release next to
  the tracks.
- **Export to .txt** in EDITOR writes the [lyrics](tagger.md#lyrics) next to each
  file.

They make new files and modify no audio file, which is why they skip the preview.
They are also not in the undo journal: delete the files if you don't want them.
TagRex asks before it replaces an image or a lyrics file that exists.

**Move to Trash** and **Move marked to Trash** are not in the journal either.
TagRex asks first, and you can get the files back from the system Trash.

Every other change to an audio file or its name goes through the gate, apart from
the two typed edits at the top of this page.

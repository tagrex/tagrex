# Getting started

A first pass through the whole loop: open some files, change one thing, see the
change before it happens, apply it, undo it. Ten minutes, and nothing is at risk
— the last step puts everything back.

## 1. Open some music

Three ways in, all equivalent:

- Type or paste a folder path into the bar at the top and press **Open**.
- Press **Browse…** and pick a folder.
- Drag a folder from your file manager onto the window.

Dragging is the most flexible: a single folder opens as a library rooted there,
while a mix of loose files and several folders opens as a *file set*. The table
then has a group for each folder that holds files, with a name that starts at the
dropped folder, for example `Album/CD1`. Files that are not in a dropped folder
are together under "Files".

To bring in more music without losing what is already open, press the
folder-with-a-plus button next to **Re-read** and pick another folder. Its files
join the table; the files already there keep their pending edits, the selection
and the sort stay, and what is open becomes a file set rooted at the folder the
two have in common. A folder whose files are all open already adds nothing.

A large library takes a while to open, since every file's tags are read. Once it
takes more than a moment, a card at the bottom of the table says how far it has
got: first how many audio files have been found, then how many of them have been
read. **Stop** on the card, or Esc, gives up. An open stopped while reading
tags lists the files read so far, and the count under the table says how many
of how many that is (`120 files of 47,221`) until **Read the rest** beside it
lists the others. An open stopped before any file was read leaves no
folder open, and a stopped **Re-read** leaves the table as it was.

If you open another folder while one is still being read, TagRex offers **Stop
and open**. The reading stops, the files read so far stay as a Stop leaves them,
and then the other folder opens. If you choose the folder that is being read,
the reading continues.

If changes are staged in the preview, opening another folder asks first and
names the number of files with staged changes. **Cancel** keeps the preview, the
table and the path as they were. With nothing staged, a folder opens at once.

TagRex remembers what it read, so the next time the library is opened, even
after a restart, only the files that have changed since are read again, along
with any new ones. Changing how tags are read in Settings (the read priority,
the multi-value separator, the code page for old tags) reads everything once
more.

If the open folder is renamed, moved or deleted outside TagRex, the window says
so as soon as you come back to it, and **Re-read** says the same: open the
folder again from its new place.

Supported formats: MP3, FLAC, Ogg Vorbis, Opus, Speex, M4A/MP4, AAC, AIFF, WAV,
Musepack, Monkey's Audio, WavPack, and Matroska audio (MKA). Anything else in
the folder is ignored. TagRex reads and writes the tags and covers of MKA
files, and plays them.

Some files of these formats have a layout that TagRex does not read or write:

- An RF64 WAV (the 64-bit WAV that a file over 4 GB must use) shows as an
  unsupported format.
- A fragmented MP4 (streaming tools write it) opens, but TagRex refuses to write
  to it. A write would break its audio.
- An MP4 that keeps its tags as QuickTime keys opens, but TagRex refuses to
  write to it. A write would lose those tags.

To tag such a file, convert it to a normal file of its format first.

When the tags or covers of an MKA file do not fit in its free space, TagRex
makes more space. It moves the audio as a whole and leaves room for later
edits. The audio does not change. A crash or power loss during this move can
damage the file, so keep a backup of files you cannot replace.

TagRex checks the free space of the disk before it writes tags. When there is too
little, it changes nothing and says how much room must be free. Free some space,
then apply again. Some network folders do not state their free space. There
TagRex cannot check it.

A FLAC file with more than one comment block shows the comments of all blocks.
The next save writes them as one block.

> **Work on copies the first time.** Not because TagRex is careless with files —
> every change is previewed and journaled — but because the fastest way to trust
> a tool is to watch it do something reversible to files you do not care about.

## 2. Look before you touch

The table fills with one row per file. Click a row to select it; the panel on the
right is TAGGER, showing that file's tags.

Two habits worth forming now:

- **Widen the table.** The button at the top left of the mode panel collapses it,
  giving the table the whole window. The splitter between them also drags.
- **Add the columns you actually care about.** **Columns** in the toolbar picks
  which tag fields are shown and in what order. The defaults are deliberately few.

## 3. Change one thing

Double-click a cell in the table — say a **Title** — type, and press **Enter**
(or click anywhere else). That is all: the new value is written to the file, and
the cell now shows what is on disk. **Escape** instead leaves the cell as it was.

A value the field cannot hold — a three-digit year, a letter in a track number —
is not written: the cell goes back to what the file says, and a message says why.

## 4. Undo it

Press the undo arrow at the start of the table's toolbar, or ⌘Z. The edit is
rolled back. The arrow beside it, or ⇧⌘Z, brings it back.

The undo journal is a database on disk, not a list in memory: close TagRex,
reopen it, open the same library, and the undo is still there waiting. That is
what makes it safe to apply a change to four hundred files at the end of a long
evening.

## 5. See a bigger change before it happens

A single cell is written as you type it, because what you typed is already on
screen. Everything that changes many files at once is shown first. Select a few
rows, open **TAGGER › EDITOR**, change their **Album** and press **Stage field
changes**.

The table turns into a diff. Changed cells show their new value; a bar floats
over the table saying how many files are about to change, with **Show old
values** to reveal what each cell is being replaced with, and **Discard** /
**Apply**.

The checkbox column that appears is not a selection — it is the *apply scope*.
Untick a row and it is left out when you apply. This is the moment to disagree
with the tool.

## 6. Apply

Press **Apply**. Now it is written, and the table returns to normal. The undo
arrow takes the whole batch back — every file in it, as one unit.

## Where to go next

- The table is where you will spend your time: [The file table](file-table.md).
- The preview gate above is worth understanding properly, including what it does
  *not* cover: [Change plans, Apply and Undo](change-plans.md).
- To fill in tags from an online source rather than by hand: [TAGGER](tagger.md).

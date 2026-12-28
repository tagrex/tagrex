# The file table

Every mode acts on the table, so how well you can carve a selection out of it
decides how quickly anything else goes. This page is about shaping the view and
picking rows; what the modes then *do* with them is on their own pages.

## Selecting rows

| Gesture | Result |
| --- | --- |
| Click a row | Select just that row |
| ⌘/Ctrl-click | Add or remove one row, keeping the rest |
| Shift-click | Select the range from the last-clicked row, keeping what a ⌘/Ctrl-click left selected |
| Drag over the tag cells | Select every row from the one you pressed to the one under the pointer; with ⌘/Ctrl held, add them to the selection. Near the top or bottom edge the table scrolls on its own |
| ⌘/Ctrl-A | Select every row the table lists |
| Click below the rows | Clear the selection |
| ↑ / ↓ | Move to the previous/next row |
| Space | Toggle the focused row in or out of the selection |
| Right-click a row | A menu of actions on the selection (or on that row, which it selects, when it is outside the selection): Play (that row), Edit tags, Find online, Select files with the same value (on a tag cell: every listed file whose value in that column is the cell's, empty included), Rename… (one file: type a new name, the extension stays, and the rename is staged in the preview), Show in Finder / Explorer / the file manager (one file), Detect BPM, Clear tags, Remove from the list, Move to Trash, with their shortcuts |

Two blocks with a gap between them take four clicks: click the first row of
the first block and Shift-click its last, then ⌘/Ctrl-click the first row of the
second block and Shift-click its last. The first block stays — a Shift-range is
added to what the last ⌘/Ctrl-click left, the way a file manager does it.

⌘/Ctrl-A selects every row the table lists — inside a text field it selects the
field's text instead, as usual. While a staged plan is under review it ticks
every changed file for Apply rather than selecting rows. The combination can be
changed in **Settings › Shortcuts**.

When a library is opened, only the first file is selected — not the whole
library, so an operation aimed at "the selection" can't run away with the lot
before you have looked at anything.

The selection count is always in the status bar at the bottom, and every panel
that acts on it repeats the count in its own heading.

While files are selected, the status bar also holds a **...** button with the
row menu for the whole selection and an **x** that clears the selection. With
the job panel collapsed it adds the job's main button as well (Preview changes,
Preview rename, Export and so on), so the action stays in reach without opening
the panel again.

**A checkbox column** can be turned on in **Settings › General** if you prefer
ticking to clicking. It is off by default, and it brings a select-all checkbox in
the table header with it. In the same place, **Shade every second row** stripes
the table (and a release card's tracklist) for anyone who finds a long row easy
to lose without grid lines.

### Selecting a whole folder

With grouping on, clicking a **group header** selects everything in that group
and expands it so you can see what you got. The modifiers mirror row clicks:
⌘/Ctrl-click toggles that group in or out of the selection without disturbing
other groups, and Shift-click extends a range from the current anchor through
the whole group.

## Sorting

Click a column header to sort by it; click again to reverse. Sorting is a view,
not an operation — it changes the order rows are listed in, never the files.

That order does matter for one thing: operations that walk the selection "in
table order", such as track numbering in [GENERATOR](generator.md), take the
order you are looking at.

## Grouping

The **View** button in the toolbar (the sliders icon) opens a slim strip under
it with two buttons that say what they are set to: **Group by: <key>** and
**Columns**. The strip's x closes it again. The View button carries a dot
while grouping is on, so a grouped table is visible with the strip closed.

**Group by** groups rows by any modeled field. The menu
lists the keys actually reached for, each with its own icon and a tick on the
one in use: **None**, **Folder**, **Album**, **Album Artist**, **Artist**,
**Disc**, **Year**, **Genre** and **Media**. **More** opens the rest in place
(**Release id** and every other field), and it is already open when the key in
use is one of them.

With grouping on, "table order" goes group after group, as the table shows it.
Files that Auto-match put in order keep the order of the release, until you sort
by a column.

Grouping is also a view. The Group by button tints while it is on, and a
button in the toolbar appears to collapse or expand every group at once.

Folder group headers show the path from the session root rather than just the
last component, so two folders both named `CD1` stay distinguishable.

## Filtering

The filter box narrows the visible rows as you type. Three things it does beyond
plain substring matching:

- **Field scope.** `artist:aphex` searches only the Artist column. Any known
  column name works as a prefix. A value runs to the next term, so
  `artist:aphex twin title:xtal` asks for both, and plain words before the
  terms search every column. A row has to match all of them. Put a value in
  double quotes only if it contains a `word:` of its own.
- **Whole values.** A value that starts with `=` matches the whole field, so
  `genre:=Trance` finds "Trance" but not "Hard Trance". Without `=`, a value
  matches anywhere in the field.
- **Empty fields.** `genre:""` finds the files with no genre. It works with
  every column.
- **Number ranges.** On Year, BPM, Track, Track Total, Disc, Track/Total,
  Disc/Total and Length, a value with a hyphen is a range. Both ends are
  included, and either end can be left out: `year:1995-1999`, `bpm:128-`,
  `length:-2:00`. Length takes `m:ss` or seconds. A value counts by its first
  number, so a year of `1996-03-01` is 1996. A start above the end, as in
  `year:1996-03`, is a text search.
- **Suggestions.** A list under the box offers what the open files hold.
  Type the start of a column's name to get the column, for example `gen` for
  `genre:`. After `genre:` the list shows each genre in the files with its
  number of files, most files first, and "(empty)" for the files without one.
  On a number column it shows the range the files cover instead. Use the arrow
  keys and Enter, or click, to choose a row. A value becomes a whole-value
  chip at once, so the table shows the number of files the list gave. The
  list keeps spellings that differ only in case apart; with Aa off, the chip
  finds all of them. Nothing
  is chosen until you step into the list, so typing and pressing Enter work as
  before. Esc closes the list.
- **Chips.** Press Enter and each finished term becomes a chip in the box,
  showing the column's name and the value. The × on a chip removes that
  condition, Backspace in an empty box removes the last one, and clicking a
  chip puts it back into the box to edit.
- **Regular expressions.** The `.*` toggle inside the box switches from
  substring to regex matching. A pattern that doesn't compile turns the box red
  rather than silently matching nothing.
- **Case sensitivity.** The `Aa` toggle. Off by default.

The × at the end of the box clears it, chips included; it shows only while
there is something to clear.

The filter sees the values the table shows, sorted the way the table is sorted,
so a field-scoped query finds what your eye finds.

> Filtering hides rows; it does not deselect them. A selected row that scrolls
> out of view because of a filter is still selected, and still gets operated on.
> Clear the filter if you want to be certain what you are about to change — the
> preview will show you regardless.

## Library health

The heart button next to the presets button lists ready-made checks, each with
the number of files it flags. The head of the menu says how many files need a
look, and stays put while the list scrolls. A check that finds nothing takes no
row of its own: a group's empty checks are named on one muted line under it
("Nothing found: No genre · No year").

Choosing a check narrows the table to those files. The button lights up and
shows how many files the check flags, and the filter box carries the check as
a chip before any typed text. The chip's ×, choosing the check again, or
**Show all files** in the menu's head brings everything back. The check that is
on keeps its row even when you have fixed every file it found. A check is a
view, not an edit: fix what it shows the usual way and the file drops out of
the list as it is re-read.

A check with details has a › in front of it, which unfolds them without
choosing the check; the check that is on opens unfolded.

- **Missing**: no title, artist, album, album artist, track number, year or
  genre, and no cover art.
- **Suspicious**: the title is the file name (with or without a leading track
  number), a year that is not a year (not `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, or
  before 1900 or after next year), a value with stray spaces around it.
- **Albums**: a track number above its total, tracks of one album that
  disagree on the total, the year or the album artist, and two files with the
  same track number. An album is the files in one folder that share an album
  name; a disc is told apart by its disc number. **Album has tracks missing**
  flags an album, disc by disc, that lacks a number from 1 to its track total,
  or with no total in the tags, a number between the ones present (1, 2 and 5
  mean 3 and 4 are missing). Its details list those albums with the numbers
  they are missing: "Album · no 3, 7-8 · 5/8". Some releases number each disc
  from 1 but give every track the total for the whole release ("1/50" on both
  discs of a 25 + 25 set); when every disc states the same total and none
  reaches it, each disc is only checked for gaps and the release is counted
  against that total ("Album · 44/50"). An album needs at least two of its
  tracks in the folder to count, so a lone track tagged "3/12" among unrelated
  files is left alone.
- **Library**: the same artist, album artist, album or genre written in more
  than one way (case, accents, runs of spaces). The commonest spelling is taken
  to be the intended one and the files with any other are flagged. Its details
  show each field with its spellings and how many files hold each.
- **Files**: tags that can't be read, and files carrying more than one tag
  block.

The checks work on what is already loaded. **No cover art** looks at whether
any of a file's tag blocks carries a picture, which is noted in the same pass
that reads the tags when the folder opens, so it costs nothing extra. A folder
image next to the files does not count as a cover, and a file whose tags could
not be read is never flagged for a missing cover.

The health filter works together with the filter box and is dropped when another
folder is opened.

## Columns

**Columns** in the View strip opens a list of every available tag field. Tick the
ones to show, drag the grips to reorder them, and drag a column's right edge in
the table to resize it. Hidden fields collect under a **Hidden** separator at the
bottom of the menu. A footer resets the whole thing — set, order, visibility and
widths — to the defaults.

**File** is marked *always shown* and its tick is disabled: it is structural
rather than a tag column, and no tag column goes in front of it. Everything
else is yours to arrange. The one exception is **Cover**: switched on, it
appears first, in front of File, and from there it can be dragged anywhere,
including back in front of File.

A few columns are read from the file rather than from a tag, and can't be edited:
**Position** (the vinyl side and track, such as `A1`), **Length**, **Tag types**
(which tag blocks the file carries) and **Cover**. Cover shows a picture glyph
for a file with embedded cover art and a struck-through one, in red, for a file
without; sorting by it puts the files without a cover first. A file whose tags
could not be read is never counted as missing a cover.

**Lyrics** shows the first line of the lyrics, and its tooltip shows the whole
text. The filter searches the whole text. Edit the lyrics in
[EDITOR](tagger.md#lyrics), not in the cell.

### A column of your own

**Add column…** at the bottom of the columns menu defines a column whose value is
a mask, rendered per row: `%artist% — %title%`, `%catalognumber% · %year%`,
`%_bitrate% kbps`. Give it a name, a pattern and an alignment; the **?** button
beside the pattern lists every placeholder.

Such a column is read-only — the value is computed, so there is nothing to edit
in the cell — and it sorts and filters on the rendered text. Its definition is
remembered with the rest of the column layout, and the row in the columns menu
carries buttons to edit or remove it.

It renders **what is on disk**. Staged edits appear once applied, not while they
sit in the preview. A pattern the parser refuses is reported when you save it,
not silently blanked.

### Fitting a column to its content

**Double-click a column's right edge** to size it to its widest value. **Fit to
content** in the columns menu does the same for every column at once, and
**Autofit by content** keeps doing it as the table changes — when rows, columns
or the value font change, not merely when the selection does.

A fitted width is an ordinary width: it persists, and it can be dragged
afterwards. Fitting is clamped at both ends, so a column never ends up narrower
than its own header, and one 400-character comment cannot push the table into
horizontal scrolling on its own.

Hovering a column header names the mask placeholder that addresses it.

Column layout is remembered between sessions.

## File details on hover

Rest the pointer on a row's file name or cover cell for a moment and a card
shows what the table only shows with extra columns: the cover, title and
artist, the folder, the format with bitrate, sample rate and channels, the
length, the file size, the tag blocks the file carries and the cover's
dimensions. When the table cuts the file name off, the card shows the whole name.
The card is read-only. Moving away, scrolling, clicking or
pressing any key closes it, and it never opens while a mouse button is held,
while a cell is being edited or while a plan is staged.

## Presets

**Presets** saves the current filter *and* sort under a name, and re-applies both
in one click. Useful for the queries you re-run constantly: everything missing a
year, everything from one label, everything whose title still has underscores in
it.

These are view presets. *Transform* presets — named chains of cleanup rules — are a different
thing, and live in [GENERATOR](generator.md).

## Editing cells in place

**Double-click** a cell to edit it — a single click selects the row instead, so
the two never fight. Enter commits the cell and leaves edit mode; clicking away
commits it too.

A committed cell is written at once, as a change of its own in the undo journal:
the undo arrow at the start of the table's toolbar, or ⌘Z, takes back the last one. **Escape** leaves
the cell as it was, writing nothing. A value the field cannot hold — a
three-digit year, a letter in a track number — is not written; the cell goes
back to what the file says and a message says why.

The row stays where it is after the write, even when the edited column is the
one the table is sorted by; it moves the next time you sort or filter.

A cell is the one edit without a preview, because what you typed is already on
screen. Edits across a selection go through **TAGGER › EDITOR**, which shows the
plan first like every other operation. See
[Change plans, Apply and Undo](change-plans.md).

## Copying and pasting values

Values can go to a spreadsheet and back. They travel as tab-separated text, one
line for each file and one column for each visible column.

- **Copy**: select the files and press ⌘C (Ctrl+C), or choose **Copy values** in
  the row menu.
- **Paste**: right-click the first cell and choose **Paste here**. TagRex puts the
  values over the table from that cell, down and to the right. If you paste
  several values while you edit a cell, it does the same.
- **Fill**: select several files, right-click a tag cell and choose
  **Copy <field> to <n> files**. Each selected file gets that value.

A paste and a fill are staged in the preview, and one undo takes them back. TagRex
skips cells that have no tag to write, such as **Length**, and values that a field
cannot hold. It also skips lines that do not fit in the table. A message gives the
number of skipped values.

## Clearing tags

The eraser at the end of the toolbar wipes the text tags of the selected files.
It is separated from the rest of the toolbar by a divider because everything to
its left configures the view, while this one acts on your files.

What it removes: modeled text fields. What it keeps: cover art and DJ cue
points. Like everything else, it stages a preview first, so Apply/Discard still
gates it, and it is undoable afterwards.

## The player

The player is for confirming that a file is what its tags claim, not for
listening to a collection.

It plays MP3, FLAC, Ogg Vorbis, Opus, M4A/MP4, AAC, AIFF, WAV and MKA. An MKA file
plays when its audio is FLAC, Vorbis, Opus, AAC, MP3 or PCM. A damaged MKA file
does not play.

It does not play Speex, Musepack, Monkey's Audio and WavPack. **Detect BPM** uses
the same decoder, so it does not measure these files. For the same reason
**Identical audio** and **Likely the same recording** in DEDUPLICATOR do not
compare them. TagRex reads and writes their tags and covers as usual.

It is always on screen, under the table. With nothing loaded it reads *No track
loaded*, and Play starts the selected track. Playback is
gapless and auto-advances through the table's visible order, stepping over group
headers and collapsed rows.

Controls: previous, play/pause, next, a seek slider, a three-state **repeat**
(off, repeat all, repeat this track — shown by the icon tinting and a small "1")
and **volume** with a mute toggle that remembers the level to come back to. The
volume level persists between runs.

The track name comes from the tags — "Wish Mountain — Radio" rather than
`102_wish_mountain_-_radio.mp3` — falling back to the file name when the tags
are empty.

On macOS the player is a system media player: the keyboard's play/pause, next
and previous keys drive it, and so do headphone controls and the Now Playing
widget in Control Center, which shows the track's title, artist, album and
cover and lets you drag its position. No permission is needed. macOS sends
these keys to whichever app is playing, so while another player is the one
playing, they stay with it.

On Linux the player is an MPRIS media player on the session bus, so the
desktop's media widget (the media controls in the notification panel or the
system tray), the media keys and `playerctl` drive it the same way: play/pause,
stop, next, previous and seeking, with the track's title, artist, album, length
and cover on show. Without a session bus the player works as before, just
without these controls.

On Windows the player is in the system media controls: the media keys,
headphone buttons and the media panel above Quick Settings play, pause and skip
it, and the panel shows the track with its cover. Where the Windows version
gives that panel a position bar, it seeks too.

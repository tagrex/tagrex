# TAGGER

Tags from two directions. **EDITOR** is you typing; **ONLINE** is a metadata
source filling things in. They are sub-tabs of the same mode because they are
usually used together: pull a release, then fix the three fields it got wrong.

## EDITOR — editing by hand

The field editor shows the tags of the current selection, grouped into **Core**,
**Standard** and **Advanced** so the fields you reach for constantly are not
buried among the ones you touch once a year.

Two rules govern it:

- **Only fields you change are written.** Leaving a field alone leaves the tag
  alone. There is no "write everything" pass that quietly normalizes fields you
  never looked at.
- **A field that differs across the selection shows `<multiple values>`** and is
  left alone unless you type in it. Select an album and set the Genre once, and
  every file gets it; leave the Title showing `<multiple values>` and each file
  keeps its own.

**Stage field changes** turns what you typed into a change plan. As everywhere
else, nothing is written until you Apply it — see
[Change plans, Apply and Undo](change-plans.md).

### Adding a field

**+ Add field** expands into one compact row: a field name and a value. The name
box suggests fields already present in the loaded library, so you don't invent
`ALBUMARTIST` when the rest of the collection says `AlbumArtist`.

### Clear tags

The eraser on the table toolbar, **Clear tags** in the file menu, or ⇧⌘X
(Ctrl+Shift+X on Windows and Linux) wipes every text tag from the selected
files for a fresh start. Cover art and DJ cue points are kept, and it stages a
preview like everything else, so it is both gated and undoable: select the
files, press it, then ⌘↩ to apply. Clearing first and then importing a release leaves
nothing behind from whoever tagged the files before.

### Detect BPM

The metronome on the table toolbar, or ⇧⌘B (Ctrl+Shift+B on Windows and Linux),
measures the tempo of the selected files from the audio and stages it in the
BPM field. A beat tracker finds the beats and the tempo is fitted through them,
then written as a whole number. It takes a few
seconds a track and runs in the background: the status bar counts the files
beside a Stop square, and while it runs the toolbar button is a Stop too.
Either ends the run at the current file and stages what was measured before
it; the count freezes and the bar goes grey until it has. Esc stops it the
same way, unless a menu is open or a text field has the cursor; a second Esc
discards the preview.

The preview shows the BPM values, in a temporary column if the table has no
BPM column, so each new value can be checked against the old one before Apply.
A file that already holds the measured number is left out of the plan. A track
with no steady beat (a beatless intro, spoken word) gets no value. A report at
the foot of the window says what was staged, with a line under it for each
thing worth knowing: where a stopped run stopped, how many long files were
skipped, and, in red, how many files had no steady beat or could not be
decoded. The report sits on the bar with Apply and Discard and goes away with
the preview.
One with a red line stays until its × is clicked or Esc is pressed: the first
Esc closes the report, the next one discards the preview.

A file longer than 20 minutes, a DJ mix in practice, is skipped and counted in
the report: it has no single tempo to measure. The limit, and a switch that
turns the whole feature off, are under **Settings › Tags and covers › BPM
detection**.

Some libraries write fast tracks at half tempo, 87 for a 174 BPM drum & bass
track. **Detected BPM range**, in the same place, folds the measured
tempo into the range you choose, so the detected value matches the rest of the
collection.

## Cover art

The cover well shows the artwork of the current selection and adapts to what it
finds:

- **One shared cover** — a thumbnail, and **Replace… / Remove / Export**.
- **Different covers across the selection** — a small fan of thumbnails, a count
  of how many files have one, and **Set one… / Remove all / Export**. It never
  implies a shared image that isn't there.
- **No cover** — a drop target, and an offer to embed a `cover.jpg` or
  `folder.jpg` already sitting next to the tracks if there is one.

You can also **drag an image onto the window** from your file manager: a single
dropped image can only mean one thing, so it is embedded as the cover of the
selection.

**Export** writes the embedded cover next to each file as an image. It is
read-only for your audio, so it writes immediately rather than staging a plan.

Embedding goes through the preview like any other change, and respects the size
and quality limits in [Settings › Cover art](settings.md#cover-art).

## ONLINE — pulling tags from a source

Pick a **Source** — Discogs, MusicBrainz, Beatport, Bandcamp or Soundeo — and
search. Discogs needs a personal token; see
[Settings › Discogs](settings.md#discogs). If you search Discogs without one,
a dialog asks for it, links to the Discogs page that gives it out, and runs
the search when you save it. The rest need none.

> This application uses Discogs' API but is not affiliated with, sponsored or
> endorsed by Discogs. "Discogs" is a trademark of Zink Media, LLC.

### Building the query

The dropdown next to the search box builds the query for you from what is
already on disk:

| Preset | Query |
| --- | --- |
| Manual | Whatever you type |
| Folder name | The selected files' folder |
| File name | The selected file's name |
| Album | The Album tag |
| Artist + Title | The Artist and Title tags |

**Folder name** is the workhorse for a collection ripped into
`Artist - Album (Year)` folders.

The two path-derived presets replace underscores with spaces, since downloaded
music is routinely filed with them and no provider will match
`la_bush_-_music_from_the_temple_of_house`. Dots are left alone — they mean
something in `Ltd.` and `Vol. 2`. The tag-derived presets are not touched at all:
an underscore in a tag was put there deliberately, and tidying tag values is
[GENERATOR](generator.md)'s job.

You can also narrow results by media type — CD, Vinyl, LP, File — and choose how
many results per page (5, 10, 15). **Load more** fetches the next page. A search
in progress can be stopped: the magnifier turns into a stop square, and Escape
also interrupts a sweep, which is what you want the moment the release you were
after is already on screen.

Results show as a **list** or a **grid**; the grid is worth switching to when you
are recognising a release by its sleeve.

### The release card

Click a card's head to expand it and load its tracklist. From there:

- **Auto-match** reorders the selected files to line up with the tracklist,
  matching on content, with ISRC treated as an exact match and called out
  separately in the result ("3 exact by ISRC"). Files that don't match confidently
  keep their place rather than shifting the matched ones — packing matches
  densely would turn one unmatched file into an off-by-one that mis-tags
  everything after it.
- **Embed cover** stages this release's cover onto the selected files.
- **The artwork button** saves the release's images to disk: as `folder.jpg` next
  to the tracks, or all images at once when the release has several.
- **Import** maps the tracklist onto the selected files and stages the result.

Individual tracks in the tracklist can be ticked and unticked, so importing a
compilation where you only want half the tracks doesn't require deselecting
files. On a release split into discs or headed runs, clicking a heading (or
Enter on it) ticks every track under it, or unticks them all when they are all
ticked already, so importing one disc of a set is a click per other disc.

### Label · cat#

A release can list several label and catalogue-number pairs — reissues,
co-releases, sometimes several from one label. Only one pair can be written, so
when there is more than one the card shows a **Label · cat#** selector and you
choose. With a single pair (or none) there is nothing to choose and no selector
appears; import takes the first.

### Vinyl releases

A vinyl position such as `B2` cannot keep its side letter in the track number
every player reads, so an import numbers a vinyl release by record: each record
is a disc, and the track number runs on across both of its sides. On a double LP
`A1`, `A2`, `B1` become disc 1 tracks 1, 2, 3 and `C1` starts disc 2 at 1. The
position itself is kept in the `POSITION` field and shown in the Position
column; see the `%position%` and `%side%` placeholders in the
[mask reference](masks.md).

**Settings › Online import › Vinyl numbering** offers two other ways: **Position
as is** writes `A1` as the track number (not on an MP4 file, which can only hold
a number), and **Side = disc** makes every side a disc of its own. A position can
also be typed into the track or disc number by hand, in the editor or through a
FROM NAME or FROM TEXT mask.

## Import, then fix

Import stages a plan; it does not write. This is the moment to read what the
source is about to give you — providers disagree about artist naming, about
whether "feat." belongs in the title, about genre vocabulary. Untick the rows you
don't want, apply the rest, then clean up the difference with
[GENERATOR](generator.md).

An import fills the disc number when the release says what it is: a disc-numbered
track position (`1-05`), a MusicBrainz medium, or — on a release that states it
holds a single disc — plain 1, so an ordinary album reads 1/1 rather than blank.
A release stating two or more discs leaves a track whose position names no disc
alone, because there 1 would be a guess.

An import also writes four release fields when the source states them:

| Field | What it holds | MusicBrainz | Discogs |
|---|---|---|---|
| Original date | The date the music first came out. A reissue keeps its own year in **Year**. | First release date of the release group | Year of the master release |
| Release type | `album`, `single` or `ep`, then `compilation` or `dj-mix` when they apply | Types of the release group | Format descriptions |
| Compilation | `1` for a release by various artists | Artist credit is Various Artists | Artist is Various |
| Disc subtitle | The title of one disc in a set | Medium title | Tracklist heading |

A disc subtitle is written only for a set of two or more discs. A heading that
only numbers the disc (`CD 1`) is not a subtitle. A heading such as
`CD1: The Mix` gives the subtitle `The Mix`. Discogs states the original year on
the master release, so the import gets it with one more request.

Each field uses its standard name in each format, for example `TDOR`, `TCMP` and
`TSST` in an MP3, and `ORIGINALDATE`, `RELEASETYPE`, `COMPILATION` and
`DISCSUBTITLE` in a FLAC.

For a disagreement you have every time rather than once, **Settings › Online
import** lists every tag an import can write, each with a checkbox. Switch off
the ones you curate yourself — genre is the usual one — and an import leaves
them exactly as the file has them, instead of writing them and making you undo
it. Everything is on by default, and a field added to the import in a later
version arrives switched on too.

Cover art is not in that list; it has its own setting on the same page,
**Cover art**. With **If missing** (the default) an import embeds the release's
cover only in files that carry no artwork at all, **Always** replaces the cover a
file already has, and **Never** leaves the artwork alone. The tags and the cover
are one change, so a single undo takes back both, and the toast after an import
says how many files are getting the cover. To put a release's cover on files
without importing anything, use **Embed cover** on the release card.

To keep the values your files already have, set **Tags** on the same page to
**If empty**. Then an import writes a field only where the file has no value
in it, and the toast says how many fields with a value were kept. See
[Fill only empty fields](#fill-only-empty-fields).

## FROM TEXT — a tracklist that exists only as text

Sometimes the tracklist is all there is: a forum post, a CD insert, a release
page no source carries. **FROM TEXT** reads it with a mask, the way FROM NAME
reads a file name. Paste the list into the box, or **Open text file…** for one
saved as text (UTF-8 or UTF-16).

Pairing is by position. The lines the mask fits are the tracks, and the first
track goes to the first selected file in table order, the second to the second,
and so on. A line the mask doesn't fit — the release heading, "Side A", a blank
line — is not a track and is skipped, so a heading never pushes every title onto
the next file. The line above the box says how it pairs up before anything is
staged: how many tracks, how many files are selected, and how many lines were
skipped. Extra tracks or extra files are left out; a skipped line you expected to
be a track is the sign of a typo in it.

The button at the end of the mask field opens the **mask builder** over the
whole list: every line, the file its track lands on, and a column for each tag
the mask names, recomputed as you type. A heading reads "not a track ·
skipped", a track left without a file says so in the File column, and the line
above the list counts the tracks, the skipped lines and whatever does not pair
up. Values are marked as in FROM NAME's builder (see [Masks](masks.md)), and
invisible characters such as tabs are drawn as in the probe.

A table copied from a web page usually separates its columns with tabs, and Tab
can't be typed into the mask box, so write it as `\t`. A release page's
tracklist — number, artist followed by a dash, title, length — reads with:

```
%track%\t%artist%–\t%title%\t%skip%
```

Copy any dash from the list itself: a page's `–` is not the `-` on the keyboard.
The read-out under the box makes these visible in the line it is matching — a
tab as ⇥, a dash or space that only looks like `-` or a space tinted, with its
name on hover.

**Suggest mask** writes one for you from the list's own layout: a table's
columns (a position, an artist with its dash, a title, a length) or a plain
line's number, dash and length, spelled with the characters the list uses. It
fills the mask box only when pressed, and suggests nothing when no reading fits
a line — the read-out then shows what the suggestion actually reads, and you can
adjust it from there.
The values come out as the line spells them, and the presets ticked behind the
wand run over them in the same press — *Discogs cleanup* drops an artist's
`(2)` and the `*` a release page puts after a name variation. The result is an ordinary plan: preview, Apply, undo.

## Fill only empty fields

FROM NAME and FROM TEXT write every field the mask reads. To keep the values
a file already has, tick **Fill only empty fields** beside **Preview tags**.
Then a field is written only where the file has no value in it. A field with
a value stays as it is. A file with nothing left to write is not in the
preview. The preview line says how many fields with a value were kept.

Each panel keeps its own setting, and it stays as you left it. GENERATOR has
the same switch beside **Preview changes**. For an online import, set
**Settings › Online import › Tags** to **If empty**.

The decision is made per file and per field. A field lock protects a field in
every file; this switch protects every field that has a value.

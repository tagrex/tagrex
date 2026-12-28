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

**Write and next** is for tagging files one at a time. Select one file, type the
values, and click the button or press ⌘↩ (Ctrl+Enter) in a field. TagRex writes
the fields at once, as an undo step of their own. Then it selects the next file
in the list and puts the cursor in the same field.

The presets that are ticked for EDITOR behind the wand clean the values you typed
before TagRex stages or writes them. None is ticked at first. See
[GENERATOR](generator.md#transform).

### Field locks

The padlock beside a field locks it. No operation changes a locked field: not an
import, a transform, a rename or **Clear tags**. Its cells in the table do not
open for editing. When a lock keeps a change out, the preview
says which field and how many files. Click the padlock again to unlock the field.
Locks last until you close TagRex.

### Adding a field

**+ Add field** expands into one compact row: a field name and a value. The name
box suggests fields already present in the selected files, so you don't invent
`ALBUMARTIST` when the rest of the collection says `AlbumArtist`.

### Lyrics

**Lyrics** is the last field of **Standard**. It takes several lines: Enter
starts a new line. Drag its lower edge to make it taller. TagRex stores the
lyrics in the standard place of each format, such as `USLT` in an MP3.

Two buttons under the field work with files next to the audio:

- **Import from files** reads `Song.lrc` or `Song.txt` for `Song.flac`, for each
  selected file, and stages the text. When both files are there, the `.lrc` file
  is used. The tag holds plain lyrics, so the timestamps and the ID tags of an
  `.lrc` file (`[ar:…]`, `[ti:…]`) are left out. A line with several timestamps
  appears once for each of them. The preview says how many files have no lyrics
  file. An empty file does not clear the lyrics.
- **Export to .txt** writes the lyrics of each selected file to a `.txt` file next
  to it. It asks before it replaces a file. A card shows how many files are done.
  **Stop** on the card, or Esc, ends the export before the next file. The files
  already written stay. The export is not in the undo journal.

A lyrics file that is not UTF-8 is read in the code page chosen in
**Settings › Tags and covers › Read Latin-1 text as**. A file that is unreadable or
over 1 MB is skipped, and the preview says so.

### Tag blocks

A file can carry its tags in more than one block, for example ID3v2 and ID3v1 in
an MP3. A line under the heading of the field editor says which block TagRex
reads, and which others the files carry.

- **Remove** beside a block drops that block and leaves the rest of the file as it
  is. Undo makes the block again from its text and pictures. Other data in it,
  such as cue points and ratings, does not come back.
- **Convert…** writes the tags as another kind of block, or changes an ID3v2 tag
  between 2.3 and 2.4. TagRex asks first. The question names the values that the
  new block cannot hold, and says if undo can bring the old block back.
- **Fix encoding** rewrites old text in Unicode. It shows when a code page is
  chosen in [Settings › Tags and covers](settings.md#tags-and-covers).

All three go through the preview.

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

**Use folder image** gives each selected track the image from its own folder. It
takes an image named like the track, `cover.jpg` or `folder.jpg`, an image named
like the album, or the only image in the folder.

**Optimize** brings the images already in the files to the
[cover settings](settings.md#cover-art): size, format, file size and square shape.
The button shows when a selected file has an image that does not meet them.

**Export** writes the embedded cover next to each file as an image. It is
read-only for your audio, so it writes immediately rather than staging a plan.

A file can hold several images. The list under the cover shows each one with its
kind, such as **Front cover**, **Back cover** or **Disc / media**. Change the kind
in the list, drag an image to a new place, rotate it by a quarter turn, or remove
it. **Add image…** embeds one more image beside the cover. Click a thumbnail to
see the image at full size.

Embedding goes through the preview like any other change, and respects the size
and quality limits in [Settings › Cover art](settings.md#cover-art).

## ONLINE — pulling tags from a source

Pick a **Source** — Discogs, MusicBrainz, Beatport, Bandcamp or Soundeo — and
search. Discogs needs a personal token; see
[Settings › Discogs](settings.md#discogs). If you search Discogs without one,
a dialog asks for it, links to the Discogs page that gives it out, and runs
the search when you save it. Beatport needs a sign-in to your own account; see
[Settings › Beatport](settings.md#beatport). The other sources need none.

> This application uses Discogs' API but is not affiliated with, sponsored or
> endorsed by Discogs. "Discogs" is a trademark of Zink Media, LLC.

### Building the query

The dropdown next to the search box builds the query for you from what is
already on disk:

| Preset | Query |
| --- | --- |
| Manual | Whatever you type |
| Folder name | The selected files' folder |
| Catalog no. in folder name | The catalog number in the folder's name, as `catno:` |
| File name | The selected file's name |
| Album | The Album tag |
| Artist + Title | The Artist and Title tags |

**Folder name** is the workhorse for a collection ripped into
`Artist - Album (Year)` folders.

TagRex reads a release folder name into its parts. The query keeps the artist
and the title. It drops the year, media and format tags such as `CDM`, `WEB` or
`[flac]`, and a release group tag after the year. A year or a date in front of
the name, as in `2022 - Artist - Title`, or between the artist and the title, as
in `Artist - 1998 - Title`, is dropped too. A catalog number in
parentheses or square brackets, such as `(AA 8815)` or `[ISP 1185]`, is offered
first in the dropdown as `catno:AA 8815`. A group with the word CD is a catalog
number when a label prefix in capitals or a number of three or more digits is
beside it, as in `(WARP CD 55)`. `(CD1)`, `(CD 2)` and `(2CD)` stay in the
title. A date in brackets, such as `(2022-10-06)`, gives the year and is not a
catalog number. A range of years, such as `(1990-1995)`, stays in the title.

A `catno:` query searches the catalog number field on Discogs, MusicBrainz and
Beatport. You can also type `catno:` yourself. On Beatport a number without
`catno:` works too: the releases with exactly this number come first. When no result
carries the number, TagRex searches again without its spaces, because a source
can space the number differently (`WARP CD 55` and `WARPCD55`). The search box
then shows the query that found the release. **Find online** tries the catalog
number first and goes on to the name when the results do not carry the number.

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

**Sort** sets the order of the results. **As found** keeps the order of the
source. **Best fit** puts the release that fits the selected files best first. It
uses the evidence of the chips on [the release card](#the-release-card), also of
the chips that are off: titles, catalog number, lengths, number of files, ISRC,
year and pairs to check. The cards move when the tracklists are loaded and
compared. They do not move while the pointer is over the list or a card is open.

Results show as a **list** or a **grid**; the grid is worth switching to when you
are recognising a release by its sleeve.

To get one release you already know, type its id or paste the link to its page
into the search box:

| Source | Id | Link |
|---|---|---|
| Discogs | the release number, such as `537768` or `[r537768]` | `discogs.com/release/...` |
| MusicBrainz | the release MBID | `musicbrainz.org/release/...` |
| Beatport | the release number | `beatport.com/release/...` |
| Bandcamp | | the address of an album or a track page |
| Soundeo | | `soundeo.com/release/...` |

The result is that release only. A number that is not a release of the source
is searched as text, so a catalog number made of digits still works.

Bandcamp search also finds singles, that is tracks that belong to no album. Their
cards show "Single". A track of an album stays out of the results, because the
album is the release.

### The release card

Each card shows chips that tell how the release fits the selected files:

| Chip | What it compares |
|---|---|
| Files | The number of selected files and the number of tracks on the release |
| Cat# | The catalog number in the folder name and the release's catalog number |
| Year | The year in the folder name or the files and the release year |
| Titles | The selected files whose title fits the track that the pairing gives them, or that have the same ISRC |
| Lengths | The selected files that are as long as a track of the release, within 2 seconds |
| ISRC | The files paired with a track by the same ISRC |
| To check | The pairs that Auto-match will ask you about |

Each chip has a check mark or a cross, so colour is not the only signal. A chip
shows only when there is something to compare. The chips that do not fit on the
line fold into a **+N** chip, and its tooltip lists them. The cards read each
release in the background, so the chips do not send more requests to the source.
**Settings › Online import › Card chips** sets which chips show, or turns them
all off.

Click a card's head to expand it and load its tracklist. From there:

- **Auto-match** pairs the selected files with the tracks of the release and
  puts them in tracklist order. See [Auto-match and pairs to check](#auto-match-and-pairs-to-check).
- **Embed cover** stages this release's cover onto the selected files.
- **The artwork button** saves the release's images to disk: as `folder.jpg` next
  to the tracks, or all images at once when the release has several.
- **Import** maps the tracklist onto the selected files and stages the result.

Individual tracks in the tracklist can be ticked and unticked, so importing a
compilation where you only want half the tracks doesn't require deselecting
files. On a release split into discs or headed runs, clicking a heading (or
Enter on it) ticks every track under it, or unticks them all when they are all
ticked already, so importing one disc of a set is a click per other disc.

The files of a mixed CD can be cut at other places than the printed tracklist
says, and then a file with the name of one track holds another track. When a
mixed release states no track lengths, TagRex cannot see this, and the open card
shows a note above the tracklist. Listen to the files before the import. The note
does not change the pairs and does not stop the import.

### Auto-match and pairs to check

Auto-match works disc by disc. It pairs a file with a track by these rules, in
this order:

1. The same ISRC.
2. The disc, from the disc tag or from a `CD1` or `Disc 2` folder. The disc tags
   count only when they name the same discs as the release.
3. The same length at the same position.
4. The same title. Case, punctuation and diacritics do not count, and any script
   works. A placeholder title such as "Track 7" counts as no title. When several
   tracks of the disc have this title, the length and the track number of the
   file say which one it is. When several files have the title of one track, the
   file with the closest length gets it. The other files do not get a track with a
   similar title.
5. A check for two tracks that changed places.
6. The same length at another position.
7. The track number.

The position of a file is its place on the disc by track number. When you select
only some files of a disc, the position is the track that has the number of the
file.

When the track number tag of a file has no number, Auto-match reads the number
from the file name:

- `07 Harbour`, `7. Harbour`, `7 - Harbour` and `(7) Harbour` have the number 7.
- `11 Harbour` has the number 11 only when the names of all files without a number
  in the tag start with a number, and these numbers are different. The `50` in
  `50 Cent - Candy Shop` is not a track number.
- `A1 Harbour` has the position A1 when the release has a track A1.
- "Track 16", as the title or as the file name, has the number 16.

When two different files get the same number, Auto-match does not use the numbers
from the names. When you select a whole disc, it uses them only if each file has a
number and all the numbers count in the same way. Disc tags that give another order,
for example on only some of the files, also turn the numbers off. Auto-match never
writes these numbers to the files.

A file with no disc tag and no such folder can be selected with the files of a
release on several discs. Auto-match pairs it last, with a track that is still
free: by its title, or by its length.

No pair is made on a guess. When the evidence does not settle a pair, the pair
waits for you. These pairs wait:

- A pair that only the track number supports.
- A pair where the length fits one track and the title fits another, also when
  another file has the track of the title.
- A pair by length at another position when the track number of the file says
  another free track, and the lengths do not rule that track out. The length on the
  source can be wrong.
- A pair by length at another position when the length also fits another file or
  another track. The file with the closest length gets the track.
- A vinyl pair by length at another position. Vinyl lengths are often wrong on
  the source.
- A pair by title when several tracks have this title, and the length and the
  track number do not settle which one it is.
- A pair by title when a part of a disc is selected, several files have this
  title, and the length and the track number do not settle which one it is. Files
  of the same length are copies of one recording, and then the pair does not wait.
- A pair by title when the lengths are more than a minute apart. The file can be
  another recording.
- On a release with several discs, a pair by length alone when the disc of the
  file is not known.

A pair that waits has a mark on its row. A bar above the tracklist counts the
pairs to check, says why each one waits, and moves from one to the next. Click
**Keep pair** or **Unpair**. When the length and the title disagree, click
**Pair by length** or **Pair by title**. When the length and the track number
disagree, click **Pair by length** or **Pair by number**. **Import** does not run
until you settle every pair.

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

An import also fills **Composer**, **Lyricist** and **Remixer** from the credits
of each track. Several names are joined as several artists are. A track with no
credit keeps the value the file has, so an import never clears these fields.

| Source | Composer | Lyricist | Remixer |
|---|---|---|---|
| Discogs | Composed By, Written-By, Music By, Songwriter | Lyrics By, Words By | Remix |
| Beatport | | | The remixers of the track |

A Discogs credit for the whole release goes to the tracks it names: a position,
a list, a range such as `A1 to A3`, or a full side. Lyricist and Remixer have one
standard name in each format: `TEXT` and `TPE4` in an MP3, `LYRICIST` and
`REMIXER` in a FLAC.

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

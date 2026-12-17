# DEDUPLICATOR and EXPORTER

Neither mode changes the tags of an audio file, so neither goes through the
preview gate. EXPORTER only writes a file of its own. DEDUPLICATOR changes
nothing until you move the copies you marked to the Trash.

## DEDUPLICATOR

Scans the whole open library for likely duplicates and groups what it finds.
Deciding which copy to keep is a judgement call, and the results give you what
you need to make it. Nothing is removed until you mark copies and move them to
the Trash.

Pick a criterion and press **Scan library**:

| By | Two files are duplicates when… |
| --- | --- |
| Artist + Title | Those two tags match |
| Album + Track | They claim the same position on the same album |
| Duration | They are the same length |
| File size | The files are the same size in bytes |
| Identical bytes | The file contents are byte-for-byte identical |
| Identical audio | The decoded sound is sample-for-sample identical |
| Likely the same recording | Their first two minutes sound alike and their lengths are within two seconds |

They form a rough ladder from loosest to strictest. **Artist + Title** finds the
same song ripped twice at different bitrates — the case worth finding, and the
one with the most false positives, since a live version and a studio version
share both tags. **Identical bytes** has no false positives at all but only finds
literal copies: the same file downloaded twice, or a backup folder that got
merged back in.

**Identical audio** compares the sound instead of the file. It decodes the audio
and groups files whose samples are exactly the same, whatever their tags, covers,
padding or container: the same track saved twice with different tags, or the
same lossless audio as FLAC and as WAV. A lossy copy of a lossless file is not
identical audio; **Likely the same recording** finds that. Only files that could
hold the same samples (same sample rate, channel count and length) are decoded,
the opening seconds first; it shows its progress and can be stopped.

**Likely the same recording** listens instead of reading tags. It takes an
acoustic fingerprint of the first two minutes of each file, on your machine with
nothing looked up online, and groups files that sound alike: the FLAC and the MP3
of one track, a copy at another bitrate or sample rate, a mono fold-down, even
when their tags disagree. Two mixes of the same song do not sound alike to it. It
decodes audio, so it is the slowest criterion; it shows its progress and can be
stopped. Treat its groups as candidates and listen before deciding.

Every scan shows its progress on the activity card, which counts the files read
as opening a folder does. Click **Stop** on the card or the **Scan library**
button, or press Esc, to stop a scan. A stopped scan shows the sets found in the
files read so far.

A scan reads the library as opening a folder does: a file that has not changed
since an earlier read is not read again. **Identical bytes** reads only the files
that have the same size as another file, and compares their first bytes before
it reads them in full. **Identical audio** and **Likely the same recording** keep
what they decoded between launches and decode again only new or changed files.
A repeat scan of a large library is therefore much faster than the first one.

### The results

The results take over the main area, one group for each set of copies, with a
summary of what was found. Each copy shows its folder, year, format, bitrate,
size and whether it has a cover, beside the artist, title, album and length. A
value that is not the same for every copy of the set is marked. The **Other
tags** column names the other tag fields that differ, and its tooltip gives the
value of each copy.

The results have a selection of their own, which never changes the TAGGER
selection. Click, ⌘-click and Shift-click a copy, or use the arrow keys and
Select all. Esc clears the selection. Double-click a copy, or press Space, to
play it and compare copies by ear. The row menu (right-click, or **...** beside
the count) has **Play**, **Show in Finder** and **Select in TAGGER**. **Select in
TAGGER** makes the chosen copies the TAGGER selection and opens TAGGER, where you
can edit them.

### Removing copies

Each copy has a tick that marks it to remove. A mark removes nothing by itself.

For **Identical bytes** and **Identical audio**, TagRex keeps the best copy of
each set and marks the others. The best copy is the one in the most complete
album folder. After that come lossless before lossy, a higher bitrate, a longer
file, more tags filled, a cover, and a shorter path. When no copy is clearly the
best, the set stays unmarked. The other criteria can group different
recordings, so their sets are never marked for you.

Change the ticks as you like. The last unmarked copy of a set cannot be marked,
so every set keeps a copy. The row menu marks and unmarks the selected copies.
The count and the size of the marked copies show above the results.

**Move marked to Trash…** asks first. It names the number of files, their size
and the number of sets they come from. It refuses while changes are staged in
the preview. The moved files leave the results and the file list, and a set
with one copy left is no longer shown. The files go to the system Trash, so you
can get them back from there.

## EXPORTER

Writes a file describing the selected tracks into the opened library folder. Your
audio files are not touched.

| Format | Output |
| --- | --- |
| Playlist | An `.m3u` playlist of the selected tracks, in table order |
| CUE | A `.cue` sheet with one `FILE` entry for each track, numbered in table order |
| CSV | One row per track with the tag columns — opens in any spreadsheet |
| HTML | A self-contained HTML table — opens in any browser |
| XML | One element per tag, for scripts and other tools |
| Report | Each track rendered through a [mask](masks.md), one line apiece |

Set the **File name** and press **Export**.

For a playlist, **One per** sets how many files to write. **Selection** makes one
playlist. **Folder** and **Album** make one for each folder or album, and the
**Name mask** gives each its file name.

Playlist entries are written relative to the playlist when the track sits inside
the library, and absolute otherwise — so a playlist exported next to its music
stays portable if you move the folder.

**Report** is the flexible one: any mask, one line per track. `%artist% -
%title%` for a tracklist to paste somewhere; `%catalognumber% — %album%` for a
label index; whatever the situation needs.

Exports write immediately and are not recorded in the undo journal. There is
nothing to roll back — delete the file if you don't want it.

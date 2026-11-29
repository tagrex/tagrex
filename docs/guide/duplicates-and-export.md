# DEDUPLICATOR and EXPORTER

Two read-only modes. Neither ever modifies an audio file, which is why neither
goes through the preview gate.

## DEDUPLICATOR

Scans the whole open library for likely duplicates and groups what it finds. It
reports; it does not delete. Deciding which copy to keep is a judgement call, and
the results give you what you need to make it.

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

The results take over the main area, grouped, with a summary of what was found.
Nothing here changes anything — act on it yourself, in the file table.

## EXPORTER

Writes a file describing the selected tracks into the opened library folder. Your
audio files are not touched.

| Format | Output |
| --- | --- |
| Playlist | An `.m3u` playlist of the selected tracks, in table order |
| CSV | One row per track with the tag columns — opens in any spreadsheet |
| HTML | A self-contained HTML table — opens in any browser |
| XML | One element per tag, for scripts and other tools |
| Report | Each track rendered through a [mask](masks.md), one line apiece |

Set the **File name** and press **Export**.

Playlist entries are written relative to the playlist when the track sits inside
the library, and absolute otherwise — so a playlist exported next to its music
stays portable if you move the folder.

**Report** is the flexible one: any mask, one line per track. `%artist% -
%title%` for a tracklist to paste somewhere; `%catalognumber% — %album%` for a
label index; whatever the situation needs.

Exports write immediately and are not recorded in the undo journal. There is
nothing to roll back — delete the file if you don't want it.

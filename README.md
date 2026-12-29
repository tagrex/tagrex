<p align="center">
  <img src="assets/logo.svg" width="100" alt="TagRex logo">
</p>

<p align="center">
  <img src="assets/wordmark-dark.svg#gh-dark-mode-only" width="320" alt="/tagrex/">
  <img src="assets/wordmark-light.svg#gh-light-mode-only" width="320" alt="/tagrex/">
</p>

<p align="center">
  <b>A free tag editor for your music library — Windows, macOS and Linux.</b><br>
  Edit tags and file names in a table, see exactly what will change before
  anything is written, and roll any batch back, even after a restart.<br>
  Fill tags from Discogs, MusicBrainz, Beatport, Bandcamp and Soundeo.
</p>

<p align="center">
  <a href="https://tagrex.github.io/tagrex/"><b>Website</b></a> ·
  <a href="https://github.com/tagrex/tagrex/releases/latest">Download</a> ·
  <a href="docs/guide/README.md">User guide</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <img src="docs/img/platforms-dark.png#gh-dark-mode-only" width="420" alt="Runs on macOS, Windows and Linux. Built with Rust and Tauri.">
  <img src="docs/img/platforms-light.png#gh-light-mode-only" width="420" alt="Runs on macOS, Windows and Linux. Built with Rust and Tauri.">
</p>

<p align="center">
  <img src="docs/img/cascade-dark.png#gh-dark-mode-only" width="900" alt="TagRex windows overlapped: the Tagger with a release card, track-length matching and the player, and behind it a rename previewed as a diff in the Renamer and a duplicate scan in the Deduplicator">
  <img src="docs/img/cascade-light.png#gh-light-mode-only" width="900" alt="TagRex windows overlapped: the Tagger with a release card, track-length matching and the player, and behind it a rename previewed as a diff in the Renamer and a duplicate scan in the Deduplicator">
</p>

<p align="center">
  <img src="docs/img/demo-dark.gif#gh-dark-mode-only" width="900" alt="A folder of untagged files is opened, a release is found on Discogs and matched, the tags are written, then a rename into a new folder is previewed, applied and undone">
  <img src="docs/img/demo-light.gif#gh-light-mode-only" width="900" alt="A folder of untagged files is opened, a release is found on Discogs and matched, the tags are written, then a rename into a new folder is previewed, applied and undone">
</p>

---

> **Status: 1.20.x.** Stable for day-to-day use: table editing, rename masks
> with a function language, tags read back out of file names and text lists,
> text transforms, online lookups, BPM detection from the audio, cover art,
> lyrics, tag block conversion, duplicate detection, exports, a preview player, a
> transactional undo journal, and an interface that speaks English, German,
> Spanish, French, Italian, Ukrainian and Russian. Bug reports and feedback are
> welcome. How to use it is in the
> [user guide](docs/guide/README.md); the design is written up in
> [docs/architecture.md](docs/architecture.md); user-visible changes are in
> [CHANGELOG.md](CHANGELOG.md).
>
> **Translations** are made on
> [Hosted Weblate](https://hosted.weblate.org/projects/tagrex/), in the browser.
> To correct a word or to review a language, start there. The rules are in
> [Translating TagRex](docs/translating.md).

## Install

Builds are on the [Releases](https://github.com/tagrex/tagrex/releases) page.
The [website](https://tagrex.github.io/tagrex/) offers the right one for your
system.

| Platform | Architectures | Package |
| --- | --- | --- |
| macOS | Apple Silicon, Intel | `.dmg` |
| Windows | x86-64, ARM64 | `.exe` installer |
| Linux | x86-64, ARM64 | `.deb`, `.rpm`, `.AppImage` |

The macOS download is one universal app that runs natively on both Apple Silicon
and Intel Macs.

**First launch on macOS and Windows.** The builds are not signed with a paid
developer certificate (no Apple notarization, no Windows code signing), so both
systems warn the first time. On macOS, open **System Settings › Privacy &
Security** and choose **Open Anyway** next to the TagRex message. On Windows,
in the SmartScreen window click **More info**, then **Run anyway**.

**Linux.** Native packages are published as `.deb` and `.rpm`, with a
self-contained `.AppImage` alongside them. From the folder you downloaded to:

```sh
sudo apt install ./TagRex_*_amd64.deb     # Debian, Ubuntu (arm64.deb on ARM)
sudo dnf install ./TagRex-*.x86_64.rpm    # Fedora (aarch64.rpm on ARM)
chmod +x TagRex_*_amd64.AppImage && ./TagRex_*_amd64.AppImage    # no install
```

**Building an AppImage.** Run `bash build-appimage.sh` to build one in a Podman
container (`Dockerfile.appimage`); the UI is static HTML/CSS/JS, so no Node or
npm step is involved.

**Updates.** Once installed, TagRex tells you when a newer release is out and
can install it itself: it downloads the update, checks its signature, installs
it and restarts. On Linux the system asks for your password to install a new
`.deb` or `.rpm`, while an AppImage replaces its own file without asking; on
Windows, administrator rights are asked for only when TagRex sits in a folder
you cannot write to, such as `Program Files`. See
[Settings](docs/guide/settings.md#general) to switch the check off.

Each AppImage also carries its update information, with a `.zsync` file next to
it on the release page. AppImage managers and AppImageUpdate use them to find a
new release and download only the parts that changed.

## What it does

**A folder is the library.** Point TagRex at one and it recurses: type or browse
to the path, drop the folder on the window, or hand it over from the file
manager — **Open With**, the Dock icon, or the command line. At launch it
reopens the folder you had open last, in the same view, with its sort, filter
and selection. A large library shows its progress while it opens and can be
stopped part-way, and what was read is kept between launches, so the next open
reads only the files that changed.

**The table is the subject.** Files load into a spreadsheet-style table with
configurable tag columns (one of them flags the files without cover art, another
shows the lyrics, and Track/Total shows `3/12` in one cell), grouping by any modeled field, filtering
(substring or regex, field-scoped as `artist:aphex`, a whole value as
`genre:=Trance`, empty fields as `genre:""`, number ranges as `year:1995-1999`,
several such terms at once shown as removable chips, with the open files'
values suggested as you type) and saved filter/sort presets.
Selection is first-class: click, ⌘/Ctrl, Shift ranges, a drag over the rows,
keyboard. Tag cells edit
in place, offering the values the library already holds as you type, and a cell
is written when you press Enter — a change of its own that undo takes back. The
EDITOR panel does the same for a whole file: Write and next (⌘/Ctrl+Enter in a
field) writes the fields you typed and moves on to the next file. Blocks of
values copy out to a spreadsheet as tab-separated text and paste back over the
table from the cell you start in, staged as a preview like any other edit. A button
beside the folder path re-reads what is open without losing your sort, filter or
pending edits, and right-clicking a row opens the file menu: play it, edit its
tags, look it up online, rename it, show it in the file manager, detect BPM or
clear tags for the selection, select every file that shares a cell's value, or
drop it from the list or move it to the system Trash.

<p align="center">
  <img src="docs/img/tagger-dark.png#gh-dark-mode-only" width="900" alt="TagRex Tagger view: a library grouped by folder in a spreadsheet-style table, with the online lookup panel on the right">
  <img src="docs/img/tagger-light.png#gh-light-mode-only" width="900" alt="TagRex Tagger view: a library grouped by folder in a spreadsheet-style table, with the online lookup panel on the right">
</p>

**Nothing is written until you look at it.** Every operation that changes files
in bulk — rename, move, a tag edit across a selection, transform, import, cover
embed — produces a change plan that is
rendered as a diff *into the table itself*, with a per-row apply scope and an
Apply/Discard bar. Applying goes through a transactional executor with a
persistent SQLite undo journal, so a batch survives an application restart and
can still be rolled back; an undone batch can be redone. When a file is gone, was
edited since or has another file in its place, undo asks before it writes. On a
disk with too little free space, nothing is written and the app says how much
room it needs.

<p align="center">
  <img src="docs/img/renamer-diff-dark.png#gh-dark-mode-only" width="900" alt="A rename previewed as a diff inside the table, with an Apply and Discard bar at the bottom">
  <img src="docs/img/renamer-diff-light.png#gh-light-mode-only" width="900" alt="A rename previewed as a diff inside the table, with an Apply and Discard bar at the bottom">
</p>

The same batch in Finder, before and after Apply:

<table align="center">
  <tr>
    <th align="center">Before</th>
    <th align="center">After</th>
  </tr>
  <tr>
    <td align="center" valign="top">
      <img src="docs/img/finder-before-dark.png#gh-dark-mode-only" width="272" alt="Finder: a folder named various la_bush as_5606 1996 holding fifteen files named 00001 la bush 1996.mp3 to 00015 la bush 1996.mp3">
      <img src="docs/img/finder-before-light.png#gh-light-mode-only" width="240" alt="Finder: a folder named various la_bush as_5606 1996 holding fifteen files named 00001 la bush 1996.mp3 to 00015 la bush 1996.mp3">
    </td>
    <td align="center" valign="top">
      <img src="docs/img/finder-after-dark.png#gh-dark-mode-only" width="468" alt="Finder: inside that folder a new folder named various_-_la_bush_-_music_from_the_temple_of_house_(as_5606)_(1996) holds files such as 101_the_x_factor_-_desert_rain.mp3">
      <img src="docs/img/finder-after-light.png#gh-light-mode-only" width="468" alt="Finder: inside that folder a new folder named various_-_la_bush_-_music_from_the_temple_of_house_(as_5606)_(1996) holds files such as 101_the_x_factor_-_desert_rain.mp3">
    </td>
  </tr>
</table>

**Fields can be locked.** A padlock beside a field in the EDITOR panel puts it
out of reach: no import, transform, rename or clear-tags can change it, its
table cells stop opening for editing, and a plan reports what the lock kept out
rather than silently doing less. Locks last for the session — one you set months
ago and forgot would be worse than none.

**Problems come to you.** The heart button next to the presets lists ready-made
checks — missing tags, a title that is only the file name, an odd year, stray
spaces, track numbers above their total or repeated, albums whose tracks
disagree, the same artist or genre spelled several ways, unreadable files — each
with a count; choosing one narrows the table to the files it flags.

**Modes**, each a verb applied to that table:

- **TAGGER** — edit tags by hand, or pull them from Discogs (personal token),
  MusicBrainz, Beatport, Bandcamp or Soundeo — the last two for underground and
  self-released electronic music the databases don't carry. Paged search (a
  release id, a release page link or a `catno:` read from the folder name finds
  the release itself), release cards with cover browser and tracklist and chips
  that say how well each release fits the selected files (the list can be sorted
  by it), and auto-numbering on import. Files are paired with tracks by evidence (ISRC, disc, length, title)
  and a pair the evidence does not settle waits for your decision instead of
  being guessed. An import also writes the composer,
  lyricist and remixer credits, the original date, the release type and the
  disc subtitle, and can be told to fill only the fields that are empty. A **FROM NAME** sub-tab runs a mask the other way
  round — the file's own name read back into tags, with `%skip%` for the junk
  that maps to nothing and a live read-out of what the pattern is pulling out.
  **FROM TEXT** does the same with a pasted or opened tracklist, one line per
  selected file, skipping the headings and side labels the mask doesn't fit.
  **EDITOR** also holds the lyrics, with a bulk import from `.lrc` and `.txt`
  files next to the audio and an export to `.txt`.
- **RENAMER** — rename files and sort them into folders from one mask
  (`%artist% - %title%`; a `/` in it makes subfolders), with conditional `[...]`
  sections, zero-padding, `%field:width%` and the function language below. What
  the mask makes of the selected file shows under it as you type, and a mask
  that can't render says which tag is empty. The result can also be moved or
  copied into a different folder; the preview groups files under the folder
  they land in. Folder moves create and clean up directories, and same-named
  sidecar files (`.lrc`, `.cue`, per-track covers…) — and, if you like, the rest
  of the folder — travel with the track. The open folder itself can be renamed
  from the tags its files share (`%albumartist% - %album% (%year%)`), and
  TagRex reopens it under the new name.
- **GENERATOR** — text transforms: case conversion (title case can keep small
  words such as `of` and `the` lowercase), find/replace, remove
  diacritics, transliterate Cyrillic and Greek to Latin, musical ⇄ Camelot key
  notation. Rules are grouped into named presets, made in their own editor,
  which tries them on a sample as you build them; every rule names the field it
  acts on, so one preset can upper-case a catalogue number while title-casing
  the titles. Field rules set a field from a mask over the file's own tags,
  extract fields out of another one, format, keep or remove values, and split,
  merge or dedupe the values of a multi-value field. Track numbering (with the total) and vinyl side numbering sit beside
  them, each with a switch: the switched-on blocks preview as one plan, so
  numbering a set and title-casing it is one Apply.
- **DEDUPLICATOR** — scan for likely duplicates by a chosen criterion:
  matching tags, length, size, identical bytes, identical decoded audio
  whatever the tags and covers, or likely the same recording by an acoustic
  fingerprint taken on this machine (the FLAC and the MP3 of one track, a copy
  at another bitrate). Each set shows how its copies differ and each copy can
  be played. For exact copies the best one is kept and the others are marked;
  the marked copies go to the system Trash only when you ask. A repeat scan of a
  large library reuses what the last one read and decoded.
- **EXPORTER** — M3U playlists, CUE sheets, CSV, HTML, XML, and mask-based
  reports. A playlist can come out as one list, or one per folder or album with
  the file names rendered from a mask.

**Cleanup is part of the job, not a second step.** Tick presets in the dialog
behind the wand and they run as part of importing a release, reading tags out
of a file name, staging values typed into EDITOR and renaming — inside that
panel's own button: one press, one
plan, one undo entry. Each job keeps its own ticked set and takes only the
rules aimed at what it produces: tag rules for imports, FROM NAME and EDITOR,
file-name rules for RENAMER. So the underscore RENAMER wants never reaches the
tags FROM NAME reads. EDITOR's set starts empty, so a value typed by hand comes
out as typed until you tick a preset there.

**A mask is a small expression language.** Placeholders are only the start:
`$name(arg,arg)` calls wrap them, arguments are patterns in their own right so
calls nest and may hold placeholders and sections of their own —
`$if2(%albumartist%,%artist%)`, `$swapprefix(%artist%)`,
`[$if(%bpm%,' - '$round($div(%bpm%,2)))]`. Forty-one functions in three groups:
reshaping a value (`lower`, `upper`, `caps`, `left`, `substr`, `replace`,
`getpart`, `stripprefix`, `cutmix`…), asking a question about it (`if`, `if2`,
`equal`, `and`, `greater`, `isnumber`, `in`…) and computing with it (`add`,
`sub`, `div`, `mod`, `min`, `max`, `round`). A value counts as true when it is
not empty — the same rule `[...]` already follows. Positions and lengths are in
characters rather than bytes and clamp instead of failing, so what stops a
rename is a bad pattern, not an awkward title. A mask that calls a function is
render-only: substitution is invertible in both directions and `$upper` is not.
Every mask input carries a `?` that lists the whole library, argument by
argument, and the masks of RENAMER, FROM NAME and FROM TEXT open in a builder
window: the mask in its own field, the reference beside it, and every selected
file (or line of the list) below with what the mask makes of it, recomputed as
you type.

**Tag blocks are visible and changeable.** One file can carry several answers
to the same question — an ID3v2 block and a stale ID3v1 one — which is why a
track can read differently in two programs. A Tag types column and a line in
the editor name what a file holds and which block is being read and written;
a spare block can be dropped; and the tags can be converted to another kind of
block, or an ID3v2 one moved between 2.3 and 2.4, which restamps the header and
keeps every frame rather than rebuilding it. All staged, all undoable.

**Old text encodings are readable.** Older files often keep Cyrillic, Greek or
East Asian text in a local code page under a Latin-1 label, so `Кино` shows as
`Êèíî`. Choose the code page in Settings and such text reads correctly, with
the bytes of anything you don't edit left alone, also in the fields that old
programs left in WAV and AIFF files. **Fix encoding** rewrites the ID3v2 text of a
selection in Unicode through the usual preview.

**Cover art** — fetch from a provider, embed, export, resize on embed, save
`folder.jpg` next to the tracks, or drag an image onto the window. One click
gives every selected track the image from its own folder, across a whole
library, a click on a thumbnail opens the cover at full size, and an image
that came in on its side turns a quarter turn either way. Images already in the
files can be optimized in bulk: shrunk to the cover size, converted to one
format, made square by cropping or padding, and kept under a file size cap.

**BPM from the audio.** Select files and the metronome on the table toolbar
measures their tempo with a neural beat tracker that runs inside the app, then
stages it in the BPM field like any other change. A range setting halves or
doubles the result for libraries that write a 174 BPM drum & bass track as 87.

**AI assistants can read the library and propose edits.** Settings connects
Claude Code or Claude Desktop over MCP: an assistant can list tracks and tags,
filter for missing fields, preview what a mask renders to and look for
duplicates in the library open in TagRex, look releases up through TagRex's
online sources without ever seeing your tokens, and read the settings your
imports follow. It never writes a file itself: the tag changes, release imports,
cover changes and renames it proposes land in the ordinary preview, and nothing is
written until you click Apply.

**A preview player** — gapless playback with prev/next, a three-state repeat and
volume, for checking that a file is what its tags claim. The seek bar draws the
track's loudness envelope, so an intro, a breakdown and a drop are three
different shapes to aim at. On macOS the media keys, the Now Playing widget and
headphone controls drive it too; on Linux the media keys, the desktop's media
widget and `playerctl` do, over MPRIS; on Windows the media keys and the media
flyout do. Settings chooses the audio output device.

**Vinyl-aware** — an import numbers a vinyl release by record: each record is a
disc and the track number runs on across both of its sides, so a 4xLP reads as
four discs. The position itself (`B2`) is kept in a `POSITION` field and shown in
a Position column, with `%position%` and `%side%` mask placeholders and a
`MediaType` tag. A setting writes the position as the track number instead, or
makes every side a disc of its own, and a position can be typed into the track
number by hand.

**Formats** — MP3, FLAC, Ogg Vorbis, Opus, Speex, M4A/MP4, AAC, AIFF, WAV,
Musepack, Monkey's Audio, WavPack, and Matroska audio (MKA). ID3v2 writes
go through the concrete tag type so DJ cue points, ratings and ReplayGain
frames survive a round-trip.

**Comfort** — an interface in English, Deutsch, Español, Français, Italiano,
Українська or Русский (or whichever of them your system asks for),
light/dark/auto themes with an accent colour of your choice, keyboard
shortcuts for the main actions that you can rebind, a bundled IBM Plex type set
so text renders identically on every OS, adjustable table density, and a
Settings › Lab section for typography still being trialled.

## Motivation

For years, [TagScanner](https://www.xdlab.ru/) and [Mp3tag](https://www.mp3tag.de/en/)
have been the reference tools for putting large music collections in order.
Both are excellent — and both are effectively Windows-only. TagScanner has no
macOS or Linux version and none is planned; Mp3tag on macOS is a paid App Store
port and there is no Linux version at all.

Anyone who migrated from Windows to Apple Silicon or Linux with years of muscle
memory in these tools is left with a fragile chain of workarounds: virtual
machines, ARM Windows builds, x86 emulation. TagRex aims to remove that chain —
one free, open-source editor with the same core workflow on Windows, macOS,
and Linux.

<details>
<summary><b>Non-goals</b></summary>

<br>


- **Not an auto-tagger.** TagRex is a precision tool for people who want to see
  and control every change. For fully automatic DJ-library tagging, see the
  excellent [One Tagger](https://onetagger.github.io/).
- **Not a library manager.** The built-in player is there to check a file, not
  to listen to a collection; TagRex keeps no catalogue of your music and no
  playback history.
- **Not an audio processor.** No format conversion, no ReplayGain analysis
  (at least initially — see the architecture doc for what is deferred).
- **Not a lyrics finder.** Lyrics can be edited, imported from `.lrc` and `.txt`
  files next to the audio, and exported to them. TagRex does not look them up
  online and does not write synchronised lyrics.
- **Not a CUE splitter.** Importing a CUE sheet only pays off if the continuous
  mix it describes is cut into tracks, which is an audio operation rather than a
  metadata one. Writing a CUE *out* of a file list is a different matter.

</details>

<details>
<summary><b>Build from source</b></summary>

<br>


Needs a Rust toolchain and the Tauri CLI. **Node is not required** — the
frontend is static HTML/CSS/JS with no build step.

```bash
cargo install tauri-cli --version "^2"
cargo tauri build
```

For a faster iteration build that skips the installer packaging:

```bash
cargo tauri build --debug --bundles app
```

To try a change without touching an installed copy, build it as **TagRex Next**:
a separate app with its own settings and history that runs side by side with
TagRex and never updates itself.

```bash
cargo tauri build --debug --bundles app --config app/tauri.next.conf.json
```

Linux additionally needs the usual WebKitGTK development packages; see the
[Tauri prerequisites](https://tauri.app/start/prerequisites/).

</details>

<a id="acknowledgements"></a>

<details>
<summary><b>Tech stack</b></summary>

<br>

A Rust core with a [Tauri](https://tauri.app/) shell and a plain HTML/CSS/JS
interface — no frontend framework and no Node toolchain. The libraries doing the
heavy lifting:

- [lofty](https://github.com/Serial-ATA/lofty-rs) — reading and writing tags in
  the supported formats. Matroska audio (MKA) is the exception: TagRex reads and
  writes it with its own code.
- [rodio](https://github.com/RustAudio/rodio) with
  [Symphonia](https://github.com/pdeljanov/Symphonia) — the preview player and
  the waveform.
- [opus-pure](https://github.com/stephenberry/opus-pure): the Opus decoder
  of the player, under the BSD 3-Clause License.
- ["Beat This!"](https://github.com/CPJKU/beat_this) through
  [beat-this-rs](https://github.com/danigb/beat-this-rs) on the
  [rten](https://github.com/robertknight/rten) runtime: BPM detection. The
  embedded model weights are under the MIT License; the notice is in
  [crates/player/models/LICENSE](crates/player/models/LICENSE).
- [SQLite](https://www.sqlite.org/) through
  [rusqlite](https://github.com/rusqlite/rusqlite) — the undo journal that
  survives a restart.
- [IBM Plex](https://github.com/IBM/plex) for the interface and
  [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) for file names
  and tag values — the bundled fonts, both under the
  [SIL Open Font License 1.1](https://openfontlicense.org/); the licence texts
  are in
  [app/ui/assets/THIRD-PARTY-FONT-LICENSES.md](app/ui/assets/THIRD-PARTY-FONT-LICENSES.md).

See [docs/architecture.md](docs/architecture.md) for the module layout and the
reasoning behind it.

</details>

<details>
<summary><b>Attribution</b></summary>

<br>


TagRex reads metadata from the third-party sources you choose. Their data belongs
to them and to the people who contribute it.

This application uses Discogs' API but is not affiliated with, sponsored or
endorsed by Discogs. "Discogs" is a trademark of Zink Media, LLC.

</details>

## License

[GPL-3.0](LICENSE). Free software stays free: forks and derivatives must remain
open source.

# Settings

Opened from the sliders icon at the top right.

**Save commits, Cancel discards** — and Escape is Cancel. That applies to
everything on this page except the controls that are deliberately live, because
their whole point is seeing the effect: **Language**, **Theme**, **Accent
colour**, **Tabs** and everything in **Lab** change the interface the moment you
touch them, and are kept whether or not you press Save. **Shortcuts** apply at
once too.

**Search** — the box at the top narrows the page to the settings that match, by
what they are called, in the language the interface is in, across every group.
Several words must all be there; a group whose name matches shows in full.
Escape empties the box (a second Escape closes Settings).

**Reset to defaults**: a group whose settings differ from how TagRex ships shows
a *Reset to defaults* link at its top right, and only then. General, Network,
Tags and covers, Online import, Files and Lab have it. Network, Tags and covers,
Online import and Files go back in the form and are kept when you Save, like any
other edit. The live controls of General and Lab go back at once. The link of
General also sets the side panel to its minimum width, and shows while the panel
is wider than that. The Discogs token and the Beatport account have no default
and no reset. Shortcuts keep their own *Reset all*.

Everything here is stored on this machine, in the app's own config directory:
none of it travels with your music or syncs anywhere.

**Version and About** — the footer shows which version of TagRex is running.
Clicking it opens the About dialog, as clicking the `/tagrex/` wordmark at the
top left does (on macOS, so does *About TagRex* in the app menu). The dialog
links to the source code, this guide, the releases and what changed in them,
the acknowledgements and the license.

## General

**Language**: the language of the interface. **Auto** follows your system
language. A language that TagRex does not have falls back to English.

**Theme** — Auto follows your system appearance; Light and Dark force one.

**Accent colour** — the colour of buttons, selections, links and the focus ring.
Pick one of the nine swatches (the first is the brand green, the default) or use
the rainbow swatch for any colour you like; **Reset** returns to the brand green.
Text on the accent is kept readable: a colour that would be too light for white
labels is darkened a little, and as text it is lightened or darkened for the
current theme. The green of confirmed states and the red of errors do not change.

**Tabs**: how the mode switcher in the top bar and the tabs of the side panel
look: **Segmented** or **Underlined tabs**.

**Selection checkbox column** — adds a checkbox column to the file table, and a
select-all checkbox in its header. Off by default, since rows select on click.
It takes effect on **Save**.

**Shade every second row** — stripes in the file table and in a release card's
tracklist, for following a long row across a wide window. The rows have no grid
lines, so this is the aid if you want one. The count starts again under each
folder heading and each tracklist section, so a group's first row is never
shaded. Off by default; takes effect on **Save**.

**Reopen the last folder**: on by default. At launch TagRex opens the folder that
was open last time, in the same mode and tab, with its sort, filter, selection
and scroll position. Staged changes that you did not apply do not come back.
Nor does a set of dropped files or of several folders. If you switch this off,
TagRex also forgets what it saved.

**Audio output** — the device the player plays through. **System default** is
the output chosen in the system's sound settings. The list shows the devices
connected when Settings opens. A track that plays when you save goes on from
the same place on the new device. If the chosen device is not connected, or does
not open within 3 seconds, the player keeps the output it has. The choice stays,
and the player tries the device again at the next start.

**Check for updates** — on by default. When TagRex starts it makes one request
to GitHub's public Releases API for the latest published release and compares
its version with the one you are running. If a newer one exists, a quiet note
appears in the top bar, and the cross beside it stops the note for that version.
The request carries nothing about you or your files beyond what any HTTPS
request does: your address and a user agent naming the TagRex version. The
[proxy](#network) applies to it. Switched off, the app makes no such request. **Check now**
asks once regardless and tells you what it found.

When the release can be installed from inside the app, the note reads **Update
to TagRex X** and the document button beside it opens the release page. Clicking
the note asks first, then downloads the update, checks its signature against the
key built into TagRex, installs it and restarts. Nothing is downloaded until you
ask. macOS replaces the app where it is; Windows runs the installer, which shows
its own progress and, when TagRex sits in a folder you cannot write to such as
`Program Files`, first asks for administrator rights; on Linux the system asks
for your password to install the new `.deb` or `.rpm`, and an AppImage replaces
its own file without asking. Apply or discard your changes, and let a BPM run
finish, before updating. Where there is nothing to install (a release without
update bundles, or a Linux copy that came neither from a package nor as an
AppImage), the note opens the release page instead.

## Sources

### Discogs

**Personal token** — required for Discogs search, release lookups and cover
fetches. Generate one in your Discogs account settings; it is stored locally in
the app's own config directory and never leaves your machine except in requests
to Discogs.

### Beatport

**Account**: a Beatport search needs your own Beatport account. **Sign in…** opens
the Beatport page in a separate window, so TagRex never sees your password. It
keeps the session in its own config directory. **Sign out** removes it. Beatport
gives API access to partners only, so this access is unofficial and can stop
without notice.

MusicBrainz, Bandcamp and Soundeo need no account.

## Network

**Proxy** — `http://host:port`, or blank for none.

**Rate limit** — requests per minute; `0` means no limit. This throttles *your*
side. A `429` response with `Retry-After` from the provider is always honoured
regardless of what you set here, so lowering this is about being a good citizen,
not about avoiding errors.

## Tags and covers

**ID3 version** — which ID3v2 revision to write for MP3, AIFF and WAV. v2.4 is
the modern default; v2.3 is worth choosing if you use older software that never
learned to read v2.4.

**Read priority** — when a file carries more than one tag block (ID3v2, Vorbis,
APE), values are read from the highest one present. Drag to reorder; there is a
Reset. Most files carry a single block, so this rarely matters — it exists for
the files where it does.

**Multi-value separator**: a track can have several artists or genres. TagRex
shows them as one value with this text between them, and writes them back as
separate values. This applies to Artist, Album Artist, Genre and Composer only.
An empty box means a semicolon and a space.

**Read Latin-1 text as**: the code page of old text. Older files often keep
Cyrillic, Greek or East Asian text in a local code page under a Latin-1 label.
Such text shows as `Êèíî`. Choose the code page in which the text was
written. The setting applies to ID3v1 tags and to ID3v2 frames marked Latin-1.
Text that really is Latin-1 reads wrongly while another code page is chosen.
The setting also applies to the RIFF INFO fields of a WAV and the text chunks of an
AIFF when their text is not UTF-8. When no code page is chosen, TagRex guesses the
code page of this text.
Text that you do not edit keeps its bytes. To rewrite old text in Unicode, see
[Tag blocks](tagger.md#tag-blocks).

### Cover art

**Max size** — pixels on the longest side. A larger fetched or chosen cover is
downscaled before embedding, so a 3000px sleeve doesn't get baked into every
track. `0` disables resizing.

**Format**: **As is** (the default) keeps the format of the image. **JPEG** and
**PNG** convert every cover to that format. A transparent image that becomes a
JPEG is laid on white.

**Max file size**: the limit for one image in KB, `0` for no limit. An image over
the limit gets a lower JPEG quality first, and then a smaller size.

**JPEG quality** — 1–100, used when a cover is re-encoded.

**Square** — makes every cover TagRex embeds square, for players that stretch
art that is not. **Crop to a square** cuts the middle square out of the image.
**Pad to a square** lays the whole image on white. **Optimize** in the EDITOR
cover panel does the same to covers already in the files.

### BPM detection

**Detect BPM**: on by default. Off hides the metronome on the table toolbar,
and its shortcut does nothing.

**Skip files longer than**: 20 minutes by default, `0` for no limit. A DJ mix
has no single tempo, and measuring one takes as long as dozens of tracks, so a
file longer than this is passed over, judged by the length its header states
before anything is decoded.

**Detected BPM range**: the range Detect BPM folds a measured tempo into, by
halving or doubling it. **As measured** (the default) writes the tempo as the
beats fall. Choose **70-140** if your library writes a 174 BPM track as 87;
**90-180** keeps drum & bass at full tempo and doubles a slow one.

## Online import

**Fields**: which tags an import may write, one
checkbox each, all on by default. A field switched off is left exactly as the
file has it; see [Import, then fix](tagger.md#import-then-fix).

**Tags**: **Always** (the default) writes every field the import produces.
**If empty** writes a field only where the file has no value in it; see
[Fill only empty fields](tagger.md#fill-only-empty-fields).

**Cover art**: whether an import also embeds the release's cover: **Never**,
**If missing** (the default, only files with no artwork at all) or **Always**.

**Card chips**: which chips a release card shows about how it fits the selected
files: Files, Catalog number, Year, Titles, Lengths, ISRC and Pairs to check. All
are on by default. A chip that is off is only hidden: the import still asks
about every pair it cannot settle. The switch on the row turns all chips off,
and then the pairing behind them does not run. See
[The release card](tagger.md#the-release-card).

**Vinyl numbering**: how an import numbers a release whose tracks sit on sides
(`A1`, `B2`). The tag standards define the track number as a number, so a side
letter has to go somewhere else.

| Choice | Disc | Track number |
|---|---|---|
| **By record** (the default) | each record: sides A and B are disc 1, C and D disc 2 | runs on across both sides: `A1`, `A2`, `B1` are 1, 2, 3 |
| **Position as is** | from the release, as for any other medium | `A1` as it is (an MP4 file still gets the number, it stores an integer) |
| **Side = disc** | each side: A is disc 1, B disc 2 | per side: `B2` is 2 |

By record numbers from the whole tracklist, so leaving a track out of the import
does not renumber the others, and the disc total counts the records (the sides
under Side = disc). A single-sided record (a set stating as many records as it
has sides) is a disc of its own, and in a set with other media (vinyl plus a CD)
the other media come after the records. Whichever you choose, the position
itself is kept in the `POSITION` field, which the `%position%` and `%side%`
placeholders read. A position that is not a vinyl side, such as `1-05`, still
gives a number. Cassette sides are numbered the same way.

## Files

**Same-named file extensions** — which same-named files travel with a renamed
or moved track. Space- or comma-separated, without the dot, case-insensitive.
The defaults cover lyrics, cue sheets and per-track cover images. Whether they
travel at all, and whether the rest of a folder goes with its album, are
checkboxes on the [RENAMER](renamer.md#sidecar-files) panel.

**Safe file names**: on by default. Names a rename or a transform creates also
work on Windows and on USB sticks and SD cards: `:` becomes ` -`, `?` and `*`
are left out, `" < > |` become `_`, and a trailing dot or space is dropped. Off
keeps these characters where your system allows them; on Windows they are
always replaced. See [RENAMER](renamer.md#reorganize-into-folders).

## AI assistants

Lets an AI assistant read the library that is open in TagRex, over the Model
Context Protocol (MCP). Supported: **Claude Code** and **Claude Desktop**.

An assistant can list tracks and their tags, read a file's tag blocks, see
what a mask renders to, list the mask placeholders and look for duplicates. It
only sees files the open library lists. It works while TagRex is running; with
no library open, it is told to ask you to open one.

It can also look releases up through TagRex's online sources (Discogs,
MusicBrainz, Beatport, Bandcamp, Soundeo) and read a release's tracklist. The
search uses the Discogs token and Beatport sign-in saved in TagRex, and the
proxy and rate limit set here; neither the token nor the sign-in is ever handed
to the assistant. And it can read the settings that decide what TagRex writes,
such as the ID3v2 version, how an import numbers vinyl and fills the genre, the
multi-value separator and your saved mask presets, so its proposals match your
imports. Connection settings such as the proxy are not shared.

**It never writes a file itself.** When you ask it to change tags, or to rename
or move files, it proposes the changes: they appear in the file table as an ordinary preview, with a chip
above the Apply bar naming the assistant and what it proposes, and TagRex asks
for your attention. Review them like any other edit, untick files or change a
value, then click **Apply** or **Discard**. Applied changes go into the history
marked with the assistant's name and can be undone like any other batch. The
assistant can ask whether you applied or discarded its proposal, and it cannot
delete anything.

A rename is built by the RENAMER from a mask, exactly as if you had typed it
there: either in place, or reorganized into folders from the library root, with
the folders it empties removed, or the open folder itself renamed from the tags
its files share, as **Rename the open folder** does. The ticked **Transform**
presets do not run on its names. An assistant cannot move
files outside the open library, and never renames, moves or deletes files
itself: when TagRex cannot make a change, it is told to say so.

To tag files from a release, the assistant proposes an import: it names the
release and which file is which track, and TagRex fetches the release and fills
the tags exactly as the **Import** button on the ONLINE panel does, following
the import settings here, cover included. Files it could not pair with a track
of that release are left out, and the assistant is told which.

The assistant can also propose cover changes, built by the same code as the
cover panel's own actions: an image of a release as the front cover, the image
from each file's own folder, the covers shrunk to the cover settings here, or
the covers removed. A release image comes through TagRex's online sources, and
new images are shrunk as in the cover panel. The staged images show in the
cover well. An assistant cannot embed an image from a web address or from a
file you did not choose: to use such an image, drop it on the cover yourself.

A proposal is refused while the table already shows unapplied changes, your own
or an earlier proposal, so it never mixes into work you have staged. Values a
field cannot hold, locked fields and files outside the library are left out,
and the assistant is told which. A proposed field the table has no column for
shows in a temporary column while the proposal is staged.

Click **Claude Code** or **Claude Desktop** to make a connection. Its card shows
what to do next:

- **Claude Code**: a `claude mcp add` command. Run it in a terminal, then start
  a new Claude Code session.
- **Claude Desktop**: a snippet for `claude_desktop_config.json` (in Claude
  Desktop: Settings, Developer, Edit Config). Merge it into the file and restart
  Claude Desktop. TagRex never edits that file itself.

The command names TagRex itself, started with `--mcp-stdio`, and a credential
file. Each connection has its own random key in that file; TagRex keeps only a
hash of it. **Copy** shows the same setup again at any time. **Remove** deletes
the connection, and the assistant is refused from its next request on.

## Shortcuts

Every keyboard shortcut in the app, one row per action. Click a combination and
press the new one: it takes effect and is stored at once, like the theme, so
Cancel does not take it back. **Escape** while recording gives up and leaves
the old one. **Reset** next to a changed row brings its default back, and
**Reset all** restores every default.

A combination can belong to one action only: picking one that is taken is
refused, and the message names the action holding it. The ones the system or
text editing needs — ⌘C, ⌘V, ⌘X, ⌘Q, ⌘W, Tab, the arrows and Space on their own,
and a few more — cannot be taken at all.

Shortcuts follow the physical key, not the letter it types, so they work the
same with a Cyrillic or any other keyboard layout. The tooltip of a button that
has a shortcut shows it after its own text.

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| Apply the staged changes | ⌘↩ | Ctrl+Enter |
| Discard the staged changes | ⌘⌫ | Ctrl+Backspace |
| Undo the last applied batch | ⌘Z | Ctrl+Z |
| Redo the last undone batch | ⇧⌘Z | Ctrl+Shift+Z |
| Clear the selected files' tags | ⇧⌘X | Ctrl+Shift+X |
| Detect the selected files' BPM | ⇧⌘B | Ctrl+Shift+B |
| Move the selected files to the Trash | ⌦ (fn+⌫) | Del |
| Open a folder | ⌘O | Ctrl+O |
| Re-read the open folder | ⌘R | Ctrl+R |
| Go to the filter | ⌘F | Ctrl+F |
| Select every row | ⌘A | Ctrl+A |
| Play / pause | ⌥Space | Ctrl+Shift+Space |
| Previous / next track | ⌘← / ⌘→ | Ctrl+Left / Ctrl+Right |
| Switch to TAGGER … EXPORTER | ⌘1 … ⌘5 | Ctrl+1 … Ctrl+5 |
| Show or hide the side panel | ⌥⌘S | Ctrl+Alt+S |
| Open Settings | ⌘, | Ctrl+, |

While you type in a text field or edit a cell, the field keeps the keys it
uses itself — ⌘A selects its text, ⌘Z undoes typing, ⌘⌫ and ⌘← move or delete
within the line. Opening a folder, re-reading it, the filter, the mode switches
and Settings work from anywhere. No shortcut acts while Settings or a dialog is
open, and one whose button is unavailable — Apply with nothing staged — does
nothing.

## Lab

Typography still being evaluated. These may change or be dropped in a later
release, which is why they are grouped apart from the settled Display options
rather than mixed in among them.

**Value font** — the face used for file names, tag values, tracklists and pattern
fields. **Mono** keeps columns aligned and `0`/`O` distinct; **Sans** matches the
rest of the interface; **Condensed** fits more text before a value truncates.

**Table font size** and **Tracklist font size** — sliders, with a live preview as
you drag.

**Release badge font**: the face of the catalogue number and the track count on a
release card, **Mono** or **Sans**.

**Media glyphs**: the icon family of the media type on a release card.

## Where things are stored

TagRex keeps its own data in the standard per-user application directory for your
platform, under `com.tagrex.desktop`:

| Platform | Location |
| --- | --- |
| macOS | `~/Library/Application Support/com.tagrex.desktop/` |
| Linux | `~/.config/com.tagrex.desktop/` |
| Windows | `%APPDATA%\com.tagrex.desktop\` |

| File | What it is |
| --- | --- |
| `settings.json` | Everything on this page that lives in the backend |
| `journal.sqlite` | The undo journal — every applied batch, across libraries |
| `listing.sqlite` | What the last reads of your files found, so that the next open reads only changed files |
| `analysis.sqlite` | What the sound scans of DEDUPLICATOR decoded, for the same reason |
| `discogs_token` | Your saved Discogs token |
| `beatport_session.json` | Your Beatport session |
| `mcp/` | AI assistant connections: their keys (hashed), the credential files and where the running window listens |

The interface itself stores a few preferences, not `settings.json`: the language,
the theme, the accent colour, the tabs, the column layout and widths, the filter
flags, the grouping key, the volume, the audio output, the keyboard shortcuts,
the last open folder and the Lab settings.

**Nothing is stored inside your music folders.** `listing.sqlite` and
`analysis.sqlite` only save time: TagRex makes them again when they are missing.
Delete the directory above and TagRex forgets your settings and your undo
history. Your music is untouched.

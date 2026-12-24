# TagRex architecture

This document fixes the module boundaries and the reasoning behind them. It was
written before any code existed and is kept current as the code catches up with
it: what follows is the shape of the program as it stands, with the reasoning
that produced it. It is the yardstick for design decisions and the first thing a
contributor should read. Per-change history is in `CHANGELOG.md`, not here.

## The one idea everything follows from

Every operation in a tag editor — renaming from a mask, parsing tags out of a
filename, importing a Discogs release, running a regex replace — is the same
thing: a **plan of changes** applied to a set of files. The defining quality of
the batch taggers this project exists to replace — the one thing they all get
right — is that the user always sees the plan rendered as a "current → new"
preview *before* anything touches disk.

Therefore the heart of TagRex is a single transactional pipeline:

```mermaid
flowchart LR
  subgraph producers["Producers of changes"]
    direction TB
    M["Mask: rename, tags from a file name"]
    T["Transforms"]
    I["Online import<br/>Discogs, MusicBrainz, Beatport,<br/>Bandcamp, Soundeo"]
    C["Cover art"]
    E["Manual edit"]
  end
  producers -->|changes| G["App::plan<br/>the one gate<br/>field locks enforced"]
  G -->|plan| V["Preview<br/>current to new,<br/>shown in the table"]
  V -->|Apply| A["Transactional apply"]
  V -->|Discard| N(["Nothing written"])
  A -->|writes| F["Files on disk"]
  A -->|old and new values| J[("Undo journal<br/>SQLite")]
  J -.->|Undo restores| F
```

Everything else — masks, transforms, online providers — is just a producer of
plans. No module writes tags or renames files directly; all writes go through
the pipeline. This is an invariant, not a preference.

## Module map

How the pieces depend on each other (an arrow means "uses"):

```mermaid
flowchart TB
  UI["Interface: app/ui<br/>static HTML, CSS, ES modules"]
  Shell["Tauri shell: app<br/>window, dialogs, clipboard, update check"]
  Agent["AI assistant<br/>Claude Code, Claude Desktop"]
  Mcp["MCP host: app/src/mcp<br/>read tools and proposals"]
  Cmd["commands<br/>the App type: session state,<br/>the plan gate, the undo journal handle"]
  subgraph Core["core"]
    Tag["Tag engine (lofty, own Matroska code)"]
    Mask["Mask engine"]
    Tr["Transforms"]
    Scan["Scanner"]
    Tx["Plan, apply, undo journal (SQLite)"]
    Match["Matching"]
    Cover["Cover art"]
    Exp["Export"]
  end
  subgraph Prov["Provider crates, one per source"]
    D["providers-discogs"]
    MB["providers-musicbrainz"]
    BP["providers-beatport"]
    BC["providers-bandcamp"]
    SO["providers-soundeo"]
  end
  Player["player<br/>rodio and Symphonia"]
  UI -->|invoke| Shell
  Agent -->|"tagrex --mcp-stdio"| Mcp
  Mcp -->|reads| Cmd
  Mcp -->|proposals for the preview| UI
  Shell --> Cmd
  Cmd --> Core
  Cmd --> Prov
  Cmd --> Player
  Prov -.->|implement the provider trait| Core
  Player -.->|shared types| Core
```

### Core (single Rust workspace member, always compiled)

| Module | Responsibility | Notes |
| --- | --- | --- |
| Tag engine | Read/write ID3v2.3/2.4, ID3v1, APE, Vorbis Comments, MP4 atoms, Matroska tags | Backed by [lofty](https://github.com/Serial-ATA/lofty-rs). The one exception is Matroska audio, which lofty does not support: `crates/core/src/matroska` reads and writes it. Writes go through the concrete tag type, so frames the app has no field for — cue points, ratings, ReplayGain — survive a round-trip. A file can carry several blocks; which one is read and written is reported, and tags can be converted from one kind to another |
| Scanner and table model | Async directory scan, virtualized list, multi-select | Must stay responsive at 50k+ files |
| Mask engine | One grammar, two directions: generate (tags → filename) and parse (filename → tags), plus a function library over both | A single implementation for both directions is mandatory — divergent placeholder behavior between rename and import is the worst class of bug this tool can have. The one deliberate exception: **a mask that calls a function is render-only**, because substitution is invertible and `$upper` is not |
| Transform pipeline | Case conversion, find/replace, regex, trimming | Composable chain of steps over fields; used by masks, manual edits, and provider post-processing (e.g. stripping Discogs `Artist (3)` disambiguation) |
| Transaction pipeline | Compile plans, render previews, apply, journal | See "Undo journal" below. Every plan the backend builds returns through **one gate** (`App::plan`), which is where field locks are enforced — an operation written later is covered without its author having to know the gate exists, and the preview cannot promise a change that apply will not make |
| Matching | Score a release candidate against the files in hand | Content-based, plus exact ISRC matching; shared by every provider so a new source inherits it |
| Cover art | Fetch, embed, export, resize, convert, `folder.jpg` | A cover change is a change in the plan like any other, so it previews and undoes like one |
| Export | Playlists, CUE sheets, CSV, HTML, XML, mask-based reports | Read-only by construction: writes go into the opened folder, never into the audio files |

### Modules outside core

| Module | Responsibility | Notes |
| --- | --- | --- |
| Lyrics (`crates/commands/src/lyrics.rs`) | Import from `.lrc` and `.txt` files, export to `.txt` | The import is a producer of plans like any other. The export makes new files and does not touch the audio |
| Stores (`listing_store.rs`, `analysis_store.rs`) | Keep what a listing read and what a sound scan decoded | For speed only. Each write and each staleness check reads the file itself. TagRex makes a damaged store again |
| Player (`crates/player`) | Playback, loudness envelope, BPM detection, audio digests, acoustic fingerprints | Decodes audio and never writes it |
| MCP host (`app/src/mcp`) | Lets an AI assistant read the open library and propose changes | A proposal is a producer of plans. It goes to the preview, and only the user can apply it |

### Plugins (module boundary now, dynamic loading maybe later)

"Plugin" initially means a **trait boundary in a separate crate**, not dynamic
loading. Rust dynamic plugins (stable ABI, `dlopen`) are pain, and a WASM
runtime is over-engineering at this stage. All providers compile into the
binary but live in isolated crates behind a common trait:

```rust
// Sketch, not final. Lives in core; providers implement it in their own crates.
trait MetadataProvider {
    fn search(&self, query: &SearchQuery) -> Result<Vec<ReleaseCandidate>>;
    fn fetch_release(&self, id: &ReleaseId) -> Result<Release>;
    fn field_mapping(&self) -> &FieldMapping;
}
```

Why this boundary matters: metadata sources die. Music stores have closed their
public APIs, and a tagger with the integration wired into its core loses the
feature outright. With providers as
isolated crates, a dead API kills one crate — the core is untouched, and the
community can add or fix sources through ordinary pull requests independent of
the core release cycle.

Plugin families:

- **Metadata sources.** Discogs first (personal user token, 60 req/min is
  plenty for tagging), MusicBrainz second (no token, better for non-electronic
  music), Beatport third (digital electronic releases, where it carries the
  catalogue, key and BPM the others do not). Bandcamp and Soundeo followed, for
  underground and self-released music. They have no API for this use, so their
  crates read the public pages. A weekly workflow (`canary.yml`) looks up known
  releases in all five sources and opens an issue when a mapped field stops
  coming back. Each source is its own workspace member
  behind the trait; adding one touches no core code, which is the whole point of
  the boundary. Others can follow as contributions.
- **Cover sources.** Fetch, embed, export.
- **Exporters.** Playlists, CUE sheets, CSV, HTML, XML, text reports.

### Deferred (deliberately out of scope for now)

- **Audio fingerprinting (AcoustID).** That is the territory of the
  automation-first taggers; the first versions prioritize manual control over
  automagic. The Chromaprint objection is gone — a pure-Rust implementation
  exists — so it was measured instead (#60): on 291 files of a club-music
  collection AcoustID named about 30% correctly, 50–90% of CD-era mainstream
  but 3–10% of the untagged rips, vinyl and masters a fingerprint lookup is for,
  and a few wrong answers came back at near-certain scores. Deferred on those
  numbers, to be re-measured rather than re-argued. This is about a lookup in an
  online service. The duplicate finder does use an acoustic fingerprint, but it
  makes it and compares it on the user's machine.
- **ReplayGain.** Audio analysis, not metadata editing. Different world.
- **Scripting / actions**, as the established taggers offer them. This is the
  one on this list that has largely happened, and along the predicted line: the
  transform pipeline was designed as a composable chain precisely so that
  scripting would become *serialization of chains into saved presets* rather
  than a new subsystem, and it did — chains are saved as named action groups and
  re-run as one plan. The mask grammar grew the other half, a function language
  over the placeholders. What is still deferred is a general scripting language
  with control flow and variables, and the case for it is weaker now.

**No longer deferred** (kept here because the reasoning is what the list is
for): the **duplicate finder** is a mode of its own, and the **exotic formats**
turned out to be as cheap as predicted — APE, WavPack, Musepack, Monkey's Audio,
Speex and the rest are read and written.

## Undo journal

The one place where extra complexity is bought up front. The journal must:

- persist across application restarts (SQLite file next to the config);
- record both tag writes (old value → new value per field) and renames
  (old path → new path);
- allow rollback of a whole batch as a unit.

Redo is deliberately not in the journal: the session keeps the plans of the
batches it undid, and Redo applies the last one again as a new batch, through
the same staleness check as any apply. Any other apply empties that stack, and
it is gone on restart.

Rationale: "renamed 8,000 files, closed the app, realized in the morning the
mask was wrong" is a real scenario, and it is exactly where every existing
editor fails.

## Command scheduling and ordering

Blocking session, settings, image and filesystem work runs on the blocking
pool. Each resource acquires its async permit before spawning work. Provider
sources have separate persistent hubs/queues; cancellation bypasses the queues.
Provider image fetchers are prepared through the source queue, then downloaded
outside it on the blocking pool with the shared bounded image-worker slots.
The fetched-image helper extraction preserves the existing output behaviour;
guarded publication is a separate contribution.

### Ordering audit

Audited the static interface at upstream `dae79c6`, including `app.js` and
`js/locks.js`, `settings.js`, `online.js`, `columns.js`, `renamer.js`, `player.js`.

- Library opening awaits `open_library`/`open_drop`, then `pushFieldLocks`, then
  `list_tracks` in `afterOpen`.
- Inline and bulk writes await preview before Apply and await Apply/Undo before
  refreshing rows/history. Rapid field-lock clicks were an ordering dependency:
  separate handlers did not await each other. `pushFieldLocks` now snapshots each
  submission and chains it after the preceding IPC, including after a failure.
- Settings Save awaits token persistence and settings adoption before refreshing
  the library when the parser code page changes.
- Provider image/release fetches are awaited before their result is consumed.
  Custom-column refreshes await each read; those are read-only.
- Fire-and-forget player controls remain synchronous Tauri commands and are not
  moved onto this queue. Fire-and-forget token saving and independent preview
  requests do not establish an ordered session mutation sequence.

The mutex serializes jobs in lock-acquisition order. It **does not guarantee
JavaScript invocation order** across separate IPC requests. The field-lock
submission chain fixes the concrete unawaited mutation sequence found in the
current static interface. This is not a protocol-wide ordering guarantee for
future callers. New code must await dependent mutations or combine them into
one native operation.

The settings/open regression deliberately overlaps saving settings with a
blocked library open and checks the newly opened session gets the new values.
Artwork downloads capture the session generation and reject publication if the
library changed while HTTP ran.

### Reproduce on macOS

```
node --test tests/unit/field-lock-order.test.js
cargo test -p tagrex blocking::tests
cargo test -p tagrex saved_preferences_reach_a_library_that_is_still_opening
cargo test -p tagrex provider_sources_keep_independent_persistent_queues
cargo test -p tagrex saving_network_preferences_does_not_wait_for_inflight_http
cargo tauri build --debug --bundles app
```

Run the debug bundle on a disposable library: open it, lock a field, preview and
apply edits, refresh, then Undo. While a provider request is slow, try another
source and save preferences. During a slow Apply, cancel and check the UI still
repaints and the batch rolls back. Download images, change libraries before the
HTTP request finishes, and check they are not published into the new session.
Native macOS/Windows runtime results are still requested; Linux workspace tests
alone do not establish those behaviours on either platform.

## Tech stack

- **Core:** Rust. Batch operations over tens of thousands of files are the hot
  path; native speed is not optional.
- **Tag I/O:** lofty. Writing ID3/Vorbis/MP4 parsers by hand is years of work
  already done elsewhere. Matroska is the exception, because lofty has no support
  for it.
- **Shell:** Tauri. One codebase for Windows, macOS (including Apple Silicon),
  and Linux; small binaries; the Rust core runs in-process.
- **Frontend:** static HTML, CSS and ES modules under `app/ui`, served straight
  to the webview. No npm, no framework and no build step — a change to the
  interface is a file edit and a reload, and the UI can be opened in an ordinary
  browser against a mock of the command layer to develop it without the shell.
  The one npm use is a CI check in `tools/lint` that fails on a name a module
  uses but neither declares nor imports (#764). Run it locally with
  `npm ci --prefix tools/lint` once, then `node tools/lint/check.js`.
  The interface strings are one JSON file per language in `app/ui/js/i18n`
  (#1053), see [Translating TagRex](translating.md).
- **Audio:** rodio over symphonia, for the preview player, with opus-pure as the
  Opus decoder. The decoded audio has four uses: playback, the loudness envelope
  that the seek bar draws, BPM detection (a neural beat tracker on the rten
  runtime), and the sound comparison of the duplicate finder. ReplayGain is still
  out of scope.

## Implementation order

Steps 1–4 are done and shipped; the order is kept because it is the argument for
why the parts were built in that sequence, and it held.

1. ~~Core without any network: scanner → table → masks → preview → apply →
   undo. Formats: MP3, FLAC, M4A.~~ This alone was already a usable tool — a
   full-featured batch tagger minus the online lookups, which is what the first
   releases were.
2. ~~`MetadataProvider` trait + Discogs provider (personal token).~~
3. ~~MusicBrainz provider.~~
4. ~~Covers and exporters.~~
5. Revisit the deferred list — in progress: the duplicate finder and the extra
   formats came off it, scripting arrived as chains and mask functions, and
   AcoustID was measured and stays deferred on the numbers (#60), and
   ReplayGain is still where it was.

## Prior art and positioning

Described as classes of tool rather than by name, because the point is the gap
between them, not a comparison against any one product.

- **The established Windows batch taggers** — the reference UX for masks,
  preview and bulk edits, and the standard TagRex is held to. Their limitation
  is the platform: no macOS or Linux build, or a paid and partial port.
- **The long-lived cross-platform desktop taggers** — capable and portable, but
  built on ageing toolkits, and the interface shows it.
- **The automation-first, fingerprint-driven taggers** — excellent at
  identifying a file with no usable tags at all, weak at manual batch surgery
  on files whose tags are merely wrong.
- **The Linux-native clones of the Windows tools** — the right model, one
  platform.

TagRex's position is the intersection nothing occupies: the manual precision of
the first class, on every desktop platform, with a modern interface. It is not
an automation tool, and it does not try to be one.

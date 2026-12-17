import { t } from "./i18n.js";

// The field catalogue (#143 split it out of app.js).
//
// Which tag fields the UI knows about and what they are called: the modeled
// fields in model order, the labels for the custom fields other taggers write,
// and the derived read-only columns. Shared by the table, the column picker,
// grouping and the field editor, which is why it is its own module.
const EXTENDED_FIELDS = [
  ["artist", "Artist"],
  ["title", "Title"],
  ["album", "Album"],
  ["albumartist", "Album Artist"],
  ["track", "Track"],
  ["tracktotal", "Track Total"],
  ["disc", "Disc"],
  ["year", "Year"],
  ["genre", "Genre"],
  ["comment", "Comment"],
  ["composer", "Composer"],
  ["publisher", "Publisher"],
  ["catalognumber", "Catalogue #"],
  ["bpm", "BPM"],
  ["isrc", "ISRC"],
  ["key", "Key"],
  ["url", "URL"],
  ["media", "Media"],
];

// Friendly names for known technical/custom frames (#136). Keyed by the raw
// custom name upper-cased (no "custom:" prefix). A custom key found here is
// promoted into the Standard group with this label; anything else stays a raw
// key/value row in the Advanced group. Extend as new well-known frames show up.
const KNOWN_CUSTOM_LABELS = {
  DISCOGS_RELEASE_ID: "Discogs Release ID",
  MUSICBRAINZ_ALBUMID: "MusicBrainz Album ID",
  MUSICBRAINZ_TRACKID: "MusicBrainz Track ID",
  REPLAYGAIN_TRACK_GAIN: "ReplayGain (track)",
  REPLAYGAIN_TRACK_PEAK: "ReplayGain peak (track)",
  REPLAYGAIN_ALBUM_GAIN: "ReplayGain (album)",
  REPLAYGAIN_ALBUM_PEAK: "ReplayGain peak (album)",
  WWWAUDIOFILE: "Audio file URL",
  ORIGARTIST: "Original Artist",
  ORIGALBUM: "Original Album",
  ORIGYEAR: "Original Year",
  ENCODEDBY: "Encoded by",
  CONDUCTOR: "Conductor",
  LYRICIST: "Lyricist",
  LYRICS: "Lyrics",
  REMIXER: "Remixer",
  // The release fields an import writes (#1003).
  ORIGINALDATE: "Original date",
  RELEASETYPE: "Release type",
  COMPILATION: "Compilation",
  DISCSUBTITLE: "Disc subtitle",
  GROUPING: "Grouping",
  SUBTITLE: "Subtitle",
  COPYRIGHT: "Copyright",
  MOOD: "Mood",
  LANGUAGE: "Language",
};

// The portable lyrics field (#1034) and its table column (#1035). The column has
// a key of its own because it shows one line of the field and is not typed in;
// the text is edited in EDITOR.
const LYRICS_FIELD = "custom:LYRICS";
const LYRICS_COLUMN = "lyrics";

// Virtual (derived, read-only) columns that aren't tag fields (#106). "position"
// reconstructs the vinyl side notation (A1/B2) from media + disc + track.
// Read-only columns derived from something other than a tag: the vinyl side
// notation (#106) and the playing time (#172). They live here rather than in
// EXTENDED_FIELDS because nothing writes them.
const VIRTUAL_COLUMNS = [
  ["position", "Position"],
  ["length", "Length"],
  // Which tag blocks the file carries (#47). The one being read comes first, so
  // a file showing values you didn't expect explains itself: "ID3v2.4 + ID3v1"
  // is a file with a second, stale answer in it.
  ["tagtypes", "Tag types"],
  // Whether the file carries embedded cover art (#730), from the same probe as
  // the tags (#447): embedded, missing, or not known for a file that was not read.
  ["cover", "Cover"],
  // The first line of the lyrics (#1035).
  [LYRICS_COLUMN, "Lyrics"],
];

// Columns that show a number and its total together, "3/12" (#972). Editable,
// unlike the virtual columns: typing into one writes the two fields it shows
// (js/trackpair.js holds how).
const PAIRED_COLUMNS = [
  ["trackpair", "Track/Total"],
  ["discpair", "Disc/Total"],
];

// The display name for a field or virtual column (#50).
//
// The English labels above stay where they are: they are the fallback and they
// document the list. What a user sees comes from the catalogue under
// `field.<key>`, so the table header, the column picker, grouping and the field
// editor all rename together with the interface. An unknown key answers itself,
// which is what a raw custom frame should show.
function fieldLabel(key) {
  if (key === LYRICS_COLUMN || key === LYRICS_FIELD) return customLabel("LYRICS");
  const catalogued = t(`field.${key}`);
  if (catalogued !== `field.${key}`) return catalogued;
  const known =
    EXTENDED_FIELDS.find(([field]) => field === key) ||
    PAIRED_COLUMNS.find(([field]) => field === key) ||
    VIRTUAL_COLUMNS.find(([field]) => field === key);
  return known ? known[1] : key;
}

// The display name of a well-known custom frame (#474, #475), or null when the
// frame is not one: the catalogue first, then the English table above.
function customLabel(name) {
  const key = `field.custom.${name}`;
  const catalogued = t(key);
  if (catalogued !== key) return catalogued;
  return KNOWN_CUSTOM_LABELS[name] || null;
}

// Group key for a track that belongs to no dropped folder (a loose dropped
// file, #127). Not a valid absolute path, so it can't collide with a folder key.
const DROP_LOOSE_KEY = "::loose::";

export {
  EXTENDED_FIELDS,
  KNOWN_CUSTOM_LABELS,
  LYRICS_COLUMN,
  LYRICS_FIELD,
  PAIRED_COLUMNS,
  VIRTUAL_COLUMNS,
  DROP_LOOSE_KEY,
  fieldLabel,
  customLabel,
};

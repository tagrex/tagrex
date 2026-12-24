// What a release card can show about how well it fits the selected files (#990).
//
// A single score says nothing a user can check: nobody can tell what "87%"
// means or why one card beats another. These are the pieces of evidence
// instead, each one a chip that agrees, disagrees or agrees in part, so the
// user reads why a release fits rather than trusting a number.
//
// No imports, so the unit tests load it as it is.

// A catalog number as letters and digits only, upper case: providers and
// folder names write the same number with other spacing and punctuation
// (`74321 241172`, `74321 24117 2`, `74321-24117-2`).
function catnoKey(value) {
  return String(value ?? "")
    .toUpperCase()
    .replace(/[^\p{L}\p{N}]+/gu, "");
}

// The catalog numbers a release states, one per entry. A provider may list
// several in one string (`TOTH 006, TOTH 006CD`), and `none` is the
// placeholder some providers use for a release without one.
function catnosOf(values) {
  const out = [];
  for (const value of values) {
    for (const part of String(value ?? "").split(/\s*[,;]\s*/)) {
      const key = catnoKey(part);
      if (key && key !== "NONE" && !out.includes(key)) out.push(key);
    }
  }
  return out;
}

// The four-digit year at the start of a date or year value, or null.
function yearOf(value) {
  const match = /^\s*(\d{4})/.exec(String(value ?? ""));
  return match ? match[1] : null;
}

// The year every value agrees on, or null when they disagree or none has one.
function sharedYear(values) {
  let year = null;
  for (const value of values) {
    const y = yearOf(value);
    if (!y) return null;
    if (year && y !== year) return null;
    year = y;
  }
  return year;
}

// The chips for one card, in display order. Each is { kind, state, ... } with
// state `hit` (agrees), `miss` (disagrees) or `part` (agrees in part). A chip
// is left out when there is nothing to compare, never shown as a miss the user
// did not ask about.
//
// The facts, all optional:
//   folderCatno, releaseCatnos  the folder name's catalog number, the release's
//   wantYear, releaseYear       the year the folder or the files give, the release's
//   files, tracks               selected files, tracks on the loaded release
//   titled, isrc, waits         from the pairing engine: files whose title fits
//                               or paired by ISRC, of those by ISRC, pairs that wait
//   lengthHits, lengthTotal     lengths that match, lengths that could
function fitChips(facts) {
  const chips = [];
  const releaseCatnos = catnosOf(facts.releaseCatnos || []);
  const folderCatno = catnoKey(facts.folderCatno);
  if (folderCatno && releaseCatnos.length) {
    chips.push({ kind: "catno", state: releaseCatnos.includes(folderCatno) ? "hit" : "miss" });
  }
  const want = yearOf(facts.wantYear);
  const have = yearOf(facts.releaseYear);
  if (want && have) chips.push({ kind: "year", state: want === have ? "hit" : "miss", year: have, want });

  const files = facts.files || 0;
  const tracks = facts.tracks || 0;
  if (files > 0 && tracks > 0) {
    // Fewer files than tracks is an incomplete folder or a pick of tracks,
    // not evidence against the release; more files than tracks is.
    const state = files === tracks ? "hit" : files < tracks ? "part" : "miss";
    chips.push({ kind: "files", state, n: files, of: tracks });
  }
  if (files > 0 && tracks > 0 && Number.isInteger(facts.titled)) {
    const n = facts.titled;
    const of = Math.min(files, tracks);
    chips.push({ kind: "titles", state: n >= of ? "hit" : n === 0 ? "miss" : "part", n, of });
  }
  if (facts.lengthTotal > 0) {
    const n = facts.lengthHits || 0;
    const of = facts.lengthTotal;
    chips.push({ kind: "lengths", state: n >= of ? "hit" : n === 0 ? "miss" : "part", n, of });
  }
  if (facts.isrc > 0) chips.push({ kind: "isrc", state: "hit", n: facts.isrc });
  if (facts.waits > 0) chips.push({ kind: "waits", state: "miss", n: facts.waits });
  return chips;
}

// How well a release fits the selection, for the "Best fit" order (#1049). It
// adds up the evidence the chips show and is never shown itself. The titles
// weigh most, and are counted over the selected files, so a single with one of
// ten files does not outrank the album with nine. A catalog number tells apart
// the editions of one album, and is not enough alone: two labels can use the
// same one. Lengths count for the release when they agree and against it when
// they do not, so a release that states none is not behind for it. A release
// not loaded yet has only its number and year to go by.
const FIT_STATE = { hit: 1, part: 0, miss: -1 };
function fitScore(facts) {
  const files = facts.files || 0;
  const share = (n) => (files > 0 ? Math.min(n / files, 1) : 0);
  let score = 0;
  for (const chip of fitChips(facts)) {
    if (chip.kind === "titles") score += 5 * share(chip.n);
    else if (chip.kind === "lengths") score += 1.5 * ((2 * chip.n) / chip.of - 1);
    else if (chip.kind === "isrc") score += share(chip.n);
    else if (chip.kind === "waits") score -= share(chip.n);
    else if (chip.kind === "catno") score += chip.state === "hit" ? 3 : -1;
    else if (chip.kind === "year") score += FIT_STATE[chip.state] / 2;
    else if (chip.kind === "files") score += FIT_STATE[chip.state];
  }
  return score;
}

// Count what a pairing says: files paired by title or ISRC, of those by ISRC,
// and pairs that wait for the user. A pair that another rule made counts for the
// titles as well when its title fits (#1050): the engine looks at the length at
// the same position first, so on the exact edition no pair is made by title.
// `pairs` is the engine's list, one entry (or null) per file.
const TITLE_BASES = new Set(["title", "close-title", "moved-title", "isrc"]);

function pairingCounts(pairs) {
  let titled = 0;
  let isrc = 0;
  let waits = 0;
  for (const pair of pairs || []) {
    if (!pair) continue;
    if (TITLE_BASES.has(pair.basis) || pair.title_fits) titled++;
    if (pair.basis === "isrc") isrc++;
    if (pair.waits) waits++;
  }
  return { titled, isrc, waits };
}

// Whether the files of a release can be cut at other places than its tracklist
// says with nothing here to show it (#1048): a mix, whose tracks run into each
// other, that states no track length. Names and tags follow the printed list,
// so a file can hold another track and still pair by its title.
function cutsUnsure(release) {
  const tracks = release?.tracks || [];
  return (
    tracks.length > 1 && (release.release_types || []).includes("dj-mix") && !tracks.some((track) => track.duration_secs)
  );
}

export { catnoKey, catnosOf, cutsUnsure, fitChips, fitScore, pairingCounts, sharedYear, yearOf };

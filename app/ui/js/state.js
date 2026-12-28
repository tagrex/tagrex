// The state every part of the frontend shares (#143 split it out of app.js).
//
// Most of the UI's state belongs to exactly one feature and stays private to
// its module; what lives here is the handful of things several modules read:
// the open library, what is selected, the staged plan, and how the table is
// currently shown.
//
// Reassignable values are exported as live bindings plus a setter. An imported
// binding can be read from anywhere and always shows the current value, but it
// cannot be assigned to from another module — hence `setTracks(...)` rather
// than `tracks = ...`. Values that are only ever mutated in place (the
// selection set, the edit buffer) need no setter and are plain exports.

import { closeGuard } from "./closeguard.js";
import { groupOrder, shownOrder } from "./shownorder.js";

// The open library's tracks, in list order (never reordered by grouping),
// with a path index kept beside them (#184). Nothing should scan the array to
// find one file: on a library of a few thousand, the tag-field grid did exactly
// that once per selected path and again per field, and a single row click cost a
// quarter of a second.
export let tracks = [];
let trackIndex = new Map();
export function setTracks(value) {
  tracks = value;
  reindexTracks();
}

// The open library's rows by group (#1059): the group key of each file, and the
// keys in the order they first appear in the list. The table and the selection
// both read them here, so they cannot disagree, and each key is worked out once
// for a list and not for every question about the selection. Forgotten when the
// list or the grouping changes, and when the table is built again after a value
// was written in place: that row stays in its group until then, as shown.
let groupView = { keyOf: null, labelOf: null };
let groupKeys = new Map();
let groupsInList = null;
export function setGroupView(value) {
  groupView = value; // from grouping.js, which reads this module
  forgetGroups();
}
export function forgetGroups() {
  groupKeys = new Map();
  groupsInList = null;
}
function groupKey(track) {
  let key = groupKeys.get(track.path);
  if (key === undefined) groupKeys.set(track.path, (key = groupView.keyOf(track)));
  return key;
}
// The order in which the groups first appear in the whole list, which is how the
// table shows them with no sorted column.
function listedGroups() {
  if (!groupsInList) groupsInList = groupOrder(tracks, groupKey, groupView.labelOf, 0);
  return groupsInList;
}
// The keys of the groups that hold `files`, in the order the table shows them.
export function shownGroups(files) {
  if (sortKey) return groupOrder(files, groupKey, groupView.labelOf, sortDir);
  const held = new Set(files.map(groupKey));
  return listedGroups().filter((key) => held.has(key));
}
export { groupKey };

// Rebuild the index after the list is reordered in place (the drag reorder does
// that) — the entries are the same, but their order is what the table shows.
export function reindexTracks() {
  trackIndex = new Map(tracks.map((t) => [t.path, t]));
  forgetGroups();
}

// The staged ChangePlan, and what produced it — apply() uses the source to
// decide whether to clear pending tag edits ("edits") or remap them across a
// rename ("rename").
export let previewPlan = null;
export function setPreviewPlan(value) {
  previewPlan = value;
  // A staged plan is what closing the window would throw away (#906).
  closeGuard.set("plan", Boolean(value && value.changes && value.changes.length));
}
// The release cover an import wants written alongside its tags (#207), waiting
// for the staging call that turns the pending edits into a plan. One plan means
// one Apply and one undo for what the user did as a single action; leaving the
// cover to its own batch is what made undoing an import bring back the tags and
// keep the artwork. Held as `{ cover, paths }`: the cover is only for the files
// the import paired with a track (#773).
export let pendingImportCover = null;
export function setPendingImportCover(value) {
  pendingImportCover = value;
}

export let previewSource = null;
export function setPreviewSource(value) {
  previewSource = value;
}

// While a plan is staged the file table enters a DIFF-STATE in place (#117):
// `diffByPath` maps each changed path to its change so the row renderer can show
// the diff, and `applySelection` is the subset of those paths ticked to apply
// (the sel column's meaning switches from row-selection to apply-scope while
// diffing). Both are null/empty when not diffing.
export let diffByPath = null;
export function setDiffByPath(value) {
  diffByPath = value;
}
// Changed fields the table has no column for (#831): while a plan is staged
// each gets a temporary column after the regular ones, so no change is staged
// out of sight. Never saved with the column layout; empty when not diffing.
export let diffColumns = [];
export function setDiffColumns(value) {
  diffColumns = value;
}
export let applySelection = new Set();
export function setApplySelection(value) {
  applySelection = value;
}

// path -> Map(field -> newValue): pending tag changes not yet applied. Both
// inline cell edits and Discogs import feed this one buffer, so they compose
// into a single preview/apply. A value of "" means "clear the field".
export const edits = new Map();

// The set of selected file paths — the single source of truth for what every
// mode operates on. Kept here (not in the DOM) so a re-render (sort, reorder,
// auto-match, staging edits) never silently wipes or widens the selection.
export const selection = new Set();

// Selected paths in the order the table shows them, group after group (#1059):
// the order every position-based operation takes the files in (an import, FROM
// TEXT, track numbers, a playlist). Files a match has placed keep the order of
// the list, which is the match. Reads the `selection` set, so it survives
// re-renders.
export function selectedPaths() {
  // This walks the list rather than the selection. Cheap next to what it used
  // to sit in front of (#184), and skipped outright when nothing is selected.
  if (selection.size === 0) return [];
  return shownOrder(tracks, selection, {
    keyOf: groupBy ? groupKey : null,
    labelOf: groupView.labelOf,
    sortDir: sortKey ? sortDir : 0,
    placed: placedBy,
    groups: groupBy && !sortKey ? listedGroups : null,
  });
}

// The file table's columns are user-configurable (#43): "file" (always first,
// structural) followed by any modeled tag field, in a persisted order.
// The columns a fresh library starts with (#173). A chosen set is persisted and
// wins over this, so changing it never rearranges anyone's table.
export const DEFAULT_COLUMNS = ["file", "artist", "title", "album", "year", "length"];
export let visibleColumns = DEFAULT_COLUMNS.slice();
export function setVisibleColumns(value) {
  visibleColumns = value;
}

// Per-column pixel widths, keyed by column key, persisted across sessions (#76:
// resizable columns). A missing key falls back to `defaultColumnWidth`. The
// table is `table-layout: fixed`, so a header-cell width governs its column.
export let columnWidths = {};
export function setColumnWidths(value) {
  columnWidths = value;
}

// Sort: which column and which direction (1 asc, -1 desc). A view concern, like
// grouping — it never reorders `tracks`.
export let sortKey = null;
export function setSortKey(value) {
  sortKey = value;
  forgetGroups(); // a sort reorders the list in place
}
export let sortDir = 1;
export function setSortDir(value) {
  sortDir = value;
}

// Some files were put in an order by hand — a drag, or a match against a release
// (#198). Kept apart from the sort rather than expressed by dropping it: the
// sort is also what holds the FOLDERS in place, so clearing it moved every
// group in the library to release three files. The flag only says the sorted
// column no longer describes every row, which the header shows.
export let manualOrder = false;
export function setManualOrder(value) {
  manualOrder = value;
  if (!value) placedBy.clear();
}

// Which match put a file in its place (#1059): path -> the match's number. The
// files of one match are used in the order of the list even when that crosses
// the groups the table shows. A sort ends it, with the hand-made order.
export const placedBy = new Map();
let matchCount = 0;
export function placeByMatch(paths) {
  matchCount += 1;
  for (const path of paths) placedBy.set(path, matchCount);
}

// The order a re-read has to keep (#776): the files as placed by hand, by a
// match or a drag, or `null` when nothing was, with the match that placed each
// (#1059). `renamed` maps the path a file had in the list to the one that an
// apply, an undo or a redo gave it (#1075), so a renamed file keeps its place too.
export function handOrder(renamed) {
  if (!manualOrder) return null;
  const now = (path) => (renamed && renamed.get(path)) || path;
  return {
    paths: tracks.map((t) => now(t.path)),
    placed: [...placedBy].map(([path, match]) => [now(path), match]),
  };
}

// A rename of the open folder takes every file in it along, also one that came
// after the rename was planned and that the batch does not name (#1075). The
// other files of the list get their new path from the folder of a file it names.
export function withWholeFolder(renamed) {
  const [first] = renamed;
  if (!first) return renamed;
  const [from, to] = first;
  // What both paths end with, from a separator on: the part inside the folder.
  let same = 0;
  let inside = 0;
  while (same < from.length && from.at(-1 - same) === to.at(-1 - same)) {
    same += 1;
    if (/[\\/]/.test(from.at(-same))) inside = same;
  }
  const [oldFolder, newFolder] = [from, to].map((path) => path.slice(0, path.length - inside));
  const separator = from.at(-inside);
  const all = new Map(renamed);
  for (const { path } of tracks) {
    if (inside && !all.has(path) && path.startsWith(oldFolder + separator)) {
      all.set(path, newFolder + path.slice(oldFolder.length));
    }
  }
  return all;
}

// Put a list just read from disk, and sorted, back into a hand-made order: the
// files placed by hand take the slots the sort gives them in the order they
// had. A file the list did not hold before is placed by the sort, and a match
// it once belonged to no longer counts for it.
export function restoreHandOrder(order) {
  if (!order) return;
  const rank = new Map(order.paths.map((path, i) => [path, i]));
  const placed = tracks
    .filter((t) => rank.has(t.path))
    .sort((a, b) => rank.get(a.path) - rank.get(b.path));
  let next = 0;
  tracks.splice(0, tracks.length, ...tracks.map((t) => (rank.has(t.path) ? placed[next++] : t)));
  reindexTracks();
  setManualOrder(true);
  placedBy.clear();
  for (const [path, match] of order.placed) {
    if (rank.has(path) && trackIndex.has(path)) placedBy.set(path, match);
  }
}

// The filter box (#44). `filterQuery` is the compiled form (re-derived by
// recompileFilter whenever the text or flags change) so the per-row test stays
// cheap; `filterError` flags a regex that failed to compile.
export let filterText = "";
export function setFilterText(value) {
  filterText = value;
}
export let filterRegex = false;
export function setFilterRegex(value) {
  filterRegex = value;
}
export let filterCase = false;
export function setFilterCase(value) {
  filterCase = value;
}
export let filterError = false;
export function setFilterError(value) {
  filterError = value;
}
// `parts` are the conditions a row must all match (#937): the free text and
// each `field:value` term, as `{ scope, needle, re }`.
export let filterQuery = { parts: [] };
export function setFilterQuery(value) {
  filterQuery = value;
}

// Grouping is purely a view concern (#20): "" | "folder" | "artist" | "album".
// It regroups rows visually but never reorders the `tracks` array; operations on
// the selection follow the groups through `selectedPaths` (#1059). Collapsed
// group keys persist across renders.
export let groupBy = "folder";
export function setGroupByValue(value) {
  groupBy = value;
  forgetGroups();
}
export const collapsedGroups = new Set();

// The dropped directories of a file-set drag-and-drop (#127), or null for an
// ordinary library. When set, the table's "drop" grouping buckets each track
// under the folder it is in, named from the dropped folder down (#1058), with
// loose files under "Files".
export let dropFolders = null;
export function setDropFolders(value) {
  dropFolders = value;
  forgetGroups();
}

// The root of the currently open session (the opened/dropped folder, or a
// file-set's common ancestor). Folder-group headers show the path relative to
// it — starting with the root's own name — so nested folders read like a tree
// (#129), matching what a reference tagger shows.
export let sessionRoot = "";
export function setSessionRoot(value) {
  sessionRoot = value;
}

// The open mode tab, and the row keyboard navigation treats as current.
export let currentMode = "tagger";
export function setCurrentMode(value) {
  currentMode = value;
}
export let activeRowPath = null;
export function setActiveRowPath(value) {
  activeRowPath = value;
}

// The last full SettingsDto read from the backend. `save_settings` overwrites
// settings.json with whatever DTO it is given, so every partial writer spreads
// this snapshot rather than sending its own fields alone.
export let savedSettings = {};
export function setSavedSettings(value) {
  savedSettings = value;
}

// Saved action groups (#57) and the shipped preset library (#137).
export let actionGroups = [];
export function setActionGroups(value) {
  actionGroups = value;
}

// Saved mask presets (#360): one shared pool the user drops into any mask input.
export let maskPresets = [];
export function setMaskPresets(value) {
  maskPresets = value;
}
export let builtinGroups = [];
export function setBuiltinGroups(value) {
  builtinGroups = value;
}

// One tag value off a track, empty string when absent — the reader every render
// path uses, so a missing field is never `undefined` in the DOM.
export function tag(track, key) {
  return track.tags[key] || "";
}

// The open library indexed by path. Held rather than built per call (#184):
// every caller wanting one file used to pay for a whole `Map` — or, worse, a
// linear scan — and those calls sit inside loops over the selection.
export function trackByPath() {
  return trackIndex;
}

/// One file by path, or undefined.
export function trackAt(path) {
  return trackIndex.get(path);
}

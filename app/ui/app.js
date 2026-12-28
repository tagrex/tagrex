"use strict";

import { TAURI, invoke } from "./js/invoke.js";
import {
  el,
  toast,
  fileName,
  folderName,
  escapeHtml,
  ico,
  confirmDialog,
  placeFloating,
  closePlanReport,
  dismissStickyToast,
  report,
  choiceDialog,
} from "./js/dom.js";
import { enablePointerReorder } from "./js/reorder.js";
import { refreshExporter, setExportKind } from "./js/exporters.js";
import { applyStaticText, planText, t as msg, tn, list as joinList } from "./js/i18n.js";
import { hooks } from "./js/hooks.js";
import { vinylPositionOf } from "./js/vinyl.js";
import { initLaunchOpen } from "./js/dragdrop.js";
import { readSession, resumeEnabled, sessionSnapshot, writeSession } from "./js/session.js";
import { encodeTsv, isBlock, parseTsv, planBlockPaste, planFill } from "./js/cellrange.js";
import {
  composeFilterQuery,
  exactValue,
  formatFilterTerm,
  inFilterRange,
  isPendingExact,
  leadingNumber,
  parseFilterQuery,
  parseFilterRange,
} from "./js/filterquery.js";
import { filterSuggestKey, initFilterSuggest } from "./js/filtersuggest.js";
import { mergeTrackRows } from "./js/rowmerge.js";
import { pairEdits, pairFieldsOf, pairSortValue, renderPair } from "./js/trackpair.js";
import {
  beginApplyProgress,
  beginUndoProgress,
  endApplyProgress,
  endUndoProgress,
  finishingApplyProgress,
} from "./js/applyprogress.js";
import { setDraftVisible, withdrawUndo } from "./js/activity.js";
import { listTracksWatched, listingRunning, listingStoppable, stopListing } from "./js/listing.js";
import { closeGuard } from "./js/closeguard.js";
import { openDecision } from "./js/openguard.js";
import {
  activeHealthLabel,
  clearHealth,
  healthAllows,
  initHealth,
  retranslateHealth,
} from "./js/health.js";
import { initUpdateCheck } from "./js/updatecheck.js";
import { initAbout } from "./js/about.js";
import { initCoverView } from "./js/coverview.js";
import "./js/tablegestures.js";
// The app's own option list for every select (#845).
import "./js/selects.js";
import { scheduleMaskExample, syncCarryToggles } from "./js/renamer.js";
import "./js/maskbuilder.js";
import { previewTagsFromName, refreshNameProbe, scheduleNameProbe } from "./js/fromname.js";
import { refreshTextProbe, scheduleTextProbe } from "./js/fromtext.js";
import {
  duplicateScanStoppable,
  refreshDeduplicator,
  runDuplicateScan,
  selectAllDuplicates,
  stopDuplicateScan,
} from "./js/dedup.js";
import {
  chooseCover,
  embedCoverFile,
  embedCoverFromPath,
  embedExternalCover,
  exportCover,
  onCoverChosen,
  previewClearTags,
  previewCoverRemove,
  refreshCoverWell,
} from "./js/cover.js";
import {
  allColumnKeys,
  columnLabel,
  columnWidth,
  customColumnOf,
  customColumnValue,
  invalidateCustomColumns,
  loadColumnWidths,
  loadColumns,
  loadCustomColumns,
  maybeAutofit,
  refreshCustomColumnCells,
  populateGroupMenu,
  renderColumnsMenu,
  renderTableHead,
  setGroupBy,
} from "./js/columns.js";
import { folderGroupLabel, groupLabel } from "./js/grouping.js";
import {
  findOnline,
  loadSavedToken,
  refreshReleaseMatches,
  retranslateOnline,
  searchBusy,
  searchPerPage,
  stopLoading,
} from "./js/online.js";
import { refreshGenerator, syncTransformPlacement } from "./js/generator.js";
import { initActionGroups, initBuiltinGroups } from "./js/chain.js";
import { migrateChains } from "./js/chains.js";
import {
  EXTENDED_FIELDS,
  KNOWN_CUSTOM_LABELS,
  LYRICS_COLUMN,
  LYRICS_FIELD,
  VIRTUAL_COLUMNS,
  fieldLabel,
} from "./js/fields.js";
import { firstLine, stagedTitle } from "./js/lyricstext.js";
import { initPlaceholderReference } from "./js/placeholders.js";
import { initMaskPresets } from "./js/maskpresets.js";
import { initTooltips } from "./js/tooltip.js";
import { initHoverCard } from "./js/hovercard.js";
import { comboOf, formatCombo, initShortcuts } from "./js/shortcuts.js";
import { bpmRunning, retranslateBpm, stopBpm } from "./js/bpm.js";
import { lyricsExportStoppable, stopLyricsExport } from "./js/lyrics.js";
import { isFieldLocked, loadFieldLocks, pushFieldLocks } from "./js/locks.js";
import {
  cellSuggestKey,
  endCellSuggest,
  openCellSuggest,
  refreshCellSuggest,
} from "./js/suggest.js";
import {
  currentFieldValue,
  refreshFieldEditor,
  openAddField,
  closeAddField,
  validateFieldValue,
  addCustomField,
  applyFieldEditor,
  stagedEditorValues,
  fieldEditorHasErrors,
} from "./js/editor.js";

// Hand the table-side refreshers to the panels that were split out (#143); see
// js/hooks.js for why this seam exists and when it goes away.
Object.assign(hooks, {
  renderTracks,
  renderPreview,
  previewEdits,
  refreshCoverWell,
  refreshLibrary,
  openDrop,
  updateSortIndicators,
  mountMeasureRows,
  renderTableHead,
  revealPath,
  selectInTagger,
  dropFromList,
  navigablePaths: () => navPaths,
  // A language change repaints the static markup itself; the open panel builds
  // some of its own text, so it is asked to draw again (#50). The library
  // indicator is dynamic too (#287) — repaint it so an open folder's name and
  // path survive the language switch instead of being left on the placeholder.
  // The table's header row and the Group by menu are built from the field
  // catalogue at start-up, so they are rebuilt too (#423); the column picker
  // builds itself each time it opens.
  retranslate: () => {
    (MODE_REFRESH[currentMode] || (() => {}))();
    renderRootDisplay();
    renderTableHead();
    populateGroupMenu();
    // What is built from `t` at draw time stays in the old language until it is
    // drawn again (#476): the table (folder bands), the status line, the release
    // cards and the Library health button.
    syncCssLabels();
    renderTracks();
    updateStatus();
    retranslateOnline();
    retranslateHealth();
    renderFilterChips(); // chips name their field in the current language (#937)
    retranslateBpm();
    retranslateAgent();
    renderSettingsNav();
  },
});
import { openSettings, cancelSettings, updateSettingsDot } from "./js/settings.js";
import { renderSettingsNav } from "./js/settingsui.js";
import { agentApplied, agentClosed, decorateAgentPlan, retranslateAgent } from "./js/agent.js";
import {
  valueFont,
  applyValueFont,
  checkboxColEnabled,
  applyCheckboxCol,
  zebraRowsEnabled,
  applyZebraRows,
  modeTabsStyle,
  applyModeTabsStyle,
  regexModeEnabled,
  caseSensitiveEnabled,
  saveFilterMode,
  tableFontPx,
  applyTableFont,
  tracklistFontPx,
  applyTracklistFont,
  badgeFont,
  applyBadgeFont,
  groupByPref,
  saveGroupBy,
} from "./js/prefs.js";
import {
  fmtTime,
  showPlayerBar,
  playTrack,
  isPlayingPath,
} from "./js/player.js";
import {
  tracks, setTracks, reindexTracks,
  previewPlan, setPreviewPlan,
  previewSource, setPreviewSource,
  pendingImportCover, setPendingImportCover,
  diffByPath, setDiffByPath,
  diffColumns, setDiffColumns,
  applySelection, setApplySelection,
  edits, selection, selectedPaths, tag, trackAt, trackByPath,
  DEFAULT_COLUMNS, visibleColumns, setVisibleColumns,
  columnWidths, setColumnWidths,
  sortKey, setSortKey, sortDir, setSortDir,
  manualOrder, setManualOrder, handOrder, withWholeFolder, restoreHandOrder,
  forgetGroups, groupKey, shownGroups,
  filterText, setFilterText,
  filterRegex, setFilterRegex,
  filterCase, setFilterCase,
  filterError, setFilterError,
  filterQuery, setFilterQuery,
  groupBy, setGroupByValue, collapsedGroups,
  dropFolders, setDropFolders,
  sessionRoot, setSessionRoot,
  currentMode, setCurrentMode,
  activeRowPath, setActiveRowPath,
  savedSettings, setSavedSettings,
  actionGroups, setActionGroups,
  builtinGroups, setBuiltinGroups,
} from "./js/state.js";

// Overlay title bar (#362, macOS only): tauri.conf.json's titleBarStyle
// "Overlay" floats the native traffic lights over the page instead of
// giving them their own strip, so the top bar needs room reserved for
// them. Only inside that actual window — the browser-only mock (mock.js)
// has no traffic lights to clear, and other platforms keep their normal
// decorated title bar regardless of the config (Tauri ignores this style
// there), so there is nothing to clear for them either.
if (TAURI && /Mac/.test(navigator.platform)) {
  document.body.classList.add("mac-overlay-titlebar");
}

// The in-app windows close where the platform closes (#565): at the start of
// their heads on macOS, on the traffic-light side; at the end on Windows; on
// Linux where the desktop's own button layout puts close, the end when it
// can't be read. CSS keys only on `close-start`.
const PLATFORM = /Mac/.test(navigator.platform) ? "mac" : /Win/.test(navigator.platform) ? "win" : "linux";
document.body.classList.add(`platform-${PLATFORM}`);
if (PLATFORM === "mac") document.body.classList.add("close-start");
if (PLATFORM === "linux" && TAURI) {
  invoke("close_button_side")
    .then((side) => document.body.classList.toggle("close-start", side === "start"))
    .catch(() => {});
}

// ---- elements ----
const rootInput = el("root");
const tableWrap = el("files-view");
const tracksBody = el("tracks-body");
const tracksEmpty = el("tracks-empty");
const applyBtn = el("diff-apply");
const undoBtn = el("undo");
const redoBtn = el("redo");
const selectAll = el("select-all");
const statusSel = el("status-sel");
// How many files the folder holds when its open was stopped part-way (#931):
// the table lists only those read, and its footer says so, with a way to read
// the rest. Any listing of every file outgrows it, which retires the note.
let partialOf = 0;

// ---- helpers ----

// ---- rendering ----
// Renders the table, overlaying any pending edits on top of the on-disk
// values (edited cells shown and marked dirty). Does NOT clear `edits` — call
// `resetEdits()` for that when loading fresh disk state.
// The text of a read-only derived column — the vinyl position (#106) or the
// playing time (#172) — or null when the column is an ordinary tag. One place,
// so the row renderer, the diff renderer, sorting and filtering cannot drift on
// what a derived cell says.
function virtualCellText(track, key, pending) {
  if (key === "position") return vinylPositionOf(track, pending);
  if (key === "length") return track.duration_secs == null ? "" : fmtTime(track.duration_secs);
  if (key === "tagtypes") return tagBlockSummary(track);
  if (key === "cover") return msg(`cover.cell.${coverState(track)}`);
  if (key === LYRICS_COLUMN) return firstLine(lyricsOf(track, pending));
  return null;
}

// The whole lyrics of a file (#1035), a pending edit laid over the file's.
function lyricsOf(track, pending) {
  return (pending && pending.has(LYRICS_FIELD) ? pending.get(LYRICS_FIELD) : track.tags[LYRICS_FIELD]) || "";
}

// The Lyrics cell (#1035) shows one line; the tooltip holds the whole text. Not
// muted like the derived columns: it is a tag, only not one to type in a cell.
function paintLyricsCell(td, track, pending) {
  const text = lyricsOf(track, pending);
  td.className = text === (track.tags[LYRICS_FIELD] || "") ? "lyrics-cell" : "lyrics-cell dirty";
  if (text) td.title = text;
}

// The text of a number/total column (#972), pending edits laid over the file's
// values, or null when `key` is no such column.
function pairCellText(track, key, pending) {
  const fields = pairFieldsOf(key);
  if (!fields) return null;
  const [number, total] = fields.map((field) => (pending && pending.has(field) ? pending.get(field) : tag(track, field)));
  return renderPair(number, total);
}

// Whether `field` takes `value`, as its own cell would, for one part of a
// number/total cell (#972). A total is a plain integer even where the separate
// check has no rule for it (the disc total has no column of its own).
function pairPartValid(field, value) {
  if (!validateFieldValue(field, value).ok) return false;
  return !field.endsWith("total") || value === "" || /^\d+$/.test(value);
}

// A column a value can be typed or pasted into: a tag field, or a number/total
// pair of them (#972).
function isTagColumn(key) {
  return !!pairFieldsOf(key) || EXTENDED_FIELDS.some(([field]) => field === key);
}

// A number/total column (#972) is locked when either of its fields is: a
// cell that wrote the number and quietly dropped the total would do less
// than it shows.
function columnFieldLocked(key) {
  return (pairFieldsOf(key) || [key]).some((field) => isFieldLocked(field));
}

// What the Cover column says about a file (#730): "embedded", "missing", or
// "unknown" for a file whose tags were not read, which must never pass for
// missing. `has_cover` is only false for a file that was read (#447).
function coverState(track) {
  if (track.unreadable) return "unknown";
  return track.has_cover === false ? "missing" : "embedded";
}

// The Cover cell shows a glyph rather than the word, which stays in the tooltip,
// the accessible name, the sort and the filter. A missing cover gets the
// conspicuous glyph: the gaps are what the column is for.
function paintCoverCell(td, track) {
  const state = coverState(track);
  const label = td.textContent;
  td.classList.add("cover-cell", `cover-${state}`);
  td.title = label;
  td.setAttribute("aria-label", label);
  td.innerHTML = state === "unknown" ? "?" : ico(state === "missing" ? "image-off" : "image");
}

// The Tag types cell (#47): every block the file carries, the one being read
// first. That order is the point — the rest are the file's other answers, and
// seeing them is how "the edit didn't take" becomes "you are reading the other
// block".
function tagBlockSummary(track) {
  const blocks = track.tag_blocks || [];
  if (!blocks.length) return "";
  const read = blocks.filter((b) => b.read_from).map((b) => b.label);
  const rest = blocks.filter((b) => !b.read_from).map((b) => b.label);
  return [...read, ...rest].join(" + ");
}

function sortValue(track, key) {
  // Length sorts on the seconds, not on "9:59" vs "10:01" as text.
  if (key === "length") return String(track.duration_secs ?? -1).padStart(9, "0");
  // Position sorts by (disc, track) numerically, so A1, A2, … B1 order holds
  // (and plain CD tracks sort numerically too) instead of by the display string.
  if (key === "position") {
    const disc = parseInt(track.tags.disc || "0", 10) || 0;
    const trk = parseInt(track.tags.track || "0", 10) || 0;
    return String(disc).padStart(4, "0") + String(trk).padStart(5, "0");
  }
  // Files carrying a second block sort together, ahead of the plain ones —
  // which is the way you would go looking for them (#47).
  if (key === "tagtypes") {
    const blocks = track.tag_blocks || [];
    return String(9 - Math.min(blocks.length, 9)) + tagBlockSummary(track).toLowerCase();
  }
  // Ascending puts the files without a cover first, then the ones not known,
  // which is where you would go looking for them (#730).
  if (key === "cover") return String(["missing", "unknown", "embedded"].indexOf(coverState(track)));
  if (key === LYRICS_COLUMN) return lyricsOf(track).trim().toLowerCase();
  // By number, then total (#972); the caller compares in natural order.
  const pair = pairFieldsOf(key);
  if (pair) return pairSortValue(track.tags[pair[0]], track.tags[pair[1]]);
  // A mask column sorts on what it renders, which is what the eye compares.
  if (customColumnOf(key)) return customColumnValue(key, track.path).toLowerCase();
  return (key === "file" ? fileName(track.path) : track.tags[key] || "").toLowerCase();
}

// The display value of one column for a track — the same source the columns and
// sort use, so a field-scoped filter (`position:B1`) sees what the eye sees.
function fieldValue(track, key) {
  if (key === "file") return fileName(track.path);
  // The whole text, where the cell shows one line of it (#1035).
  if (key === LYRICS_COLUMN) return lyricsOf(track, edits.get(track.path));
  const derived = virtualCellText(track, key, edits.get(track.path));
  if (derived !== null) return derived;
  const pair = pairCellText(track, key, edits.get(track.path));
  if (pair !== null) return pair;
  if (customColumnOf(key)) return customColumnValue(key, track.path);
  return track.tags[key] || "";
}

// Re-derive the parsed filter from the raw text + mode flags (#44). Runs on any
// change to either, so `matchesFilter` stays a cheap per-row test. A `field:`
// term scopes its value to one column when the prefix names a known one;
// otherwise the colon is treated as part of the query. A query holds free text
// and any number of terms, all of which a row must match (#937); the grammar
// is in js/filterquery.js. In regex mode each pattern is compiled once here,
// inside a try/catch, so an invalid pattern is flagged (`filterError`) and can
// never throw from the render loop.
// The columns a `field:from-to` term reads as a number range (#991).
const RANGE_COLUMNS = new Set(["year", "bpm", "track", "tracktotal", "disc", "trackpair", "discpair", "length"]);

function recompileFilter() {
  setFilterError(false);
  const keys = new Set(allColumnKeys());
  const { free, terms } = parseFilterQuery(filterText, (key) => keys.has(key));
  const parts = [
    { scope: null, needle: free },
    ...terms.map(({ key, value, empty }) => {
      if (empty) return { scope: key, empty: true };
      // `field:=value` matches the whole field (#993); a bare `=` is still
      // being typed and asks for nothing. In regex mode `=` is just a character.
      if (!filterRegex) {
        if (isPendingExact(value)) return { scope: key, needle: "" };
        const exact = exactValue(value);
        if (exact !== null) return { scope: key, exact };
      }
      // A range is a pattern in regex mode, as any other value.
      const range = !filterRegex && RANGE_COLUMNS.has(key) ? parseFilterRange(value) : null;
      return range ? { scope: key, range } : { scope: key, needle: value };
    }),
  ]
    .filter((part) => part.needle || part.empty || part.range || part.exact)
    .map((part) => {
      if (!part.needle) return part;
      let re = null;
      if (filterRegex) {
        try {
          re = new RegExp(part.needle, filterCase ? "" : "i");
        } catch (e) {
          setFilterError(true);
        }
      }
      return { ...part, re };
    });
  setFilterQuery({ parts });
}

function matchesFilter(track) {
  // The library health check that is on (#436) narrows the table before the
  // filter box does.
  if (!healthAllows(track.path)) return false;
  return filterQuery.parts.every((part) => matchesFilterPart(track, part));
}

// One condition of the filter: the free text, or one `field:value` term.
function matchesFilterPart(track, { scope, needle, re, empty, range, exact }) {
  // `field:""` and `field:from-to` (#991) test the column's value itself.
  if (empty) return !fieldValue(track, scope).trim();
  if (exact) {
    const value = fieldValue(track, scope).trim();
    return filterCase ? value === exact : value.toLowerCase() === exact.toLowerCase();
  }
  if (range) {
    const n = scope === "length" ? track.duration_secs : leadingNumber(fieldValue(track, scope));
    return inFilterRange(n, range);
  }
  // A broken regex filters nothing (the box shows the error) so the UI never
  // hangs or empties out mid-keystroke.
  if (filterRegex && !re) return true;
  // Scope to one column, or search the file name plus every tag value so a
  // column the user added (#43) is filterable too.
  // A number/total column on screen (#972) is searched as it reads, "2/12".
  const hay = scope
    ? fieldValue(track, scope)
    : [
        fileName(track.path),
        ...Object.values(track.tags),
        ...visibleColumns.filter((key) => pairFieldsOf(key)).map((key) => fieldValue(track, key)),
      ].join(" ");
  if (re) return re.test(hay);
  return filterCase ? hay.includes(needle) : hay.toLowerCase().includes(needle.toLowerCase());
}

function updateSortIndicators() {
  document.querySelectorAll("th.sortable").forEach((th) => {
    const ind = th.querySelector(".sort-ind");
    const sorted = th.dataset.sort === sortKey;
    ind.innerHTML = sorted ? ico(sortDir > 0 ? "tri-up" : "tri-down") : "";
    // A hand-made order (a drag, a match) leaves the sort in force for
    // everything it didn't touch (#198). The indicator fades rather than
    // vanishing, so the column still says what orders the list while admitting
    // that some rows are where they were put.
    ind.classList.toggle("manual", sorted && manualOrder);
    ind.title = sorted && manualOrder ? msg("app.reorderedByHand") : "";
  });
}

// ---- filter mode + saved presets (#44) ----
// The finished `field:value` terms shown as chips in the filter field (#937).
let filterChips = [];
// Reflect the current mode flags onto the two in-box toggles and the input's
// error state, and re-derive the parsed query. Call after any change to the
// filter text or flags, before renderTracks.
function syncFilterControls() {
  recompileFilter();
  const reBtn = el("filter-regex");
  const caseBtn = el("filter-case");
  reBtn.classList.toggle("on", filterRegex);
  reBtn.setAttribute("aria-pressed", String(filterRegex));
  caseBtn.classList.toggle("on", filterCase);
  caseBtn.setAttribute("aria-pressed", String(filterCase));
  const box = el("filter");
  // The error and the empty state belong to the field around the box (#547):
  // the red border, and a clear button only when there is text to clear.
  box.parentElement.classList.toggle("has-error", filterError);
  box.parentElement.classList.toggle("is-empty", !box.value && !filterChips.length);
  box.title = filterError ? msg("app.invalidRegex") : "";
}

// A named preset captures the full view query: filter text + mode flags, the
// sort column/direction, and the grouping — everything the user tuned by hand.
// The key lives here, next to its only readers: left behind in columns.js by
// the module split, it was out of scope and every load and save threw (#763).
const PRESETS_STORAGE_KEY = "tagrex.filterPresets";

function loadPresets() {
  try {
    const saved = JSON.parse(localStorage.getItem(PRESETS_STORAGE_KEY));
    return Array.isArray(saved) ? saved.filter((p) => p && typeof p.name === "string") : [];
  } catch (e) {
    return [];
  }
}

function savePresets(list) {
  try {
    localStorage.setItem(PRESETS_STORAGE_KEY, JSON.stringify(list));
  } catch (e) {
    /* localStorage unavailable — presets just won't persist */
  }
}

// Store the current view under `name` (replacing a same-named one).
function saveCurrentPreset(name) {
  name = name.trim();
  if (!name) return;
  const list = loadPresets().filter((p) => p.name !== name);
  list.push({
    name,
    filter: filterText,
    regex: filterRegex,
    caseSensitive: filterCase,
    sortKey,
    sortDir,
    group: groupBy,
  });
  list.sort((a, b) => a.name.localeCompare(b.name));
  savePresets(list);
  renderPresetsMenu();
}

// Re-apply a saved preset: restore the filter text/flags, sort, and grouping,
// then reflect them onto every control and repaint.
function applyPreset(p) {
  showFilterQuery(p.filter || "");
  setFilterRegex(!!p.regex);
  setFilterCase(!!p.caseSensitive);
  saveFilterMode();
  syncFilterControls();

  setGroupBy(p.group || "", { rerender: false });

  if (p.sortKey) applySort(p.sortKey, p.sortDir === -1 ? -1 : 1);
  else renderTracks();
}

function renderPresetsMenu() {
  const menu = el("presets-menu");
  menu.innerHTML = "";
  const list = loadPresets();
  if (!list.length) {
    const empty = document.createElement("div");
    empty.className = "col-menu-sep";
    empty.textContent = msg("app.noPresets");
    menu.appendChild(empty);
  }
  for (const p of list) {
    const row = document.createElement("div");
    row.className = "col-menu-row preset-row";

    const apply = document.createElement("button");
    apply.type = "button";
    apply.className = "text-btn preset-apply";
    apply.textContent = p.name;
    apply.title = presetSummary(p);
    apply.addEventListener("click", () => {
      applyPreset(p);
      menu.hidden = true;
    });

    const del = document.createElement("button");
    del.type = "button";
    del.className = "preset-del";
    del.innerHTML = ico("close");
    del.title = msg("app.deletePreset", { name: p.name });
    del.addEventListener("click", (e) => {
      e.stopPropagation();
      savePresets(loadPresets().filter((q) => q.name !== p.name));
      renderPresetsMenu();
    });

    row.append(apply, del);
    menu.appendChild(row);
  }

  // Save-current footer: name the current filter + sort and store it.
  const foot = document.createElement("div");
  foot.className = "col-menu-foot preset-save";
  const input = document.createElement("input");
  input.type = "text";
  input.placeholder = msg("app.saveCurrentAs");
  input.spellcheck = false;
  input.className = "preset-name";
  const save = document.createElement("button");
  save.type = "button";
  // The same Save as the mask presets' (#592): a button, not a link.
  save.className = "btn";
  save.textContent = msg("action.save");
  const commit = () => {
    if (input.value.trim()) {
      saveCurrentPreset(input.value);
      input.value = "";
    }
  };
  save.addEventListener("click", (e) => {
    // Saving repaints the menu, which detaches this button before the click
    // reaches the outside-click handler; keep the menu open on the new list.
    e.stopPropagation();
    commit();
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      commit();
    }
  });
  foot.append(input, save);
  menu.appendChild(foot);
}

// A human-readable one-liner for a preset's tooltip.
function presetSummary(p) {
  const bits = [];
  if (p.filter) {
    bits.push(
      msg("app.presetFilter", { filter: p.filter }) +
        (p.regex ? " (regex)" : "") +
        (p.caseSensitive ? " (Aa)" : ""),
    );
  }
  if (p.sortKey) {
    bits.push(msg("app.presetSort", { column: columnLabel(p.sortKey), dir: p.sortDir === -1 ? "↓" : "↑" }));
  }
  if (p.group) bits.push(msg("app.presetGroup", { group: p.group }));
  return bits.length ? bits.join(" · ") : msg("app.presetEmpty");
}

// Build one track row. `groupKey` (when grouping) tags the row so a click on it
// can tell which folder it belongs to. Returned rather than appended: the window
// renderer (#189) decides which rows exist at all, and a single row is also
// rebuilt in place when only its own contents changed (#186).
// The columns shown in front of File (#733): only Cover may go there, and it
// does when it is switched on, until it is dragged elsewhere.
function leadingColumns() {
  return visibleColumns.slice(0, Math.max(visibleColumns.indexOf("file"), 0));
}

// Rows are built File first, then the other columns in order; move the cells of
// the columns shown in front of File to where their headers are.
function placeLeadingCells(tr) {
  const lead = leadingColumns().length;
  if (!lead) return;
  const fileTd = tr.querySelector(":scope > td.file");
  if (!fileTd) return;
  const cells = [];
  for (let n = fileTd.nextElementSibling; n && cells.length < lead; n = n.nextElementSibling) cells.push(n);
  for (const td of cells) fileTd.before(td);
}

function buildTrackRow(track, groupKey) {
  const pending = edits.get(track.path);
  const tr = document.createElement("tr");
  tr.dataset.path = track.path;
  if (groupKey !== null) tr.dataset.group = groupKey;
  // An unreadable file (tags failed to parse) is shown but inert: it can't be
  // selected, played, or edited, and every mode's preview already skips it. It's
  // listed only so it never looks like the file vanished (#83).
  if (track.unreadable) {
    tr.classList.add("unreadable");
    tr.innerHTML = `
      <td class="sel"><input type="checkbox" disabled title="${escapeHtml(msg("app.unreadableTags"))}" /></td>
      <td class="file" title="${escapeHtml(msg("app.unreadablePath", { path: track.path }))}">${escapeHtml(fileName(track.path))}</td>
      <td class="unreadable-note" colspan="${visibleColumns.length + diffColumns.length - 1 - leadingColumns().length}">${escapeHtml(msg("app.unreadableNote"))}</td>`;
    // A column shown in front of File (#733) still gets its cell, so File stays
    // under its own header; the note spans the rest.
    const fileTd = tr.querySelector(":scope > td.file");
    for (const field of leadingColumns()) {
      const td = document.createElement("td");
      td.className = "position-cell";
      td.textContent = virtualCellText(track, field, pending) ?? "";
      if (field === "cover") paintCoverCell(td, track);
      fileTd.before(td);
    }
    return tr;
  }
  // Diff-state (#117): a staged plan renders its change into this same table in
  // place — no separate Preview view. Staged rows show the new values (dirty)
  // and the sel column becomes the per-row apply scope; other rows recede.
  if (diffByPath) {
    fillDiffRow(tr, track);
    placeLeadingCells(tr);
    return tr;
  }
  if (isPlayingPath(track.path)) tr.classList.add("playing");
  // Checkbox + row highlight both reflect the `selection` set (source of truth),
  // so re-rendering never changes what's selected.
  const isSel = selection.has(track.path);
  if (isSel) tr.classList.add("selected");
  tr.innerHTML = `
      <td class="sel"><input type="checkbox" ${isSel ? "checked" : ""} data-path="${escapeHtml(track.path)}" /></td>
      <td class="file" title="${escapeHtml(track.path)}">${escapeHtml(fileName(track.path))}</td>`;
  for (const field of visibleColumns) {
    if (field === "file") continue; // rendered above; placeLeadingCells puts any column ahead of it
    // A mask column (#150): computed, so read-only like Position — and it shows
    // what is on disk, since the backend renders it from the file.
    const custom = customColumnOf(field);
    if (custom) {
      const td = document.createElement("td");
      td.className = `position-cell align-${custom.align}`;
      td.textContent = customColumnValue(field, track.path);
      tr.appendChild(td);
      continue;
    }
    // A derived column (#106 Position, #172 Length): read-only, so it isn't
    // editable and carries no dirty state.
    const derived = virtualCellText(track, field, pending);
    if (derived !== null) {
      const td = document.createElement("td");
      td.className = "position-cell";
      td.textContent = derived;
      if (field === "cover") paintCoverCell(td, track);
      if (field === LYRICS_COLUMN) paintLyricsCell(td, track, pending);
      tr.appendChild(td);
      continue;
    }
    // A number/total column (#972) shows the two fields as one value, pending
    // edits to either laid over the file's.
    const pair = pairFieldsOf(field);
    const original = pair ? pairCellText(track, field, null) : tag(track, field);
    const edited = pair ? pair.some((part) => pending && pending.has(part)) : pending && pending.has(field);
    const value = pair ? pairCellText(track, field, pending) : edited ? pending.get(field) : original;
    const td = document.createElement("td");
    // A locked column keeps its cell shape and its dirty/error states, and
    // simply refuses to be edited (#48). Still marked `editable` so the diff and
    // the column machinery treat it like any other tag column — what `locked`
    // takes away is the double-click.
    td.className = "editable" + (pair ? " pair-cell" : "") + (columnFieldLocked(field) ? " locked" : "");
    // Not editable until double-clicked (single click selects the row).
    // The "double-click to edit" hint is a self-managed tooltip (see cellTip
    // below), not a native title — same-text neighbours made the OS bubble
    // linger over the wrong cell.
    td.contentEditable = "false";
    td.spellcheck = false;
    td.dataset.path = track.path;
    td.dataset.field = field;
    td.dataset.original = original;
    td.textContent = value;
    if (edited && value !== original) td.classList.add("dirty");
    tr.appendChild(td);
  }
  placeLeadingCells(tr);
  return tr;
}

// One row of the in-table diff (#117). A staged row shows the plan's new values
// (dirty/error cells) and its sel checkbox is the per-row apply tick tracked in
// `applySelection`; an untouched row shows current values, inert. Reuses
// diffCell()/diffDir() from the old preview-table renderer.
function fillDiffRow(tr, track) {
  const change = diffByPath.get(track.path);
  const pending = edits.get(track.path);
  if (!change) {
    // Untouched row: current values, no apply tick, no editing/selection.
    tr.classList.add("untouched");
    tr.innerHTML =
      `<td class="sel"><input type="checkbox" disabled title="${escapeHtml(msg("app.notPartOfChange"))}" /></td>` +
      `<td class="file" title="${escapeHtml(track.path)}">${escapeHtml(fileName(track.path))}</td>`;
    for (const field of visibleColumns) {
      if (field === "file") continue;
      const td = document.createElement("td");
      const derived = virtualCellText(track, field, pending);
      if (derived !== null) {
        td.className = "position-cell";
        td.textContent = derived;
        if (field === "cover") paintCoverCell(td, track);
        if (field === LYRICS_COLUMN) paintLyricsCell(td, track, pending);
      } else if (pairFieldsOf(field)) {
        td.className = "pair-cell";
        td.textContent = pairCellText(track, field, null);
      } else {
        td.textContent = tag(track, field);
      }
      tr.appendChild(td);
    }
    for (const field of diffColumns) {
      const td = document.createElement("td");
      td.textContent = tag(track, field);
      tr.appendChild(td);
    }
    return;
  }
  tr.classList.add("staged");
  const ticked = applySelection.has(track.path);
  tr.innerHTML =
    `<td class="sel"><input type="checkbox" class="apply-tick" ${ticked ? "checked" : ""} data-path="${escapeHtml(track.path)}" title="${escapeHtml(msg("app.includeInApply"))}" /></td>` +
    diffFileCellHtml(change, track);
  for (const field of visibleColumns) {
    if (field === "file") continue;
    // A change to the lyrics shows in their column (#1035).
    if (field === LYRICS_COLUMN) {
      tr.appendChild(diffTd(change, LYRICS_FIELD, track));
      continue;
    }
    const derived = virtualCellText(track, field, pending);
    if (derived !== null) {
      const td = document.createElement("td");
      td.className = "position-cell";
      td.textContent = derived;
      if (field === "cover") paintCoverCell(td, track);
      tr.appendChild(td);
      continue;
    }
    // A changed visible field shows the new value (dirty/error); an unchanged one
    // shows the current value. A changed field without a column gets a
    // temporary one below (#831).
    tr.appendChild(diffTd(change, field, track));
  }
  for (const field of diffColumns) tr.appendChild(diffTd(change, field, track));
}

function diffTd(change, field, track) {
  const cell = diffCell(change, field, track);
  const td = document.createElement("td");
  td.className = cell.cls;
  // A value of several lines is cut to its first one, and the tooltip holds the
  // new text whole (#1035).
  td.textContent = firstLine(cell.text);
  // Two texts of several lines in one tooltip are hard to tell apart, so the
  // old one is cut to its first line then.
  const severalLines = (value) => /[\r\n]/.test(value || "");
  const both = cell.cls === "dirty" && severalLines(cell.text) && severalLines(cell.old);
  const note = both ? msg("app.was", { old: firstLine(cell.old) }) : cell.title;
  const title = stagedTitle(cell.text, note, field === LYRICS_FIELD);
  if (title) td.title = title;
  if (cell.old) {
    const old = document.createElement("span");
    old.className = "cell-old";
    old.textContent = firstLine(cell.old);
    td.appendChild(old);
  }
  return td;
}

// The File cell for a staged row: on a rename/move it shows the new name, the
// new relative folder beneath it (on a reorganize, #37), and the struck old name
// revealed under "Show old values". A non-rename change keeps the plain name.
function diffFileCellHtml(change, track) {
  if (!change.rename_to) {
    return `<td class="file" title="${escapeHtml(track.path)}">${escapeHtml(fileName(track.path))}</td>`;
  }
  const moved = diffDir(change.rename_to) !== diffDir(change.path);
  // Grouped by destination (#385), the header above already names the folder.
  const pathLine = moved && !destGrouping
    ? `<span class="fpath">${ico("corner")}${escapeHtml(diffDir(change.rename_to))}/</span>`
    : "";
  // Sidecars travelling with this rename/move (#58): a count badge, each pair
  // named in the tooltip so the plan is honest about what else will move.
  // Only the track's own: folder leftovers ride on one of a folder's changes
  // but belong to the folder, and the destination header counts them (#403).
  const own = (change.sidecar_renames || []).filter(
    ([from]) => !(change.folder_extras || []).includes(from),
  );
  const sc = own.length ? own : null;
  const scBadge = sc
    ? `<span class="fsidecars" title="${escapeHtml(
        sc.map(([from, to]) => `${fileName(from)}  →  ${fileName(to)}`).join("\n")
      )}">+${sc.length} sidecar${sc.length === 1 ? "" : "s"}</span>`
    : "";
  return (
    `<td class="file dirty" title="${escapeHtml(change.path)}  →  ${escapeHtml(change.rename_to)}">` +
    `<span class="fcell"><span class="fname">${escapeHtml(fileName(change.rename_to))}</span>${pathLine}${scBadge}` +
    `<span class="cell-old">${escapeHtml(fileName(change.path))}</span></span></td>`
  );
}

// A collapsible group header row spanning the table width.
function buildGroupHeader(key, count) {
  const collapsed = collapsedGroups.has(key);
  const tr = document.createElement("tr");
  tr.className = "group-head" + (collapsed ? " collapsed" : "");
  tr.dataset.group = key;
  const dest = destGroups.get(key);
  if (dest || key === UNCHANGED_GROUP_KEY) {
    // A destination group (#385): where these files land, whether that folder
    // is new, and how many land there — the question a rename/move preview is
    // actually asked.
    tr.classList.add("dest");
    const label = dest
      ? `<span class="group-arrow">→</span><span class="group-label" title="${escapeHtml(dest.dir)}">${escapeHtml(dest.label)}</span>` +
        (dest.createsFolder ? `<span class="group-new">${escapeHtml(msg("diff.newFolder"))}</span>` : "")
      : `<span class="group-label unchanged">${escapeHtml(msg("diff.unchangedGroup"))}</span>`;
    // What else comes along from the source folder (#403): the rip log, loose
    // art, a Scans subfolder — named in the tooltip, below the destination.
    const extras = dest && dest.extras.length
      ? ` <span class="group-extras muted" title="${escapeHtml(
          dest.extras.map((to) => (to.startsWith(dest.dir) ? to.slice(dest.dir.length + 1) : to)).join("\n"),
        )}">+ ${escapeHtml(tn("unit.folderFile", dest.extras.length))}</span>`
      : "";
    tr.innerHTML = `<td class="group-cell" colspan="${2 + visibleColumns.length + diffColumns.length}">
      <span class="group-caret">${collapsed ? ico("chevron-right") : ico("caret-down")}</span>
      ${label}
      <span class="group-count muted">· ${escapeHtml(tn("unit.file", count))}${extras}</span>
    </td>`;
    return tr;
  }
  tr.innerHTML = `<td class="group-cell" colspan="${2 + visibleColumns.length + diffColumns.length}">
      <span class="group-caret">${collapsed ? ico("chevron-right") : ico("caret-down")}</span>
      <span class="group-label">${escapeHtml(groupLabel(key))}</span>
      <span class="group-count muted">· ${tn("unit.file", count)}</span>
    </td>`;
  return tr;
}

// ---- the windowed table (#189) ----
// The table used to keep one DOM row per file, so a library of a few thousand
// paid for rows nobody could see: every render, every restyle, and every walk
// over the rows was priced against the library rather than against the window.
//
// What the table shows is now a MODEL — an ordered list of group headers and
// tracks — of which only the slice the viewport covers is built as rows, held in
// place by a spacer row above and below. Everything that used to read the rows
// (select-all, ranges, group selection, keyboard navigation, the group toggle)
// reads the model; everything that paints rows works on the rendered slice.
//
// The rule to keep: the DOM is a view of the model, never the source of truth
// for what the table contains. `selection` was already a set for exactly this
// reason (#20) — this extends the same discipline to order, grouping and counts.

// The rendered list: group headers plus the tracks of expanded groups, in order.
let viewItems = [];
// Selectable paths in visual order, INCLUDING files inside collapsed groups —
// collapsing a folder hides its rows, it doesn't take its files out of scope
// (select-all and Shift-ranges covered them when they were hidden rows too).
let viewPaths = [];
let viewPathIndex = new Map(); // path -> index in viewPaths
// The paths the keyboard walks: what is actually on screen, so ↑/↓ skip a
// collapsed folder rather than stepping through it invisibly.
let navPaths = [];
let navPathIndex = new Map();
let groupPaths = new Map(); // group key -> its paths, in order
let viewGroups = []; // group keys in order
// A staged rename/move that sends files to another folder is grouped by where
// they land (#385), not by where they sit: `destGrouping` says the model is in
// that shape, `destGroups` describes each destination group by its key.
const DEST_GROUP_PREFIX = "\u0000dest:";
const UNCHANGED_GROUP_KEY = "\u0000unchanged";
let destGrouping = false;
let destGroups = new Map(); // key -> { dir, label, createsFolder }
let itemIndexByPath = new Map(); // path -> index in viewItems (rendered items only)
// Per-item height in px once measured; null until then, when the per-kind
// estimate stands in. Rows are uniform in practice, but a staged rename is two
// lines tall, so heights are learned rather than assumed.
let itemHeights = [];
let itemTops = []; // prefix sums, itemTops[i] = top of item i (length n + 1)
let rowHeightEstimate = 18;
let groupHeightEstimate = 22;
// The sticky header's height, re-read once per model rebuild: it sits inside the
// scroller, so the furthest the list can be scrolled counts it too.
let headHeight = 0;
// The rows currently in the DOM, by path — the replacement for querying the
// table, and the set every painter iterates.
let renderedRows = new Map();
let renderedFirst = 0;
let renderedLast = -1;
// Rows built above and below the viewport, so a small scroll shows real rows
// rather than a gap waiting to be filled.
const OVERSCAN_ROWS = 10;

function itemHeightAt(i) {
  const measured = itemHeights[i];
  if (measured != null) return measured;
  return viewItems[i].kind === "group" ? groupHeightEstimate : rowHeightEstimate;
}

function recomputeItemTops() {
  itemTops = new Array(viewItems.length + 1);
  let top = 0;
  for (let i = 0; i < viewItems.length; i++) {
    itemTops[i] = top;
    top += itemHeightAt(i);
  }
  itemTops[viewItems.length] = top;
}

// First item at or after `offset` px, by binary search over the prefix sums.
function itemIndexAt(offset) {
  let lo = 0;
  let hi = viewItems.length - 1;
  let found = viewItems.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (itemTops[mid + 1] > offset) {
      found = mid;
      hi = mid - 1;
    } else {
      lo = mid + 1;
    }
  }
  return Math.max(0, found);
}

// The header text for each destination group (#385): the folder below the one
// the mask was rendered under. Renamed in place, that's just the new subfolder;
// sent elsewhere, it leads with the destination's own name — "Tagged/ › Album/".
// Two in-place groups that would read the same (the same subfolder made in two
// different albums) lead with their album's name too, so none is ambiguous.
function labelDestGroups() {
  const sepOf = (p) => (p.includes("\\") && !p.includes("/") ? "\\" : "/");
  const rel = (info) => {
    const root = (info.root || "").replace(/[\\/]+$/, "");
    if (!root || !(info.dir === root || info.dir.startsWith(root + sepOf(info.dir)))) return null;
    return info.dir.slice(root.length + 1).replace(/\\/g, "/");
  };
  const short = new Map();
  for (const [key, info] of destGroups) {
    const r = rel(info);
    if (r === null) short.set(key, `${folderGroupLabel(info.dir)}/`);
    else if (info.inPlace && r) short.set(key, `${r}/`);
    else short.set(key, null);
  }
  const counts = new Map();
  for (const label of short.values()) if (label) counts.set(label, (counts.get(label) || 0) + 1);
  for (const [key, info] of destGroups) {
    const label = short.get(key);
    if (label && (counts.get(label) === 1 || rel(info) === null)) {
      info.label = label;
    } else {
      const r = rel(info);
      const rootLeaf = fileName((info.root || "").replace(/[\\/]+$/, ""));
      info.label = r ? `${rootLeaf}/ › ${r}/` : `${rootLeaf}/`;
    }
  }
}

// Rebuild the model from the track list, the filter, the grouping and the staged
// plan. No DOM work at all — the window render is what touches the table.
function buildViewModel() {
  // A staged change always stays visible so the whole plan can be reviewed and
  // scoped, even if the current filter would otherwise hide it (#117).
  const visible = tracks.filter((t) => (diffByPath && diffByPath.has(t.path)) || matchesFilter(t));
  viewItems = [];
  viewPaths = [];
  navPaths = [];
  groupPaths = new Map();
  viewGroups = [];
  const pushTrack = (track, groupKey, shown) => {
    if (shown) viewItems.push({ kind: "track", track, groupKey });
    if (track.unreadable) return; // inert: never selectable, never navigable
    viewPaths.push(track.path);
    if (shown) navPaths.push(track.path);
  };
  destGrouping = Boolean(
    diffByPath &&
      [...diffByPath.values()].some((c) => c.rename_to && diffDir(c.rename_to) !== diffDir(c.path)),
  );
  destGroups = new Map();
  if (destGrouping) {
    // Destinations first, in first-appearance order; whatever the plan leaves
    // where it is follows in one "staying where they are" group.
    const destOrder = [];
    const restOrder = [];
    const byKey = new Map();
    for (const track of visible) {
      const change = diffByPath.get(track.path);
      let key;
      if (change && change.rename_to) {
        const dir = diffDir(change.rename_to);
        key = DEST_GROUP_PREFIX + dir;
        if (!destGroups.has(key)) {
          destGroups.set(key, { dir, root: change.rename_root || null, inPlace: true, createsFolder: false, extras: [] });
          destOrder.push(key);
        }
        const info = destGroups.get(key);
        if (change.creates_folder) info.createsFolder = true;
        // The folder's leftovers travelling here (#403), as their target paths.
        for (const [from, to] of change.sidecar_renames || []) {
          if ((change.folder_extras || []).includes(from)) info.extras.push(to);
        }
        if (!info.root || diffDir(change.path) !== info.root.replace(/[\\/]+$/, "")) info.inPlace = false;
      } else {
        // One group, whatever the grouping: its folder or artist would only
        // compete with the destinations for the question the preview asks.
        key = UNCHANGED_GROUP_KEY;
        if (!byKey.has(key)) restOrder.push(key);
      }
      if (!byKey.has(key)) byKey.set(key, []);
      byKey.get(key).push(track);
    }
    labelDestGroups();
    for (const key of [...destOrder, ...restOrder]) {
      viewGroups.push(key);
      viewItems.push({ kind: "group", key, count: byKey.get(key).length });
      const shown = !collapsedGroups.has(key);
      const paths = [];
      for (const track of byKey.get(key)) {
        pushTrack(track, key, shown);
        if (!track.unreadable) paths.push(track.path);
      }
      groupPaths.set(key, paths);
    }
  } else if (groupBy) {
    // Grouping never reorders the underlying files. The order of the groups is
    // shared with the operations on the selection (#1059).
    // A value written in place moves its row now (`refreshTrackInPlace`).
    if (writtenInPlace) forgetGroups();
    writtenInPlace = false;
    const byKey = new Map();
    for (const track of visible) {
      const key = groupKey(track);
      if (!byKey.has(key)) byKey.set(key, []);
      byKey.get(key).push(track);
    }
    // Group order (#196): with a column sort active, first appearance means "the
    // folder whose first file sorts first", which reads as random. So the
    // folders take their own order, in the sort's direction. With nothing
    // sorted, first appearance is the scan order — what opening a folder implies.
    // It counts over the whole list, so a filter does not move the groups.
    const order = shownGroups(visible);
    for (const key of order) {
      viewGroups.push(key);
      viewItems.push({ kind: "group", key, count: byKey.get(key).length });
      const shown = !collapsedGroups.has(key);
      const paths = [];
      for (const track of byKey.get(key)) {
        pushTrack(track, key, shown);
        if (!track.unreadable) paths.push(track.path);
      }
      groupPaths.set(key, paths);
    }
  } else {
    for (const track of visible) pushTrack(track, null, true);
  }
  viewPathIndex = new Map(viewPaths.map((p, i) => [p, i]));
  navPathIndex = new Map(navPaths.map((p, i) => [p, i]));
  itemIndexByPath = new Map();
  // Zebra rows (#915): every second row of a group, counted from its
  // heading, so the stripes stay put while the window scrolls.
  let stripe = 0;
  viewItems.forEach((item, i) => {
    if (item.kind === "group") stripe = 0;
    if (item.kind === "track") {
      itemIndexByPath.set(item.track.path, i);
      item.even = stripe % 2 === 1;
      stripe += 1;
    }
  });
  itemHeights = new Array(viewItems.length).fill(null);
  recomputeItemTops();
}

// A spacer stands in for the rows outside the window, so the table is as tall as
// the whole list and the scrollbar means what it says.
function spacerRow(height) {
  const tr = document.createElement("tr");
  tr.className = "spacer";
  tr.setAttribute("aria-hidden", "true");
  const td = document.createElement("td");
  td.colSpan = 2 + visibleColumns.length + diffColumns.length;
  td.style.height = `${Math.max(0, Math.round(height))}px`;
  tr.appendChild(td);
  return tr;
}

function setSpacerHeights() {
  const top = tracksBody.firstElementChild;
  const bottom = tracksBody.lastElementChild;
  if (top && top.classList.contains("spacer")) {
    top.firstElementChild.style.height = `${Math.max(0, Math.round(itemTops[renderedFirst] || 0))}px`;
  }
  if (bottom && bottom.classList.contains("spacer")) {
    const below = itemTops[viewItems.length] - itemTops[Math.min(renderedLast + 1, viewItems.length)];
    bottom.firstElementChild.style.height = `${Math.max(0, Math.round(below))}px`;
  }
}

// Learn the real heights of the rows just built. A row that turns out taller
// than its estimate (a staged rename is two lines) moves everything below it, so
// the scroll offset is corrected by however much the rows ABOVE the window
// changed — the first rendered row then stays exactly where the eye left it.
function measureRenderedRows() {
  // Reading a height forces the browser to lay the table out, so ask only when
  // the window holds a row whose height is still a guess. Scrolling back over
  // ground already covered costs nothing.
  let unmeasured = false;
  for (let i = renderedFirst; i <= renderedLast; i++) {
    if (itemHeights[i] == null) {
      unmeasured = true;
      break;
    }
  }
  if (!unmeasured) return;
  let changed = false;
  let index = renderedFirst;
  for (const tr of tracksBody.children) {
    if (tr.classList.contains("spacer")) continue;
    const height = tr.offsetHeight;
    if (!height) continue;
    const item = viewItems[index];
    if (item) {
      if (item.kind === "group") groupHeightEstimate = height;
      else rowHeightEstimate = height;
      if (itemHeights[index] !== height) {
        itemHeights[index] = height;
        changed = true;
      }
    }
    index += 1;
  }
  if (!changed) return;
  const before = itemTops[renderedFirst];
  recomputeItemTops();
  const shift = itemTops[renderedFirst] - before;
  if (shift) tableWrap.scrollTop += shift;
  setSpacerHeights();
}

// One row of the model, ready to insert.
function buildItemRow(i) {
  const item = viewItems[i];
  if (item.kind === "group") return buildGroupHeader(item.key, item.count);
  const tr = buildTrackRow(item.track, item.groupKey);
  if (item.even) tr.classList.add("even");
  tr.tabIndex = item.track.path === activeRowPath ? 0 : -1;
  renderedRows.set(item.track.path, tr);
  return tr;
}

function dropRow(tr) {
  if (tr.dataset.path) renderedRows.delete(tr.dataset.path);
  tr.remove();
}

// Build the rows the viewport covers (plus the overscan). Cheap enough to run on
// every scroll event: it is bounded by the window, not by the library — and a
// scroll that moves the window by a row or two only builds those rows, because
// an overlapping window is trimmed and extended rather than rebuilt.
function renderWindow({ force = false } = {}) {
  // Before the table is shown for the first time it has no height yet; a nominal
  // one keeps the first render from being a single row.
  const viewportHeight = tableWrap.clientHeight || 600;
  // A rebuilt model can leave the scroller past the end of what is now a much
  // shorter list — a filter narrowing to a handful, a collapse-all. The browser
  // will clamp the offset when it next lays the table out, so clamp it here
  // first: cutting the window for a position that is about to be corrected
  // leaves the rows built somewhere the eye isn't.
  const maxTop = Math.max(0, headHeight + itemTops[viewItems.length] - viewportHeight);
  if (tableWrap.scrollTop > maxTop) tableWrap.scrollTop = maxTop;
  const viewportTop = tableWrap.scrollTop;
  const first = Math.max(0, itemIndexAt(viewportTop) - OVERSCAN_ROWS);
  const last = Math.min(viewItems.length - 1, itemIndexAt(viewportTop + viewportHeight) + OVERSCAN_ROWS);
  if (!force && first === renderedFirst && last === renderedLast) return;
  const rowCount = renderedLast - renderedFirst + 1;
  const intact = rowCount > 0 && tracksBody.children.length === rowCount + 2;
  const overlaps = intact && first <= renderedLast && last >= renderedFirst;
  if (!force && overlaps) {
    const topSpacer = tracksBody.firstElementChild;
    const bottomSpacer = tracksBody.lastElementChild;
    while (renderedFirst < first) {
      dropRow(topSpacer.nextElementSibling);
      renderedFirst += 1;
    }
    while (renderedLast > last) {
      dropRow(bottomSpacer.previousElementSibling);
      renderedLast -= 1;
    }
    while (renderedFirst > first) {
      renderedFirst -= 1;
      topSpacer.after(buildItemRow(renderedFirst));
    }
    while (renderedLast < last) {
      renderedLast += 1;
      bottomSpacer.before(buildItemRow(renderedLast));
    }
    setSpacerHeights();
    measureRenderedRows();
    return;
  }
  renderedFirst = first;
  renderedLast = last;
  renderedRows = new Map();
  const frag = document.createDocumentFragment();
  frag.appendChild(spacerRow(itemTops[first] || 0));
  for (let i = first; i <= last; i++) frag.appendChild(buildItemRow(i));
  frag.appendChild(spacerRow(itemTops[viewItems.length] - itemTops[Math.min(last + 1, viewItems.length)]));
  tracksBody.replaceChildren(frag);
  // The rows were built from the current selection, so that is what the DOM
  // shows (#184: the painter only touches rows whose state moved).
  paintedSelection = new Set(selection);
  measureRenderedRows();
}

// The row for a path, when it is on screen. Off-window paths have no row — that
// is the point — so every caller has to tolerate `undefined`.
function renderedRow(path) {
  return renderedRows.get(path);
}

// Fit-to-content (#151) against a windowed table. Measuring what is rendered
// would fit a column to whatever happens to be on screen, and the widest value
// is usually elsewhere — so the measurer borrows a few real rows per column,
// the longest values in the list, and the browser lays those out for real.
// Collapsed folders are excluded for the same reason they were when their rows
// were `display: none`: a hidden value never set a column's width.
const MEASURE_CANDIDATES = 3;

function mountMeasureRows(keys) {
  const wanted = new Map();
  for (const key of keys) {
    // Longest first, by character count — a stand-in for width good enough to
    // pick the handful of candidates the browser then measures properly.
    const best = [];
    for (const item of viewItems) {
      if (item.kind !== "track") continue;
      const value = fieldValue(item.track, key);
      const length = (key === LYRICS_COLUMN ? firstLine(value) : value).length;
      if (best.length < MEASURE_CANDIDATES) {
        best.push({ length, item });
        best.sort((a, b) => a.length - b.length);
      } else if (length > best[0].length) {
        best[0] = { length, item };
        best.sort((a, b) => a.length - b.length);
      }
    }
    for (const { item } of best) wanted.set(item.track.path, item);
  }
  const borrowed = [];
  for (const [path, item] of wanted) {
    if (renderedRows.has(path)) continue; // already in the table, already measured
    const tr = buildTrackRow(item.track, item.groupKey);
    tracksBody.appendChild(tr);
    borrowed.push(tr);
  }
  return () => borrowed.forEach((tr) => tr.remove());
}

tableWrap.addEventListener("scroll", () => renderWindow(), { passive: true });
// The window is a function of the viewport, so anything that resizes it — the
// OS window, the mode-panel splitter, showing the table for the first time —
// has to re-cut it.
new ResizeObserver(() => renderWindow({ force: true })).observe(tableWrap);

function renderTracks() {
  updateSortIndicators();
  tracksEmpty.hidden = tracks.length > 0;
  headHeight = el("tracks").tHead?.offsetHeight || headHeight;
  buildViewModel();
  renderWindow({ force: true });

  // The group toggle only makes sense while grouped (#32).
  el("toggle-groups").hidden = !groupBy;
  syncGroupToggle();

  // While diffing the sel column is the apply scope, not the selection, so the
  // selection UI must not repaint the checkboxes — refresh the action bar instead.
  if (diffByPath) updateDiffBar();
  else syncSelectionUI();
  refreshRoving();
  // Sticky autofit (#151): re-fit only when what the cells show has actually
  // changed — this runs on every paint, including a plain row click.
  maybeAutofit();
}

// Selection count in the status bar ("N/M selected"). Uses the checked-row
// count directly; total size/duration are deferred (#27 notes → their own issue).
// The status bar is the single home for the table's counts (#126): the total
// file count (or `visible/total` when a filter is active, replacing the old
// `Files (N)` toolbar label) plus the selection count.
function updateStatus() {
  syncSelectionBar();
  const total = tracks.length;
  if (!total) {
    statusSel.textContent = "";
    return;
  }
  const selected = selectedPaths().length;
  // DEDUPLICATOR hides the table (#980): its scan covers the whole library, so
  // the footer counts the library and says nothing of a filter or a selection
  // the user cannot see there.
  const dedup = inDeduplicator();
  const filtering = !dedup && (filterText || activeHealthLabel());
  const files = filtering
    ? `${tracks.filter(matchesFilter).length}/${tn("unit.file", total)}`
    : tn("unit.file", total);
  // The active check names itself in the filter field's chip (#559).
  // While a preview is staged, the rows outside it recede and the selection
  // alone reads as wrong (#777): the count the action bar applies goes beside it.
  const staged = diffByPath ? ` · ${applySelection.size} ${msg("diff.toApply")}` : "";
  // A stopped open (#931): "N files of M", and the button that reads the rest.
  const partial = partialOf > total;
  statusSel.textContent = partial ? msg("status.partialOf", { files, total: partialOf }) : files;
  if (partial) {
    const readRest = document.createElement("button");
    readRest.type = "button";
    readRest.className = "text-btn status-read-rest";
    readRest.textContent = msg("status.readRest");
    readRest.title = msg("status.readRestTitle");
    readRest.disabled = !!diffByPath;
    readRest.addEventListener("click", refreshLibrary);
    statusSel.append(" · ", readRest);
  }
  if (dedup) return;
  // With files selected and nothing staged the footer is the selection bar
  // (#936): the selected count reads stronger than the idle count beside it.
  if (selected && !diffByPath) {
    const strong = document.createElement("b");
    strong.className = "status-selected";
    strong.textContent = tn("count.selected", selected);
    statusSel.append(" · ", strong);
  } else {
    statusSel.append(` · ${tn("count.selected", selected)}${staged}`);
  }
  // A filter hides rows without deselecting them (#809): selected files out of
  // sight still take part in the next action, so the bar counts them.
  const hidden = filtering && selected ? tracks.filter((track) => selection.has(track.path) && !matchesFilter(track)).length : 0;
  if (hidden) {
    const note = document.createElement("span");
    note.className = "status-hidden";
    note.textContent = ` · ${tn("count.hiddenByFilter", hidden)}`;
    note.title = msg("status.hiddenByFilterTitle");
    statusSel.append(note);
  }
}

// ---- the selection bar (#936) ----
// The panel button the bar offers: the main button of the job on screen. It is
// looked up rather than copied, so the bar always does what that button does,
// under its own label. DEDUPLICATOR scans the library, not the selection, and
// sub-tabs with no main button (ONLINE searches from its own field) offer none.
function selectionPrimary() {
  if (inDeduplicator()) return null;
  const panel = document.querySelector(".mode-panel:not([hidden])");
  if (!panel) return null;
  return [...panel.querySelectorAll("button.primary")].find((b) => !b.closest("[hidden]")) || null;
}

// DEDUPLICATOR replaces the file table with its own results (#118), and the
// TAGGER selection stays behind it, kept for the return. Nothing may act on
// that selection while it is out of sight (#980): the selection bar, the row
// menu it opens, Delete, Select all and Esc's discard all check this.
function inDeduplicator() {
  return currentMode === "deduplicator";
}

function syncSelectionBar() {
  const bar = el("sel-actions");
  const on = tracks.length > 0 && selection.size > 0 && !diffByPath && !inDeduplicator();
  bar.hidden = !on;
  if (!on) return;
  const target = selectionPrimary();
  const button = el("sel-primary");
  button.hidden = !target;
  if (!target) return;
  button.replaceChildren(...[...target.childNodes].map((node) => node.cloneNode(true)));
  button.disabled = target.disabled;
  button.title = target.title || target.textContent.trim();
}

el("sel-primary").addEventListener("click", () => {
  const target = selectionPrimary();
  if (target && !target.disabled) target.click();
});
el("sel-more").addEventListener("click", (e) => {
  const paths = selectedPaths();
  if (!paths.length || diffByPath || inDeduplicator()) return;
  // Play plays the row the keyboard is on when it is selected, else the first
  // selected file in table order.
  const path = selection.has(activeRowPath) ? activeRowPath : paths[0];
  const track = trackAt(path);
  showFileCtx(0, 0, null, null, {
    path,
    unreadable: !!(track && track.unreadable),
    above: e.currentTarget.getBoundingClientRect(),
  });
});
// Letting go of the selection, as a plain click below the rows does (#346).
el("sel-clear").addEventListener("click", () => {
  if (!selection.size) return;
  selection.clear();
  selAnchor = null;
  syncSelectionUI();
});

function resetEdits() {
  edits.clear();
}

// Move pending edits from old paths to new paths after a rename is applied, so
// tag edits survive a rename instead of being orphaned by the path change.
// The selection after files moved (#842): a renamed file stays selected under
// its new path, a path no longer listed leaves the selection, and an emptied
// selection falls back to the first readable track, the rule opening a folder
// follows. Rebuilt in one pass, so two files that swap names swap correctly.
function carrySelection(renamed = new Map()) {
  const present = new Set(tracks.map((track) => track.path));
  const carried = [...selection]
    .map((path) => renamed.get(path) ?? path)
    .filter((path) => present.has(path));
  selection.clear();
  for (const path of carried) selection.add(path);
  if (selection.size === 0) {
    const firstReadable = tracks.find((track) => !track.unreadable);
    if (firstReadable) selection.add(firstReadable.path);
  }
}

function remapEditsAfterRename(plan) {
  for (const change of plan.changes) {
    if (change.rename_to && edits.has(change.path)) {
      edits.set(change.rename_to, edits.get(change.path));
      edits.delete(change.path);
    }
  }
}

function onCellEdit(td) {
  if (pairFieldsOf(td.dataset.field)) {
    onPairCellEdit(td);
    return;
  }
  const { path, field, original } = td.dataset;
  const value = td.textContent.trim();
  const unstage = () => {
    if (edits.has(path)) {
      edits.get(path).delete(field);
      if (edits.get(path).size === 0) edits.delete(path);
    }
  };
  // Typed fields (year / track / disc / bpm) are validated with the same rule
  // the EDITOR form and the backend use. An invalid value lights up the cell's
  // error state and is never staged, so an apply can't try to write it (#76).
  if (!validateFieldValue(field, value).ok) {
    td.classList.add("error");
    td.classList.remove("dirty");
    unstage();
    return;
  }
  td.classList.remove("error");
  if (value === original) {
    td.classList.remove("dirty");
    unstage();
  } else {
    td.classList.add("dirty");
    if (!edits.has(path)) edits.set(path, new Map());
    edits.get(path).set(field, value);
  }
}

// A number/total cell being typed in (#972): the parts the text states are
// staged against the file's values, each checked as its own cell would be.
// Text either field refuses lights up the cell and stages nothing.
function onPairCellEdit(td) {
  const { path, field } = td.dataset;
  const [number, total] = pairFieldsOf(field);
  const track = trackAt(path);
  const unstage = (key) => {
    if (!edits.has(path)) return;
    edits.get(path).delete(key);
    if (edits.get(path).size === 0) edits.delete(path);
  };
  const parts = pairEdits(field, td.textContent, pairPartValid);
  if (!parts || !track) {
    td.classList.add("error");
    td.classList.remove("dirty");
    unstage(number);
    unstage(total);
    return;
  }
  td.classList.remove("error");
  const stated = new Map(parts);
  for (const key of [number, total]) {
    if (!stated.has(key) || stated.get(key) === tag(track, key)) {
      unstage(key);
      continue;
    }
    if (!edits.has(path)) edits.set(path, new Map());
    edits.get(path).set(key, stated.get(key));
  }
  const pending = edits.get(path);
  td.classList.toggle("dirty", [number, total].some((key) => pending && pending.has(key)));
}

// ---- writing a cell edit (#507) ----
// A cell is written the moment it is committed — Enter, or leaving it — as one
// batch of its own in the undo journal, so the undo arrow and ⌘Z take it back
// like anything else. There is no preview: the new value is what was just
// typed, already on screen, and staging it behind Preview edits + Apply was two
// clicks to confirm what nobody needed shown. The panels that change many files
// at once (EDITOR, imports, GENERATOR) keep theirs.
//
// One write at a time: committing a cell and moving straight on to the next
// queues the second behind the first, and both wait out an apply or an undo
// already running.
let cellWrites = Promise.resolve();
// What is already queued, by file and field: Enter both blurs the cell and asks
// for the write itself, and only one of the two should reach the backend.
const queuedCellWrites = new Map();

function commitCellEdit(td) {
  const { path, field, original } = td.dataset;
  // A value that failed validation was never staged; the cell goes back to what
  // the file says and the reason is shown, rather than leaving text on screen
  // that is not in the file.
  if (td.classList.contains("error")) {
    // A number/total cell (#972) takes numbers on either side of its slash.
    const { hint } = pairFieldsOf(field)
      ? { hint: msg("editor.hintNumbers") }
      : validateFieldValue(field, td.textContent.trim());
    td.textContent = original;
    td.classList.remove("error");
    if (hint) toast(hint, true);
    return;
  }
  // A number/total cell (#972) writes whichever of its two fields it changed,
  // as one batch.
  const fields = pairFieldsOf(field) || [field];
  const pending = edits.get(path);
  const changes = fields.filter((key) => pending && pending.has(key)).map((key) => ({ field: key, value: pending.get(key) }));
  if (!changes.length) return; // nothing changed
  const value = changes.map((change) => `${change.field}=${change.value}`).join("\u0000");
  const key = `${path}\u0000${field}`;
  if (queuedCellWrites.get(key) === value) return;
  queuedCellWrites.set(key, value);
  cellWrites = cellWrites.then(async () => {
    await writeCellEdit(path, changes);
    if (queuedCellWrites.get(key) === value) queuedCellWrites.delete(key);
  });
}

async function writeCellEdit(path, changes) {
  while (applying || undoing) await new Promise((resolve) => setTimeout(resolve, 50));
  // Taken off the pending set whatever happens next: written, refused, or
  // failed, the cell then shows what the file says.
  const pending = edits.get(path);
  for (const { field, value } of changes) {
    if (pending?.get(field) === value) pending.delete(field);
  }
  if (pending && pending.size === 0) edits.delete(path);
  applying = true;
  try {
    const plan = await invoke("preview_tag_edits", {
      edits: changes.map(({ field, value }) => ({ path, field, value })),
      cover: null,
    });
    if (plan.changes.length > 0) {
      await invoke("apply_plan", { plan });
      await refreshHistory();
    }
    const note = cellWriteNote(changes, plan);
    if (note) toast(note.text, note.problem);
  } catch (e) {
    toast(String(e), true);
  } finally {
    applying = false;
  }
  await refreshTrackInPlace(path);
}

// What a cell write did other than what was typed (#973). A cell has no
// preview to show it, so it is said in a toast: a value the file cannot hold,
// which the backend flags and the apply skips, and a total cleared with its
// number on a tag that keeps the two as one value (#700).
function cellWriteNote(asked, plan) {
  const planned = plan.changes.flatMap((change) => change.tag_changes);
  const refused = asked.filter(({ field }) => planned.some((change) => change.field === field && change.invalid));
  if (refused.length) {
    return { text: msg("cells.notWritten", { fields: refused.map(({ field }) => diffLabel(field)).join(", ") }), problem: true };
  }
  const taken = planned.find(
    (change) => !change.invalid && change.new == null && change.field.endsWith("total") && !asked.some(({ field }) => field === change.field)
  );
  return taken ? { text: msg("cells.totalTaken", { total: diffLabel(taken.field) }), problem: false } : null;
}

// Bring one file's row up to date without re-sorting or regrouping the table:
// the edited row stays under the pointer even when its column is the sort key,
// and moves the next time the table is sorted or filtered. Only that file is
// read again, not the whole library (#943).
let writtenInPlace = false;
async function refreshTrackInPlace(path) {
  try {
    const fresh = (await invoke("list_track_rows", { paths: [path] })).find((track) => track.path === path);
    const track = trackAt(path);
    if (fresh && track) {
      // Its group as shown, before the value it is grouped by changes (#1059).
      if (groupBy) groupKey(track);
      Object.assign(track, fresh);
      writtenInPlace = true;
    }
  } catch (e) {
    toast(String(e), true);
  }
  invalidateCustomColumns();
  renderWindow({ force: true });
  refreshCustomColumnCells();
  if (currentMode === "tagger") refreshFieldEditor();
}

// EDITOR's "Write and next" (#790): write the fields typed for the one selected
// file at once, as a cell edit is written on Enter, then select the next file in
// the list with the caret back in the same field. Tagging files one by one by
// hand was type, Stage, look at the plan, Apply, pick the next file; Stage stays
// for edits across several files, where the preview is worth having.
async function writeFieldEditorAndNext() {
  const paths = selectedPaths();
  if (paths.length !== 1) {
    toast(msg("editor.writeNextOne"), true);
    return;
  }
  // A staged plan is under review; writing past it would leave it stale.
  if (diffByPath) {
    toast(msg("editor.writeNextStaged"), true);
    return;
  }
  if (fieldEditorHasErrors()) {
    toast(msg("editor.writeNextFix"), true);
    return;
  }
  if (applying || undoing) return;
  const path = paths[0];
  const focusKey = document.activeElement?.closest?.("#fields-body")
    ? document.activeElement.dataset.key
    : null;
  const values = await stagedEditorValues();
  const list = [...values].map(([field, value]) => ({ path, field, value }));
  let wrote = false;
  if (list.length) {
    applying = true;
    try {
      const plan = await invoke("preview_tag_edits", { edits: list, cover: null });
      if (plan.changes.length > 0) {
        await invoke("apply_plan", { plan });
        wrote = true;
      }
    } catch (e) {
      toast(String(e), true);
      return;
    } finally {
      applying = false;
    }
    // A value staged for these fields earlier is written now, not pending.
    const pending = edits.get(path);
    if (pending) {
      for (const field of values.keys()) pending.delete(field);
      if (pending.size === 0) edits.delete(path);
    }
    if (wrote) await refreshHistory();
    await refreshTrackInPlace(path);
  }
  const index = navPathIndex.get(path);
  const next = index === undefined ? undefined : navPaths[index + 1];
  const name = fileName(path);
  if (next) revealPath(next);
  if (wrote) toast(msg(next ? "editor.wroteNext" : "editor.wroteLast", { file: name }));
  // The field editor was rebuilt for the new selection; the caret goes back to
  // the field it was in, its text selected, ready to be typed over.
  const input = focusKey && el("fields-body").querySelector(`.field-input[data-key="${CSS.escape(focusKey)}"]`);
  if (input && !input.disabled) {
    input.focus();
    input.select();
  }
}

// Escape leaves a cell as it was: the typed value is dropped and nothing is
// written.
function cancelCellEdit(td) {
  const { path, field, original } = td.dataset;
  const pending = edits.get(path);
  if (pending) {
    for (const key of pairFieldsOf(field) || [field]) pending.delete(key);
    if (pending.size === 0) edits.delete(path);
  }
  td.textContent = original;
  td.classList.remove("dirty", "error");
}

// Reveal the file table. The Preview view is gone (#117): a staged plan now
// renders into this same table via the diff-state, and the duplicate scan is the
// DEDUPLICATOR mode driven from setMode (#118). With no sibling views left, the
// old `Files` tab is now a plain label (#121); this just toggles the file table.
function showView(which) {
  el("files-view").hidden = which !== "files";
}

// ---- duplicate finder (#40): a read-only library scan, grouped ----
function discardPreview() {
  // A preview built from the pending-edits buffer (inline edits + Discogs
  // import) owns that buffer, so discarding it must also drop those staged
  // values; other previews just drop the plan. exitDiffState() repaints the
  // table back to its normal (non-diff) state either way.
  const wasEdits = previewSource === "edits";
  if (wasEdits) resetEdits();
  exitDiffState();
}

// Path -> track lookup, so the diff can show the current value of a file's
// unchanged main/extra columns. Rebuilt per render from the live `tracks`.

// Stage `previewPlan` into the file table's diff-state (#117). Named renderPreview
// still because every mutating mode funnels its plan here; there is no separate
// Preview view any more — the same #tracks table shows the change in place with a
// floating Apply/Discard bar. An empty plan just leaves the table untouched.
function renderPreview(plan) {
  if (!plan || plan.changes.length === 0) {
    // A plan a lock emptied would otherwise land as "nothing to change", which
    // is the one message it must not give: nothing changed BECAUSE of the lock,
    // and the difference is the whole point of having one (#48). Said here
    // rather than in each caller — every mode's plan comes through this.
    const skips = (plan && plan.locked_skipped) || [];
    if (skips.length) {
      const parts = skips.map((s) =>
        msg("locks.fieldOnFiles", { field: diffLabel(s.field), files: tn("unit.file", s.files) })
      );
      toast(msg("toast.nothingLeftLocked", { fields: parts.join(", ") }));
    }
    exitDiffState();
    return;
  }
  enterDiffState();
}

// Entering and leaving the diff-state is a re-render of the WINDOW (#189), not
// of the library: the staged rows the viewport holds are rebuilt, everything
// else recedes by a rule hanging off the body-level `diffing` class, and a
// staged file the filter would otherwise hide is in the model because the model
// builder keeps it (#117). This is what #186 was reaching for by patching rows
// one at a time; with the table windowed, the plain renderer is already that
// cheap and the patching layer went away with it.

// Enter the in-table diff-state: build the path->change map, tick every changed
// file for apply by default, show the change in the table, and float the bar.
// The operation without the pattern it ran, but WITH whatever the backend
// appended after it: `Tags from name: %artist% - %title% · cleaned up` is three
// facts, and only the middle one is redundant here (#232).
function shortPlanDescription(description) {
  const [head, ...rest] = description.split(": ");
  if (!rest.length) return description;
  const marks = rest.join(": ").split(" · ").slice(1);
  return [head, ...marks].join(" · ");
}

function enterDiffState() {
  setDiffByPath(new Map(previewPlan.changes.map((c) => [c.path, c])));
  setApplySelection(new Set(diffByPath.keys()));
  setDiffColumns(fieldsWithoutColumn(previewPlan));
  renderTableHead();
  document.body.classList.add("diffing");
  el("diff-show-old").checked = false;
  el("tracks").classList.remove("show-old");
  showView("files"); // never diff over the dedup view
  renderTracks();
  // The pill names the OPERATION, not the pattern behind it (#232). A mask can
  // be a hundred characters and it was typed a few centimetres above this bar,
  // so spelling it out here is the longest thing on screen saying the least —
  // while in the undo journal, which is where the description is stored, it is
  // the very thing that tells you months later what a batch did. So the head of
  // the description shows and the whole of it is a hover away.
  const plan = el("ab-plan");
  const description = planText(previewPlan);
  plan.textContent = description ? ` · ${shortPlanDescription(description)}` : "";
  if (description && description !== shortPlanDescription(description)) {
    plan.title = description;
  } else {
    plan.removeAttribute("title");
  }
  renderLockedSkips();
  setDraftVisible(true);
  updateDiffBar();
  updateRefreshButton(); // a staged plan puts the re-read out of reach (#212)
  // The rule chain acts on the staged plan while one is staged (#142), and its
  // wording says so — so it has to hear about entering and leaving this state.
  refreshGenerator();
}

// The fields a plan changes that the table has no column for (#831): known
// fields in field order, then custom ones by name.
function fieldsWithoutColumn(plan) {
  const changed = new Set(plan.changes.flatMap((c) => (c.tag_changes || []).map((t) => t.field)));
  const known = EXTENDED_FIELDS.map(([key]) => key).filter((key) => changed.has(key));
  const custom = [...changed].filter((key) => !known.includes(key)).sort();
  // A number/total column on screen shows both of its fields (#972).
  const shown = new Set(visibleColumns.flatMap((key) => pairFieldsOf(key) || [key]));
  if (shown.has(LYRICS_COLUMN)) shown.add(LYRICS_FIELD);
  return [...known, ...custom].filter((key) => !shown.has(key));
}

// What a lock kept out of the staged plan (#48).
//
// A change that silently did not happen is the one thing a lock must never be,
// so the bar names the fields and how many files each would have touched. It
// reads as a note rather than an error: nothing went wrong, the plan did
// exactly what the locks said it could.
function renderLockedSkips() {
  const note = el("ab-locked");
  const skips = (previewPlan && previewPlan.locked_skipped) || [];
  note.hidden = skips.length === 0;
  if (!skips.length) return;
  const parts = skips.map((s) =>
    msg("locks.fieldOnFiles", { field: diffLabel(s.field), files: tn("unit.file", s.files) })
  );
  note.textContent = ` · ${msg("locks.lockedList", { fields: parts.join(", ") })}`;
  note.title = msg(parts.length === 1 ? "locks.lockedTitleOne" : "locks.lockedTitleMany");
}

// Leave the diff-state: drop the plan + apply scope and put the plain rows back.
function exitDiffState() {
  setPreviewPlan(null);
  setPreviewSource(null);
  setDiffByPath(null);
  setApplySelection(new Set());
  if (diffColumns.length) {
    setDiffColumns([]);
    renderTableHead();
  }
  document.body.classList.remove("diffing");
  el("tracks").classList.remove("show-old");
  setDraftVisible(false);
  closePlanReport(); // a report about this plan goes with it (#562)
  agentClosed(); // an assistant's proposal left without an Apply (#830)
  renderTracks();
  refreshGenerator();
  updateRefreshButton(); // the re-read is reachable again (#212)
}

// The few words CSS draws (::before content) come from a custom property, so they
// follow the interface language like everything else (#475).
function syncCssLabels() {
  document.documentElement.style.setProperty("--cleared-label", JSON.stringify(msg("app.cleared")));
  syncPanelCellMin();
}

// The side panels' closing grid (#579) is three equal cells with the run button
// in the last; a cell must hold the longest run button in this language, or
// "Preview changes" in Russian wraps onto two lines. Measured off the labels,
// since most panels are hidden; a button alone in its row is left out.
function syncPanelCellMin() {
  // EDITOR's Stage sits in a wrapper since #862 but still counts, as it did.
  const buttons = [...document.querySelectorAll(".panel-actions > .primary:not(:only-child), #fields-apply")];
  if (!buttons.length) return;
  const style = getComputedStyle(buttons[0]);
  const ctx = document.createElement("canvas").getContext("2d");
  ctx.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const chrome =
    parseFloat(style.paddingLeft) +
    parseFloat(style.paddingRight) +
    parseFloat(style.borderLeftWidth) +
    parseFloat(style.borderRightWidth);
  // A leading icon (#857) takes its width and the gap after it.
  const iconRoom = (b) => (b.querySelector(".ico") ? 22 : 0);
  const widest = Math.max(...buttons.map((b) => ctx.measureText(b.textContent.trim()).width + iconRoom(b)));
  document.documentElement.style.setProperty("--panel-cell-min", `${Math.ceil(widest + chrome + 2)}px`);
}

// Sync the floating action bar (apply count + enabled) and the header select-all
// tri-state to `applySelection`. Every changed file starts ticked; unticking
// some narrows what a single Apply writes (#81).
function updateDiffBar() {
  if (!diffByPath) return;
  const staged = diffByPath.size;
  const n = applySelection.size;
  el("ab-count").textContent = String(n);
  applyBtn.disabled = n === 0;
  updateStatus(); // the status bar names the same count (#777)
  selectAll.checked = n > 0 && n === staged;
  selectAll.indeterminate = n > 0 && n < staged;
}

/* ---- per-cell diff helpers (#80, reused by the in-table diff-state #117) ----
   The Preview view's mirror table is gone; the file table now shows the diff in
   place (fillDiffRow). These helpers still compute the state + text of one
   changed cell, so they are shared by that renderer. */

// Main columns (mirror the file table, minus play).
const DIFF_MAIN_COLS = ["file", "artist", "title", "album", "year"];

function diffLabel(field) {
  return field.startsWith("custom:") ? field.slice(7) : fieldLabel(field);
}

function diffDir(path) {
  const i = Math.max(String(path).lastIndexOf("/"), String(path).lastIndexOf("\\"));
  return i >= 0 ? path.slice(0, i) : "";
}

// The state + text of one field cell for one file: unchanged | dirty | error |
// cleared. `track` supplies the current value for an unchanged cell.
function diffCell(change, field, track) {
  if (pairFieldsOf(field)) return diffPairCell(change, field, track);
  const tc = (change.tag_changes || []).find((t) => t.field === field);
  const current = track ? (track.tags[field] || "") : "";
  if (!tc) return { text: current, cls: "unchanged" + (current ? "" : " empty") };
  const nv = tc.new == null ? "" : String(tc.new);
  const ov = tc.old == null ? "" : String(tc.old);
  if (tc.invalid) {
    return { text: nv, cls: "error", title: msg("app.invalidValue", { field: diffLabel(field), value: nv, old: ov || "∅" }), old: ov };
  }
  if (nv === "") return { text: "", cls: "dirty cleared", title: msg("app.clearedWas", { old: ov }), old: ov };
  return { text: nv, cls: "dirty", title: msg("app.was", { old: ov || "∅" }), old: ov };
}

// A number/total cell in the diff (#972): the pair as it will read, from the
// changes to either field and the file's values for the other.
function diffPairCell(change, field, track) {
  const [number, total] = pairFieldsOf(field);
  const find = (key) => (change.tag_changes || []).find((t) => t.field === key);
  const current = (key) => (track ? track.tags[key] || "" : "");
  const side = (key, which) => {
    const tc = find(key);
    if (!tc) return current(key);
    const value = which === "new" ? tc.new : tc.old;
    return value == null ? "" : String(value);
  };
  const changes = [find(number), find(total)].filter(Boolean);
  const now = renderPair(current(number), current(total));
  if (!changes.length) return { text: now, cls: "pair-cell unchanged" + (now ? "" : " empty") };
  const nv = renderPair(side(number, "new"), side(total, "new"));
  const ov = renderPair(side(number, "old"), side(total, "old"));
  if (changes.some((tc) => tc.invalid)) {
    return { text: nv, cls: "pair-cell error", title: msg("app.invalidValue", { field: diffLabel(field), value: nv, old: ov || "∅" }), old: ov };
  }
  if (nv === "") return { text: "", cls: "pair-cell dirty cleared", title: msg("app.clearedWas", { old: ov }), old: ov };
  return { text: nv, cls: "pair-cell dirty", title: msg("app.was", { old: ov || "∅" }), old: ov };
}

// The newest batch in the history, as last read (#935): the activity card's
// Undo belongs to one batch and goes once another is on top.
let historyTop = null;
let undoOfferedFor = null;

async function refreshHistory() {
  try {
    const batches = await invoke("history", {});
    historyTop = batches.length ? batches[0].id : null;
    if (undoOfferedFor !== null && undoOfferedFor !== historyTop) {
      undoOfferedFor = null;
      withdrawUndo();
    }
    undoBtn.disabled = batches.length === 0;
    // Undo is icon-only now (#115) — reflect the batch count in the tooltip /
    // aria-label instead of overwriting the SVG with text.
    const label = batches.length
      ? msg("topbar.undoCount", { batches: tn("unit.batch", batches.length) })
      : msg("topbar.undo");
    undoBtn.title = label;
    undoBtn.setAttribute("aria-label", label);
    // Redo (#775): what this session undid and can bring back.
    const redoable = await invoke("redo_count", {});
    redoBtn.disabled = redoable === 0;
    const redoLabel = redoable
      ? msg("topbar.redoCount", { batches: tn("unit.batch", redoable) })
      : msg("topbar.redo");
    redoBtn.title = redoLabel;
    redoBtn.setAttribute("aria-label", redoLabel);
  } catch (e) {
    /* history is best-effort in the toolbar */
  }
}



// A path as a file manager hands it over (#179). Finder's "Copy as Pathname"
// wraps anything containing a space in single quotes, a shell copy uses double
// ones, and a path dragged into a terminal comes back with its spaces escaped.
// Pasted verbatim, none of those name a folder — and what followed was an empty
// table rather than a word about why.
function cleanPastedPath(raw) {
  let path = (raw || "").trim();
  // A matching pair only: a quote on one side alone is part of the name.
  const quote = path[0];
  if ((quote === "'" || quote === '"') && path.endsWith(quote) && path.length > 1) {
    path = path.slice(1, -1);
  }
  // A Windows path (a drive letter or a UNC share) uses the backslash as its
  // separator, not as an escape: unescaping turned C:\Users\me into C:Usersme and
  // the folder chooser's own answer into "No such folder" (#464).
  if (/^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\")) return path;
  return path.replace(/\\(.)/g, "$1").trim();
}


// ---- recently opened libraries (#180) ----
//
// A display preference like the column set, so localStorage rather than
// settings.json. Most recent first, no duplicates, and only real libraries: a
// drop of loose files opens a session rooted at their common ancestor, which is
// not a folder anyone chose to open.
const RECENT_ROOTS_KEY = "tagrex.recentRoots";
const RECENT_ROOTS_MAX = 8;

function recentRoots() {
  try {
    const saved = JSON.parse(localStorage.getItem(RECENT_ROOTS_KEY) || "[]");
    return Array.isArray(saved) ? saved.filter((p) => typeof p === "string" && p) : [];
  } catch (e) {
    return [];
  }
}

function writeRecentRoots(list) {
  try {
    localStorage.setItem(RECENT_ROOTS_KEY, JSON.stringify(list.slice(0, RECENT_ROOTS_MAX)));
  } catch (e) {
    /* storage unavailable — the list just won't persist */
  }
  el("root-recent").hidden = list.length === 0;
}

// Reopening a folder moves it up rather than adding a second row.
function rememberRoot(path) {
  if (!path) return;
  writeRecentRoots([path, ...recentRoots().filter((p) => p !== path)]);
}

// A folder that has since moved or been unmounted stops being offered.
function forgetRoot(path) {
  writeRecentRoots(recentRoots().filter((p) => p !== path));
}

function closeRecentMenu() {
  el("root-recent-menu").hidden = true;
  el("root-recent").setAttribute("aria-expanded", "false");
}

function toggleRecentMenu() {
  const menu = el("root-recent-menu");
  if (!menu.hidden) {
    closeRecentMenu();
    return;
  }
  const list = recentRoots();
  menu.innerHTML = "";
  for (const path of list) {
    const parts = path.split(/[\\/]/).filter(Boolean);
    const name = parts.pop() || path;
    const row = document.createElement("button");
    row.type = "button";
    row.className = "col-menu-row tk-menu-item recent-row";
    // The tail is what tells two of these apart; the head is the tooltip's job.
    row.innerHTML =
      `<span class="path-parent">${escapeHtml(parts.length ? `${parts.length > 1 ? "…/" : "/"}${parts[parts.length - 1]}/` : "")}</span>` +
      `<span class="path-name">${escapeHtml(name)}</span>`;
    row.title = path;
    row.addEventListener("click", () => {
      closeRecentMenu();
      rootInput.value = path;
      openLibrary();
    });
    menu.appendChild(row);
  }
  menu.hidden = false;
  el("root-recent").setAttribute("aria-expanded", "true");
  // `floating` is what neutralizes .col-menu's own absolute placement so the
  // inline offsets from placeFloating are the ones that count (#160).
  menu.classList.add("floating");
  placeRecentMenu();
}

// The list is as wide as the path box it drops from (#407), not as wide as its
// longest row: it belongs to that box, and a narrower one read as a separate
// popup hanging off its left end.
function placeRecentMenu() {
  // The whole field (#547), which the caret is now part of, and which is still
  // there while the path is being typed and the indicator is hidden.
  const box = el("root-field");
  placeFloating(el("root-recent-menu"), box, {
    align: "left",
    width: box.getBoundingClientRect().width,
  });
}
window.addEventListener("resize", () => {
  if (!el("root-recent-menu").hidden) placeRecentMenu();
});

// ---- the library indicator and its one button (#177) ----
//
// `openedRoot` is what is actually open; the input is what the user is saying.
// The button's role follows the difference between them, NOT focus: pasting a
// path and reaching for the button blurs the field, and a focus-driven toggle
// would turn Open back into Browse just in time for the click to open a folder
// dialog instead of the pasted path.
let openedRoot = "";

function libraryIsDirty() {
  const typed = rootInput.value.trim();
  return typed !== "" && typed !== openedRoot;
}

// Name the open folder: the folder itself in full, its parent path dimmed and
// elided from the left (the tail is the half that answers "which one?"), the
// whole path in the tooltip.
function renderRootDisplay() {
  const display = el("root-display");
  const parent = display.querySelector(".path-parent");
  const name = display.querySelector(".path-name");
  if (!openedRoot) {
    parent.textContent = "";
    // Not a `data-i18n` on the span (#287): the static-text pass would then
    // overwrite an open folder's name with this placeholder on every language
    // change. The name is dynamic, so its empty-state text is set here instead.
    name.textContent = msg("topbar.noFolder");
    display.classList.add("empty");
    display.title = msg("topbar.chooseFolder");
    return;
  }
  const parts = openedRoot.split(/[\\/]/).filter(Boolean);
  name.textContent = parts.pop() || openedRoot;
  // Only the folder it sits in, with a leading ellipsis for everything above:
  // "…/Temp music/" says where you are, "/Users/oleg…" says nothing, and that
  // is what a plain end-elided path gives you. The whole path is the tooltip.
  parent.textContent = parts.length
    ? `${parts.length > 1 ? "…/" : "/"}${parts[parts.length - 1]}/`
    : "";
  display.classList.remove("empty");
  display.title = openedRoot;
  fitRootDisplay();
}

// The parent segment is worth showing whole or not at all (#182): shaved down to
// `…/Temp m…` it is noise, and a second ellipsis in a line this short reads as
// damage. CSS can only shave, so the choice is made here — measure, and drop the
// segment when the line overflows, leaving the name the whole width.
function fitRootDisplay() {
  const display = el("root-display");
  const parent = display.querySelector(".path-parent");
  const name = display.querySelector(".path-name");
  if (!parent.textContent) return;
  parent.hidden = false;
  // Not `scrollWidth > clientWidth` on the button: the name clamps itself with
  // an ellipsis, so the content always "fits" and the overflow never shows up
  // there. What matters is the width the name WANTS — its own scrollWidth —
  // next to the parent it would have to share with.
  const style = getComputedStyle(display);
  const inner =
    display.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  if (parent.offsetWidth + name.scrollWidth > inner) parent.hidden = true;
}

// Browse… normally, Open while the field says something else. Label, tooltip and
// accessible name move together, as the search/stop button's do (#111).
function updateLibAction() {
  const dirty = libraryIsDirty();
  const btn = el("lib-action");
  // The button lost its word (#230), so the glyph is what carries the state:
  // a folder to go and choose one, the import arrow to open what was typed.
  el("lib-action-glyph").setAttribute("href", dirty ? "#i-import" : "#i-folder");
  btn.classList.toggle("opening", dirty);
  btn.title = dirty ? msg("app.openTyped") : msg("topbar.chooseFolder");
  btn.setAttribute("aria-label", btn.title);
  // The title is off the element while the pointer is on it; put the new one
  // where the tooltip will find it rather than losing the change (#230).
  if (btn.dataset.tipText) btn.dataset.tipText = btn.title;
  updateRefreshButton();
}

// Whether the folder can be re-read right now (#212). Not before anything is
// open, and not while a plan is staged: the diff describes files as they were
// when it was built, and a re-scan under it would leave it talking about a
// library that has moved. Discarding a plan is a decision, not a side effect of
// pressing Refresh.
function updateRefreshButton() {
  const btn = el("lib-refresh");
  const staged = Boolean(diffByPath);
  btn.disabled = !openedRoot || staged;
  btn.title = staged
    ? msg("app.rereadBlocked")
    : msg("topbar.reread");
  btn.setAttribute("aria-label", msg("topbar.reread"));
  updateAddFolderButton();
}

// Add a folder (#846): offered once something is open, under the same rule as
// Refresh, since a staged diff is about the list it was built on.
function updateAddFolderButton() {
  const btn = el("lib-add");
  const staged = Boolean(diffByPath);
  btn.hidden = !openedRoot;
  btn.disabled = staged;
  btn.title = staged ? msg("app.addBlocked") : msg("topbar.addFolder");
  btn.setAttribute("aria-label", msg("topbar.addFolder"));
  if (btn.dataset.tipText) btn.dataset.tipText = btn.title;
}

// Re-read the open folder (#212).
//
// Deliberately not a reopen: sort, grouping, filter, the column layout and the
// mode you are in all stay exactly as they were — the point is to see what the
// folder says now, not to start again. What cannot survive is anything keyed to
// a path that has gone: a selection entry and a pending edit for a file no
// longer there are dropped, and everything still present keeps both.
async function refreshLibrary() {
  if (!openedRoot || diffByPath) return;
  const btn = el("lib-refresh");
  btn.disabled = true;
  const done = beginRead(); // an open may stop it and wait for it (#975)
  try {
    // A folder that has gone is said to be gone, not counted as empty (#838).
    if (await libraryRootGone(true)) return;
    // With progress and Stop, as an open lists (#926); stopped, the table
    // stays as it was.
    const listing = await listTracksWatched(folderName(openedRoot));
    // The table already lists every file, so a part of them is not shown in
    // its place (#930).
    // Stopped after the last file was read, nothing is missing (#931).
    const whole = listing.complete || (listing.total > 0 && listing.tracks.length === listing.total);
    if (!whole) {
      toast(msg("listing.rereadStopped"));
      return;
    }
    const fresh = listing.tracks;
    partialOf = 0; // every file is listed now (#931)
    const present = new Set(fresh.map((track) => track.path));
    const goneFromSelection = [...selection].filter((path) => !present.has(path));
    const goneFromEdits = [...edits.keys()].filter((path) => !present.has(path));
    for (const path of goneFromSelection) selection.delete(path);
    for (const path of goneFromEdits) edits.delete(path);
    const before = tracks.length;
    const order = handOrder();
    setTracks(fresh);
    sortKeepingHandOrder(order); // the sort stays, as everything else does (#526)
    // Nothing left selected but files to select: the same rule the open path
    // follows, so an operation is never aimed at nothing without saying so.
    if (selection.size === 0) {
      const firstReadable = fresh.find((track) => !track.unreadable);
      if (firstReadable) selection.add(firstReadable.path);
    }
    renderTracks();
    refreshCustomColumnCells();
    syncSelectionUI();
    const delta = fresh.length - before;
    const change =
      delta === 0
        ? msg("reread.noChange")
        : delta > 0
          ? msg("reread.more", { tracks: tn("unit.track", delta) })
          : msg("reread.gone", { tracks: tn("unit.track", -delta) });
    const dropped = goneFromEdits.length
      ? msg("reread.dropped", { edits: tn("unit.pendingEdit", goneFromEdits.length) })
      : "";
    toast(
      msg("toast.reread", {
        folder: folderName(openedRoot),
        tracks: tn("unit.track", fresh.length),
        change,
        dropped,
      })
    );
  } catch (e) {
    toast(String(e), true);
  } finally {
    done();
    updateRefreshButton();
  }
}

// The open library's folder renamed, moved or deleted outside the app (#838).
// Checked when the window comes back to the front and on a re-read, and said
// once per disappearance (`always` repeats it, for the re-read that asked). The
// old path stops being offered among the recent folders, as an unopenable
// recent folder does (#180).
let goneRoot = "";
async function libraryRootGone(always = false) {
  if (!openedRoot) return false;
  let missing = null;
  try {
    missing = await invoke("library_root_missing", {});
  } catch (e) {
    return false;
  }
  if (!missing) {
    goneRoot = "";
    return false;
  }
  if (always || goneRoot !== missing) {
    goneRoot = missing;
    forgetRoot(missing);
    toast(msg("app.libraryGone", { folder: folderName(missing) }), true);
  }
  return true;
}
window.addEventListener("focus", () => libraryRootGone());

// The open folder renamed by a batch (#841), or renamed back by its undo: the
// session is rooted at the new path, and the window follows it there, in the
// path field and among the recent folders, instead of saying the folder has gone.
const FOLDER_RENAME_CODE = "plan.renameFolder";
async function followLibraryRoot() {
  let root = null;
  try {
    root = await invoke("library_root", {});
  } catch (e) {
    return;
  }
  if (!root || root === openedRoot) return;
  if (openedRoot) forgetRoot(openedRoot);
  rememberRoot(root);
  setSessionRoot(root);
  openedRoot = root;
  rootInput.value = root;
  goneRoot = "";
  renderRootDisplay();
}

// Show the input over the indicator, with the current path selected so a paste
// replaces it outright.
function editRootPath() {
  // The BOX, not the button inside it (#181): the border and the recent-folders
  // caret belong to the indicator and have to leave with it, and the inner
  // button carries a `display` of its own that would outrank `hidden` anyway.
  closeRecentMenu();
  el("root-box").hidden = true;
  rootInput.hidden = false;
  rootInput.value = openedRoot;
  rootInput.focus();
  rootInput.select();
  updateLibAction();
}

// Back to the indicator. Only when the field agrees with what is open — while it
// says something else, it has to stay visible, or the Open button would be
// offering to open something the user can no longer see.
function leaveRootEdit() {
  if (libraryIsDirty()) return;
  rootInput.hidden = true;
  el("root-box").hidden = false;
  renderRootDisplay();
  updateLibAction();
}

// ---- actions ----
async function openLibrary() {
  const root = cleanPastedPath(rootInput.value);
  if (!root) {
    toast(msg("app.enterPath"), true);
    return;
  }
  // Asked before anything is opened (#974). Refused, the field goes back to
  // what is open: a path typed, picked or chosen from the recent list is not
  // left there as if it had been opened.
  if (!(await mayOpen(root === openedRoot && !dropFolders))) {
    rootInput.value = openedRoot;
    leaveRootEdit();
    return;
  }
  // Show what is actually about to be opened, not what was pasted.
  rootInput.value = root;
  try {
    await invoke("open_library", { root });
    setDropFolders(null); // a typed/browsed open is a plain library, not a drop
    rememberRoot(root);
    await afterOpen(root);
  } catch (e) {
    // A recent folder that no longer opens stops being offered (#180): a list
    // that keeps suggesting something unopenable is worse than a short one.
    if (recentRoots().includes(root)) {
      forgetRoot(root);
      toast(msg("app.folderGone", { folder: folderName(root) }), true);
      return;
    }
    toast(String(e), true);
  }
}

// Whether an open may go ahead (#974): asked by openLibrary and openDrop, which
// every way of opening ends in, before the backend opens anything. Opening
// discards a staged plan (afterOpen), so with one staged it asks first, as
// quitting does (#906); while an operation runs it refuses; with nothing to
// lose it says yes at once, so the resume at launch and a folder the OS hands
// over open with no question. While a folder is being read it offers to stop
// that and open the other folder (#975).
async function mayOpen(sameFolder) {
  // Waiting for a stopped read to settle, a further open is not taken.
  if (switchingFolder) return false;
  const decision = openDecision({
    running: closeGuard.has("activity"),
    listing: listingRunning(),
    staged: closeGuard.has("plan"),
    sameFolder,
  });
  if (decision === "open") return true;
  if (decision === "stop") return stopAndOpen(sameFolder);
  if (decision === "reading") {
    toast(msg("open.reading"));
    return false;
  }
  if (decision === "running") {
    toast(msg("open.running", { operation: el("act-title").textContent }), true);
    return false;
  }
  if (decision === "same") {
    toast(msg("open.sameFolder"));
    return false;
  }
  // A drop or a hand-over while another question is up waits for no answer.
  if (!el("confirm-modal").hidden) return false;
  return confirmDialog(msg("open.staged"), msg("open.discard"), {
    detail: stagedDetail(),
    danger: true,
  });
}

function stagedDetail() {
  const files = previewPlan ? new Set(previewPlan.changes.map((c) => c.path)).size : 0;
  return msg("close.stagedDetail", { files: tn("unit.file", files) });
}

// An open asked for while a folder is being read (#975): one question, which
// also names a staged plan the open would discard, then the listing stops and
// the stopped open or re-read settles completely (its table, toast and
// history) before the new folder opens, so nothing of it lands afterwards.
let switchingFolder = false;
async function stopAndOpen(sameFolder) {
  if (!el("confirm-modal").hidden) return false;
  const staged = closeGuard.has("plan") && !readingOpens;
  const agreed = await confirmDialog(
    msg(staged ? "open.stopStaged" : "open.stop"),
    msg("open.stopAndOpen"),
    staged ? { detail: stagedDetail(), danger: true } : {},
  );
  if (!agreed) return false;
  switchingFolder = true;
  try {
    stopListing();
    while (reading) await reading;
  } finally {
    switchingFolder = false;
  }
  // Asked again of what the stopped read left: a plan was already answered
  // for, but another operation started meanwhile still refuses the open.
  const after = openDecision({
    running: closeGuard.has("activity"),
    listing: listingRunning(),
    sameFolder,
  });
  if (after === "open") return true;
  if (after === "running") {
    toast(msg("open.running", { operation: el("act-title").textContent }), true);
  }
  return false;
}

// The open or re-read that is reading the folder and showing what it read,
// from its listing to its last toast (#975). An open that stops it waits for
// all of it, so nothing of the stopped one lands on the new folder's table.
// `readingOpens` says the read is an open, which drops a staged plan anyway:
// that plan was already answered for when the open was asked.
let reading = null;
let readingOpens = false;
function beginRead(opens = false) {
  let end;
  const read = new Promise((resolve) => {
    end = resolve;
  });
  reading = read;
  readingOpens = opens;
  return () => {
    if (reading === read) {
      reading = null;
      readingOpens = false;
    }
    end();
  };
}

// Shared tail of every "open a session" path (Open, Browse, or a drag-and-drop):
// pull the track list and reset all per-session view state. `label` is what the
// success toast names. When `dropFolders` is set (a file-set drop, #127) the
// table defaults to drop-origin grouping; otherwise the saved group pref.
async function afterOpen(label) {
  const done = beginRead(true);
  try {
    await readOpened(label);
  } finally {
    done();
  }
}

async function readOpened(label) {
  setSessionRoot(label); // the opened/dropped root — folder group labels hang off it
  // What is open is now what the field says, so the button falls back to
  // Browse… and the indicator takes over from the input (#177).
  openedRoot = label;
  rootInput.value = label;
  leaveRootEdit();
  // Opening builds a new backend session with nothing locked, and the locks
  // belong to the person rather than to the folder they happen to have open —
  // so they are handed to it again (#48).
  await pushFieldLocks();
  // A large library takes long to list, so the listing shows its progress and
  // can be stopped (#926). Stopped after some files were read, the folder is
  // open with those files listed, and Re-read lists the rest (#930). Stopped
  // before any was read, the folder is not opened at all: the session is
  // closed and the window goes back to having nothing open.
  const listing = await listTracksWatched(folderName(label));
  const listed = listing.tracks;
  // Stopped after the last file was read, nothing is missing (#931).
  const partial = !listing.complete && listed.length > 0 && listed.length < listing.total;
  const stopped = !listing.complete && listed.length === 0;
  if (stopped) {
    await invoke("close_library", {});
    setDropFolders(null);
    setSessionRoot("");
    openedRoot = "";
    rootInput.value = "";
    renderRootDisplay();
  }
  setTracks(listed);
  partialOf = partial ? listing.total : 0; // the footer's note (#931)
  // The scanner lists names as text (`1, 10, 2`); the header's sort is what the
  // table shows, here as after an apply (#196, #526).
  sortTracks();
  // Only the first readable track is selected on open (#128), so an operation
  // never silently hits the whole library — the user picks what to work on
  // (a row, a range, a whole folder via its group header, or the select-all
  // box). The set (not the DOM) holds the selection. Unreadable placeholders
  // (#83) can't be operated on, so the first readable one is chosen.
  selection.clear();
  const firstReadable = tracks.find((t) => !t.unreadable);
  if (firstReadable) selection.add(firstReadable.path);
  // Opening a session drops any staged plan and leaves the diff-state.
  setPreviewPlan(null);
  setPreviewSource(null);
  setDiffByPath(null);
  setApplySelection(new Set());
  if (diffColumns.length) {
    setDiffColumns([]);
    renderTableHead();
  }
  document.body.classList.remove("diffing");
  setDraftVisible(false);
  agentClosed(); // a staged proposal goes with the plan (#832)
  resetEdits();
  setSortKey(null);
  setSortDir(1);
  setManualOrder(false);
  showFilterQuery("");
  clearHealth(); // a check belongs to the library it was run on (#436)
  syncFilterControls(); // clears the parsed query + any regex-error state
  setGroupBy(dropFolders ? "drop" : groupByPref(), { persist: false, rerender: false });
  renderTracks();
  if (stopped) {
    updateRefreshButton();
    toast(msg("listing.openStopped", { folder: folderName(label) }));
    return;
  }
  // Mask columns (#150) are rendered by the backend, so they arrive a beat after
  // the rows do. The table paints immediately with the cells blank and repaints
  // once the values land — a visible column is never worth blocking the open on.
  refreshCustomColumnCells();
  showView("files");
  showPlayerBar();
  await refreshHistory();
  // The folder's own name, not the path to it: the path field above the table
  // is already showing that, and spelling it out again is most of the toast
  // (#267).
  // Stopped part-way, the toast says how much of the folder is listed (#930).
  const opened = partial
    ? msg("listing.openPartial", { folder: folderName(label), done: listed.length, total: listing.total })
    : msg("toast.opened", { folder: folderName(label), tracks: tn("unit.track", tracks.length) });
  // A damaged undo journal was set aside on open (#676): say so, and where it went.
  let setAside = null;
  try {
    setAside = await invoke("take_journal_notice", {});
  } catch (e) {
    setAside = null; // an older backend without the command: nothing to report
  }
  // Stopped part-way, the toast points at the footer's button (#931) and
  // stays long enough to read, not until closed: the footer says it too (#932).
  const notes = partial ? [{ text: msg("listing.openPartialRest"), linger: true }] : [];
  if (setAside) {
    notes.push(
      { text: msg("app.journalReset"), problem: true },
      { text: msg("app.journalSetAside", { path: setAside }), problem: false },
    );
  }
  if (notes.length) report(opened, notes);
  else toast(opened);
}

// Add `folder`'s files to the files already open (#846). Not a reopen: the
// backend extends the session, and here the edits, the selection, the sort,
// the grouping and the history all stay. What is open becomes a set of files
// rooted at their common folder, the same shape a drop of several folders
// opens as, so drop grouping gains the folder that was open and the new one.
// With nothing open yet it is simply Open.
async function addFolderPath(folder) {
  if (!folder) return;
  if (!openedRoot) {
    rootInput.value = folder;
    await openLibrary();
    return;
  }
  if (diffByPath) return;
  try {
    const result = await invoke("add_folder", { folder });
    if (!result.added) {
      toast(msg("toast.folderAddedNothing", { folder: folderName(folder) }));
      return;
    }
    const known = new Set(dropFolders || []);
    setDropFolders([...(dropFolders || []), ...result.folders.filter((f) => !known.has(f))]);
    setSessionRoot(result.root);
    openedRoot = result.root;
    rootInput.value = result.root;
    leaveRootEdit();
    const order = handOrder();
    setTracks(await invoke("list_tracks", {}));
    sortKeepingHandOrder(order);
    carrySelection();
    renderTracks();
    refreshCustomColumnCells();
    syncSelectionUI();
    toast(
      msg("toast.folderAdded", {
        tracks: tn("unit.track", result.added),
        folder: folderName(folder),
      })
    );
  } catch (e) {
    toast(String(e), true);
  } finally {
    updateRefreshButton();
  }
}

async function chooseFolderToAdd() {
  const dialog = window.__TAURI__ && window.__TAURI__.dialog;
  try {
    // Browser development has no native chooser; a prompt stands in for it.
    const picked = dialog
      ? await dialog.open({ directory: true, multiple: false })
      : window.prompt(msg("topbar.addFolder"));
    if (picked) await addFolderPath(picked);
  } catch (e) {
    toast(String(e), true);
  }
}

// Open a drag-and-drop of `paths` (#127). The backend resolves a lone folder to
// a library and anything else to a file-set; `dropFolders` (the dropped dirs)
// drives the table's drop-origin grouping, and is null for library mode.
async function openDrop(paths) {
  if (!paths || !paths.length) return;
  // The same question as a typed open (#974). A lone folder that is the one
  // open now is that folder again; anything else is a different session.
  const same = paths.length === 1 && paths[0] === openedRoot && !dropFolders;
  if (!(await mayOpen(same))) return;
  try {
    const result = await invoke("open_drop", { paths });
    setDropFolders(result.mode === "files" ? result.folders || [] : null);
    rootInput.value = result.root;
    // A dropped FOLDER is a library and worth remembering (#180); a drop of
    // loose files is rooted at their common ancestor, which nobody chose.
    if (result.mode !== "files") rememberRoot(result.root);
    await afterOpen(result.root);
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- picking up where you left off (#873) ----
// What session.js keeps is read off the live view every couple of seconds and
// stored only when it changed. Polling rather than a save at each change: the
// view moves in dozens of places (every sort, filter, selection and scroll
// path), and a missed one would quietly bring back a stale view. A quit gives
// no reliable last event in a webview, so a short interval is also what bounds
// how much a quit can lose.
//
// `sessionSaved` is the text last stored, and null until the launch's resume
// has run: saving before that would store the empty window the app starts
// with over the entry it is about to read.
let sessionSaved = null;
const SESSION_SAVE_MS = 2000;

function currentSessionSnapshot() {
  return sessionSnapshot({
    // A plain folder only: a file set (a drop of files, Add folder) is not
    // resumable, so it leaves nothing to reopen rather than its parent.
    root: openedRoot && !dropFolders ? openedRoot : "",
    mode: currentMode,
    subtab: document.querySelector(".subtab.active")?.dataset.subtab,
    // An order made by hand is not a sort and is not kept.
    sortKey: manualOrder ? null : sortKey,
    sortDir,
    filter: filterText,
    selection,
    scrollTop: tableWrap.scrollTop,
  });
}

function saveSession() {
  if (sessionSaved === null || !resumeEnabled()) return;
  sessionSaved = writeSession(currentSessionSnapshot(), sessionSaved);
}

// Put the saved view back over a folder that has just been opened. Each part
// is checked against what is there now: a column that no longer exists is not
// sorted on, and selected files that are gone are left out.
function restoreView(saved) {
  if (saved.mode !== currentMode) setMode(saved.mode);
  setSubtab(saved.subtab);
  if (saved.filter) {
    showFilterQuery(saved.filter);
    syncFilterControls();
  }
  if (saved.sortKey && allColumnKeys().includes(saved.sortKey)) {
    setSortKey(saved.sortKey);
    setSortDir(saved.sortDir);
    sortTracks();
  }
  const listed = saved.selection.filter((path) => {
    const track = trackAt(path);
    return track && !track.unreadable;
  });
  if (listed.length) {
    selection.clear();
    for (const path of listed) selection.add(path);
    anchorSelection(listed[0]);
  }
  renderTracks();
  // The rows exist once the table has been laid out; scrolling before that is
  // clamped to nothing.
  requestAnimationFrame(() => {
    tableWrap.scrollTop = saved.scrollTop;
    renderWindow();
  });
}

// Called once at startup, after a folder the OS handed over has had its turn
// (`launchOpened`): that one wins over the saved one.
async function resumeSession(launchOpened) {
  const saved = !launchOpened && resumeEnabled() ? readSession() : null;
  try {
    if (!saved || openedRoot) return;
    rootInput.value = saved.root;
    // The ordinary Open, so a folder that is gone is reported and dropped
    // from the recent list the way any recent folder that no longer opens is.
    await openLibrary();
    // A folder that did not open is not left in the path field: nobody typed
    // it, and the window should start as it does with nothing to resume.
    if (!openedRoot) {
      rootInput.value = "";
      leaveRootEdit();
    }
    // Gone, or something else was opened while this one was loading.
    if (openedRoot !== saved.root || dropFolders) return;
    restoreView(saved);
  } finally {
    // Anything but the stored text, so the first save writes what is open now
    // (or forgets an entry whose folder did not open).
    sessionSaved = undefined;
    saveSession();
  }
}
setInterval(saveSession, SESSION_SAVE_MS);
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") saveSession();
});
window.addEventListener("pagehide", saveSession);


async function previewEdits() {
  const list = [];
  for (const [path, fields] of edits) {
    for (const [field, value] of fields) {
      list.push({ path, field, value });
    }
  }
  if (list.length === 0) {
    toast(msg("app.noPendingEdits"), true);
    return;
  }
  try {
    // The cover rides along exactly once: whether it is written at all is the
    // backend's decision (the import-cover setting, per file), but a second
    // staging must not silently re-offer it.
    const pending = pendingImportCover;
    setPendingImportCover(null);
    setPreviewPlan(
      await invoke("preview_tag_edits", {
        edits: list,
        cover: pending ? pending.cover : null,
        coverPaths: pending ? pending.paths : null,
      }),
    );
    // An assistant's proposal (#830) is marked as its own in the history.
    decorateAgentPlan(previewPlan);
    setPreviewSource("edits");
    renderPreview(previewPlan);
  } catch (e) {
    toast(String(e), true);
  }
}

// True while an Apply is running (#437), or an Undo (#448).
let applying = false;
let undoing = false;

// Bring the list up to date after a batch was applied, undone or redone
// (#943). `touched` names every path the batch touched, before and after a
// rename, and only those files are read again: on a large library listing
// everything took far longer than writing one field. `null` (a folder rename
// moves every file) lists the whole library, as before. The caller sorts.
async function rereadAfterBatch(touched) {
  if (!Array.isArray(touched)) {
    setTracks(await invoke("list_tracks", {}));
    return;
  }
  const fresh = await invoke("list_track_rows", { paths: touched });
  setTracks(mergeTrackRows(tracks, touched, fresh, { natural: !sortKey }));
}

// Every path a plan touches: each change's file, and where a rename or a copy
// puts it (#943).
function touchedPaths(plan) {
  return plan.changes.flatMap((change) => (change.rename_to ? [change.path, change.rename_to] : [change.path]));
}

async function apply() {
  if (!previewPlan || previewPlan.changes.length === 0) return;
  const wasRename = previewSource === "rename" || previewSource === "folder" || previewSource === "renameFile";
  const wasEdits = previewSource === "edits";
  // Only the ticked rows are applied (#81). The apply scope is the sel-column
  // tick set (`applySelection`) while diffing. The plan the backend gets — and
  // undo journals — is exactly this subset. A folder rename (#841) is one step
  // that takes every file along, so it applies whole.
  const folderRename = !!previewPlan.folder_rename;
  const appliedPlan = {
    ...previewPlan,
    changes: folderRename
      ? previewPlan.changes
      : previewPlan.changes.filter((c) => applySelection.has(c.path)),
  };
  if (appliedPlan.changes.length === 0) {
    toast(msg("app.tickOneRow"), true);
    return;
  }
  const appliedPaths = new Set(appliedPlan.changes.map((c) => c.path));
  // A second Apply (the shortcut, a double click) would queue behind the first.
  if (applying || undoing) return;
  applying = true;
  // The card's outcome (#843): what was applied, or why not.
  const appliedText = msg("toast.applied", { files: tn("unit.file", appliedPlan.changes.length) });
  let outcome = null;
  let written = false;
  try {
    await beginApplyProgress(appliedPlan, folderRename);
    await invoke("apply_plan", { plan: appliedPlan });
    written = true;
    finishingApplyProgress();
    agentApplied(appliedPlan.changes.length);
    if (wasRename) {
      remapEditsAfterRename(appliedPlan); // keep pending tag edits, new paths
    } else if (wasEdits) {
      // Drop only the applied files' edits; unticked files keep their staged
      // edits so a follow-up apply can still write them.
      for (const path of appliedPaths) edits.delete(path);
    }
    // cover apply leaves the tag-edits buffer untouched (separate change kind)
    const renamed = new Map(
      appliedPlan.changes.filter((c) => c.rename_to && !c.copy).map((c) => [c.path, c.rename_to]),
    );
    const order = handOrder(renamed);
    if (folderRename) await followLibraryRoot();
    await rereadAfterBatch(folderRename ? null : touchedPaths(appliedPlan));
    sortKeepingHandOrder(order); // the list came back in scan order (#196)
    carrySelection(renamed);
    // Mask columns render from disk, and an apply is exactly when what is on
    // disk changed under unchanged paths (#150).
    invalidateCustomColumns();
    // exitDiffState() drops the plan + apply scope and repaints the table.
    exitDiffState();
    syncSelectionUI();
    refreshCustomColumnCells();
    await refreshHistory();
    // The card offers to take this batch back (#935), and only this one.
    const batchId = historyTop;
    undoOfferedFor = batchId;
    outcome = ["success", appliedText, "", batchId === null ? {} : { undo: () => undo(batchId) }];
  } catch (e) {
    // A cancel is the user's own doing and left everything as it was: say so
    // rather than raising it as a failure (#437). A failure after the write
    // still says what was written, with the error under it.
    const code = e && e.failure && e.failure.message && e.failure.message.code;
    if (code === "error.plan.cancelled") outcome = ["cancelled", msg("toast.applyCancelled")];
    else outcome = ["error", written ? appliedText : msg("activity.applyFailed"), String(e)];
  } finally {
    endApplyProgress(...(outcome || []));
    applying = false;
  }
}

// After "undo what was not touched", each field another edit changed is named,
// a line per file, so the user knows which files still hold a newer value. Kept
// on screen until dismissed, but not in the problem colour: keeping them is
// what the user asked for (#683).
const UNDO_KEPT_FILES_SHOWN = 5;
function undoKeptParts(kept) {
  const byFile = new Map();
  for (const { path, field } of kept) {
    if (!byFile.has(path)) byFile.set(path, []);
    const label = field.startsWith("custom:") ? field.slice("custom:".length) : fieldLabel(field);
    byFile.get(path).push(field === "tag_blocks" ? msg("undo.tagBlocks") : label);
  }
  if (kept.length === 0) return [];
  const parts = [{ text: tn("app.undidKept", kept.length), keep: true }];
  for (const [path, labels] of [...byFile].slice(0, UNDO_KEPT_FILES_SHOWN)) {
    parts.push({ text: `${fileName(path)}: ${joinList(labels)}`, problem: false });
  }
  const more = byFile.size - UNDO_KEPT_FILES_SHOWN;
  if (more > 0) parts.push({ text: tn("app.undidKeptMore", more), problem: false });
  return parts;
}

// The files that the undo left out because they are no longer there (#1078).
function undoMissingParts(missing) {
  if (missing.length === 0) return [];
  const parts = [{ text: tn("app.undidMissing", missing.length), keep: true }];
  for (const path of missing.slice(0, UNDO_KEPT_FILES_SHOWN)) {
    parts.push({ text: fileName(path), problem: false });
  }
  const more = missing.length - UNDO_KEPT_FILES_SHOWN;
  if (more > 0) parts.push({ text: tn("app.undidKeptMore", more), problem: false });
  return parts;
}

// Undo a batch, and ask about what stands in its way: a file that is no longer
// there (#1078), then a file edited since (#658). One batch can have both, so the
// answers add up. Null when the user would rather not undo.
async function undoAsking(batchId) {
  const answers = {};
  let forgotten = false;
  for (;;) {
    try {
      await beginUndoProgress();
      return { ...(await invoke("undo", { batchId, ...answers })), forgotten };
    } catch (e) {
      // One that stopped part-way has changed files, so the table comes first.
      if (e && e.failure && e.failure.renamed) throw e;
      const failure = e && e.failure && e.failure.message;
      const subject = fileName((failure && failure.args && failure.args.path) || "");
      if (failure && failure.code === "error.plan.fileMissing" && !answers.skipMissing) {
        endUndoProgress();
        // With no file there at all the undo can only take the change off the
        // history. The drive may just be disconnected, so that is not the default.
        const all = !!failure.args.all;
        const choice = all
          ? await choiceDialog(msg("undo.allMissing.title"), {
              subject,
              detail: msg("undo.allMissing.detail"),
              primary: msg("undo.changed.cancel"),
              secondary: msg("undo.allMissing.forget"),
              cancel: null,
            })
          : await choiceDialog(msg("undo.missing.title"), {
              subject,
              detail: msg("undo.missing.detail"),
              primary: msg("undo.missing.others"),
              cancel: msg("undo.changed.cancel"),
            });
        if (choice !== (all ? "secondary" : "primary")) return null;
        answers.skipMissing = true;
        forgotten = all;
      } else if (failure && failure.code === "error.plan.changedSinceApplied" && !answers.mode) {
        endUndoProgress();
        const choice = await choiceDialog(msg("undo.changed.title"), {
          subject,
          detail: msg("undo.changed.detail"),
          primary: msg("undo.changed.keep"),
          secondary: msg("undo.changed.overwrite"),
          cancel: msg("undo.changed.cancel"),
        });
        if (!choice) return null;
        answers.mode = choice === "primary" ? "keep_changed" : "overwrite";
      } else {
        throw e;
      }
    }
  }
}

// The table after an undo has changed files, `touched` being every path that it
// could have changed.
async function showAfterUndo(pairs, touched, folderUndone) {
  resetEdits();
  if (folderUndone) await followLibraryRoot();
  // The files that have their old names again keep their place (#1075).
  let renamed = new Map(pairs || []);
  if (folderUndone) renamed = withWholeFolder(renamed);
  const order = handOrder(renamed);
  await rereadAfterBatch(folderUndone ? null : touched);
  sortKeepingHandOrder(order); // the list came back in scan order (#196)
  carrySelection(renamed);
  invalidateCustomColumns();
  // exitDiffState() also clears previewPlan/previewSource and repaints.
  exitDiffState();
  syncSelectionUI();
  refreshCustomColumnCells();
  await refreshHistory();
}

// `expectedId` is the batch the activity card's Undo was offered for (#935):
// when something newer is on top by now, nothing is undone.
async function undo(expectedId = null) {
  // The backend takes one job at a time; a second click would only queue (#448).
  if (applying || undoing) return;
  undoing = true;
  undoOfferedFor = null;
  let outcome = null;
  let folderUndone = false;
  try {
    const batches = await invoke("history", {});
    if (batches.length === 0) return;
    if (expectedId !== null && batches[0].id !== expectedId) {
      toast(msg("undo.offerStale"), true);
      return;
    }
    // What is being undone, read before the undo takes it off the history.
    const undoneBatch = batches[0];
    folderUndone = undoneBatch.message?.code === FOLDER_RENAME_CODE;
    const result = await undoAsking(undoneBatch.id);
    if (!result) return;
    const kept = result.kept || [];
    const missing = result.missing || [];
    // What was left out is a report to read at leisure; a plain undo is the
    // card's outcome (#843).
    if (kept.length + missing.length === 0) outcome = ["success", msg("app.undid")];
    else report(msg(result.forgotten ? "app.undoForgotten" : "app.undid"), [...undoKeptParts(kept), ...undoMissingParts(missing)]);
    await showAfterUndo(result.renamed, result.touched, folderUndone);
  } catch (e) {
    outcome = ["error", msg("activity.undoFailed"), String(e)];
    // It stopped part-way: some files have their old names or tags back (#1076).
    const { renamed, touched } = (e && e.failure) || {};
    if (Array.isArray(renamed)) await showAfterUndo(renamed, touched, folderUndone).catch(() => {});
  } finally {
    endUndoProgress(...(outcome || []));
    undoing = false;
  }
}


// Apply the batch undone last again (#775). It comes back as a new batch, so
// the list is read again exactly as after an apply. A file changed since the
// undo is refused by the backend, and the redo stays offered.
async function redo() {
  if (applying || undoing) return;
  undoing = true;
  let outcome = null;
  try {
    await beginUndoProgress("redo.running");
    const batch = await invoke("redo", {});
    if (!batch) return;
    outcome = ["success", msg("app.redid")];
    resetEdits();
    const folderRedone = batch.message?.code === FOLDER_RENAME_CODE;
    if (folderRedone) await followLibraryRoot();
    let renamed = new Map(batch.renamed || []); // as after an undo (#1075)
    if (folderRedone) renamed = withWholeFolder(renamed);
    const order = handOrder(renamed);
    await rereadAfterBatch(folderRedone ? null : batch.touched);
    sortKeepingHandOrder(order); // the list came back in scan order (#196)
    carrySelection(renamed);
    invalidateCustomColumns();
    exitDiffState();
    syncSelectionUI();
    refreshCustomColumnCells();
  } catch (e) {
    outcome = ["error", msg("activity.redoFailed"), String(e)];
  } finally {
    endUndoProgress(...(outcome || []));
    undoing = false;
    await refreshHistory();
  }
}

// ---- mode tabs ----
// The active mode's panel is the only one shown; entering a mode refreshes its
// panel against the current selection. The table (subject) never changes — only
// the right-hand panel (verb) swaps.
const MODE_REFRESH = {
  // The mask example reads the selection, so it goes stale like TAGGER's own
  // field grid does while a different mode was open (#382).
  renamer: scheduleMaskExample,
  tagger: refreshTagger,
  generator: refreshGenerator,
  exporter: refreshExporter,
  deduplicator: refreshDeduplicator,
};
// TAGGER is the primary tool, so it's the default tab (see index.html). Keep
// this in sync with the tab/panel marked active/visible there.

function setMode(name) {
  setCurrentMode(name);
  // The dock borrows the GENERATOR panel's chain block (#149, #233); this puts
  // it wherever the new mode says it belongs — back in that panel on the way
  // into GENERATOR, into the dock on the way out of it if it is pinned.
  // Which also decides whether the wand is offered at all: the chain belongs to
  // some jobs and not others (#236).
  syncTransformPlacement();
  document.querySelectorAll(".mode-tab").forEach((tab) => {
    tab.classList.toggle("active", tab.dataset.mode === name);
  });
  document.querySelectorAll(".mode-panel").forEach((panel) => {
    panel.hidden = panel.id !== `panel-${name}`;
  });
  // DEDUPLICATOR (#118) is the one mode that takes over the main area: its
  // read-only results replace the file table (and the Files/Preview strip), the
  // way its controls sit in the right panel like every other mode. Leaving it
  // restores the normal table view.
  const dedup = name === "deduplicator";
  document.body.classList.toggle("mode-deduplicator", dedup);
  // TAGGER manages its own scroll/gutter per subtab (#374) — .mode-col's own
  // gutter reservation is redundant dead weight while it's showing.
  document.body.classList.toggle("mode-tagger", name === "tagger");
  if (dedup) {
    // The read-only scan owns the main area; a staged plan's diff-state stays
    // intact underneath — its floating bar just hides until a normal mode returns.
    // Focus leaves the table it hides (#980), or arrows and paste would still
    // reach rows the user cannot see (the mode's shortcut works from a cell).
    if (tableWrap.contains(document.activeElement)) document.activeElement.blur();
    el("files-view").hidden = true;
    el("duplicates-view").hidden = false;
    setDraftVisible(false);
  } else {
    el("duplicates-view").hidden = true;
    showView("files");
    if (diffByPath) setDraftVisible(true);
  }
  // Uncollapse when a tab is clicked, so switching modes always reveals the panel.
  document.body.classList.remove("panel-collapsed");
  (MODE_REFRESH[name] || (() => {}))();
  // The selection bar offers the new job's main button (#936), and the footer
  // drops or brings back the selection DEDUPLICATOR hides (#980).
  updateStatus();
}

// Refresh the TAGGER field grid for the selection. The Discogs card list
// persists across mode switches (a search isn't thrown away when you leave).
function refreshTagger() {
  refreshFieldEditor();
  scheduleNameProbe(); // no-op unless FROM NAME is the open sub-tab
  scheduleTextProbe(); // the same for FROM TEXT, whose counts follow the selection
}

document.querySelectorAll(".mode-tab").forEach((tab) => {
  tab.addEventListener("click", () => setMode(tab.dataset.mode));
});

// Collapse/expand the mode panel to give the table the full width.
el("panel-toggle").addEventListener("click", () => {
  document.body.classList.toggle("panel-collapsed");
});

// Drop the mode-tab labels to icon-only when the labelled tabs no longer fit the
// top bar (#116, #280). Measured with labels shown (compact removed first), so the
// natural width is the yardstick — no oscillation. Keeps a fifth/longer mode
// (DEDUPLICATOR) from ever truncating the bar.
function updateCompactTabs() {
  // Measure row 1 (#343): the tabs now share their row only with the brand and
  // the app actions — the path box dropped to its own row — so the tab-collapse
  // signal is that row overflowing, not the whole (two-row) top bar.
  const bar = document.querySelector(".topbar-main");
  const tabs = document.querySelector(".mode-tabs");
  if (!bar || !tabs) return;
  document.body.classList.remove("compact-tabs");
  // On a shrink the spacer collapses first; once it is spent the row overflows
  // its own width — that overflow, measured with labels shown, is the signal to
  // fall back to icon-only tabs (#280).
  if (bar.scrollWidth > bar.clientWidth) document.body.classList.add("compact-tabs");
  // Centred over the window (#880), the tabs are out of the row's flow, so the
  // row never overflows on their account: the signal is the tabs reaching the
  // wordmark (or the Next badge) on their left.
  const left = [el("edition-badge"), el("brand")].find((n) => n && n.getClientRects().length);
  if (left && tabs.getBoundingClientRect().left < left.getBoundingClientRect().right + 12) {
    document.body.classList.add("compact-tabs");
  }
}
// The bar can overflow rather than shrink, so observing it never fires on a
// viewport shrink — track the viewport (the root element) instead, plus the window
// resize event, and run once at startup.
window.addEventListener("resize", updateCompactTabs);
// The switcher's look (Settings › General) changes its width without any resize.
document.addEventListener("tagrex:mode-tabs-style", updateCompactTabs);
if (window.ResizeObserver) {
  new ResizeObserver(updateCompactTabs).observe(document.documentElement);
}
updateCompactTabs();

// Right-click handling (#132). The webview's native menu (Reload / Inspect
// Element, plus a wall of macOS text services) looks out of place, so it's
// always suppressed. Over a text input or an editing tag cell we show our own
// minimal Cut/Copy/Paste/Select-All menu instead; elsewhere right-click does
// nothing. On macOS a Ctrl-click is an OS-level right-click, so this also keeps
// it from popping a menu (the additive-select modifier there is ⌘).
const editCtx = el("edit-ctx");
let ctxField = null; // the input / editing cell the menu acts on

function hideEditCtx() {
  editCtx.hidden = true;
  ctxField = null;
}

function showEditCtx(x, y, field) {
  ctxField = field;
  // The keys on the right, in this platform's notation (#560); a read-only
  // field can be copied from but not cut or pasted into.
  for (const key of editCtx.querySelectorAll(".ctx-key")) key.textContent = formatCombo(key.dataset.combo);
  const readOnly = !!(field.readOnly || field.disabled || field.getAttribute("contenteditable") === "false");
  editCtx.querySelector('[data-cmd="cut"]').disabled = readOnly;
  const paste = editCtx.querySelector('[data-cmd="paste"]');
  paste.disabled = readOnly;
  // Paste goes muted when there is nothing to paste. Only through the plugin:
  // the web API would raise a permission prompt just to open a menu.
  if (TAURI && !readOnly) {
    TAURI.invoke("plugin:clipboard-manager|read_text")
      .then((res) => {
        const text = typeof res === "string" ? res : (res && res.plainText && res.plainText.text) || "";
        if (ctxField === field) paste.disabled = !text;
      })
      .catch(() => {});
  }
  editCtx.hidden = false;
  // Measure once visible, then clamp so the menu never spills off-screen.
  const r = editCtx.getBoundingClientRect();
  const pad = 8;
  editCtx.style.left = Math.max(pad, Math.min(x, window.innerWidth - r.width - pad)) + "px";
  editCtx.style.top = Math.max(pad, Math.min(y, window.innerHeight - r.height - pad)) + "px";
}

document.addEventListener("contextmenu", (e) => {
  e.preventDefault(); // never show the webview's native menu
  const field = e.target.closest('input, textarea, [contenteditable="true"]');
  if (field) {
    hideFileCtx();
    showEditCtx(e.clientX, e.clientY, field);
    return;
  }
  hideEditCtx();
  // Every file row carries its own menu (#213, #855). Inert while a plan is
  // staged, like every other row gesture — the diff names files, and taking one
  // out from under it would leave the plan talking about something that is gone.
  const tr = diffByPath ? null : e.target.closest("#tracks-body tr");
  if (tr && tr.dataset.path) showFileCtx(e.clientX, e.clientY, tr, e.target.closest("td.editable"));
  else hideFileCtx();
});

// ---- the file column's context menu (#213) ----
const fileCtx = el("file-ctx");
// The paths the open menu acts on, decided when it opens rather than when an
// item is clicked: what the menu is about must be what was on screen when it
// appeared, even if something else moves in between.
let fileCtxPaths = [];
// The row the menu was opened on, which Play plays (#855).
let fileCtxRow = null;
// The tag cell it was opened on, if any: where Paste here lands and what the
// fill copies (#890).
let fileCtxCell = null;

// The file manager's own name for showing a file (#855).
const REVEAL_LABEL = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent || "")
  ? "ctx.revealMac"
  : /Win/.test(navigator.platform || navigator.userAgent || "")
    ? "ctx.revealWindows"
    : "ctx.revealLinux";

function hideFileCtx() {
  fileCtx.hidden = true;
  fileCtxPaths = [];
  fileCtxRow = null;
  fileCtxCell = null;
}

// The selection bar's "..." opens it with no row under the pointer (#936):
// `opts` then names the row Play plays and whether it reads, and `above` is the
// button's rectangle the menu opens over.
function showFileCtx(x, y, tr, td = null, opts = {}) {
  const path = tr ? tr.dataset.path : opts.path;
  // Right-clicking inside the selection acts on all of it; right-clicking
  // outside narrows to that row and SELECTS it, so nothing is ever done to
  // files the user cannot see are involved.
  if (!selection.has(path)) {
    selection.clear();
    selection.add(path);
    setActiveRowByPath(path, false);
    syncSelectionUI();
  }
  fileCtxPaths = selectedPaths();
  fileCtxRow = path;
  const many = fileCtxPaths.length > 1;
  const unreadable = tr ? tr.classList.contains("unreadable") : !!opts.unreadable;
  fileCtx.querySelector('[data-cmd="play"]').disabled = unreadable;
  fileCtx.querySelector('[data-cmd="rename"]').disabled = many || unreadable;
  const reveal = fileCtx.querySelector('[data-cmd="reveal"]');
  reveal.querySelector(".ctx-label").textContent = msg(REVEAL_LABEL);
  reveal.disabled = many;
  fileCtx.querySelector('[data-cmd="hide"] .ctx-label').textContent = many
    ? msg("ctx.removeN", { files: tn("unit.file", fileCtxPaths.length) })
    : msg("ctx.removeFromList");
  fileCtx.querySelector('[data-cmd="trash"] .ctx-label').textContent = many
    ? msg("ctx.trashN", { files: tn("unit.file", fileCtxPaths.length) })
    : msg("ctx.trash");
  // The toolbar's own actions (#563) follow their buttons: Detect BPM goes when
  // it is switched off and rests while a run is on, Clear tags rests with its
  // button. The keys come from the shortcut map, so a rebinding shows here.
  const bpmButton = el("detect-bpm");
  const bpmItem = fileCtx.querySelector('[data-cmd="bpm"]');
  bpmItem.hidden = bpmButton.hidden;
  bpmItem.disabled = bpmRunning() || bpmButton.disabled;
  fileCtx.querySelector('[data-cmd="clear"]').disabled = el("clear-tags").disabled;
  // Blocks of cells (#890): Paste here and the fill need a tag cell to aim at,
  // and the fill a selection of several files to copy it into.
  fileCtxCell =
    td && td.dataset.field && !unreadable
      ? { path, field: td.dataset.field, value: td.textContent.trim(), locked: td.classList.contains("locked") }
      : null;
  const writableCell = fileCtxCell && !fileCtxCell.locked && isTagColumn(fileCtxCell.field);
  // Select the files with this cell's value (#997): any tag cell, empty or not.
  const same = fileCtx.querySelector('[data-cmd="select-same"]');
  same.hidden = !fileCtxCell;
  if (fileCtxCell) {
    same.querySelector(".ctx-label").textContent = msg("ctx.selectSame", { field: columnLabel(fileCtxCell.field) });
  }
  fileCtx.querySelector('[data-cmd="paste-here"]').disabled = !writableCell;
  const fill = fileCtx.querySelector('[data-cmd="fill"]');
  fill.hidden = !(writableCell && many);
  if (!fill.hidden) {
    fill.querySelector(".ctx-label").textContent = msg("ctx.fillField", {
      field: columnLabel(fileCtxCell.field),
      files: tn("unit.file", fileCtxPaths.length),
    });
  }
  for (const key of fileCtx.querySelectorAll(".ctx-key")) {
    key.textContent = formatCombo(key.dataset.combo || comboOf(key.dataset.action));
  }
  fileCtx.hidden = false;
  const r = fileCtx.getBoundingClientRect();
  const pad = 8;
  // Over the bar's button, its right edge on the button's.
  if (opts.above) {
    x = opts.above.right - r.width;
    y = opts.above.top - r.height - 4;
  }
  fileCtx.style.left = Math.max(pad, Math.min(x, window.innerWidth - r.width - pad)) + "px";
  fileCtx.style.top = Math.max(pad, Math.min(y, window.innerHeight - r.height - pad)) + "px";
}

// The value a file shows in a column, a pending edit included: what the cell
// says, which is what "the same value" means to the eye (#997).
function shownValue(track, field) {
  const pending = edits.get(track.path);
  if (pending && pending.has(field)) return String(pending.get(field) ?? "").trim();
  return String(fieldValue(track, field) ?? "").trim();
}

// Select every listed file whose value in `field` is the one `path` shows
// (#997). The filter decides what is listed, so a file it hides is left out;
// the row the menu was opened on stays the active one.
function selectSameValue(path, field) {
  const track = trackAt(path);
  if (!track) return;
  const value = shownValue(track, field);
  const same = tracks.filter((t) => !t.unreadable && matchesFilter(t) && shownValue(t, field) === value);
  if (!same.length) return;
  selection.clear();
  for (const t of same) selection.add(t.path);
  selAnchor = path;
  setActiveRowByPath(path, false);
  syncSelectionUI();
  toast(
    msg(value ? "toast.selectedSame" : "toast.selectedSameEmpty", {
      files: tn("unit.file", same.length),
      field: columnLabel(field),
      value,
    }),
  );
}

// Drop rows from the table without touching disk. The library is the model, so
// this is a filter over it — and a re-read (#212) brings them all back, which is
// what makes "remove from the list" safe to offer beside a deletion.
function dropFromList(paths) {
  const gone = new Set(paths);
  for (const path of gone) {
    selection.delete(path);
    edits.delete(path);
  }
  setTracks(tracks.filter((track) => !gone.has(track.path)));
  if (selection.size === 0) {
    const firstReadable = tracks.find((track) => !track.unreadable);
    if (firstReadable) selection.add(firstReadable.path);
  }
  renderTracks();
  syncSelectionUI();
}

async function trashFiles(paths) {
  const ok = await confirmDialog(
    msg("confirm.trash", { files: tn("unit.file", paths.length) }),
    msg("action.moveToTrash"),
    { danger: true }
  );
  if (!ok) return;
  try {
    const trashed = await invoke("trash_files", { paths });
    dropFromList(trashed);
    toast(msg("toast.trashed", { files: tn("unit.file", trashed.length) }));
  } catch (e) {
    toast(String(e), true);
  }
}

fileCtx.addEventListener("click", (e) => {
  const item = e.target.closest(".ctx-item");
  if (!item) return;
  const paths = fileCtxPaths;
  const row = fileCtxRow;
  const cell = fileCtxCell;
  hideFileCtx();
  if (!paths.length) return;
  if (item.dataset.cmd === "play") {
    if (row) playTrack(row);
  } else if (item.dataset.cmd === "edit") {
    // Opening the menu made `paths` the selection, which is what the panels act on.
    setMode("tagger");
    setSubtab("editor");
  } else if (item.dataset.cmd === "online") {
    setMode("tagger");
    setSubtab("online");
    findOnline();
  } else if (item.dataset.cmd === "select-same") {
    if (cell && row) selectSameValue(row, cell.field);
  } else if (item.dataset.cmd === "rename") {
    openRenameOne(paths[0]);
  } else if (item.dataset.cmd === "reveal") {
    invoke("reveal_file", { path: paths[0] }).catch((e) => toast(String(e), true));
  } else if (item.dataset.cmd === "hide") {
    dropFromList(paths);
    toast(msg("toast.removedFromList", { files: tn("unit.file", paths.length) }));
  } else if (item.dataset.cmd === "trash") {
    trashFiles(paths);
  } else if (item.dataset.cmd === "bpm") {
    // Opening the menu made `paths` the selection, which is what these act on.
    el("detect-bpm").click();
  } else if (item.dataset.cmd === "clear") {
    el("clear-tags").click();
  } else if (item.dataset.cmd === "copy-values") {
    copySelectedValues();
  } else if (item.dataset.cmd === "paste-here") {
    if (cell) pasteHere(cell, paths);
  } else if (item.dataset.cmd === "fill") {
    if (cell) stageCells(planFill(paths, cell.field, cell.value, cellAccepts), "fill");
  }
});

document.addEventListener("mousedown", (e) => {
  if (!fileCtx.hidden && !e.target.closest("#file-ctx")) hideFileCtx();
});

// ---- rename one file (#858) ----
const renameModal = el("rename-modal");
let renamePath = null;

// The name and the extension apart: the extension stays, so only the name is
// offered for editing.
function splitFileName(path) {
  const name = path.split(/[\\/]/).pop();
  const dot = name.lastIndexOf(".");
  return dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ""];
}

function openRenameOne(path) {
  renamePath = path;
  const [stem, ext] = splitFileName(path);
  const input = el("rename-name");
  input.value = stem;
  el("rename-ext").textContent = ext ? msg("renameOne.keepsExt", { ext }) : "";
  el("rename-ext").hidden = !ext;
  renameModal.hidden = false;
  input.focus();
  input.select();
}

function closeRenameOne() {
  renameModal.hidden = true;
  renamePath = null;
}

async function submitRenameOne() {
  const path = renamePath;
  if (!path) return;
  try {
    const plan = await invoke("preview_rename_file", { path, name: el("rename-name").value });
    closeRenameOne();
    if (!plan.changes.length) {
      toast(msg("renameOne.same"));
      return;
    }
    setPreviewPlan(plan);
    // Its own source: the RENAMER rebuilds a "rename" plan from its mask.
    setPreviewSource("renameFile");
    renderPreview(previewPlan);
  } catch (e) {
    toast(String(e), true);
  }
}

el("rename-ok").addEventListener("click", submitRenameOne);
el("rename-cancel").addEventListener("click", closeRenameOne);
el("rename-close").addEventListener("click", closeRenameOne);
renameModal.addEventListener("click", (e) => {
  if (e.target === renameModal) closeRenameOne();
});
el("rename-name").addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    e.preventDefault();
    submitRenameOne();
  } else if (e.key === "Escape") {
    e.preventDefault();
    closeRenameOne();
  }
});
window.addEventListener("scroll", hideFileCtx, true);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") hideFileCtx();
});

// Paste at the caret. Read the clipboard through the Tauri plugin — reading it
// with navigator.clipboard.readText() makes WKWebView pop a system "Paste"
// permission pill (#132). In browser-dev there's no plugin, so fall back to the
// web API there. The insert goes through execCommand so it lands at the caret
// and feeds the cell's normal edit handling.
async function pasteIntoField(field) {
  let text = "";
  try {
    if (TAURI) {
      const res = await TAURI.invoke("plugin:clipboard-manager|read_text");
      text = typeof res === "string" ? res : (res && res.plainText && res.plainText.text) || "";
    } else if (navigator.clipboard && navigator.clipboard.readText) {
      text = (await navigator.clipboard.readText()) || "";
    }
  } catch (_) {
    text = "";
  }
  // Several cells pasted into a table cell are a block, as with the keys (#890).
  if (field && field.matches && field.matches("td.editable") && field.isContentEditable) {
    const matrix = parseTsv(text);
    if (matrix && isBlock(matrix)) {
      pasteBlockAt(field, matrix);
      return;
    }
  }
  if (field && field.focus) field.focus();
  if (text) document.execCommand("insertText", false, text);
}

// Act on mousedown (fires before the field loses its selection) and keep the
// field focused so execCommand targets it.
editCtx.addEventListener("mousedown", (e) => {
  const item = e.target.closest(".ctx-item");
  if (!item || item.disabled) return;
  e.preventDefault();
  const field = ctxField;
  if (field && field.focus) field.focus();
  const cmd = item.dataset.cmd;
  if (cmd === "cut") document.execCommand("cut");
  else if (cmd === "copy") document.execCommand("copy");
  else if (cmd === "selectall") document.execCommand("selectAll");
  else if (cmd === "paste") pasteIntoField(field);
  hideEditCtx();
});

// Dismiss on any outside interaction.
document.addEventListener("mousedown", (e) => {
  if (!editCtx.hidden && !e.target.closest("#edit-ctx")) hideEditCtx();
});
window.addEventListener("scroll", hideEditCtx, true);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") hideEditCtx();
});

// ---- blocks of cells (#890) ----
// Values go out of the table and come back in as spreadsheet text (cellrange.js
// reads and writes it). A block or a fill changes many files at once, so it is
// staged as an ordinary preview and written by Apply as one undo batch, like
// EDITOR's changes; only a single typed cell is written at once (#507).

// Whether `key` of `path` can take `value`: tag columns of readable files, with
// the same check a typed cell gets. The file name, derived and mask columns
// hold no tag to write.
function cellAccepts(path, key, value) {
  const track = trackAt(path);
  if (!track || track.unreadable) return "readonly";
  if (!isTagColumn(key)) return "readonly";
  if (pairFieldsOf(key)) return pairEdits(key, value, pairPartValid) ? "ok" : "invalid";
  return validateFieldValue(key, value).ok ? "ok" : "invalid";
}

// The selected files as rows of the visible columns, in the table's order.
function selectedValuesTsv() {
  const rows = [];
  for (const path of viewPaths) {
    if (!selection.has(path)) continue;
    const track = trackAt(path);
    if (track) rows.push(visibleColumns.map((key) => fieldValue(track, key)));
  }
  return { text: encodeTsv(rows), files: rows.length };
}

async function copySelectedValues() {
  const { text, files } = selectedValuesTsv();
  if (!files) return;
  try {
    await navigator.clipboard.writeText(text);
  } catch (e) {
    // An engine that refuses the async API: copy through a selection.
    const area = document.createElement("textarea");
    area.value = text;
    document.body.append(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }
  toast(msg("cells.copied", { files: tn("unit.file", files) }));
}

// Copy is the selection's when nothing else would be copied: no cell or field
// is being typed in, no text is selected, and no window is over the table.
function copyTakesSelection() {
  if (diffByPath || !selection.size || document.body.classList.contains("mode-deduplicator")) return false;
  const active = document.activeElement;
  if (active && (active.isContentEditable || active.matches("input, textarea, select"))) return false;
  if (active && active !== document.body && !tableWrap.contains(active)) return false;
  const text = window.getSelection();
  if (text && !text.isCollapsed && String(text)) return false;
  return el("settings").hidden && !document.querySelector(".modal-backdrop:not([hidden])");
}

// The keys reach the page as a keydown in a browser; in the macOS app the Edit
// menu's Copy may take them first and send a copy event instead, and WebKit
// only enables that menu item when the page claims the copy in `beforecopy`.
document.addEventListener("keydown", (e) => {
  if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey || e.code !== "KeyC") return;
  if (!copyTakesSelection()) return;
  e.preventDefault();
  copySelectedValues();
});
document.addEventListener("beforecopy", (e) => {
  if (copyTakesSelection()) e.preventDefault();
});
document.addEventListener("copy", (e) => {
  if (!copyTakesSelection() || !e.clipboardData) return;
  const { text, files } = selectedValuesTsv();
  if (!files) return;
  e.preventDefault();
  e.clipboardData.setData("text/plain", text);
  toast(msg("cells.copied", { files: tn("unit.file", files) }));
});

async function readClipboardText() {
  try {
    if (TAURI) {
      const res = await TAURI.invoke("plugin:clipboard-manager|read_text");
      return typeof res === "string" ? res : (res && res.plainText && res.plainText.text) || "";
    }
    if (navigator.clipboard && navigator.clipboard.readText) return (await navigator.clipboard.readText()) || "";
  } catch (_) {
    /* nothing readable on the clipboard */
  }
  return "";
}

// The files on screen from `path` down, unreadable ones included: they keep
// their line of a pasted block, though they take nothing from it.
function rowsFrom(path) {
  const shown = viewItems.filter((item) => item.kind === "track").map((item) => item.track.path);
  const start = shown.indexOf(path);
  return start < 0 ? [path] : shown.slice(start);
}

function columnsFrom(field) {
  const start = visibleColumns.indexOf(field);
  return start < 0 ? [field] : visibleColumns.slice(start);
}

// Stage what a paste or a fill planned, and say what it left out.
async function stageCells(plan, kind) {
  if (diffByPath) return;
  const notes = [];
  if (plan.readonly) notes.push({ text: msg("cells.skippedReadonly", { cells: tn("unit.cell", plan.readonly) }), problem: false });
  if (plan.invalid) notes.push({ text: msg("cells.skippedInvalid", { cells: tn("unit.cell", plan.invalid) }), problem: true });
  if (plan.rowsLeft) notes.push({ text: msg("cells.rowsLeft", { lines: tn("unit.line", plan.rowsLeft) }), problem: true });
  if (plan.colsLeft) notes.push({ text: msg("cells.colsLeft", { columns: tn("unit.column", plan.colsLeft) }), problem: true });
  if (!plan.edits.length) {
    report(msg("cells.nothing"), notes);
    return;
  }
  // A typed cell still being written is not folded into this plan.
  await cellWrites;
  // A number/total value (#972) is the edits to the fields it states.
  plan = {
    ...plan,
    edits: plan.edits.flatMap((edit) =>
      pairFieldsOf(edit.field)
        ? (pairEdits(edit.field, edit.value, pairPartValid) || []).map(([field, value]) => ({ path: edit.path, field, value }))
        : [edit]
    ),
  };
  for (const { path, field, value } of plan.edits) {
    if (!edits.has(path)) edits.set(path, new Map());
    edits.get(path).set(field, value);
  }
  await previewEdits();
  if (!diffByPath) {
    // Nothing staged (every value already in the files, or a refusal): the
    // values must not linger as pending edits for the next preview to pick up.
    for (const { path, field } of plan.edits) {
      const pending = edits.get(path);
      if (!pending) continue;
      pending.delete(field);
      if (pending.size === 0) edits.delete(path);
    }
    renderTracks();
    if (!(previewPlan && previewPlan.locked_skipped && previewPlan.locked_skipped.length)) toast(msg("cells.unchanged"));
    return;
  }
  if (notes.length) {
    const title = msg(kind === "fill" ? "cells.filled" : "cells.pasted", { values: tn("unit.value", plan.edits.length) });
    report(title, notes);
  }
}

// Lay a block over the table from cell `td`, which is being edited: its own
// edit gives way to the block's first value.
function pasteBlockAt(td, matrix) {
  const { path, field } = td.dataset;
  endCellSuggest();
  cancelCellEdit(td);
  td.contentEditable = "false";
  td.blur();
  stageCells(planBlockPaste(matrix, rowsFrom(path), columnsFrom(field), cellAccepts), "paste");
}

// A paste of several cells into a cell being edited is a block; one value is
// ordinary text for that cell and is left to the field.
tracksBody.addEventListener("paste", (e) => {
  const td = e.target.closest && e.target.closest("td.editable");
  if (!td || !td.isContentEditable || !e.clipboardData) return;
  const matrix = parseTsv(e.clipboardData.getData("text/plain"));
  if (matrix === null) {
    e.preventDefault();
    toast(msg("cells.tooLarge"), true);
    return;
  }
  if (!isBlock(matrix)) return;
  e.preventDefault();
  pasteBlockAt(td, matrix);
});

// The row menu's Paste here, on cell `cell` of a row: a block lands from that
// cell; one value fills that column of the selection when the row is part of a
// selection of several files, else goes into the one cell.
async function pasteHere(cell, paths) {
  const text = await readClipboardText();
  if (!text) {
    toast(msg("cells.empty"), true);
    return;
  }
  const matrix = parseTsv(text);
  if (matrix === null) {
    toast(msg("cells.tooLarge"), true);
    return;
  }
  if (!isBlock(matrix) && paths.length > 1 && paths.includes(cell.path)) {
    stageCells(planFill(paths, cell.field, matrix[0][0], cellAccepts), "fill");
    return;
  }
  stageCells(planBlockPaste(matrix, rowsFrom(cell.path), columnsFrom(cell.field), cellAccepts), "paste");
}

// ---- diff-state action bar (#117) ----
el("dup-scan").addEventListener("click", runDuplicateScan);
el("diff-discard").addEventListener("click", discardPreview);
// "Show old values" (#80 Q1): reveal the struck-through old value under each
// changed cell. A density toggle over the default single-line (new-only) diff.
el("diff-show-old").addEventListener("change", (e) => {
  el("tracks").classList.toggle("show-old", e.target.checked);
});

// ---- wire up ----
// One button, two roles (#177): what it does is what its label says.
el("lib-action").addEventListener("click", () =>
  libraryIsDirty() ? openLibrary() : browseForFolder()
);
el("lib-refresh").addEventListener("click", refreshLibrary);
el("lib-add").addEventListener("click", chooseFolderToAdd);
el("root-display").addEventListener("click", editRootPath);
el("root-recent").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleRecentMenu();
});
document.addEventListener("click", (e) => {
  const menu = el("root-recent-menu");
  if (!menu.hidden && !menu.contains(e.target)) closeRecentMenu();
});

applyBtn.addEventListener("click", apply);
undoBtn.addEventListener("click", () => undo());
redoBtn.addEventListener("click", redo);
el("fields-add").addEventListener("click", addCustomField);
el("fields-add-toggle").addEventListener("click", openAddField);
el("fields-add-cancel").addEventListener("click", closeAddField);
// Enter commits the field; Escape collapses the row (#114).
for (const id of ["fields-new-name", "fields-new-value"]) {
  el(id).addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      addCustomField();
    } else if (e.key === "Escape") {
      e.preventDefault();
      closeAddField();
    }
  });
}
el("fields-apply").addEventListener("click", applyFieldEditor);
el("fields-write-next").addEventListener("click", writeFieldEditorAndNext);
// Clear tags lives on the table toolbar and in the file menu, in every mode;
// EDITOR has no button of its own for it (#876).
el("clear-tags").addEventListener("click", previewClearTags);
el("export-kind").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-fmt]");
  if (btn) setExportKind(btn.dataset.fmt);
});
// TAGGER sub-tabs: ONLINE (a metadata source), EDITOR (tag fields + cover),
// FROM NAME (the file's own name, #139) — three ways to the same outcome.
function setSubtab(name) {
  document.querySelectorAll(".subtab").forEach((t) => t.classList.toggle("active", t.dataset.subtab === name));
  document.querySelectorAll(".subtab-panel").forEach((p) => {
    p.hidden = p.id !== `subtab-${name}`;
  });
  // The probe is only computed while it's on screen; opening the tab is when it
  // has to catch up with the current selection and pattern.
  if (name === "filename") refreshNameProbe();
  if (name === "fromtext") refreshTextProbe();
  // A cover fetched in ONLINE is staged while EDITOR is out of sight; the image
  // set shows the staged one, so it is read again on the way in (#893).
  if (name === "editor") refreshCoverWell();
  // Each sub-tab is its own chain context — ONLINE and FROM NAME have one,
  // EDITOR deliberately has none (#236).
  syncTransformPlacement();
  // The selection bar offers this sub-tab's main button, if it has one (#936).
  syncSelectionBar();
}
document.querySelectorAll(".subtab").forEach((tab) => {
  tab.addEventListener("click", () => setSubtab(tab.dataset.subtab));
});


document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  // Settings sheet takes precedence.
  if (!el("settings").hidden) {
    cancelSettings();
    return;
  }
  // Esc interrupts an in-progress search sweep (#108) — e.g. the wanted release
  // is already visible. Don't hijack Esc while editing a cell.
  const editing = document.activeElement && document.activeElement.isContentEditable;
  if (!editing && searchBusy()) {
    stopLoading();
    e.preventDefault();
  }
});

// Esc lets go of a staged plan, as Discard (⌘⌫) does (#533), when nothing else
// Esc closes is open. Decided in the capture phase: the menus and popovers close
// themselves on Esc in their own handlers, and checked after them one press
// would close a menu and throw the plan away with it.
//
// While BPM detection runs, Esc stops it instead, as its Stop does (#539), and
// leaves alone any plan already staged: the run stages its own when it ends,
// and the next Esc lets go of that.
//
// While a folder is opened or re-read, Esc stops that, as the card's Stop does
// (#929), even from the path field the folder was opened from: nothing else
// in the window is worth Esc while the whole table waits on the listing.
const ESC_POPUPS = [
  "file-ctx",
  "edit-ctx",
  "group-menu",
  "columns-menu",
  "pl-volume-pop",
  "ph-menu",
  "preset-menu",
  "query-preset-menu",
];
window.addEventListener(
  "keydown",
  (e) => {
    if (e.key !== "Escape" || e.isComposing) return;
    const detecting = bpmRunning();
    const listing = listingStoppable();
    const deduping = duplicateScanStoppable();
    const exporting = lyricsExportStoppable();
    // A report or error waiting to be dismissed closes first (#562), so the
    // plan it describes isn't thrown away under it.
    const sticky = !el("toast").hidden && !el("toast-close").hidden;
    if (!diffByPath && !detecting && !sticky && !listing && !deduping && !exporting) return;
    const active = document.activeElement;
    const typing =
      active && (active.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(active.tagName));
    const popupOpen =
      ESC_POPUPS.some((id) => el(id) && !el(id).hidden) ||
      !!document.querySelector(".sg-menu:not([hidden]), .modal-backdrop:not([hidden])") ||
      !el("settings").hidden;
    if (popupOpen) return;
    if (listing) {
      e.preventDefault();
      // The path field's own Esc puts back what is open, mid-open.
      e.stopPropagation();
      stopListing();
      return;
    }
    if (typing || searchBusy()) return;
    if (sticky) {
      e.preventDefault();
      dismissStickyToast();
      return;
    }
    if (detecting) {
      e.preventDefault();
      stopBpm();
      return;
    }
    if (exporting) {
      e.preventDefault();
      stopLyricsExport();
      return;
    }
    // A duplicate scan stops as a listing does (#985).
    if (deduping) {
      e.preventDefault();
      stopDuplicateScan();
      return;
    }
    // DEDUPLICATOR hides the plan's bar (#980): a plan out of sight is not
    // thrown away by a key meant for something on screen.
    if (inDeduplicator()) return;
    const discard = el("diff-discard");
    if (discard && !discard.disabled) {
      e.preventDefault();
      discard.click();
    }
  },
  true,
);

// ⌘/Ctrl+A selects every row the table lists, not the whole page (#345). Without
// this the browser's own select-all fires and text-highlights the entire UI.
// The shortcut registry runs it (#432): it leaves a text field its own
// select-all, stays out while Settings or a dialog is open, and matches the
// physical key, so a Cyrillic layout no longer breaks it.
function selectAllRows() {
  // DEDUPLICATOR hides the rows it would select (#980); there the keys select
  // its own results instead (#981).
  if (inDeduplicator()) {
    selectAllDuplicates();
    return;
  }
  // While diffing, the sel column is the apply scope (#117), so select all of it.
  if (diffByPath) {
    setApplySelection(new Set(diffByPath.keys()));
    for (const tr of tracksBody.querySelectorAll("tr.staged")) {
      const cb = tr.querySelector(".apply-tick");
      if (cb) cb.checked = true;
    }
    updateDiffBar();
    return;
  }
  for (const path of viewPaths) selection.add(path);
  syncSelectionUI();
}

// Open a native folder chooser (Tauri dialog plugin). The scanner recurses into
// subfolders, so picking a folder loads everything under it. Outside Tauri
// (browser dev) there's no native dialog — fall back to focusing the path field.
async function browseForFolder() {
  const dialog = window.__TAURI__ && window.__TAURI__.dialog;
  if (!dialog) {
    // Browser development has no native chooser: open the field instead, which
    // is the only way in there.
    toast(msg("app.typePath"));
    editRootPath();
    return;
  }
  try {
    const picked = await dialog.open({ directory: true, multiple: false });
    if (!picked) return; // user cancelled
    rootInput.value = picked;
    await openLibrary();
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- reorder files by dragging the File cell ----
// Implemented with mouse events (not HTML5 drag-and-drop) because WKWebView,
// the macOS Tauri webview, doesn't drive native DnD reliably. Mouse events
// behave identically everywhere.
let dragPath = null;
// Every path being dragged (#349): the whole selection when the grabbed row is
// part of it, otherwise just that one row. A Set for the hover test; the drop
// recovers their order from `tracks`.
let dragPaths = new Set();
// Where the dragged row would land: { path: hovered row, below: true if it
// drops after that row (cursor in its lower half), false if before it }.
let dropInfo = null;

function rowUnder(clientX, clientY) {
  // Not named `el`: that is the imported element lookup now (#143).
  const under = document.elementFromPoint(clientX, clientY);
  return under && under.closest("#tracks-body tr");
}

function clearDropMarkers() {
  tracksBody.querySelectorAll("tr").forEach((tr) => tr.classList.remove("drop-above", "drop-below"));
}

tracksBody.addEventListener("mousedown", (e) => {
  if (diffByPath) return; // no manual reorder while reviewing a staged diff
  const cell = e.target.closest("td.file");
  if (!cell) return;
  e.preventDefault(); // don't start a text selection
  dragPath = cell.closest("tr").dataset.path;
  // Drag the whole selection when the grabbed row belongs to it (#349),
  // otherwise just the row under the cursor. Dragging an unselected row does
  // not change what is selected.
  dragPaths =
    selection.has(dragPath) && selection.size > 1 ? new Set(selection) : new Set([dragPath]);
  for (const tr of tracksBody.querySelectorAll("tr")) {
    if (dragPaths.has(tr.dataset.path)) tr.classList.add("dragging");
  }
  document.addEventListener("mousemove", onDragMove);
  document.addEventListener("mouseup", onDragUp);
});

function onDragMove(e) {
  clearDropMarkers();
  dropInfo = null;
  const row = rowUnder(e.clientX, e.clientY);
  // Skip group headers and any row being dragged — a block can't drop onto itself.
  if (!row || !row.dataset.path || dragPaths.has(row.dataset.path)) return;
  const rect = row.getBoundingClientRect();
  const below = e.clientY > rect.top + rect.height / 2;
  row.classList.add(below ? "drop-below" : "drop-above");
  dropInfo = { path: row.dataset.path, below };
}

function onDragUp() {
  document.removeEventListener("mousemove", onDragMove);
  document.removeEventListener("mouseup", onDragUp);
  clearDropMarkers();
  tracksBody.querySelectorAll("tr").forEach((tr) => tr.classList.remove("dragging"));
  const moving = dragPaths;
  const drop = dropInfo;
  dragPath = null;
  dragPaths = new Set();
  dropInfo = null;
  if (!moving.size || !drop) return;

  // The dragged rows in their current order, and everything else. The drop
  // target is never one of the dragged rows (the hover test skips them), so it
  // is in `rest`.
  const moved = tracks.filter((t) => moving.has(t.path));
  const rest = tracks.filter((t) => !moving.has(t.path));
  if (!moved.length) return;
  const targetIndex = rest.findIndex((t) => t.path === drop.path);
  if (targetIndex < 0) return; // target vanished; leave the order untouched
  rest.splice(drop.below ? targetIndex + 1 : targetIndex, 0, ...moved);
  tracks.splice(0, tracks.length, ...rest); // rewrite the shared array in place
  reindexTracks(); // the list is the same files in a new order (#184)
  // The dragged row supersedes the sort for itself, not for the library (#198):
  // clearing the sort key also released the folder order, so moving one file
  // moved every group.
  setManualOrder(true);
  renderTracks();
}

// ---- select by dragging over the table (#731) ----
// Pressing a tag cell and dragging selects every row from the pressed one to the
// one under the pointer, the way a file manager's band does; with ⌘/Ctrl the band
// is added to what was selected. The File cell keeps its own drag, the row
// reorder above. Rows are counted in the model's order (`viewPaths`), so a band
// covers rows the windowed table has not drawn and rows in a collapsed folder,
// exactly like a Shift-range — which is what it is built on.
const BAND_THRESHOLD = 4; // px before a press counts as a drag, so a click stays a click
const BAND_EDGE = 32; // px from the table's top or bottom edge where it scrolls itself
const BAND_MAX_SPEED = 18; // px a frame at (or past) the edge
let band = null;

tracksBody.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.shiftKey || diffByPath) return;
  if (e.target.closest("td.file, td.sel, tr.group-head")) return;
  const cell = e.target.closest("td");
  if (!cell || cell.isContentEditable) return; // a cell being edited owns the mouse
  const tr = cell.closest("tr");
  if (!tr || !tr.dataset.path || tr.classList.contains("unreadable")) return;
  if (!viewPathIndex.has(tr.dataset.path)) return;
  band = {
    start: tr.dataset.path,
    startY: e.clientY,
    add: e.metaKey || e.ctrlKey,
    active: false,
    index: viewPathIndex.get(tr.dataset.path),
    pointer: { x: e.clientX, y: e.clientY },
    frame: 0,
  };
  document.addEventListener("mousemove", onBandMove);
  document.addEventListener("mouseup", onBandUp);
});

// A band can also start in the empty area below the rows (#784), the same area
// where a plain click deselects (#346): the `#files-view` background or a
// windowing spacer row. It is anchored on the row nearest the press, the last
// one when the press is below them all, and selects nothing until the pointer
// reaches a row, so dragging up from below takes in the rows from the bottom.
tableWrap.addEventListener("mousedown", (e) => {
  if (e.button !== 0 || e.shiftKey || diffByPath || !viewPaths.length) return;
  const tr = e.target.closest("tr");
  if (e.target !== tableWrap && !(tr && tr.classList.contains("spacer"))) return;
  // A press on the wrapper's own scrollbar lands on the wrapper too.
  const box = tableWrap.getBoundingClientRect();
  if (e.clientX - box.left >= tableWrap.clientLeft + tableWrap.clientWidth) return;
  if (e.clientY - box.top >= tableWrap.clientTop + tableWrap.clientHeight) return;
  const near = bandIndexAt(e.clientX, e.clientY);
  const start = near === null ? viewPaths.length - 1 : near;
  band = {
    start: viewPaths[start],
    startY: e.clientY,
    add: e.metaKey || e.ctrlKey,
    active: false,
    fromEmpty: true,
    index: null,
    pointer: { x: e.clientX, y: e.clientY },
    frame: 0,
  };
  document.addEventListener("mousemove", onBandMove);
  document.addEventListener("mouseup", onBandUp);
});

// The index in `viewPaths` of the row under the pointer, clamped into the table
// so a pointer held above or below it still names the edge row. Null over a
// group header or the empty area past the last row, which keeps the band as is.
function bandIndexAt(x, y) {
  const box = tableWrap.getBoundingClientRect();
  const head = tableWrap.querySelector("thead");
  const top = box.top + (head ? head.getBoundingClientRect().height : 0) + 1;
  const row = rowUnder(Math.min(Math.max(x, box.left + 1), box.right - 1), Math.min(Math.max(y, top), box.bottom - 1));
  if (!row || !row.dataset.path || !viewPathIndex.has(row.dataset.path)) return null;
  return viewPathIndex.get(row.dataset.path);
}

function onBandMove(e) {
  if (!band) return;
  band.pointer = { x: e.clientX, y: e.clientY };
  if (!band.active) {
    if (Math.abs(e.clientY - band.startY) < BAND_THRESHOLD) return;
    band.active = true;
    document.body.classList.add("band-selecting");
    window.getSelection()?.removeAllRanges();
    // Start from the pressed row alone, on top of the selection when adding.
    if (!band.add) selection.clear();
    anchorSelection(band.start);
    // From the empty area nothing is under the pointer yet: fitBand selects the
    // range once it reaches a row.
    if (!band.fromEmpty) selectRangeFromAnchor(band.index, band.index);
    syncSelectionUI();
    band.frame = requestAnimationFrame(bandTick);
  }
  e.preventDefault();
  fitBand();
}

// Fit the band to the row under the pointer. Called on every pointer move, and
// on every frame of an auto-scroll, which moves rows under a pointer held still.
function fitBand() {
  const index = bandIndexAt(band.pointer.x, band.pointer.y);
  if (index === null || index === band.index) return;
  band.index = index;
  selectRangeFromAnchor(viewPathIndex.get(band.start), index);
  syncSelectionUI();
}

// One frame of the drag: scroll when the pointer is near an edge. Runs every
// frame while the drag lasts, because a pointer held still at the edge keeps
// scrolling new rows under itself.
function bandTick() {
  if (!band || !band.active) return;
  const box = tableWrap.getBoundingClientRect();
  const y = band.pointer.y;
  let speed = 0;
  if (y < box.top + BAND_EDGE) speed = -Math.min(BAND_MAX_SPEED, ((box.top + BAND_EDGE - y) / BAND_EDGE) * BAND_MAX_SPEED);
  else if (y > box.bottom - BAND_EDGE)
    speed = Math.min(BAND_MAX_SPEED, ((y - (box.bottom - BAND_EDGE)) / BAND_EDGE) * BAND_MAX_SPEED);
  if (speed) {
    tableWrap.scrollTop += Math.round(speed) || Math.sign(speed);
    // The windowed table draws the rows that just scrolled in on its own scroll
    // handler; draw them now so the row under the pointer exists this frame.
    renderWindow();
    fitBand();
  }
  band.frame = requestAnimationFrame(bandTick);
}

function onBandUp() {
  document.removeEventListener("mousemove", onBandMove);
  document.removeEventListener("mouseup", onBandUp);
  const finished = band;
  band = null;
  if (!finished || !finished.active) return; // a plain click: the click handler selects
  cancelAnimationFrame(finished.frame);
  document.body.classList.remove("band-selecting");
  // The browser still fires a click where the button came up — on a row it would
  // reselect that row alone, on the empty area it would clear the selection.
  // That click comes straight after this mouseup, before any timer; released
  // outside the window there is none, so the swallow must not outlive the turn.
  const swallow = (e) => e.stopPropagation();
  window.addEventListener("click", swallow, { capture: true, once: true });
  setTimeout(() => window.removeEventListener("click", swallow, { capture: true }), 0);
  // The pressed row stays the anchor, so a following Shift-click extends the band.
  const last = viewPaths[finished.index];
  if (last) setActiveRowByPath(last, true);
}

rootInput.addEventListener("input", updateLibAction);
rootInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") openLibrary();
  // Escape abandons the edit: back to what is open, and out of the field.
  if (e.key === "Escape") {
    rootInput.value = openedRoot;
    leaveRootEdit();
  }
});
// Leaving the field returns the indicator, unless what was typed is still
// unopened — that has to stay visible while the button offers to open it.
rootInput.addEventListener("blur", leaveRootEdit);
renderRootDisplay();
updateLibAction();
// The bar narrows with the window, so what fits changes with it (#182).
window.addEventListener("resize", fitRootDisplay);
el("root-recent").hidden = recentRoots().length === 0;
selectAll.addEventListener("change", () => {
  const on = selectAll.checked;
  // While diffing the header box toggles the whole apply scope, not selection.
  if (diffByPath) {
    setApplySelection(new Set(on ? diffByPath.keys() : []));
    for (const tr of tracksBody.querySelectorAll("tr.staged")) {
      const cb = tr.querySelector(".apply-tick");
      if (cb) cb.checked = on;
    }
    updateDiffBar();
    return;
  }
  // Every file the table lists, not just the rows on screen (#189) — including
  // the ones inside a collapsed folder, which select-all covered when they were
  // hidden rows too.
  for (const path of viewPaths) {
    if (on) selection.add(path);
    else selection.delete(path);
  }
  syncSelectionUI();
});
// Direct checkbox clicks feed the selection set — or, while diffing, the
// per-row apply scope (the sel column's meaning switches in diff-state, #117).
tracksBody.addEventListener("change", (e) => {
  const cb = e.target.closest(".sel input[type=checkbox]");
  if (!cb) return;
  if (diffByPath) {
    // Only a staged row has an apply tick. A row outside the plan keeps its own
    // (inert) selection box while diffing (#186), so ignore it here.
    if (!diffByPath.has(cb.dataset.path)) return;
    if (cb.checked) applySelection.add(cb.dataset.path);
    else applySelection.delete(cb.dataset.path);
    updateDiffBar();
    return;
  }
  if (cb.checked) selection.add(cb.dataset.path);
  else selection.delete(cb.dataset.path);
  syncSelectionUI();
});

// ---- row selection ----
// The `selection` set is the source of truth (see its declaration). On top of
// checkboxes, clicking a row selects it the way a file list does (click = only
// this row, ⌘/Ctrl = toggle, Shift = range); double-clicking a group's name
// toggles that whole group. Editing a cell is a deliberate double-click, so the
// single click is free for selection.
let selAnchor = null; // path of the last row clicked, for Shift-range
// What a Shift-range is added to: the selection as a ⌘/Ctrl click left it,
// without the anchor. A file list keeps an earlier block when a second one is
// started with ⌘ and extended with Shift — select 1–25, ⌘-click 27, Shift-click
// 51 and both blocks stay; only the range from the anchor moves as Shift-clicks
// repeat. A plain click starts over with nothing under it.
let selBase = new Set();

// Select `base` plus the rows from the anchor through index `to`. Only what is
// still selected of the base counts, so a selection changed some other way since
// (Select all, a folder opened) is not brought back by a stale base.
function selectRangeFromAnchor(from, to) {
  const keep = [...selBase].filter((p) => selection.has(p));
  selection.clear();
  for (const p of keep) selection.add(p);
  const [lo, hi] = from <= to ? [from, to] : [to, from];
  for (let i = lo; i <= hi; i++) selection.add(viewPaths[i]);
}

// Make `path` the anchor of the next Shift-range, with the rest of the current
// selection as what that range is added to.
function anchorSelection(path) {
  selAnchor = path;
  selBase = new Set(selection);
  selBase.delete(path);
}

function rowCheckbox(tr) {
  return tr.querySelector(".sel input[type=checkbox]");
}

// Push the `selection` set onto the checkboxes + row highlight, set the
// select-all tri-state, and refresh the status count. Called after any change.
// What the DOM was last told about the selection, so a change can be applied to
// the rows it actually concerns (#184). Walking every row to toggle a class is
// most of what a row click cost on a library of a few thousand.
let paintedSelection = new Set();

function syncSelectionUI() {
  // Only the rows on screen can be painted; the ones off it are built from the
  // selection when they scroll in (#189). The tri-state still speaks for the
  // whole table, so its count comes from the model.
  for (const [path, tr] of renderedRows) {
    const on = selection.has(path);
    if (on !== paintedSelection.has(path)) {
      const cb = rowCheckbox(tr);
      if (cb) cb.checked = on;
      tr.classList.toggle("selected", on);
    }
  }
  paintedSelection = new Set(selection);
  let checked = 0;
  for (const path of viewPaths) if (selection.has(path)) checked += 1;
  selectAll.checked = checked > 0 && checked === viewPaths.length;
  selectAll.indeterminate = checked > 0 && checked < viewPaths.length;
  updateStatus();
  // Mode-panel headings show a selection count ("— N selected"); they otherwise
  // only refresh on mode entry, so keep them live as the selection changes.
  updatePanelCounts();
  // The TAGGER field grid shows the current selection's values, so keep it in
  // step as the selection changes while that mode is open — and so does the
  // FROM NAME probe, which reads the first selected file's name.
  if (currentMode === "tagger") {
    refreshFieldEditor();
    scheduleNameProbe();
    scheduleTextProbe();
    // An expanded release card compares its listed lengths against the selected
    // files (#188), so the deltas go stale the moment the selection moves.
    refreshReleaseMatches();
  }
  // RENAMER's mask example reads the first selected track (#382).
  if (currentMode === "renamer") scheduleMaskExample();
}

// Selection-dependent counts in the GENERATOR/EXPORTER panel headings. Cheap
// text updates safe to run on every selection change (the panels stay in the
// DOM even while hidden); the full panel refresh still happens on mode entry.
function updatePanelCounts() {
  const count = selectedPaths().length;
  // One noun for one selection in every head (#593).
  el("transform-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
  el("autonum-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
  el("vinyl-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
  el("export-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
}

function selectRow(tr, e) {
  if (tr.classList.contains("unreadable")) return; // inert — can't be selected
  const path = tr.dataset.path;
  if (e.shiftKey && selAnchor) {
    // The range runs over the model's order, so it spans files whose rows are
    // off screen or inside a collapsed folder (#189).
    const b = viewPathIndex.get(path);
    const a = viewPathIndex.has(selAnchor) ? viewPathIndex.get(selAnchor) : b;
    selectRangeFromAnchor(a, b);
  } else if (e.metaKey || e.ctrlKey) {
    if (selection.has(path)) selection.delete(path);
    else selection.add(path);
    anchorSelection(path);
  } else {
    selection.clear();
    selection.add(path);
    anchorSelection(path);
  }
  syncSelectionUI();
  setActiveRow(tr, true); // clicking a row also makes it the keyboard-nav anchor
}

// Which selection gesture a group-header click carries: Shift = extend a range,
// ⌘/Ctrl = add/toggle, otherwise replace. Mirrors row-click modifiers.
function groupSelectMode(e) {
  if (e.shiftKey) return "range";
  if (e.metaKey || e.ctrlKey) return "add";
  return "replace";
}

// Select a whole folder from its group header (#130, #131), by `mode`:
//  - "replace": the selection becomes exactly this folder's files.
//  - "add" (⌘/Ctrl): toggle this folder in/out, leaving other groups alone.
//  - "range" (Shift): extend from the anchor row through this whole folder,
//    selecting everything in between — the standard Shift-range behaviour.
// The group is expanded first so the choice is visible; replace/add drop the
// anchor on the folder's first file so a following Shift extends from there,
// while range keeps the existing anchor (as a range extension should).
function selectGroup(key, mode) {
  if (collapsedGroups.has(key)) toggleGroup(key); // reveal what's being selected
  const paths = groupPaths.get(key) || [];
  if (paths.length === 0) return;
  const gStart = viewPathIndex.get(paths[0]);
  const gEnd = viewPathIndex.get(paths[paths.length - 1]);
  if (mode === "range") {
    let a = selAnchor && viewPathIndex.has(selAnchor) ? viewPathIndex.get(selAnchor) : -1;
    if (a < 0) a = gStart;
    // From the anchor through the whole folder, whichever side of it — or
    // around it — the folder is.
    selectRangeFromAnchor(Math.min(a, gStart), Math.max(a, gEnd));
  } else if (mode === "add") {
    const allSelected = paths.every((p) => selection.has(p));
    for (const p of paths) {
      if (allSelected) selection.delete(p);
      else selection.add(p);
    }
    anchorSelection(paths[0]);
  } else {
    selection.clear();
    for (const p of paths) selection.add(p);
    anchorSelection(paths[0]);
  }
  syncSelectionUI();
}

// Enter edit mode on a cell and select its text (double-click, per the hint).
function beginCellEdit(cell) {
  cell.contentEditable = "true";
  cell.focus();
  // Read the library's values for this column once per edit, not per keystroke
  // (#63). Nothing shows until something is typed.
  openCellSuggest(cell);
  const range = document.createRange();
  range.selectNodeContents(cell);
  const sel = window.getSelection();
  sel.removeAllRanges();
  sel.addRange(range);
}

tracksBody.addEventListener("click", (e) => {
  if (diffByPath) return; // rows are inert while a staged diff is under review
  if (e.target.closest("td.sel")) return; // checkbox toggle → change listener
  const groupHead = e.target.closest("tr.group-head");
  if (groupHead) {
    // The caret has its own collapse listener. A modified click (⌘/Ctrl add,
    // Shift range) selects the folder; a plain click does nothing, so plain
    // folder-select stays the double-click gesture and a stray click never
    // wipes the selection.
    const mode = groupSelectMode(e);
    if (!e.target.closest(".group-caret") && mode !== "replace") {
      selectGroup(groupHead.dataset.group, mode);
    }
    return;
  }
  const tr = e.target.closest("tr");
  if (!tr || !tr.dataset.path) return;
  const cell = e.target.closest("td.editable");
  if (cell && cell.isContentEditable) return; // mid-edit: don't reselect
  selectRow(tr, e);
});

// A plain click in the empty area below the rows deselects, like a file manager
// (#346) — the counterpart to ⌘/Ctrl+A. The click lands on the `#files-view`
// background (few files, no bottom spacer) or a windowing spacer row; clicks on
// a real row, group header, checkbox or the column header are left to their own
// handlers, and a modified click keeps the selection for range/add.
el("files-view").addEventListener("click", (e) => {
  if (diffByPath || e.metaKey || e.ctrlKey || e.shiftKey) return;
  if (e.target.closest("thead") || e.target.closest("td.sel")) return;
  const tr = e.target.closest("tr");
  if (tr && (tr.dataset.path || tr.classList.contains("group-head"))) return;
  if (selection.size) {
    selection.clear();
    selAnchor = null;
    syncSelectionUI();
  }
});

tracksBody.addEventListener("dblclick", (e) => {
  if (diffByPath) return; // no editing/playing while reviewing a staged diff
  const head = e.target.closest("tr.group-head");
  if (head) {
    // Caret double-click just toggles collapse (handled by the click listener);
    // double-clicking the name selects the folder — plainly it replaces the
    // selection, ⌘/Ctrl adds it, Shift extends a range (#130, #131).
    if (!e.target.closest(".group-caret")) {
      selectGroup(head.dataset.group, groupSelectMode(e));
    }
    return;
  }
  // Double-clicking the file name plays the track (the per-row play button was
  // removed, #99 redesign); tag cells still double-click to edit.
  const fileCell = e.target.closest("td.file");
  if (fileCell) {
    const tr = e.target.closest("tr");
    if (tr && tr.dataset.path && !tr.classList.contains("unreadable")) {
      playTrack(tr.dataset.path);
    }
    return;
  }
  const cell = e.target.closest("td.editable");
  if (cell && !cell.classList.contains("locked")) {
    hideCellTip();
    beginCellEdit(cell);
  }
});

// contentEditable is turned off again when a cell loses focus (blur doesn't
// bubble, so listen in the capture phase).
tracksBody.addEventListener(
  "blur",
  (e) => {
    if (e.target.classList && e.target.classList.contains("editable")) {
      e.target.contentEditable = "false";
      endCellSuggest(); // the suggestion list belongs to the edit (#63)
      commitCellEdit(e.target); // leaving the cell writes it (#507)
    }
  },
  true,
);

// ---- editable-cell hover hint ----
// A self-managed tooltip rather than the native `title`: every editable cell
// carries the same text, so the OS bubble stayed anchored to the first cell when
// the pointer moved onto an identical neighbour. This one hides the instant the
// pointer leaves a cell, re-arms on the next, and never shows mid-edit.
const cellTip = document.createElement("div");
cellTip.className = "cell-tip";
cellTip.textContent = msg("app.dblClickEdit");
cellTip.hidden = true;
document.body.appendChild(cellTip);

let cellTipCell = null;
let cellTipTimer = 0;

function hideCellTip() {
  clearTimeout(cellTipTimer);
  cellTipTimer = 0;
  cellTipCell = null;
  cellTip.hidden = true;
}

function showCellTipAt(x, y) {
  cellTip.hidden = false;
  // Clamp to the viewport so the bubble never spills off-screen at the edges.
  const left = Math.min(x + 14, window.innerWidth - cellTip.offsetWidth - 6);
  const top = Math.min(y + 18, window.innerHeight - cellTip.offsetHeight - 6);
  cellTip.style.left = `${left}px`;
  cellTip.style.top = `${top}px`;
}

tracksBody.addEventListener("pointermove", (e) => {
  if (e.pointerType && e.pointerType !== "mouse") return; // no hover on touch
  const cell = e.target.closest("td.editable");
  if (!cell || cell.isContentEditable) {
    if (cellTipCell) hideCellTip();
    return;
  }
  if (cell !== cellTipCell) {
    // Onto a new cell: drop any showing/pending bubble and re-arm the delay.
    clearTimeout(cellTipTimer);
    cellTip.hidden = true;
    cellTipCell = cell;
    // A locked cell explains itself rather than offering an edit it will
    // refuse — and says where the lock can be taken off again (#48).
    cellTip.textContent = cell.classList.contains("locked")
      ? msg("app.lockedCell")
      : msg("app.dblClickEdit");
    const { clientX, clientY } = e;
    cellTipTimer = window.setTimeout(() => showCellTipAt(clientX, clientY), 350);
  }
});

tracksBody.addEventListener("pointerleave", hideCellTip);
tracksBody.addEventListener("pointerdown", hideCellTip);
// Scrolling moves the cells out from under a fixed-position bubble — drop it.
window.addEventListener("scroll", hideCellTip, true);

// ---- keyboard row navigation (roving tabindex) ----
// Exactly one data row is tabbable (tabindex 0); ↑/↓ move focus between visible
// rows and Space toggles the focused row's selection. This makes the row focus
// ring (states.css) reachable for a keyboard-heavy tool.

// Keep exactly one row tabbable; called after every render. The anchor is a
// PATH, not a row (#189): the row it names may be scrolled out of the window,
// and it has to survive that.
function refreshRoving() {
  if (navPaths.length === 0) {
    setActiveRowPath(null);
    return;
  }
  if (!navPathIndex.has(activeRowPath)) setActiveRowPath(navPaths[0]);
  for (const [path, tr] of renderedRows) tr.tabIndex = path === activeRowPath ? 0 : -1;
}

// Scroll `path` into view when it is outside the window, so a row reached by
// keyboard exists to be focused. The sticky header sits over the top of the
// scroller, so a row arriving from above is placed below it rather than under it.
function scrollPathIntoView(path) {
  const index = itemIndexByPath.get(path);
  if (index === undefined) return;
  const headHeight = el("tracks").querySelector("thead")?.offsetHeight || 0;
  const top = itemTops[index];
  const bottom = top + itemHeightAt(index);
  const viewTop = tableWrap.scrollTop + headHeight;
  const viewBottom = tableWrap.scrollTop + tableWrap.clientHeight;
  if (top < viewTop) tableWrap.scrollTop = Math.max(0, top - headHeight);
  else if (bottom > viewBottom) tableWrap.scrollTop += bottom - viewBottom;
  renderWindow();
}

// Make `path` the keyboard anchor, and focus its row when asked — bringing it on
// screen first if the window doesn't hold it.
function setActiveRowByPath(path, focus) {
  setActiveRowPath(path);
  if (focus && path) scrollPathIntoView(path);
  for (const [p, tr] of renderedRows) tr.tabIndex = p === activeRowPath ? 0 : -1;
  if (focus && path) renderedRow(path)?.focus();
}

function setActiveRow(tr, focus) {
  setActiveRowByPath(tr ? tr.dataset.path : null, focus);
}

// Point the table at one file: select it alone, make it the keyboard anchor and
// bring it on screen. What the player's title does when clicked (#216) — after
// a few minutes of listening, "which row is this?" is a real question, and the
// bar is the only thing that knows the answer.
//
// Returns false when the file is not in the open library at all; a file that is
// there but hidden by the filter or inside a collapsed folder still selects,
// since the selection is the model's and not the DOM's (#189) — it simply has no
// row to scroll to.
function revealPath(path) {
  if (!path || !trackAt(path)) return false;
  selection.clear();
  selection.add(path);
  setActiveRowByPath(path, true);
  syncSelectionUI();
  return true;
}

// DEDUPLICATOR's Select in TAGGER (#981): the chosen copies become the
// selection, the first of them on screen. Files the table no longer lists
// (removed from the list since the scan) are left out.
function selectInTagger(paths) {
  const listed = paths.filter((path) => trackAt(path));
  if (!listed.length) return;
  selection.clear();
  for (const path of listed) selection.add(path);
  selAnchor = listed[0];
  setMode("tagger");
  setActiveRowByPath(listed[0], true);
  syncSelectionUI();
}

tracksBody.addEventListener("keydown", (e) => {
  // Don't hijack keys while editing a cell or typing in a control.
  if (e.target.isContentEditable || e.target.matches("input, textarea, select")) return;
  const tr = e.target.closest("tr");
  if (!tr || !tr.dataset.path) return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const i = navPathIndex.get(tr.dataset.path);
    const next = i === undefined ? undefined : navPaths[e.key === "ArrowDown" ? i + 1 : i - 1];
    if (next) setActiveRowByPath(next, true);
  } else if (e.key === " ") {
    e.preventDefault(); // Space would otherwise scroll
    const path = tr.dataset.path;
    // While diffing, Space toggles the focused staged row's apply tick.
    if (diffByPath) {
      if (!diffByPath.has(path)) return; // untouched rows aren't tickable
      if (applySelection.has(path)) applySelection.delete(path);
      else applySelection.add(path);
      const cb = tr.querySelector(".apply-tick");
      if (cb) cb.checked = applySelection.has(path);
      updateDiffBar();
      return;
    }
    if (selection.has(path)) selection.delete(path);
    else selection.add(path);
    anchorSelection(path);
    syncSelectionUI();
  }
});


// Sort by clicking a column header (toggles direction). Reorders `tracks`
// itself so position-based mapping follows the visible order.
function sortBy(key) {
  const before = sortMotionTops();
  if (sortKey === key) applySort(key, -sortDir);
  else applySort(key, 1);
  playSortMotion(before);
}

// The rows glide to the places a header click sorted them into (#892), so the
// eye can follow a file through the reorder. Only the rows the viewport shows
// take part: the table is windowed (#189), so the cost is bounded by the screen,
// not by the library. Restoring a preset's sort or re-reading the folder stays
// instant; only a header click is a sort the user is watching happen.
const SORT_MOTION_MS = 260;
const SORT_MOTION_EASING = "cubic-bezier(.22,1,.36,1)";
let sortMotionRun = 0;

function sortMotionKey(tr) {
  if (tr.dataset.path) return `p:${tr.dataset.path}`;
  if (tr.dataset.group !== undefined) return `g:${tr.dataset.group}`;
  return null;
}

function sortMotionWanted() {
  return (
    typeof Element.prototype.animate === "function" &&
    !window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

// Where each rendered row is on screen now. Read through the box, so a row that
// is still gliding from the previous click starts the next glide from where it
// is seen, not from where it is going. A row more than a screen away from the
// visible area would streak across the whole table, so it fades in instead.
function sortMotionTops() {
  const tops = new Map();
  if (!sortMotionWanted()) return tops;
  const view = tableWrap.getBoundingClientRect();
  for (const tr of tracksBody.children) {
    const key = tr.classList.contains("spacer") ? null : sortMotionKey(tr);
    if (!key) continue;
    const top = tr.getBoundingClientRect().top;
    if (top < view.top - view.height || top > view.bottom + view.height) continue;
    tops.set(key, top);
  }
  return tops;
}

function playSortMotion(before) {
  if (!before.size) return;
  const view = tableWrap.getBoundingClientRect();
  const table = el("tracks");
  const finished = [];
  for (const tr of tracksBody.children) {
    const key = tr.classList.contains("spacer") ? null : sortMotionKey(tr);
    if (!key) continue;
    const box = tr.getBoundingClientRect();
    if (box.bottom <= view.top || box.top >= view.bottom) continue;
    const was = before.get(key);
    let frames;
    if (was === undefined) {
      // Not on screen before the sort: it appears where the sort put it.
      frames = [{ opacity: 0 }, { opacity: 1 }];
    } else {
      const shift = was - box.top;
      if (Math.abs(shift) < 1) continue;
      frames = [{ transform: `translateY(${shift}px)` }, { transform: "none" }];
    }
    const animation = tr.animate(frames, { duration: SORT_MOTION_MS, easing: SORT_MOTION_EASING });
    finished.push(animation.finished.catch(() => {}));
  }
  if (!finished.length) return;
  // The sticky header stays above the rows that glide under it.
  const run = ++sortMotionRun;
  table.classList.add("sorting");
  const settle = () => {
    if (run === sortMotionRun) table.classList.remove("sorting");
  };
  Promise.all(finished).then(settle);
  // A hidden window does not run animations, so their promises may wait.
  setTimeout(settle, SORT_MOTION_MS + 200);
}

// Sort by `key` in an explicit direction (1 asc, -1 desc) — the toggle-free core
// shared by header clicks and preset restore (#44).
function applySort(key, dir) {
  setSortKey(key);
  setSortDir(dir);
  sortTracks();
  renderTracks();
}

// Put `tracks` in the active sort's order. Separate from applySort because a
// freshly read list has to be sorted again without re-deciding what the sort is
// (#196): an apply or an undo replaces the list with what is on disk, in scan
// order, while the header still claims a sort — so everything jumped, the folder
// being worked on included, and nothing said why.
function sortTracks() {
  if (!sortKey) return;
  // Whatever was placed by hand is placed by the sort now (#198): a fresh sort
  // is where a hand-made order ends. A re-read from disk keeps it, through
  // sortKeepingHandOrder (#776).
  setManualOrder(false);
  tracks.sort(
    (a, b) =>
      sortValue(a, sortKey).localeCompare(sortValue(b, sortKey), undefined, { numeric: true }) *
      sortDir,
  );
}

// `sortTracks` for a list just read from disk, keeping a hand-made order
// (#776). The ticks of a match pair the i-th ticked track with the i-th file,
// so a re-read that sorted the files back by name (an apply, an undo, a
// refresh, #196) left those ticks pointing at the wrong files. The sort places
// the list; the files placed by hand then take the slots it gives them in the
// order they had. A file the list did not hold before is placed by the sort.
function sortKeepingHandOrder(order) {
  sortTracks();
  restoreHandOrder(order);
}

// Sort clicks are delegated on the header so dynamically-built columns (#43)
// stay sortable.
el("tracks").querySelector("thead").addEventListener("click", (e) => {
  if (e.target.closest(".col-resize")) return; // grip click is a resize, not a sort
  const th = e.target.closest("th.sortable");
  if (th) sortBy(th.dataset.sort);
});

// The View strip (#939): the View button opens and closes it, and closing it
// closes the grouping and columns menus it holds.
function setViewStripOpen(open) {
  el("view-strip").hidden = !open;
  el("view-btn").setAttribute("aria-expanded", String(open));
  el("view-btn").classList.toggle("open", open);
  if (!open) {
    el("group-menu").hidden = true;
    el("columns-menu").hidden = true;
  }
}
el("view-btn").addEventListener("click", () => setViewStripOpen(el("view-strip").hidden));
el("view-close").addEventListener("click", () => setViewStripOpen(false));

// Column picker popover (#43): toggle, drag-reorder, and outside-click close.
el("columns-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const menu = el("columns-menu");
  if (menu.hidden) renderColumnsMenu();
  menu.hidden = !menu.hidden;
});
document.addEventListener("click", (e) => {
  const menu = el("columns-menu");
  if (!menu.hidden && !menu.contains(e.target) && e.target !== el("columns-btn")) {
    menu.hidden = true;
  }
});
// Grouping is a view overlay — changing it only re-renders, never reorders
// `tracks`. Collapsed state is per grouping, so setGroupBy resets it.
el("group-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const menu = el("group-menu");
  menu.hidden = !menu.hidden;
});
el("group-menu").addEventListener("click", (e) => {
  const opt = e.target.closest(".group-opt");
  if (!opt) return;
  el("group-menu").hidden = true;
  setGroupBy(opt.dataset.group);
});
document.addEventListener("click", (e) => {
  const menu = el("group-menu");
  if (!menu.hidden && !menu.contains(e.target) && !e.target.closest("#group-btn")) menu.hidden = true;
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") el("group-menu").hidden = true;
});

// Collapse/expand a group by clicking its header. Which rows exist is a model
// question now (#189): a collapsed folder's tracks leave the rendered list
// entirely rather than being rows with `display: none`. The selection is a set,
// so it survives the rebuild untouched.
function toggleGroup(key) {
  const collapse = !collapsedGroups.has(key);
  if (collapse) collapsedGroups.add(key);
  else collapsedGroups.delete(key);
  buildViewModel();
  renderWindow({ force: true });
  syncGroupToggle();
}
// Collapse/expand only via the caret at the start of the header, so a click on
// the group name is free to (double-)select the group instead.
tracksBody.addEventListener("click", (e) => {
  const caret = e.target.closest(".group-caret");
  if (!caret) return;
  const head = caret.closest("tr.group-head");
  if (head) toggleGroup(head.dataset.group);
});

// Expand/collapse every group at once (#32), through the same model rebuild as
// an individual header.
function setAllGroupsCollapsed(collapse) {
  collapsedGroups.clear();
  if (collapse) for (const key of viewGroups) collapsedGroups.add(key);
  buildViewModel();
  renderWindow({ force: true });
}
// The two Expand all / Collapse all buttons collapsed into one state toggle:
// while any group is still open it offers "collapse", and once everything is
// shut it flips to "expand". Icon + tooltip are re-derived from the model rather
// than a remembered flag, so per-group clicks keep it honest.
function syncGroupToggle() {
  const btn = el("toggle-groups");
  if (!btn || btn.hidden) return;
  const anyOpen = viewGroups.some((key) => !collapsedGroups.has(key));
  const label = anyOpen ? msg("toolbar.collapseGroups") : msg("toolbar.expandGroups");
  btn.innerHTML = ico(anyOpen ? "collapse-all" : "expand-all");
  btn.title = label;
  btn.setAttribute("aria-label", label);
  btn.dataset.collapse = anyOpen ? "1" : "0";
}
el("toggle-groups").addEventListener("click", () => {
  setAllGroupsCollapsed(el("toggle-groups").dataset.collapse !== "0");
  syncGroupToggle();
});

// Typing re-renders the whole table, which on a large library is far slower
// than the typing (#184) — so the render waits for a pause. The controls follow
// the keystroke, so the box itself never feels laggy.
let filterTimer = null;
el("filter").addEventListener("input", (e) => {
  // Keep the raw text — case matters in regex/case-sensitive mode; lowercasing
  // for a plain match happens in matchesFilter.
  setFilterText(composeFilterQuery(e.target.value, filterChips));
  syncFilterControls();
  clearTimeout(filterTimer);
  filterTimer = setTimeout(renderTracks, 120);
});
// The field's clear button (#547): the same as deleting the text by hand, and
// the chips with it (#937).
el("filter-clear").addEventListener("click", () => {
  const box = el("filter");
  box.value = "";
  filterChips = [];
  renderFilterChips();
  box.dispatchEvent(new Event("input", { bubbles: true }));
  box.focus();
});

// ---- filter terms as chips (#937) ----
// A finished `field:value` term turns into a chip in the filter field; the
// text box keeps the free text and the term being typed. The query string
// (`filterText`) stays the source of truth: it is composed from the box and the
// chips on every change, and a saved or preset query is split back into them.
// `filterChips` itself is declared with the filter controls, which read it.

// Show `query` in the field: its finished terms as chips, the rest as text.
function showFilterQuery(query) {
  const keys = new Set(allColumnKeys());
  const { free, terms } = parseFilterQuery(String(query || "").trim(), (key) => keys.has(key));
  filterChips = terms.filter((term) => (term.value && !isPendingExact(term.value)) || term.empty);
  el("filter").value = free;
  setFilterText(composeFilterQuery(free, filterChips));
  renderFilterChips();
}

// Re-derive the query after the chips changed, and repaint.
function filterChipsChanged() {
  renderFilterChips();
  el("filter").dispatchEvent(new Event("input", { bubbles: true }));
}

function renderFilterChips() {
  const box = el("filter");
  for (const chip of box.parentElement.querySelectorAll(".filter-term")) chip.remove();
  filterChips.forEach((term, index) => {
    const chip = document.createElement("span");
    chip.className = "field-chip filter-term";
    chip.dataset.index = String(index);
    // The field shows the column's name in the current language; the query
    // keeps the canonical one, which the tooltip spells.
    const name = document.createElement("span");
    name.className = "filter-term-text";
    // An exact term (#993) reads "Genre = Trance".
    const exact = exactValue(term.value);
    name.textContent = term.empty
      ? `${columnLabel(term.key)}: ${msg("filter.emptyValue")}`
      : exact !== null
        ? `${columnLabel(term.key)} = ${exact}`
        : `${columnLabel(term.key)}: ${term.value}`;
    chip.title = msg("filter.termTitle", { term: formatFilterTerm(term) });
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "icon";
    remove.title = msg("filter.removeTerm");
    remove.setAttribute("aria-label", msg("filter.removeTerm"));
    remove.innerHTML = ico("close");
    chip.append(name, remove);
    box.before(chip);
  });
  box.parentElement.classList.toggle("is-empty", !box.value && !filterChips.length);
}

// Enter finishes the terms typed so far: each becomes a chip, and the free
// text stays in the box. False when there was no finished term.
function finishFilterTerms() {
  const box = el("filter");
  const keys = new Set(allColumnKeys());
  const { free, terms } = parseFilterQuery(box.value, (key) => keys.has(key));
  const done = terms.filter((term) => (term.value && !isPendingExact(term.value)) || term.empty);
  if (!done.length) return false;
  filterChips = [...filterChips, ...done];
  box.value = free;
  filterChipsChanged();
  return true;
}

el("filter").addEventListener("keydown", (e) => {
  const box = e.target;
  if (e.isComposing) return;
  // The suggestion list (#992) takes the arrows, and Enter once an arrow has
  // stepped into it.
  if (filterSuggestKey(e)) return;
  if (e.key === "Enter") {
    if (finishFilterTerms()) e.preventDefault();
    return;
  }
  // Backspace at the start of an empty box takes the last chip away.
  if (e.key === "Backspace" && !box.value && filterChips.length) {
    e.preventDefault();
    filterChips = filterChips.slice(0, -1);
    filterChipsChanged();
  }
});

el("filter").parentElement.addEventListener("click", (e) => {
  const chip = e.target.closest(".filter-term");
  if (!chip) return;
  const index = Number(chip.dataset.index);
  const term = filterChips[index];
  if (!term) return;
  const box = el("filter");
  filterChips = filterChips.filter((_, i) => i !== index);
  // Its text goes back into the box for editing, after the free text, so the
  // box still reads as free text followed by a term.
  if (!e.target.closest("button")) {
    box.value = [box.value.trim(), formatFilterTerm(term)].filter(Boolean).join(" ");
  }
  filterChipsChanged();
  box.focus();
  box.setSelectionRange(box.value.length, box.value.length);
});
// Field names and values offered under the filter box (#992), from what the
// open files hold. A chosen value becomes a chip at once.
initFilterSuggest(el("filter"), el("filter").parentElement, {
  columns: () => allColumnKeys().map((key) => ({ key, label: columnLabel(key) })),
  isKey: (key) => allColumnKeys().includes(key),
  valueOf: fieldValue,
  isRangeColumn: (key) => RANGE_COLUMNS.has(key),
  offersValues: (key) => key !== LYRICS_COLUMN,
  numberOf: (track, key, text) => (key === "length" ? track.duration_secs : leadingNumber(text)),
  formatNumber: (key, n) => (key === "length" ? fmtTime(n) : String(n)),
  // A chosen value matches the whole field (#993), so the table shows the
  // count the list gave: `=value`, or in regex mode the escaped `^value$`.
  literal: (value) => (filterRegex ? `^${value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$` : `=${value}`),
  finish: finishFilterTerms,
});
// Regex / case toggles (#44): flip the flag, persist, recompile, repaint.
el("filter-regex").addEventListener("click", () => {
  setFilterRegex(!filterRegex);
  saveFilterMode();
  syncFilterControls();
  renderTracks();
});
el("filter-case").addEventListener("click", () => {
  setFilterCase(!filterCase);
  saveFilterMode();
  syncFilterControls();
  renderTracks();
});
// Presets popover (#44): mirrors the columns picker — toggle + outside-click close.
el("presets-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  const menu = el("presets-menu");
  if (menu.hidden) renderPresetsMenu();
  menu.hidden = !menu.hidden;
});
document.addEventListener("click", (e) => {
  const menu = el("presets-menu");
  if (!menu.hidden && !menu.contains(e.target) && e.target !== el("presets-btn")) {
    menu.hidden = true;
  }
});
// The action-groups popovers (#57) wire their own toggle and outside-click
// close, in chain.js, since there is one per rule chain (#144).
// Track edits on any editable cell (event delegation).
tracksBody.addEventListener("input", (e) => {
  if (!e.target.classList.contains("editable")) return;
  onCellEdit(e.target);
  refreshCellSuggest(e.target); // offer what the library already says (#63)
});
// Enter commits a cell instead of inserting a newline, and leaves edit mode.
tracksBody.addEventListener("keydown", (e) => {
  if (!e.target.classList.contains("editable")) return;
  // The suggestion list gets first refusal on the arrows, and on Enter/Escape
  // only once an arrow has stepped into it (#63) — so a cell nobody is reading
  // suggestions for still commits on Enter exactly as it always has.
  if (cellSuggestKey(e)) return;
  if (e.key === "Enter" || e.key === "Escape") {
    e.preventDefault();
    // Escape is the cell's own: it must not also stop a search or close
    // something else.
    if (e.key === "Escape") e.stopPropagation();
    // Ending the edit ends the suggestions with it, said here rather than left
    // to the blur listener below: turning contentEditable off moves focus to
    // the body WITHOUT firing a blur on the cell, so the list would stay on
    // screen over a cell nobody is editing any more (#63) — and for the same
    // reason the write is asked for here too (#507).
    endCellSuggest();
    if (e.key === "Escape") cancelCellEdit(e.target);
    e.target.contentEditable = "false";
    e.target.blur();
    if (e.key === "Enter") commitCellEdit(e.target);
  }
});

loadSavedToken();
// What the session locks (#48). Nothing is open yet at start-up, so this
// normally answers "nothing"; after a window reload with a library still open it
// is what stops the padlocks from disagreeing with the backend enforcing them.
loadFieldLocks();

// Apply the saved column choice (#43) and build the header before any library
// is opened.
// The persisted filter-mode flags (#44), read at start-up into shared state.
setFilterRegex(regexModeEnabled());
setFilterCase(caseSensitiveEnabled());
loadCustomColumns(); // before loadColumns: it validates keys against the pool
loadColumns();
loadColumnWidths();
renderTableHead();
applyValueFont(valueFont());
applyCheckboxCol(checkboxColEnabled());
applyZebraRows(zebraRowsEnabled());
applyModeTabsStyle(modeTabsStyle());
// --panel-inset (#374) is the right padding every mode-panel and TAGGER/
// ONLINE's own head/scroll use — 14px, matching the topbar's own right
// inset above them, with none of these elements reserving a
// scrollbar-gutter of their own any more (an earlier version of this fix
// tried scrollbar-gutter: stable, but WKWebView reserves the *platform's*
// default scrollbar metrics there rather than respecting our own
// ::-webkit-scrollbar styling — wider than the 14px budget, with no way for
// CSS to ask it what that width actually is and compensate). This is a
// defensive safety net, not the fix itself: after the first layout pass,
// nudge --panel-inset by however far TAGGER/ONLINE's own search-format
// select (default-visible at startup, no mode switch needed) still sits
// from the topbar's rightmost icon (the panel toggle since #421), in case
// some other engine has its own equivalent quirk (a <select> chrome inset,
// for instance) that plain 14px doesn't already account for.
(function calibratePanelInset() {
  requestAnimationFrame(() => {
    // The toggle's own edge: it is a plain button at the end of the path row
    // since #880 (it sat 4px inside a track before, which #863 measured off).
    const ref = el("panel-toggle");
    const target = el("search-format");
    if (!ref || !target) return;
    // A hidden window can hold this frame back until after a mode switch; the
    // select then measures as all zeros and the "gap" is the whole window,
    // which set the inset to 0 (#580). Nothing to calibrate against: keep 14px.
    if (!target.getClientRects().length) return;
    const delta = ref.getBoundingClientRect().right - target.getBoundingClientRect().right;
    // A safety net of a few pixels, no more: on a narrow panel the select
    // wraps and the "gap" ran to 43-106px, pushing every panel's content in.
    if (Math.abs(delta) < 0.5 || Math.abs(delta) > 4) return;
    const current = parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--panel-inset")) || 14;
    // target sitting delta px left of ref means too much padding — less
    // padding pushes its content right to close the gap, hence current -
    // delta (padding and the gap move in the same direction, not opposite).
    document.documentElement.style.setProperty("--panel-inset", `${Math.max(0, current - delta)}px`);
  });
})();
applyTableFont(tableFontPx());
applyTracklistFont(tracklistFontPx());
applyBadgeFont(badgeFont());
// Reflect saved defaults onto the grouping + search page-size selects (#108).
// Grouping options are built from the modeled fields (#43), then the saved
// choice is applied.
populateGroupMenu();
el("search-per-page").value = String(searchPerPage);
// Load saved action groups (#57) from settings.json into the Groups popover.
// The per-job chains become presets once the saved ones are in (#392).
initActionGroups().then(() => {
  migrateChains();
  // RENAMER's carry toggles show the saved settings (#405).
  syncCarryToggles();
});
initBuiltinGroups();
// Reflect saved filter-mode flags (#44) onto the toggles.
syncFilterControls();
// Wire the placeholder reference (#148) and warm its catalogue, so the column
// headers can name their placeholder without an await per header. The head is
// already drawn by then, so it is redrawn once the names are available.
initPlaceholderReference().then(renderTableHead);
initMaskPresets();
// Put the interface into the chosen language before anything else paints (#50).
// Early, because the panels below read their own labels back out of the DOM.
applyStaticText();
syncCssLabels();
// The app's own tooltips over the chrome (#230), for the controls that are a
// glyph and nothing else.
initTooltips();
initHoverCard();
// Keyboard shortcuts (#432): one registry, rebindable in Settings. Select-all
// has no button to press, so it hands its own handler in.
initShortcuts({
  selectAll: selectAllRows,
  // The same as the file menu's Move to Trash (#600), with its confirmation, on
  // the selection; inert while a plan is staged, like the menu, and in
  // DEDUPLICATOR, where the selection is out of sight (#980).
  trash: () => {
    if (diffByPath || inDeduplicator()) return;
    const paths = selectedPaths();
    if (paths.length) trashFiles(paths);
  },
});
// The close question (#906). The backend holds a close of the window, or the
// macOS Quit item, only while the guard says closing would lose something, and
// then asks here: a staged plan would be thrown away, a running operation
// stopped part-way. With nothing to lose the window closes with no question.
let askingToClose = false;
async function askToClose() {
  if (askingToClose || !el("confirm-modal").hidden) return;
  askingToClose = true;
  try {
    const running = closeGuard.has("activity");
    if (!running && !closeGuard.has("plan")) {
      await invoke("quit_app");
      return;
    }
    const files = previewPlan ? new Set(previewPlan.changes.map((c) => c.path)).size : 0;
    const quit = running
      ? await confirmDialog(msg("close.running"), msg("close.quit"), {
          detail: msg("close.runningDetail", { operation: el("act-title").textContent }),
          danger: true,
        })
      : await confirmDialog(msg("close.staged"), msg("close.quit"), {
          detail: msg("close.stagedDetail", { files: tn("unit.file", files) }),
          danger: true,
        });
    if (quit) await invoke("quit_app");
  } catch (e) {
    toast(String(e), true);
  } finally {
    askingToClose = false;
  }
}

function initCloseQuestion() {
  closeGuard.connect((on) => invoke("set_close_guard", { on }));
  const events = window.__TAURI__ && window.__TAURI__.event;
  if (events) events.listen("tagrex://close-requested", askToClose);
}

initHealth(() => {
  renderTracks();
  updateStatus();
});
initUpdateCheck();
initAbout();
initCoverView();
initCloseQuestion();
// A damaged settings file was set aside at startup (#808): say so, and where.
// The red line keeps the report up until it is dismissed.
invoke("take_settings_notice", {})
  .then((setAside) => {
    if (setAside) report(msg("app.settingsReset"), [{ text: msg("app.settingsSetAside", { path: setAside }), problem: true }]);
  })
  .catch(() => {
    /* an older backend without the command: nothing to report */
  });
// Open whatever the OS handed the app on the way in (#51) — a folder from
// "Open With", from the Dock icon, or from a second launch. After the hooks
// above, since it opens through the same one a drop does. Then the folder
// that was open last time comes back, unless the OS handed one over (#873).
initLaunchOpen()
  .catch(() => false)
  .then(resumeSession);
// Put the transform chain where the saved preference says it belongs (#233):
// nothing calls setMode at startup, so without this a pinned chain would come
// back unpinned after a restart.
syncTransformPlacement();

// ---- dev surface (#143) ----
// app.js is a module now, so nothing in it is global by accident. The
// browser-served verification path drives the UI by calling into it, so the few
// entry points it needs are exposed deliberately, in one place, instead of the
// whole file leaking into `window`. Harmless in the native app: it is a handle
// on functions the UI itself already calls.
window.tagrex = {
  invoke,
  openLibrary,
  setMode,
  setSubtab,
  selectedPaths,
  renderTracks,
  get tracks() {
    return tracks;
  },
  get selection() {
    return selection;
  },
  get previewPlan() {
    return previewPlan;
  },
};

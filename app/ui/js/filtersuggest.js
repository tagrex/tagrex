// Field names and values offered under the table filter (#992).
//
// The filter takes `field:value` terms (#937), `field:""` and number ranges
// (#991), but it asks the user to know the field names and how each value is
// spelled. This list offers both from what the open files hold, the way an
// editable cell offers its values (#63, js/suggest.js), and it reuses that
// list's look.
//
// The same two rules hold as in the cells:
//
// - **It offers what the library holds.** Values are counted per file over the
//   whole library in memory, most files first, so "Hard Trance" beside
//   "Hard-Trance" shows up as two rows with their counts.
// - **It never types for you.** No row is chosen until an arrow key steps into
//   the list, so typing a query and pressing Enter does what it always did.
//
// What the filter field does with a choice (writing it, turning it into a
// chip) stays in app.js, which hands this module its callbacks; the module
// imports nothing from the table, so there is no cycle back into app.js.
import { escapeHtml, placeFloating } from "./dom.js";
import { formatFilterTerm, leadingNumber, typingFilterTerm } from "./filterquery.js";
import { t } from "./i18n.js";
import { tracks } from "./state.js";

// How many rows the list shows, as in the cells.
const MAX_ROWS = 8;

const menu = document.createElement("div");
menu.className = "sg-menu fs-menu";
menu.hidden = true;
document.body.appendChild(menu);

let box = null;
let anchor = null;
let options = null;
// The term being typed, the rows on show, and the row the arrows stepped onto
// (-1 until an arrow key is pressed).
let typing = null;
let shown = [];
let active = -1;
// True while a choice is written into the box: the `input` event that follows
// would otherwise reopen the list on the text it just wrote.
let applying = false;
// One column's values, read from the model at most once per change of the
// library: { key, source, count, values, empty, min, max }.
let cache = null;

function columnStats(key) {
  if (cache && cache.key === key && cache.source === tracks && cache.count === tracks.length) return cache;
  const counts = new Map();
  let empty = 0;
  let min = null;
  let max = null;
  const range = options.isRangeColumn(key);
  for (const track of tracks) {
    const value = String(options.valueOf(track, key) ?? "").trim();
    if (!value) {
      empty += 1;
      continue;
    }
    if (range) {
      const n = options.numberOf(track, key, value);
      if (n === null || n === undefined || Number.isNaN(n)) continue;
      min = min === null ? n : Math.min(min, n);
      max = max === null ? n : Math.max(max, n);
    } else {
      counts.set(value, (counts.get(value) || 0) + 1);
    }
  }
  const values = [...counts.entries()]
    .map(([value, files]) => ({ value, files }))
    .sort((a, b) => b.files - a.files || a.value.localeCompare(b.value));
  cache = { key, source: tracks, count: tracks.length, values, empty, min, max };
  return cache;
}

// Rows that start with the typed text first, then rows that contain it, each
// keeping its own order.
function narrow(entries, typed, text) {
  const needle = typed.trim().toLowerCase();
  if (!needle) return entries.slice(0, MAX_ROWS);
  const starting = [];
  const containing = [];
  for (const entry of entries) {
    const at = text(entry).toLowerCase().indexOf(needle);
    if (at === 0) starting.push({ ...entry, at });
    else if (at > 0) containing.push({ ...entry, at });
  }
  return [...starting, ...containing].slice(0, MAX_ROWS);
}

function keyRows(partial) {
  const needle = partial.toLowerCase();
  return options
    .columns()
    .filter(({ key, label }) => key.startsWith(needle) || label.toLowerCase().startsWith(needle))
    .slice(0, MAX_ROWS)
    .map(({ key, label }) => ({ kind: "key", key, label }));
}

// The rows for the term being typed, and a line of help above them (the range
// a number column covers), or nothing when the list has no answer to give.
function rowsFor(term) {
  if (term.kind === "key") {
    const rows = keyRows(term.partial);
    // The word already is the one field it could become: nothing left to offer
    // until the colon is typed.
    return { rows, hint: "" };
  }
  const stats = columnStats(term.key);
  // An exact term's `=` (#993) is not part of the value being looked for.
  const typed = term.partial.replace(/^=/, "");
  let rows = [];
  let hint = "";
  if (options.isRangeColumn(term.key)) {
    if (stats.min !== null) {
      const from = options.formatNumber(term.key, stats.min);
      const to = options.formatNumber(term.key, stats.max);
      hint = t("filter.suggest.range", { from, to });
    }
  } else if (options.offersValues(term.key)) {
    rows = narrow(stats.values, typed, (entry) => entry.value).map((entry) => ({ kind: "value", ...entry }));
  }
  // The empty row stays while nothing of a value has been typed: it is the
  // answer to "which files have none", not a spelling.
  if (stats.empty > 0 && !typed.trim()) rows.push({ kind: "empty", files: stats.empty });
  const settled =
    rows.length === 1 && rows[0].kind === "value" && rows[0].value.toLowerCase() === typed.trim().toLowerCase();
  return { rows: settled ? [] : rows, hint: settled ? "" : hint };
}

function marked(text, at, length) {
  if (!length || at === undefined || at < 0) return escapeHtml(text);
  return `${escapeHtml(text.slice(0, at))}<b>${escapeHtml(text.slice(at, at + length))}</b>${escapeHtml(
    text.slice(at + length),
  )}`;
}

function rowMarkup(row, index) {
  const cls = `sg-row${index === active ? " active" : ""}${row.kind === "empty" ? " fs-empty" : ""}`;
  let value = "";
  let side = "";
  if (row.kind === "key") {
    value = escapeHtml(row.label);
    side = escapeHtml(`${row.key}:`);
  } else if (row.kind === "empty") {
    value = escapeHtml(t("filter.emptyValue"));
    side = String(row.files);
  } else {
    value = marked(row.value, row.at, typing.partial.replace(/^=/, "").trim().length);
    side = String(row.files);
  }
  return `<button type="button" class="${cls}" data-index="${index}">
    <span class="sg-value">${value}</span><span class="sg-count">${side}</span></button>`;
}

function paint(hint) {
  const help = hint ? `<div class="fs-hint">${escapeHtml(hint)}</div>` : "";
  menu.innerHTML = help + shown.map(rowMarkup).join("");
}

export function closeFilterSuggest() {
  menu.hidden = true;
  menu.innerHTML = "";
  shown = [];
  active = -1;
  typing = null;
}

// Re-read the term at the caret and show what fits it.
function refresh() {
  if (applying || !box || document.activeElement !== box) return;
  const term = typingFilterTerm(box.value, box.selectionStart, options.isKey);
  if (!term) {
    closeFilterSuggest();
    return;
  }
  const { rows, hint } = rowsFor(term);
  if (!rows.length && !hint) {
    closeFilterSuggest();
    return;
  }
  typing = term;
  shown = rows;
  // A list that re-filters under a moving highlight would take the wrong row
  // on Enter, so stepping in starts again with each keystroke.
  active = -1;
  menu.hidden = false;
  paint(hint);
  menu.style.minWidth = `${Math.min(anchor.getBoundingClientRect().width, 320)}px`;
  placeFloating(menu, anchor, { gap: 2 });
}

// Write `text` over the typed part of the term, leave the caret after it.
function replaceTyped(text) {
  const caret = box.selectionStart;
  const before = box.value.slice(0, typing.start);
  const after = box.value.slice(caret);
  applying = true;
  box.value = before + text + after;
  const at = before.length + text.length;
  box.setSelectionRange(at, at);
  box.dispatchEvent(new Event("input", { bubbles: true }));
  applying = false;
}

function accept(index) {
  const row = shown[index];
  if (!row || !typing) return;
  if (row.kind === "key") {
    // A field name opens that field's values at once.
    replaceTyped(`${row.key}:`);
    refresh();
    return;
  }
  const value = row.kind === "empty" ? "" : options.literal(row.value);
  replaceTyped(formatFilterTerm({ key: typing.key, value }));
  closeFilterSuggest();
  options.finish();
}

function step(delta) {
  if (!shown.length) return;
  active = (active + delta + shown.length + 1) % (shown.length + 1);
  // The extra position is "none of them": arrowing past the end lets go of
  // the list and hands the typed text back.
  if (active === shown.length) active = -1;
  menu.querySelectorAll(".sg-row").forEach((row, index) => row.classList.toggle("active", index === active));
}

/// The keys the list claims, called first in the filter box's keydown
/// handler. Returns true when it took the key.
export function filterSuggestKey(e) {
  if (!box || e.target !== box) return false;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    if (menu.hidden) refresh();
    if (menu.hidden || !shown.length) return false;
    e.preventDefault();
    step(e.key === "ArrowDown" ? 1 : -1);
    return true;
  }
  if (menu.hidden) return false;
  if (e.key === "Escape") {
    e.preventDefault();
    closeFilterSuggest();
    return true;
  }
  // Enter and Tab reach the list only once an arrow key has stepped into it.
  if ((e.key === "Enter" || e.key === "Tab") && active >= 0) {
    e.preventDefault();
    accept(active);
    return true;
  }
  return false;
}

/// Attach the list to the filter box. `options` holds what only the table
/// knows: `columns()` ([{ key, label }]), `isKey(key)`, `valueOf(track, key)`
/// (what the column shows), `isRangeColumn(key)`, `numberOf(track, key,
/// text)`, `formatNumber(key, n)`, `literal(value)` (the value as the current
/// filter mode reads it), `finish()` (turn the finished terms into chips) and
/// `offersValues(key)`, false for a field whose values are too long to list.
export function initFilterSuggest(input, field, opts) {
  box = input;
  anchor = field;
  options = { numberOf: (_track, _key, text) => leadingNumber(text), offersValues: () => true, ...opts };
  box.addEventListener("input", refresh);
  box.addEventListener("click", refresh);
  box.addEventListener("blur", closeFilterSuggest);
  // `mousedown`, defaulted away, so the box keeps its focus: a blur closes the
  // list before a click could land on it.
  menu.addEventListener("mousedown", (e) => {
    e.preventDefault();
    const row = e.target.closest(".sg-row");
    if (row) accept(Number(row.dataset.index));
  });
  window.addEventListener("resize", closeFilterSuggest);
}

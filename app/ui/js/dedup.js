// The DEDUPLICATOR mode (#40, #118, #143 split it out of app.js).
//
// A scan: it groups the library by the chosen criterion and shows what it
// found. The results have a selection of their own (#981), never TAGGER's:
// rows can be selected, played, shown in the file manager and handed to
// TAGGER. They show how the copies of a set differ (#982), and copies can be
// marked to remove (#983).
//
// The one change to files made here is Move marked to Trash (#984): after a
// confirmation, through the confined trash path the file table's own Trash
// uses (#213), and never a permanent delete. Every set keeps a copy.
import { confirmDialog, el, escapeHtml, fileName, toast } from "./dom.js";
import { currentLang, t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { diffByPath, selectedPaths, tag, trackAt, tracks } from "./state.js";
import { beginActivity } from "./activity.js";
import { hooks } from "./hooks.js";
import { customLabel, fieldLabel } from "./fields.js";
import { keepBest } from "./keepbest.js";
import { isPlayingPath, playTrack } from "./player.js";

const PROGRESS_EVENT = "tagrex://duplicate-progress";
let scanRunning = false;
let scanStopping = false;
// This scan's handle on the activity card (#843).
let activity = null;
// The last scan's outcome, drawn again on a language change or a return to the
// mode (#822): { criterion, groups, cancelled, failed }. Null before any scan.
let last = null;
let scanning = false;

// The Scan button is Stop while a scan runs (#985). Its data-i18n key is
// swapped along with the text, so a language change mid-run keeps the right
// label (#287).
function paintScanButton() {
  const button = el("dup-scan");
  const key = scanRunning ? "dedup.stop" : "dedup.scan";
  // The label and the icon before it (#857), not the whole button.
  const label = button.querySelector("span");
  label.dataset.i18n = key;
  label.textContent = t(key);
  button.querySelector("use").setAttribute("href", scanRunning ? "#i-stop" : "#i-search");
  button.disabled = scanStopping;
}

// The activity title for each stage a scan reports. Every scan first reads
// the library's files (#985); identical bytes then compares the files that
// share a size (#986); identical audio (#821) compares openings
// and confirms in full; likely the same recording (#894) fingerprints, then
// compares the fingerprints.
const STAGE_TITLES = {
  read: "activity.dedupRead",
  bytes: "activity.dedupBytes",
  quick: "activity.dedupQuick",
  full: "activity.dedupFull",
  print: "activity.dedupPrint",
  compare: "activity.dedupCompare",
};

// The command each decoding criterion runs; the others run find_duplicates.
const DECODING_SCANS = {
  audio: "find_audio_duplicates",
  sound: "find_sound_duplicates",
};

function count(n) {
  return new Intl.NumberFormat(currentLang()).format(n);
}

// The progress goes on the activity card (#843) and, so a scan is not missed,
// in the empty results area too (#985).
function paintProgress(stage, done, total) {
  const title = t(STAGE_TITLES[stage] || "activity.dedupRead");
  const detail = total ? t("activity.countOf", { done: count(done), total: count(total) }) : "";
  activity.progress({ title, percent: total ? (done / total) * 100 : null, detail });
  const note = el("dup-scan-note");
  if (note && !scanStopping) note.textContent = detail ? `${title} ${detail}` : title;
}

function stopScan() {
  if (!scanRunning || scanStopping) return;
  scanStopping = true;
  paintScanButton();
  activity.stopping(t("dedup.stopping"));
  const note = el("dup-scan-note");
  if (note) note.textContent = t("dedup.stopping");
  invoke("cancel_find_duplicates", {});
}

// Every scan reads the whole library, which takes a while on a big one, so
// it reports progress on the activity card (#843) and can be stopped there,
// from the Scan button or with Escape (#985), keeping the sets found so far.
async function runScan(criterion) {
  const command = DECODING_SCANS[criterion];
  scanRunning = true;
  scanStopping = false;
  paintScanButton();
  activity = beginActivity({ title: t("activity.dedupRead"), stop: stopScan });
  el("dup-results").innerHTML = `<p id="dup-scan-note" class="empty inert-panel">${escapeHtml(t("activity.dedupRead"))}</p>`;
  const events = window.__TAURI__ && window.__TAURI__.event;
  const unlisten = events
    ? await events.listen(PROGRESS_EVENT, (e) => paintProgress(e.payload.stage, e.payload.done, e.payload.total))
    : null;
  try {
    const result = command ? await invoke(command, {}) : await invoke("find_duplicates", { criterion });
    const failed = result.failed ? result.failed.length : 0;
    last = { criterion, groups: result.groups, cancelled: result.cancelled, failed };
    scanning = false;
    paintResults();
  } catch (e) {
    el("dup-summary").textContent = "";
    el("dup-results").innerHTML = "";
    toast(String(e), true);
  } finally {
    if (unlisten) unlisten();
    scanRunning = false;
    scanStopping = false;
    activity.finish();
    activity = null;
    paintScanButton();
  }
}

/// Whether a scan is under way and can still be stopped, for Escape (#985).
function duplicateScanStoppable() {
  return scanRunning && !scanStopping;
}

// What a decoding criterion costs, under the picker. The data-i18n key is
// swapped along with the text, so a language change keeps the right one (#287).
const CRITERION_HINTS = { audio: "dedup.audioHint", sound: "dedup.soundHint" };

function paintCriterionHint() {
  const hint = el("dup-audio-hint");
  const key = CRITERION_HINTS[el("dup-criterion").value];
  hint.hidden = !key;
  if (key) {
    hint.dataset.i18n = key;
    hint.textContent = t(key);
  }
  // What the ticks will do for this criterion (#983).
  const markHint = el("dup-mark-hint");
  const markKey = AUTO_MARK.has(el("dup-criterion").value) ? "dedup.markHint.auto" : "dedup.markHint.manual";
  markHint.dataset.i18n = markKey;
  markHint.textContent = t(markKey);
}

async function runDuplicateScan() {
  if (scanRunning) {
    stopScan();
    return;
  }
  const criterion = el("dup-criterion").value;
  el("dup-summary").textContent = t("dedup.scanning");
  scanning = true;
  try {
    await runScan(criterion);
  } finally {
    scanning = false;
  }
}

// The line a group is headed with (#822). Criteria that match on tag values
// show those values; the others are labelled here, in the interface language,
// from what every file in the group shares.
function groupLabel(group, criterion) {
  const first = group.files[0];
  switch (criterion) {
    case "hash":
      return t("dedup.key.identicalBytes");
    case "audio":
      return t("dedup.key.identicalAudio");
    case "sound":
      return t("dedup.key.soundsAlike");
    case "size":
      return t("dedup.key.size", { size: first.size_bytes.toLocaleString(currentLang()) });
    case "duration":
      return mmss(first.duration_secs);
    default:
      return group.key;
  }
}

// Draw the last scan's outcome in the current language.
function paintResults() {
  if (!last) return;
  if (last.cancelled && !last.groups.length) {
    // Stopped before anything was confirmed: that is not a clean library.
    el("dup-summary").textContent = t("dedup.stoppedEarly");
    el("dup-results").innerHTML = `<p class="empty inert-panel">${t("dedup.pickKey")}</p>`;
    pruneToResults();
    return;
  }
  // A new scan starts its marks afresh (#983); a redraw of the same one keeps
  // whatever the user ticked.
  if (markedFor !== last) {
    marked.clear();
    if (AUTO_MARK.has(last.criterion)) autoMark(last.groups);
    markedFor = last;
  }
  renderDuplicates(last.groups, last.criterion);
  const notes = [];
  if (last.cancelled) notes.push(t("dedup.stopped"));
  if (last.failed) notes.push(tn("dedup.failed", last.failed));
  if (notes.length) el("dup-summary").textContent += ` · ${notes.join(" · ")}`;
}

function humanSize(bytes) {
  if (!bytes) return "";
  const units = ["B", "KB", "MB", "GB"];
  let n = bytes;
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${n < 10 && i > 0 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

function mmss(secs) {
  if (!secs) return "";
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

// Entering DEDUPLICATOR with no scan yet shows a prompt; a prior scan's results
// persist across mode switches (#118), and are drawn again so a language
// changed meanwhile reaches them (#822).
function refreshDeduplicator() {
  if (scanning) return;
  if (last) {
    paintResults();
    return;
  }
  const results = el("dup-results");
  if (!results.querySelector("table, .empty")) {
    results.innerHTML = `<p class="empty inert-panel">${t("dedup.pickKey")}</p>`;
  }
}

// ---- how the copies of a set differ (#982) ----
// A copy as the results show it: the scan's own facts about the file, and what
// the open folder already listed for it (format, tags, cover). A copy the table
// no longer lists keeps the scan's facts and leaves the rest blank.
function copyOf(file, base) {
  const track = trackAt(file.path);
  const dir = dirOf(file.path);
  const ext = file.path.includes(".") ? file.path.slice(file.path.lastIndexOf(".") + 1).toUpperCase() : "";
  return {
    file,
    track,
    dir,
    folder: dir.split(/[\\/]/).slice(base).join("/") || dir,
    year: track ? tag(track, "year") : "",
    format: ((track && track.format) || ext).toUpperCase(),
    cover: track ? !!track.has_cover : null,
  };
}

function tagOf(copy, key) {
  return copy.track ? tag(copy.track, key) : "";
}

// The columns, in order. `value` is what copies are compared by, `text` how
// the cell reads when it is not the value itself. The folder is not marked
// when it differs: copies nearly always sit in different folders, so the mark
// would be on every row and say nothing.
const COLUMNS = [
  { key: "file", head: () => t("column.file"), cls: "file", value: (c) => fileName(c.file.path), title: (c) => c.file.path },
  { key: "folder", head: () => t("dedup.col.folder"), cls: "dup-path", noDiff: true, value: (c) => c.folder, title: (c) => c.dir },
  { key: "artist", head: () => t("field.artist"), value: (c) => c.file.artist },
  { key: "title", head: () => t("field.title"), value: (c) => c.file.title },
  { key: "album", head: () => t("field.album"), value: (c) => c.file.album },
  { key: "year", head: () => t("field.year"), num: true, value: (c) => c.year },
  { key: "format", head: () => t("dedup.col.format"), value: (c) => c.format },
  { key: "length", head: () => t("field.length"), num: true, value: (c) => c.file.duration_secs, text: (c) => mmss(c.file.duration_secs) },
  {
    key: "bitrate",
    head: () => t("dedup.col.bitrate"),
    num: true,
    value: (c) => c.file.bitrate_kbps || 0,
    text: (c) => (c.file.bitrate_kbps ? `${c.file.bitrate_kbps}k` : ""),
  },
  { key: "size", head: () => t("dedup.col.size"), num: true, value: (c) => c.file.size_bytes, text: (c) => humanSize(c.file.size_bytes) },
  {
    key: "cover",
    head: () => t("field.cover"),
    value: (c) => c.cover,
    text: (c) => (c.cover === null ? "" : t(c.cover ? "dedup.cover.yes" : "dedup.cover.no")),
  },
];
// Where the "other tags" column goes: right after Year, the last tag column.
const OTHER_AT = COLUMNS.findIndex((col) => col.key === "year") + 1;
// Tags the columns already show, left out of the "other tags" list.
const SHOWN_TAGS = new Set(["artist", "title", "album", "year"]);

// The other tag fields whose values differ between the copies of a set, by
// label: [{ key, label }]. Only copies the table lists have tags to compare.
function otherTagDifferences(copies) {
  const listed = copies.filter((c) => c.track);
  if (listed.length < 2) return [];
  const keys = new Set(listed.flatMap((c) => Object.keys(c.track.tags)));
  return [...keys]
    .filter((key) => !SHOWN_TAGS.has(key) && new Set(listed.map((c) => tagOf(c, key))).size > 1)
    .map((key) => ({ key, label: tagLabel(key) }))
    .sort((a, b) => a.label.localeCompare(b.label, currentLang()));
}

// A tag field's name as the table header gives it; a custom frame by its own
// name, or the well-known name it has (#474).
function tagLabel(key) {
  if (key.startsWith("custom:")) {
    const name = key.slice("custom:".length);
    return customLabel(name) || name;
  }
  return fieldLabel(key);
}

function dirOf(path) {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return i > 0 ? path.slice(0, i) : "";
}

// How many leading parts of a folder path every listed copy shares, less one:
// the folders read from the last shared one down, so a copy in `.../lib/a` and
// one in `.../lib/b` show as `lib/a` and `lib/b`.
function folderBase(dirs) {
  if (!dirs.length) return 0;
  const split = dirs.map((dir) => dir.split(/[\\/]/));
  let shared = split[0].length;
  for (const parts of split.slice(1)) {
    let i = 0;
    while (i < shared && i < parts.length && parts[i] === split[0][i]) i += 1;
    shared = i;
  }
  return Math.max(shared - 1, 0);
}

function renderDuplicates(groups, criterion) {
  const results = el("dup-results");
  const fileCount = groups.reduce((n, g) => n + g.files.length, 0);
  el("dup-summary").textContent = groups.length
    ? `${tn("unit.set", groups.length)} · ${tn("unit.file", fileCount)}`
    : t("dedup.none");
  if (!groups.length) {
    results.innerHTML = `<p class="empty inert-panel">${escapeHtml(t("dedup.clean"))}</p>`;
    // Nothing listed: no selection and no marks are left (#984).
    pruneToResults();
    return;
  }
  // Same .files table shell as the main view, so the read-only result set reads
  // as the workspace in a grouped state (design A7). Group rows carry an
  // "N copies" badge + the matched key.
  const base = folderBase(groups.flatMap((g) => g.files.map((f) => dirOf(f.path))));
  const rows = groups
    .map((g, setIndex) => {
      const head = `<tr class="dup-group"><td colspan="${COLUMNS.length + 2}"><span class="dup-badge">${escapeHtml(tn("dedup.copies", g.files.length))}</span><span class="dup-key">${escapeHtml(groupLabel(g, criterion))}</span></td></tr>`;
      const copies = g.files.map((f) => copyOf(f, base));
      // A column whose values are not the same for every copy is marked in
      // each of them (#982), so the difference shows at a glance.
      const differs = new Set(
        COLUMNS.filter((col) => !col.noDiff && new Set(copies.map((c) => String(col.value(c)))).size > 1).map(
          (col) => col.key,
        ),
      );
      const others = otherTagDifferences(copies);
      const files = copies
        .map((c) => {
          const cells = COLUMNS.map((col) => {
            const cls = [col.cls, col.num ? "num" : "", differs.has(col.key) ? "dup-diff" : ""].filter(Boolean).join(" ");
            const text = col.text ? col.text(c) : String(col.value(c) ?? "");
            // A text cell may be cut short, so it carries its whole value.
            const title = col.title ? col.title(c) : col.num ? "" : text;
            return `<td${cls ? ` class="${cls}"` : ""}${title ? ` title="${escapeHtml(title)}"` : ""}>${escapeHtml(text)}</td>`;
          });
          const otherTitle = others.map((o) => `${o.label}: ${tagOf(c, o.key) || "-"}`).join("\n");
          const otherCell = `<td class="dup-other${others.length ? " dup-diff" : ""}"${otherTitle ? ` title="${escapeHtml(otherTitle)}"` : ""}>${escapeHtml(others.map((o) => o.label).join(", "))}</td>`;
          // The other tags sit with the tag columns, before the file's facts.
          cells.splice(OTHER_AT, 0, otherCell);
          // The tick that marks the copy to remove (#983) leads the row; its
          // state is painted by paintMarks.
          cells.unshift(`<td class="dup-mark"><input type="checkbox" class="dup-tick" /></td>`);
          return `<tr class="dup-file${isPlayingPath(c.file.path) ? " playing" : ""}" data-path="${escapeHtml(c.file.path)}" data-set="${setIndex}" tabindex="-1">${cells.join("")}</tr>`;
        })
        .join("");
      return head + files;
    })
    .join("");
  const heads = COLUMNS.map((col) => `<th${col.num ? ' class="num"' : ""}>${escapeHtml(col.head())}</th>`);
  heads.splice(OTHER_AT, 0, `<th title="${escapeHtml(t("dedup.col.otherTagsTitle"))}">${escapeHtml(t("dedup.col.otherTags"))}</th>`);
  heads.unshift(
    `<th class="dup-mark" title="${escapeHtml(t("dedup.markTitle"))}" aria-label="${escapeHtml(t("dedup.markTitle"))}"><svg class="ico"><use href="#i-trash"/></svg></th>`,
  );
  results.innerHTML = `<table class="files dup-results-table">
    <thead><tr>${heads.join("")}</tr></thead>
    <tbody>${rows}</tbody></table>`;
  // A selection outlives a redraw (a language change, a return to the mode),
  // but only for the copies still listed.
  pruneToResults();
}

// Keep the selection and the marks to the copies the results list, then
// paint both. A copy whose set dissolved (#984) is no longer listed.
function pruneToResults() {
  const listed = new Set(resultPaths());
  for (const path of [...dupSelection]) if (!listed.has(path)) dupSelection.delete(path);
  for (const path of [...marked]) if (!listed.has(path)) marked.delete(path);
  if (anchorPath && !listed.has(anchorPath)) anchorPath = null;
  if (activePath && !listed.has(activePath)) activePath = null;
  paintSelection();
  paintMarks();
}

// ---- marks: copies to remove (#983) ----
// A tick per copy. Marking removes nothing; Move marked to Trash (#984) acts
// on the marks. In every set at least one copy stays unmarked.
const marked = new Set();
// The scan the marks were made for: a new scan starts them afresh.
let markedFor = null;
// The criteria exact enough to mark for the user. Sets found by tags, length,
// size or by how they sound can hold different recordings (an original and
// its remix), so there the ticks are the user's alone.
const AUTO_MARK = new Set(["hash", "audio"]);

// How many listed files share each folder and album, for "the most complete
// album folder" (js/keepbest.js).
function albumFolderCounts() {
  const counts = new Map();
  for (const track of tracks) {
    const album = tag(track, "album");
    if (!album) continue;
    const key = `${dirOf(track.path)}\u0000${album}`;
    counts.set(key, (counts.get(key) || 0) + 1);
  }
  return counts;
}

// The facts js/keepbest.js decides by, for one copy.
function keepFacts(copy, counts) {
  const album = tagOf(copy, "album");
  return {
    // The other tracks of its album in its folder, itself left out.
    albumFolder: album ? (counts.get(`${copy.dir}\u0000${album}`) || 1) - 1 : 0,
    format: copy.format,
    bitrate: copy.file.bitrate_kbps,
    duration: copy.file.duration_secs,
    tagsFilled: copy.track ? Object.values(copy.track.tags).filter((v) => v !== "").length : 0,
    hasCover: copy.cover,
    path: copy.file.path,
  };
}

// Keep the best copy of each set and mark the others. Only copies the open
// list holds take part (the Trash takes nothing else), and a set with no clear
// best is left unmarked for the user.
function autoMark(groups) {
  const counts = albumFolderCounts();
  for (const g of groups) {
    const copies = g.files.map((f) => copyOf(f, 0)).filter((c) => c.track);
    const best = keepBest(copies.map((c) => keepFacts(c, counts)));
    if (best < 0) continue;
    copies.forEach((c, i) => i !== best && marked.add(c.file.path));
  }
}

// The copies of each set as the results list them: set index -> paths.
function setsOnScreen() {
  const sets = new Map();
  for (const tr of resultRows()) {
    const list = sets.get(tr.dataset.set) || [];
    list.push(tr.dataset.path);
    sets.set(tr.dataset.set, list);
  }
  return sets;
}

// Mark a copy unless it is the last unmarked one of its set.
function markCopy(path, sets) {
  if (marked.has(path) || !trackAt(path)) return;
  const set = [...sets.values()].find((paths) => paths.includes(path)) || [path];
  if (set.filter((p) => !marked.has(p)).length <= 1) return;
  marked.add(path);
}

function paintMarks() {
  const sets = setsOnScreen();
  const unmarkedIn = new Map([...sets].map(([key, paths]) => [key, paths.filter((p) => !marked.has(p)).length]));
  for (const tr of resultRows()) {
    const path = tr.dataset.path;
    const on = marked.has(path);
    const tick = tr.querySelector(".dup-tick");
    const listed = !!trackAt(path);
    const lastKept = !on && unmarkedIn.get(tr.dataset.set) <= 1;
    tick.checked = on;
    tick.disabled = !listed || lastKept;
    tick.title = !listed ? t("dedup.markUnlisted") : lastKept ? t("dedup.markLast") : t("dedup.markTitle");
    tr.classList.toggle("marked", on);
  }
  const sizes = new Map((last ? last.groups : []).flatMap((g) => g.files.map((f) => [f.path, f.size_bytes])));
  const total = [...marked].reduce((sum, path) => sum + (sizes.get(path) || 0), 0);
  const summary = el("dup-marked");
  summary.hidden = !marked.size;
  summary.textContent = marked.size ? tn("dedup.marked", marked.size, { size: humanSize(total) }) : "";
  // With copies marked, the bar offers to move them (#984) where the note
  // that nothing changes stands otherwise.
  el("dup-trash").hidden = !marked.size;
  el("dup-ro-note").hidden = !!marked.size;
}

// ---- Move marked to Trash (#984) ----
async function trashMarked() {
  // A staged plan names files; one taken away under it would leave the plan
  // talking about something gone, as the file table's Trash refuses too.
  if (diffByPath) {
    toast(t("dedup.trashStaged"), true);
    return;
  }
  if (scanning || scanRunning || !last) return;
  const paths = [...marked].filter((path) => trackAt(path));
  if (!paths.length) return;
  // Every set keeps a copy: the ticks already see to it, and this checks again.
  const sets = [...setsOnScreen().values()];
  if (sets.some((set) => set.every((path) => marked.has(path)))) {
    toast(t("dedup.trashRefused"), true);
    return;
  }
  const sizes = new Map(last.groups.flatMap((g) => g.files.map((f) => [f.path, f.size_bytes])));
  const total = paths.reduce((sum, path) => sum + (sizes.get(path) || 0), 0);
  const touched = sets.filter((set) => set.some((path) => paths.includes(path))).length;
  const ok = await confirmDialog(t("confirm.trash", { files: tn("unit.file", paths.length) }), t("action.moveToTrash"), {
    detail: t("dedup.trashDetail", { size: humanSize(total), sets: tn("unit.set", touched) }),
    danger: true,
  });
  if (!ok) return;
  let trashed;
  try {
    trashed = await invoke("trash_files", { paths });
  } catch (e) {
    toast(String(e), true);
    return;
  }
  const gone = new Set(trashed);
  // Out of the file table, and out of the results: a set left with one copy
  // is no longer a set.
  hooks.dropFromList(trashed);
  for (const path of gone) {
    marked.delete(path);
    dupSelection.delete(path);
  }
  last = {
    ...last,
    groups: last.groups
      .map((g) => ({ ...g, files: g.files.filter((f) => !gone.has(f.path)) }))
      .filter((g) => g.files.length > 1),
  };
  // The marks left are the user's; the scan they were made for goes on.
  markedFor = last;
  paintResults();
  toast(t("toast.trashed", { files: tn("unit.file", trashed.length) }));
}
el("dup-trash").addEventListener("click", trashMarked);

// ---- the results' own selection (#981) ----
// Its own set, never TAGGER's: what is selected here is what the row menu acts
// on, and TAGGER's selection only changes when Select in TAGGER is chosen.
const dupSelection = new Set();
let anchorPath = null; // the row a Shift-click extends from
let activePath = null; // the row the keys move from

function resultRows() {
  return [...el("dup-results").querySelectorAll("tr.dup-file")];
}

function resultPaths() {
  return resultRows().map((tr) => tr.dataset.path);
}

// The selected copies in the order the results list them.
function selectedCopies() {
  return resultPaths().filter((path) => dupSelection.has(path));
}

function paintSelection() {
  for (const tr of resultRows()) {
    tr.classList.toggle("selected", dupSelection.has(tr.dataset.path));
    tr.tabIndex = tr.dataset.path === activePath ? 0 : -1;
  }
  const count = dupSelection.size;
  el("dup-sel").hidden = !count;
  el("dup-sel-count").textContent = count ? tn("count.selected", count) : "";
}

function setActive(path, focus) {
  activePath = path;
  paintSelection();
  if (!focus || !path) return;
  const tr = resultRows().find((row) => row.dataset.path === path);
  if (tr) {
    tr.focus({ preventScroll: true });
    tr.scrollIntoView({ block: "nearest" });
  }
}

// A click selects the row alone, Cmd/Ctrl+click adds or takes it away, and
// Shift+click selects the run from the anchor, as in the file table.
function clickRow(path, { toggle, range }) {
  if (range && anchorPath) {
    const paths = resultPaths();
    const a = paths.indexOf(anchorPath);
    const b = paths.indexOf(path);
    if (!toggle) dupSelection.clear();
    for (const p of paths.slice(Math.min(a, b), Math.max(a, b) + 1)) dupSelection.add(p);
  } else if (toggle) {
    if (dupSelection.has(path)) dupSelection.delete(path);
    else dupSelection.add(path);
    anchorPath = path;
  } else {
    dupSelection.clear();
    dupSelection.add(path);
    anchorPath = path;
  }
  setActive(path, true);
}

function clearSelection() {
  if (!dupSelection.size) return;
  dupSelection.clear();
  anchorPath = null;
  paintSelection();
}

// Select every copy the results list (Cmd+A while the mode is on).
function selectAllDuplicates() {
  const paths = resultPaths();
  if (!paths.length) return;
  for (const path of paths) dupSelection.add(path);
  if (!activePath) activePath = paths[0];
  paintSelection();
}

const resultsEl = el("dup-results");
// The row a double-click began on. Two quick clicks on different rows can
// reach the page as a double-click; only two on the same row play it.
let firstClickPath = null;
resultsEl.addEventListener("click", (e) => {
  const tr = e.target.closest("tr.dup-file");
  if (!tr) return;
  // The tick's cell marks the copy (#983) and leaves the selection alone.
  if (e.target.closest("td.dup-mark")) {
    firstClickPath = null;
    return;
  }
  if (e.detail <= 1) firstClickPath = tr.dataset.path;
  clickRow(tr.dataset.path, { toggle: e.metaKey || e.ctrlKey, range: e.shiftKey });
});
resultsEl.addEventListener("change", (e) => {
  const tick = e.target.closest(".dup-tick");
  if (!tick) return;
  const path = tick.closest("tr.dup-file").dataset.path;
  if (tick.checked) markCopy(path, setsOnScreen());
  else marked.delete(path);
  paintMarks();
});
resultsEl.addEventListener("dblclick", (e) => {
  const tr = e.target.closest("tr.dup-file");
  if (tr && !e.metaKey && !e.ctrlKey && !e.shiftKey && tr.dataset.path === firstClickPath) playTrack(tr.dataset.path);
});
resultsEl.addEventListener("contextmenu", (e) => {
  const tr = e.target.closest("tr.dup-file");
  if (!tr) return;
  e.preventDefault();
  // Right-clicking outside the selection narrows it to that row, so the menu
  // never acts on copies the user did not see were involved.
  if (!dupSelection.has(tr.dataset.path)) clickRow(tr.dataset.path, {});
  else setActive(tr.dataset.path, false);
  showDupCtx(e.clientX, e.clientY);
});
resultsEl.addEventListener("keydown", (e) => {
  const tr = e.target.closest("tr.dup-file");
  if (!tr) return;
  const paths = resultPaths();
  const i = paths.indexOf(tr.dataset.path);
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const next = paths[e.key === "ArrowDown" ? i + 1 : i - 1];
    if (next) clickRow(next, { range: e.shiftKey });
  } else if (e.key === " ") {
    e.preventDefault();
    playTrack(tr.dataset.path);
  } else if (e.key === "Escape" && dupSelection.size && dupCtx.hidden) {
    e.preventDefault();
    clearSelection();
  }
});

// ---- the row menu (#981) ----
const dupCtx = el("dup-ctx");
// The file manager's own name for showing a file, as the file table's menu says.
const REVEAL_LABEL = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent || "")
  ? "ctx.revealMac"
  : /Win/.test(navigator.platform || navigator.userAgent || "")
    ? "ctx.revealWindows"
    : "ctx.revealLinux";
// The copies the open menu acts on, fixed when it opens.
let ctxPaths = [];

function hideDupCtx() {
  dupCtx.hidden = true;
  ctxPaths = [];
}

// At the pointer, or over the bar's "..." when `above` is its rectangle.
function showDupCtx(x, y, above = null) {
  ctxPaths = selectedCopies();
  if (!ctxPaths.length) return;
  const many = ctxPaths.length > 1;
  dupCtx.querySelector('[data-cmd="reveal"] .ctx-label').textContent = t(REVEAL_LABEL);
  dupCtx.querySelector('[data-cmd="reveal"]').disabled = many;
  // Mark offers itself while a selected copy can still be marked, Unmark while
  // one is marked (#983).
  dupCtx.querySelector('[data-cmd="mark"]').disabled = !ctxPaths.some((p) => !marked.has(p) && trackAt(p));
  dupCtx.querySelector('[data-cmd="unmark"]').disabled = !ctxPaths.some((p) => marked.has(p));
  dupCtx.hidden = false;
  const r = dupCtx.getBoundingClientRect();
  const pad = 8;
  if (above) {
    x = above.right - r.width;
    y = above.bottom + 4;
  }
  dupCtx.style.left = Math.max(pad, Math.min(x, window.innerWidth - r.width - pad)) + "px";
  dupCtx.style.top = Math.max(pad, Math.min(y, window.innerHeight - r.height - pad)) + "px";
}

dupCtx.addEventListener("click", (e) => {
  const item = e.target.closest(".ctx-item");
  if (!item || item.disabled) return;
  const paths = ctxPaths;
  hideDupCtx();
  if (!paths.length) return;
  const cmd = item.dataset.cmd;
  if (cmd === "play") {
    // The row the keys are on when it is selected, else the first selected copy.
    playTrack(paths.includes(activePath) ? activePath : paths[0]);
  } else if (cmd === "reveal") {
    invoke("reveal_file", { path: paths[0] }).catch((err) => toast(String(err), true));
  } else if (cmd === "tagger") {
    hooks.selectInTagger(paths);
  } else if (cmd === "mark") {
    // Copy by copy, so a set's last unmarked copy stays unmarked (#983).
    const sets = setsOnScreen();
    for (const path of paths) markCopy(path, sets);
    paintMarks();
  } else if (cmd === "unmark") {
    for (const path of paths) marked.delete(path);
    paintMarks();
  }
});
document.addEventListener("mousedown", (e) => {
  if (!dupCtx.hidden && !dupCtx.contains(e.target)) hideDupCtx();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !dupCtx.hidden) hideDupCtx();
});
window.addEventListener("scroll", () => dupCtx.hidden || hideDupCtx(), true);
el("dup-more").addEventListener("click", (e) => {
  if (!dupCtx.hidden) {
    hideDupCtx();
    return;
  }
  showDupCtx(0, 0, e.currentTarget.getBoundingClientRect());
});
el("dup-sel-clear").addEventListener("click", clearSelection);

el("dup-criterion").addEventListener("change", paintCriterionHint);
paintCriterionHint();

export { duplicateScanStoppable, refreshDeduplicator, runDuplicateScan, selectAllDuplicates, stopScan as stopDuplicateScan };

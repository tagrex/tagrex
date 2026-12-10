// The DEDUPLICATOR mode (#40, #118, #143 split it out of app.js).
//
// A read-only scan: it groups the library by the chosen criterion and shows
// what it found behind a lock banner. Nothing here changes a file — deleting a
// duplicate is deliberately not offered.
//
// The results have a selection of their own (#981), never TAGGER's: rows can be
// selected, played, shown in the file manager and handed to TAGGER.
import { el, escapeHtml, fileName, toast } from "./dom.js";
import { currentLang, t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { selectedPaths } from "./state.js";
import { beginActivity } from "./activity.js";
import { hooks } from "./hooks.js";
import { isPlayingPath, playTrack } from "./player.js";

const AUDIO_EVENT = "tagrex://duplicate-progress";
let audioRunning = false;
let audioStopping = false;
// This scan's handle on the activity card (#843).
let activity = null;
// The last scan's outcome, drawn again on a language change or a return to the
// mode (#822): { criterion, groups, cancelled, failed }. Null before any scan.
let last = null;
let scanning = false;

// The Scan button is Stop while an identical-audio scan runs. Its data-i18n
// key is swapped along with the text, so a language change mid-run keeps the
// right label (#287).
function paintScanButton() {
  const button = el("dup-scan");
  const key = audioRunning ? "dedup.stop" : "dedup.scan";
  // The label and the icon before it (#857), not the whole button.
  const label = button.querySelector("span");
  label.dataset.i18n = key;
  label.textContent = t(key);
  button.querySelector("use").setAttribute("href", audioRunning ? "#i-stop" : "#i-search");
  button.disabled = audioStopping;
}

// The activity title for each stage a decoding scan reports: identical audio
// (#821) compares openings, then confirms in full; likely the same recording
// (#894) fingerprints, then compares the fingerprints.
const STAGE_TITLES = {
  quick: "activity.dedupQuick",
  full: "activity.dedupFull",
  print: "activity.dedupPrint",
  compare: "activity.dedupCompare",
};

// The command each decoding criterion runs, and the stage it starts with.
const DECODING_SCANS = {
  audio: { command: "find_audio_duplicates", first: "quick" },
  sound: { command: "find_sound_duplicates", first: "print" },
};

function paintAudioProgress(stage, done, total) {
  activity.progress({
    title: t(STAGE_TITLES[stage] || "activity.dedupQuick"),
    percent: total ? (done / total) * 100 : null,
    detail: total ? t("activity.countOf", { done, total }) : "",
  });
}

function stopAudioScan() {
  if (!audioRunning || audioStopping) return;
  audioStopping = true;
  paintScanButton();
  activity.stopping(t("dedup.stopping"));
  invoke("cancel_find_duplicates", {});
}

// Identical decoded audio (#821) and likely the same recording (#894):
// decoding takes a while on a big library, so it reports progress on the
// activity card (#843) and can be stopped there or from the Scan button,
// keeping the groups confirmed so far.
async function runAudioScan(criterion) {
  const scan = DECODING_SCANS[criterion];
  audioRunning = true;
  audioStopping = false;
  paintScanButton();
  activity = beginActivity({ title: t(STAGE_TITLES[scan.first]), stop: stopAudioScan });
  const events = window.__TAURI__ && window.__TAURI__.event;
  const unlisten = events
    ? await events.listen(AUDIO_EVENT, (e) => paintAudioProgress(e.payload.stage, e.payload.done, e.payload.total))
    : null;
  try {
    const result = await invoke(scan.command, {});
    last = { criterion, groups: result.groups, cancelled: result.cancelled, failed: result.failed.length };
    scanning = false;
    paintResults();
  } catch (e) {
    el("dup-summary").textContent = "";
    toast(String(e), true);
  } finally {
    if (unlisten) unlisten();
    audioRunning = false;
    audioStopping = false;
    activity.finish();
    activity = null;
    paintScanButton();
  }
}

// What a decoding criterion costs, under the picker. The data-i18n key is
// swapped along with the text, so a language change keeps the right one (#287).
const CRITERION_HINTS = { audio: "dedup.audioHint", sound: "dedup.soundHint" };

function paintCriterionHint() {
  const hint = el("dup-audio-hint");
  const key = CRITERION_HINTS[el("dup-criterion").value];
  hint.hidden = !key;
  if (!key) return;
  hint.dataset.i18n = key;
  hint.textContent = t(key);
}

async function runDuplicateScan() {
  if (audioRunning) {
    stopAudioScan();
    return;
  }
  const criterion = el("dup-criterion").value;
  el("dup-summary").textContent = t("dedup.scanning");
  scanning = true;
  if (DECODING_SCANS[criterion]) {
    el("dup-results").innerHTML = "";
    try {
      await runAudioScan(criterion);
    } finally {
      scanning = false;
    }
    return;
  }
  el("dup-results").innerHTML = "";
  try {
    const groups = await invoke("find_duplicates", { criterion });
    last = { criterion, groups, cancelled: false, failed: 0 };
    scanning = false;
    paintResults();
  } catch (e) {
    el("dup-summary").textContent = "";
    toast(String(e), true);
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
    return;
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

function renderDuplicates(groups, criterion) {
  const results = el("dup-results");
  const fileCount = groups.reduce((n, g) => n + g.files.length, 0);
  el("dup-summary").textContent = groups.length
    ? `${tn("unit.set", groups.length)} · ${tn("unit.file", fileCount)}`
    : t("dedup.none");
  if (!groups.length) {
    results.innerHTML = `<p class="empty inert-panel">${escapeHtml(t("dedup.clean"))}</p>`;
    return;
  }
  // Same .files table shell as the main view, so the read-only result set reads
  // as the workspace in a grouped state (design A7). Group rows carry an
  // "N copies" badge + the matched key.
  const rows = groups
    .map((g) => {
      const head = `<tr class="dup-group"><td colspan="6"><span class="dup-badge">${escapeHtml(tn("dedup.copies", g.files.length))}</span><span class="dup-key">${escapeHtml(groupLabel(g, criterion))}</span></td></tr>`;
      const files = g.files
        .map(
          (f) => `<tr class="dup-file${isPlayingPath(f.path) ? " playing" : ""}" data-path="${escapeHtml(f.path)}" tabindex="-1">
            <td class="file" title="${escapeHtml(f.path)}">${escapeHtml(fileName(f.path))}</td>
            <td>${escapeHtml(f.artist)}</td>
            <td>${escapeHtml(f.title)}</td>
            <td>${escapeHtml(f.album)}</td>
            <td class="num">${mmss(f.duration_secs)}</td>
            <td class="num dup-note">${humanSize(f.size_bytes)}${f.bitrate_kbps ? ` · ${f.bitrate_kbps}k` : ""}</td>
          </tr>`,
        )
        .join("");
      return head + files;
    })
    .join("");
  results.innerHTML = `<table class="files dup-results-table">
    <thead><tr><th>${escapeHtml(t("column.file"))}</th><th>${escapeHtml(t("field.artist"))}</th><th>${escapeHtml(t("field.title"))}</th><th>${escapeHtml(t("field.album"))}</th><th class="num">${escapeHtml(t("field.length"))}</th><th class="num">${escapeHtml(t("dedup.sizeRate"))}</th></tr></thead>
    <tbody>${rows}</tbody></table>`;
  // A selection outlives a redraw (a language change, a return to the mode),
  // but only for the copies still listed.
  const listed = new Set(resultPaths());
  for (const path of [...dupSelection]) if (!listed.has(path)) dupSelection.delete(path);
  if (anchorPath && !listed.has(anchorPath)) anchorPath = null;
  if (activePath && !listed.has(activePath)) activePath = null;
  paintSelection();
}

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
  if (e.detail <= 1) firstClickPath = tr.dataset.path;
  clickRow(tr.dataset.path, { toggle: e.metaKey || e.ctrlKey, range: e.shiftKey });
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

export { refreshDeduplicator, runDuplicateScan, selectAllDuplicates };

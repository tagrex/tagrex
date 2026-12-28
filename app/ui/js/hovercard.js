// The hover card of a table row (#938).
//
// Resting the pointer on a row's file name or cover cell for a moment shows
// what the table only shows by adding columns or opening a panel: the cover,
// the folder, the audio properties, the size, the tag blocks and the cover's
// dimensions. It is read-only and holds no actions, so it never competes with
// editing; any key, scroll, click or leaving the cell closes it.
//
// The row's own data comes from the listing; the size, the audio properties
// and the cover are read for that one file on the image queue, once per row
// (a re-read row is a new object and is read again).
import { invoke } from "./invoke.js";
import { t } from "./i18n.js";
import { el, escapeHtml, placeFloating } from "./dom.js";
import { trackAt } from "./state.js";
import { folderGroupLabel } from "./grouping.js";

const DELAY = 600;
// Folder breadcrumbs longer than this keep their first and last ones.
const CRUMBS_SHOWN = 4;

const details = new WeakMap();
let timer = 0;
let cell = null;
let stashedTitle = null;
let shown = false;

function card() {
  return el("hover-card");
}

function readDetails(track) {
  if (!details.has(track)) {
    details.set(
      track,
      invoke("read_file_details", { path: track.path }).catch(() => null),
    );
  }
  return details.get(track);
}

// Whether a card may open now: a plain mouse resting on the table, with no
// button held and none of the table's own gestures under way.
function quiet(event) {
  if (event.pointerType && event.pointerType !== "mouse") return false;
  if (event.buttons) return false;
  const body = document.body;
  if (["band-selecting", "resizing", "resizing-col", "drag-active", "diffing"].some((c) => body.classList.contains(c))) return false;
  const active = document.activeElement;
  if (active && active.isContentEditable) return false;
  if (!el("file-ctx").hidden) return false;
  return true;
}

function fmtTime(seconds) {
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

function fmtBytes(bytes) {
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  return `${value.toLocaleString(document.documentElement.lang || undefined, { maximumFractionDigits: digits, minimumFractionDigits: digits })} ${units[unit]}`;
}

// The file's folder as breadcrumbs from the open folder's name, the middle
// left out when there are many.
function crumbs(path) {
  const folder = path.replace(/[\\/][^\\/]*$/, "");
  const parts = folderGroupLabel(folder).split("/").filter(Boolean);
  const kept = parts.length > CRUMBS_SHOWN ? [parts[0], "…", ...parts.slice(-(CRUMBS_SHOWN - 2))] : parts;
  return kept.map((part) => `<span class="hc-crumb">${escapeHtml(part)}</span>`).join('<span class="hc-sep">›</span>');
}

function row(label, value) {
  return value ? `<dt>${escapeHtml(label)}</dt><dd>${value}</dd>` : "";
}

// Whether the row cuts the file name off, or has no column for it (#1079).
function nameCutOff(target) {
  const name = target.parentElement.querySelector(":scope > td.file");
  return !name || name.scrollWidth > name.clientWidth;
}

function render(track, info, cutOff) {
  const tags = track.tags || {};
  const name = track.path.split(/[\\/]/).pop();
  const audio = [
    track.format,
    info && info.bitrate_kbps ? `${info.bitrate_kbps} kbps` : "",
    info && info.sample_rate_hz ? `${(info.sample_rate_hz / 1000).toLocaleString(document.documentElement.lang || undefined)} kHz` : "",
    info && info.channels ? (info.channels === 1 ? t("hoverCard.mono") : info.channels === 2 ? t("hoverCard.stereo") : t("hoverCard.channels", { n: info.channels })) : "",
  ].filter(Boolean).map(escapeHtml).join(" · ");
  const blocks = (track.tag_blocks || []).map((block) => escapeHtml(block.label)).join(" · ");
  let cover = "";
  if (info && info.cover) {
    const size = info.cover_width && info.cover_height ? `${info.cover_width} × ${info.cover_height}` : "";
    const mime = (info.cover.mime || "").replace(/^image\//, "").toUpperCase();
    cover = [size, mime, info.cover_bytes ? fmtBytes(info.cover_bytes) : ""].filter(Boolean).map(escapeHtml).join(" · ");
  } else if (info) {
    cover = escapeHtml(t("hoverCard.noCover"));
  }
  const image = info && info.cover
    ? `<img class="hc-cover" alt="" src="data:${escapeHtml(info.cover.mime)};base64,${info.cover.data_base64}">`
    : `<span class="hc-cover hc-cover-none"></span>`;
  card().innerHTML =
    `<div class="hc-head">${image}<div class="hc-names">` +
    `<div class="${tags.title ? "hc-title" : "hc-title hc-whole"}">${escapeHtml(tags.title || name)}</div>` +
    (tags.artist ? `<div class="hc-artist">${escapeHtml(tags.artist)}</div>` : "") +
    (tags.title && cutOff ? `<div class="hc-file hc-whole">${escapeHtml(name)}</div>` : "") +
    `<div class="hc-path">${crumbs(track.path)}</div>` +
    `</div></div>` +
    `<dl class="hc-facts">` +
    row(t("hoverCard.audio"), audio) +
    row(t("hoverCard.length"), track.duration_secs != null ? escapeHtml(fmtTime(track.duration_secs)) : "") +
    row(t("hoverCard.size"), info && info.size_bytes != null ? escapeHtml(fmtBytes(info.size_bytes)) : "") +
    row(t("hoverCard.tags"), blocks) +
    row(t("hoverCard.cover"), cover) +
    `</dl>`;
}

function restoreTitle() {
  if (cell && stashedTitle !== null) cell.title = stashedTitle;
  stashedTitle = null;
}

export function closeHoverCard() {
  clearTimeout(timer);
  timer = 0;
  restoreTitle();
  cell = null;
  if (shown) {
    card().hidden = true;
    shown = false;
  }
}

async function open(target, track) {
  const info = await readDetails(track);
  // The pointer moved on, or something closed the card, while it was read.
  if (cell !== target || !target.isConnected) return;
  render(track, info, nameCutOff(target));
  const box = card();
  box.hidden = false;
  shown = true;
  placeFloating(box, target, { gap: 6 });
}

function cellOf(node) {
  const td = node instanceof Element ? node.closest("#tracks-body td.file, #tracks-body td.cover-cell") : null;
  return td && td.parentElement.dataset.path ? td : null;
}

export function initHoverCard() {
  const body = el("tracks-body");
  body.addEventListener("pointerover", (event) => {
    const target = cellOf(event.target);
    if (target === cell) return;
    closeHoverCard();
    if (!target || !quiet(event)) return;
    const track = trackAt(target.parentElement.dataset.path);
    if (!track) return;
    cell = target;
    // The platform bubble of the cell's title would turn up under the card.
    stashedTitle = target.getAttribute("title");
    if (stashedTitle !== null) target.removeAttribute("title");
    timer = setTimeout(() => {
      timer = 0;
      open(target, track);
    }, DELAY);
  });
  body.addEventListener("pointerout", (event) => {
    if (cell && !cell.contains(event.relatedTarget)) closeHoverCard();
  });
  // Anything the user does closes it: it is never in the way of the next act.
  for (const type of ["pointerdown", "keydown", "wheel"]) {
    window.addEventListener(type, closeHoverCard, true);
  }
  window.addEventListener("scroll", closeHoverCard, true);
  window.addEventListener("blur", closeHoverCard);
}

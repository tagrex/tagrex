// The settings slide-over (#79, #143 split it out of app.js).
//
// App-wide preferences, opened from the top-bar gear: the Discogs token,
// network options, tag write/read defaults, sidecar extensions, and the display
// section that drives the preference module. It reads the whole SettingsDto and
// writes the whole thing back — `save_settings` overwrites settings.json with
// what it is given, so the saved snapshot is spread rather than replaced.
import { el, ico, toast } from "./dom.js";
import { applyStaticText, setLanguage, t, tOr } from "./i18n.js";
import { hooks } from "./hooks.js";
import { invoke } from "./invoke.js";
import { enablePointerReorder } from "./reorder.js";
import {
  ACTIONS,
  actionLabel,
  comboFromEvent,
  comboOf,
  formatCombo,
  isDefault,
  rebind,
  resetAllShortcuts,
  resetShortcut,
  setCapturing,
} from "./shortcuts.js";
import { actionGroups, savedSettings, setSavedSettings } from "./state.js";
import { audioOutput, audioOutputName, setAudioOutput } from "./player.js";
import {
  applyBadgeFont,
  MEDIA_GLYPH_SET_DEFAULT,
  TABLE_FONT_DEFAULT,
  TRACKLIST_FONT_DEFAULT,
  VALUE_FONT_DEFAULT,
  clampTableFont,
  clampTracklistFont,
  applyCheckboxCol,
  applyZebraRows,
  applyModeTabsStyle,
  MODE_TABS_STYLE_DEFAULT,
  modeTabsStyle,
  applyTableFont,
  applyTheme,
  ACCENT_PRESETS,
  ACCENT_BRAND_SWATCH,
  accentColor,
  saveAccent,
  applyTracklistFont,
  applyValueFont,
  badgeFont,
  checkboxColEnabled,
  zebraRowsEnabled,
  FIT_CHIP_KINDS,
  fitChipsEnabled,
  setFitChipsEnabled,
  fitChipsHidden,
  setFitChipsHidden,
  tableFontPx,
  langMode,
  mediaGlyphSet,
  setMediaGlyphSet,
  themeMode,
  tracklistFontPx,
  valueFont,
} from "./prefs.js";
import { MEDIA_GLYPH_SET_OPTIONS } from "./mediaglyphs.js";
import { checkUpdateNow } from "./updatecheck.js";
import { resumeEnabled, setResumeEnabled } from "./session.js";
import { setBpmEnabled } from "./bpm.js";
import { panelWidthIsDefault, resetPanelWidth } from "./tablegestures.js";
import { refreshAssistants, retranslateAssistants } from "./assistants.js";
import {
  clearSettingsSearch,
  renderSettingsNav,
  initGroupResets,
  initSettingsSearch,
  refreshGroupResets,
} from "./settingsui.js";

// ---- settings slide-over (#79) ----
// App-wide preferences, opened from the top-bar gear. The Discogs token lives
// here now (moved out of TAGGER › ONLINE); the search still reads it via the
// same #discogs-token input.
let id3Choice = "v24"; // "v23" | "v24", mirrored by the segmented control
// Whether an import brings the release's cover (#207): "never" | "if-missing"
// | "always", mirrored by its segmented control.
let importCoverChoice = "if-missing";
// How an import numbers a vinyl release (#642, #795): "records" (the default:
// disc = record, the number runs on across its sides) | "position" (A1 as the
// track number) | "sides" (disc = side).
let importTrackChoice = "records";

function updateSettingsDot() {
  el("settings-open").classList.toggle("has-token", !!el("discogs-token").value.trim());
}

function setId3Choice(choice) {
  id3Choice = choice;
  el("set-id3")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.id3 === choice));
}

// BPM detection skips files longer than this many minutes (#538); 0 = no limit.
const BPM_MAX_MINUTES_DEFAULT = 20;

function bpmMaxFromForm() {
  const minutes = parseInt(el("set-bpm-max").value, 10);
  return Number.isNaN(minutes) ? BPM_MAX_MINUTES_DEFAULT : Math.max(0, minutes);
}

// Whether an import replaces the tags or only fills empty fields (#1002).
let importTagsChoice = "always";

function setImportTagsChoice(choice) {
  importTagsChoice = choice === "if-empty" ? "if-empty" : "always";
  el("set-import-tags")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.importTags === importTagsChoice));
}

function setImportCoverChoice(choice) {
  importCoverChoice = choice;
  el("set-import-cover")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.importCover === choice));
}

function setImportTrackChoice(choice) {
  importTrackChoice = choice;
  el("set-import-track")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.importTrack === choice));
}

// Reflect + apply a language choice (#50). Live, like the theme: the static
// text is repainted by `setLanguage` itself, and the panel on screen is asked
// to redraw the parts it builds at runtime — its hints and counts — so the
// switch shows behind the sheet rather than at the next navigation.
function setLanguageChoice(mode) {
  el("set-lang").value = mode;
  setLanguage(mode, () => {
    hooks.retranslate();
    relabelImportFields();
    relabelFitChips();
    renderShortcuts();
    setMediaGlyphChoice();
    retranslateAssistants();
  });
}

// Reflect + apply a theme choice from the segmented control (live, like the font
// slider — persisted immediately so the preview sticks).
function setThemeChoice(mode) {
  applyTheme(mode);
  el("set-theme")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.themeMode === mode));
}

// The mode switcher's look, live like the theme: apply and tick the matching card.
function setModeTabsChoice(style) {
  applyModeTabsStyle(style);
  const current = modeTabsStyle();
  el("set-tabs-style")
    .querySelectorAll('input[name="tabs-style"]')
    .forEach((r) => {
      r.checked = r.value === current;
    });
}

// Accent colour (#431), live like the theme: pick a swatch or a custom colour and
// the whole UI follows behind the sheet. The swatches are built once from the
// presets; the row only reflects which one (or the custom input) is current.
function buildAccentSwatches() {
  const group = el("set-accent");
  const custom = group.querySelector(".accent-custom");
  ACCENT_PRESETS.forEach((preset) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "accent-swatch";
    b.dataset.accent = preset.hex || "";
    b.style.background = preset.hex || ACCENT_BRAND_SWATCH;
    b.setAttribute("role", "radio");
    // Named through data-i18n-*, so a live language change renames them too.
    b.dataset.i18nTitle = `settings.accent.${preset.id}`;
    b.dataset.i18nAriaLabel = `settings.accent.${preset.id}`;
    group.insertBefore(b, custom);
  });
  applyStaticText(group);
}
function setAccentChoice(hex) {
  saveAccent(hex);
  reflectAccentChoice();
}
function reflectAccentChoice() {
  const current = accentColor();
  const group = el("set-accent");
  let onPreset = false;
  group.querySelectorAll(".accent-swatch").forEach((b) => {
    const on = (b.dataset.accent || null) === current;
    onPreset = onPreset || on;
    b.setAttribute("aria-checked", String(on));
  });
  const custom = el("set-accent-custom");
  const customOn = Boolean(current) && !onPreset;
  custom.parentElement.classList.toggle("active", customOn);
  custom.parentElement.style.background = customOn ? current : "";
  if (current) custom.value = current;
  el("set-accent-reset").hidden = !current;
}

function setBadgeFontChoice(mode) {
  applyBadgeFont(mode);
  el("set-badge-font")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.badgeFont === mode));
}

// Same live treatment for the value-font choice — the swap is visible behind the
// settings sheet, so applying on click beats waiting for Save.
function setValueFontChoice(mode) {
  applyValueFont(mode);
  el("set-value-font")
    .querySelectorAll(".seg-btn")
    .forEach((b) => b.classList.toggle("active", b.dataset.valueFont === mode));
}

// Tag-read priority (#84): the order tag blocks are consulted when a file
// carries more than one. Persisted as an ordered list of keys; the default
// order matches the common case (ID3v2 first).
const PRIO_KEYS = ["id3v2", "vorbis", "ape"];
const PRIO_LABELS = { id3v2: "ID3v2", vorbis: "Vorbis Comments", ape: "APE" };
let readPriority = PRIO_KEYS.slice();

// Normalize a saved/loaded list to exactly the known keys in the given order,
// appending any known key the list omitted so all three always show.
function normalizePriority(list) {
  const known = new Set(PRIO_KEYS);
  const seen = [];
  for (const k of Array.isArray(list) ? list : []) {
    if (known.has(k) && !seen.includes(k)) seen.push(k);
  }
  for (const k of PRIO_KEYS) if (!seen.includes(k)) seen.push(k);
  return seen;
}

function renderPrioList() {
  const list = el("set-prio");
  list.innerHTML = "";
  for (const key of readPriority) list.appendChild(prioItem(key));
}

// Reset read priority to the default order (#91). Takes effect on Save, like the
// rest of the settings panel.
function resetPriority() {
  readPriority = PRIO_KEYS.slice();
  renderPrioList();
}

function prioItem(key) {
  const li = document.createElement("li");
  li.className = "prio-item";
  li.dataset.key = key;

  const grip = document.createElement("span");
  grip.className = "prio-grip";
  grip.innerHTML = ico("grip");
  grip.title = t("action.dragToReorder");
  enablePointerReorder(grip, li, el("set-prio"), ".prio-item", (dragged, target, below) => {
    const order = readPriority.filter((k) => k !== dragged);
    let to = order.indexOf(target);
    if (below) to += 1;
    order.splice(to, 0, dragged);
    readPriority = order;
    renderPrioList();
  });

  const label = document.createElement("span");
  label.className = "prio-label";
  label.textContent = PRIO_LABELS[key] || key;

  li.append(grip, label);
  return li;
}

// Default sidecar extensions (#58), mirroring the backend's default set. Shown
// when settings have never been saved.
const DEFAULT_SIDECAR_EXTS = ["lrc", "cue", "txt", "jpg", "jpeg", "png"];

// Parse the sidecar-extensions input: split on spaces/commas, drop a leading
// dot, lower-case, de-duplicate, and drop empties.
function parseSidecarExts(raw) {
  return [
    ...new Set(
      (raw || "")
        .split(/[\s,]+/)
        .map((e) => e.trim().replace(/^\./, "").toLowerCase())
        .filter(Boolean)
    ),
  ];
}

// ---- which fields an online import may write (#152) ----
//
// The rows come from the backend (`import_fields`), which is also what
// `preview_import` is tested against, so this list cannot offer a field the
// import doesn't produce or miss one it does.
//
// Stored as a DENY list of storage keys: a ticked box means "not in the list".
// That way an absent or older settings.json means "write everything", which is
// the historical behaviour, and a field added later is written by default rather
// than silently excluded.
let importFieldRows = [];

async function renderImportFields(skip) {
  const host = el("set-import-fields");
  if (!importFieldRows.length) {
    try {
      importFieldRows = await invoke("import_fields", {});
    } catch (e) {
      host.innerHTML = "";
      return; // no catalogue — leave the section empty rather than guessing
    }
  }
  const denied = new Set(skip || []);
  host.innerHTML = "";
  for (const field of importFieldRows) {
    const row = document.createElement("label");
    row.className = "import-field";
    const box = document.createElement("input");
    box.type = "checkbox";
    // A row is on unless every key it governs is denied — the release-id row
    // covers both provider keys.
    box.checked = !field.keys.every((k) => denied.has(k));
    box.dataset.keys = field.keys.join(" ");
    const name = document.createElement("span");
    name.className = "import-field-name";
    // The label in the interface's language (#422); the English the backend
    // sent is the fallback for a code this catalogue doesn't know.
    name.dataset.code = field.code || "";
    name.dataset.label = field.label;
    name.textContent = tOr(field.code, field.label);
    row.append(box, name);
    host.appendChild(row);
  }
}

// The language was switched with Settings open: relabel the rows in place, so
// what is ticked stays as it is until Save.
function relabelImportFields() {
  el("set-import-fields")
    .querySelectorAll(".import-field-name")
    .forEach((name) => (name.textContent = tOr(name.dataset.code, name.dataset.label)));
}

// The deny list the form currently describes.
function importSkipFromForm() {
  const skip = [];
  el("set-import-fields")
    .querySelectorAll("input[type=checkbox]")
    .forEach((box) => {
      if (!box.checked) skip.push(...box.dataset.keys.split(" "));
    });
  return skip;
}

function setAllImportFields(on) {
  el("set-import-fields")
    .querySelectorAll("input[type=checkbox]")
    .forEach((box) => (box.checked = on));
}

// ---- which fit chips a release card shows (#990) ----
// A local display choice like the zebra rows: kept in localStorage, applied on
// Save. A ticked box shows the chip.
function renderFitChips(hidden) {
  const host = el("set-fit-chips");
  const off = new Set(hidden);
  host.innerHTML = "";
  for (const kind of FIT_CHIP_KINDS) {
    const row = document.createElement("label");
    row.className = "import-field";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = !off.has(kind);
    box.dataset.kind = kind;
    const name = document.createElement("span");
    name.className = "import-field-name";
    name.dataset.kind = kind;
    name.textContent = t(`settings.fitChip.${kind}`);
    row.append(box, name);
    host.appendChild(row);
  }
}

function relabelFitChips() {
  el("set-fit-chips")
    .querySelectorAll(".import-field-name")
    .forEach((name) => (name.textContent = t(`settings.fitChip.${name.dataset.kind}`)));
}

// The per-chip boxes only mean something while the switch over them is on:
// off, they stay as they are but cannot be changed.
function syncFitChipBoxes() {
  const on = el("set-fit-chips-on").checked;
  el("set-fit-chips").classList.toggle("disabled", !on);
  el("set-fit-chips")
    .querySelectorAll("input[type=checkbox]")
    .forEach((box) => (box.disabled = !on));
}

// The kinds the form switches off.
function fitChipsHiddenFromForm() {
  return [...el("set-fit-chips").querySelectorAll("input[type=checkbox]")]
    .filter((box) => !box.checked)
    .map((box) => box.dataset.kind);
}

// ---- Beatport sign-in (#162) ----
// The account is not part of SettingsDto: the backend owns the tokens and this
// only reflects them, so signing in and out take effect at once rather than on
// Save. Sign-in opens Beatport's own login window — nothing is typed here.
async function refreshBeatportAccount() {
  let status = { authorized: false, username: "" };
  try {
    status = await invoke("beatport_status", {});
  } catch (e) {
    /* treat an unreadable session as signed out */
  }
  el("beatport-account").textContent = status.authorized
    ? status.username
      ? t("settings.beatport.signedInAs", { user: status.username })
      : t("settings.beatport.signedIn")
    : t("settings.beatport.notSignedIn");
  el("beatport-signin").textContent = status.authorized
    ? t("settings.beatport.signInAgain")
    : t("settings.beatport.signIn");
  el("beatport-signout").hidden = !status.authorized;
}

async function beatportSignIn() {
  const btn = el("beatport-signin");
  btn.disabled = true;
  el("beatport-account").textContent = t("settings.beatport.waiting");
  try {
    const username = await invoke("beatport_login", {});
    toast(username ? t("settings.beatport.toastAs", { user: username }) : t("settings.beatport.toast"));
  } catch (e) {
    toast(String(e), true);
  } finally {
    btn.disabled = false;
    await refreshBeatportAccount();
  }
}

async function beatportSignOut() {
  try {
    await invoke("beatport_logout", {});
    toast(t("toast.settings.signedOut"));
  } catch (e) {
    toast(String(e), true);
  }
  await refreshBeatportAccount();
}

// The output devices to choose from (#999), asked for each time Settings
// opens, since headphones come and go. A saved device that is not connected
// now stays listed, so opening Settings does not forget it.
async function renderAudioOutputs() {
  const select = el("set-audio-output");
  const saved = audioOutput();
  let devices = [];
  try {
    devices = await invoke("player_output_devices", {});
  } catch (e) {
    /* no audio host: only the default is offered */
  }
  select.replaceChildren();
  const add = (value, label) => {
    const option = document.createElement("option");
    option.value = value;
    option.textContent = label;
    select.append(option);
  };
  add("", t("settings.audioOutput.default"));
  for (const device of devices || []) add(device.id, device.name);
  if (saved && !(devices || []).some((device) => device.id === saved)) {
    add(saved, t("settings.audioOutput.missing", { name: audioOutputName() || saved }));
  }
  select.value = saved;
}

async function openSettings() {
  await refreshBeatportAccount();
  await refreshAssistants();
  // Populate from saved values (the token is already in #discogs-token).
  try {
    const s = await invoke("load_settings", {});
    el("set-proxy").value = s.proxy || "";
    el("set-rate").value = s.rate_limit_per_min || 0;
    el("set-check-updates").checked = s.check_updates !== false;
    setId3Choice(s.id3_v23 ? "v23" : "v24");
    setImportTagsChoice(s.import_fill_empty ? "if-empty" : "always");
    setImportCoverChoice(s.import_cover || "if-missing");
    // A settings file from before #795 has only the #642 switch.
    setImportTrackChoice(s.import_vinyl_numbering || (s.import_vinyl_position ? "position" : "records"));
    el("set-cover-max").value = s.cover_max_px || 0;
    el("set-cover-quality").value = s.cover_quality || 85;
    el("set-cover-format").value = s.cover_format || "";
    el("set-cover-max-kb").value = s.cover_max_kb || 0;
    el("set-cover-square").value = s.cover_square || "";
    el("set-bpm-range").value = String(s.bpm_floor || 0);
    el("set-bpm-detection").checked = s.bpm_detection !== false;
    el("set-bpm-max").value = s.bpm_max_minutes ?? BPM_MAX_MINUTES_DEFAULT;
    el("set-portable-names").checked = s.portable_names !== false;
    readPriority = normalizePriority(s.read_priority);
    // The separator is whitespace-significant ("; " is not ";"), so it goes
    // into the box verbatim and comes back verbatim — no trim anywhere (#46).
    el("set-multi-sep").value = s.multi_value_separator || "";
    el("set-code-page").value = s.legacy_code_page || "";
    el("set-sidecar-exts").value = (s.sidecar_extensions && s.sidecar_extensions.length
      ? s.sidecar_extensions
      : DEFAULT_SIDECAR_EXTS
    ).join(" ");
    await renderImportFields(s.import_skip_fields);
  } catch (e) {
    /* defaults already in the DOM */
    readPriority = PRIO_KEYS.slice();
    el("set-multi-sep").value = "";
    el("set-code-page").value = "";
    el("set-sidecar-exts").value = DEFAULT_SIDECAR_EXTS.join(" ");
    await renderImportFields([]);
  }
  // Display prefs live in localStorage, not the backend settings.
  setThemeChoice(themeMode());
  reflectAccentChoice();
  setLanguageChoice(langMode());
  el("set-checkbox-col").checked = checkboxColEnabled();
  el("set-zebra-rows").checked = zebraRowsEnabled();
  el("set-fit-chips-on").checked = fitChipsEnabled();
  renderFitChips(fitChipsHidden());
  syncFitChipBoxes();
  el("set-resume-session").checked = resumeEnabled();
  await renderAudioOutputs();
  setModeTabsChoice(modeTabsStyle());
  setValueFontChoice(valueFont());
  el("set-table-font").value = tableFontPx();
  el("set-table-font-val").textContent = `${tableFontPx()}px`;
  el("set-tracklist-font").value = tracklistFontPx();
  el("set-tracklist-font-val").textContent = `${tracklistFontPx()}px`;
  setBadgeFontChoice(badgeFont());
  setMediaGlyphChoice();
  renderPrioList();
  renderShortcuts();
  renderSettingsNav();
  clearSettingsSearch();
  el("settings").hidden = false;
  refreshGroupResets();
}

// Populate (once) and select the current value of the LAB media-glyph picker.
function setMediaGlyphChoice() {
  const sel = el("set-media-glyphs");
  if (!sel.options.length) {
    for (const opt of MEDIA_GLYPH_SET_OPTIONS) {
      const o = document.createElement("option");
      o.value = opt.value;
      sel.append(o);
    }
  }
  // Labelled on every call, so a language change shows (#626).
  MEDIA_GLYPH_SET_OPTIONS.forEach((opt, i) => {
    sel.options[i].textContent = opt.labelKey ? t(opt.labelKey) : opt.label;
  });
  sel.value = mediaGlyphSet();
}

function closeSettings() {
  endCapture();
  el("settings").hidden = true;
}

// ---- keyboard shortcuts (#432) ----
// One row per action in the registry: what it does, its combination, and a
// Reset when it is not the default. Clicking the combination records the next
// one pressed; Esc or a click elsewhere gives up. A binding applies and is
// stored at once — the registry refuses a taken or reserved one and says why.
let capturingId = null;

function shortcutMessage(text) {
  const msg = el("set-shortcuts-msg");
  msg.textContent = text || "";
  msg.hidden = !text;
}

function renderShortcuts() {
  const host = el("set-shortcuts");
  host.innerHTML = "";
  for (const action of ACTIONS) {
    const row = document.createElement("div");
    row.className = "shortcut-row";
    const label = document.createElement("span");
    label.className = "shortcut-label";
    label.textContent = actionLabel(action.id);
    const combo = document.createElement("button");
    combo.type = "button";
    combo.className = "shortcut-combo";
    combo.dataset.action = action.id;
    const capturingThis = capturingId === action.id;
    combo.classList.toggle("capturing", capturingThis);
    combo.textContent = capturingThis ? t("shortcuts.press") : formatCombo(comboOf(action.id));
    combo.addEventListener("click", () => startCapture(action.id));
    const reset = document.createElement("button");
    reset.type = "button";
    reset.className = "text-btn shortcut-reset";
    reset.textContent = t("settings.reset");
    reset.title = t("shortcuts.resetOne", { combo: formatCombo(action.combo) });
    reset.style.visibility = isDefault(action.id) ? "hidden" : "";
    reset.addEventListener("click", () => {
      const result = resetShortcut(action.id);
      shortcutMessage(result.ok ? "" : result.error);
      renderShortcuts();
    });
    row.append(label, combo, reset);
    host.appendChild(row);
  }
}

function startCapture(id) {
  endCapture();
  capturingId = id;
  setCapturing(true);
  shortcutMessage("");
  document.addEventListener("keydown", onCaptureKey, true);
  document.addEventListener("pointerdown", onCapturePointer, true);
  renderShortcuts();
  host().querySelector(`.shortcut-combo[data-action="${id}"]`)?.focus();
}

function host() {
  return el("set-shortcuts");
}

function endCapture() {
  if (!capturingId) return;
  capturingId = null;
  setCapturing(false);
  document.removeEventListener("keydown", onCaptureKey, true);
  document.removeEventListener("pointerdown", onCapturePointer, true);
  renderShortcuts();
}

// Capture phase, ahead of everything: the key being recorded must not also do
// what it does — Esc would close the sheet, ⌘R would re-read the folder.
function onCaptureKey(e) {
  e.preventDefault();
  e.stopImmediatePropagation();
  if (e.code === "Escape" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
    endCapture();
    return;
  }
  const combo = comboFromEvent(e);
  if (!combo) return; // a modifier on its own — keep listening
  const result = rebind(capturingId, combo);
  shortcutMessage(result.ok ? "" : result.error);
  endCapture();
}

function onCapturePointer(e) {
  if (e.target.closest?.(".shortcut-combo.capturing")) return;
  endCapture();
}

async function saveSettings() {
  // Everything from here on is inside the try, not just the two invokes: the
  // object below is built from the form and from imported state, and when a
  // `savedSettings` that was never imported threw there, the failure escaped as
  // an unhandled rejection — no toast, sheet left open, nothing saved, and no
  // sign anything had gone wrong (#156).
  try {
    const token = el("discogs-token").value.trim();
    // Spread the last-known settings so we keep fields this form doesn't edit —
    // notably the saved action groups (#57), which also live in settings.json.
    // What the open library shows was read in the old code page (#698).
    const codePageChanged = (savedSettings.legacy_code_page || "") !== el("set-code-page").value;
    const settings = {
      ...savedSettings,
      proxy: el("set-proxy").value.trim(),
      rate_limit_per_min: Math.max(0, parseInt(el("set-rate").value, 10) || 0),
      check_updates: el("set-check-updates").checked,
      id3_v23: id3Choice === "v23",
      read_priority: readPriority.slice(),
      multi_value_separator: el("set-multi-sep").value,
      legacy_code_page: el("set-code-page").value,
      cover_max_px: Math.max(0, parseInt(el("set-cover-max").value, 10) || 0),
      cover_quality: Math.min(100, Math.max(1, parseInt(el("set-cover-quality").value, 10) || 85)),
      cover_format: el("set-cover-format").value,
      cover_max_kb: Math.max(0, parseInt(el("set-cover-max-kb").value, 10) || 0),
      cover_square: el("set-cover-square").value,
      action_groups: actionGroups,
      sidecar_extensions: parseSidecarExts(el("set-sidecar-exts").value),
      import_skip_fields: importSkipFromForm(),
      import_cover: importCoverChoice,
      import_fill_empty: importTagsChoice === "if-empty",
      import_vinyl_numbering: importTrackChoice,
      import_vinyl_position: importTrackChoice === "position",
      bpm_floor: parseInt(el("set-bpm-range").value, 10) || 0,
      bpm_detection: el("set-bpm-detection").checked,
      bpm_max_minutes: bpmMaxFromForm(),
      portable_names: el("set-portable-names").checked,
    };
    setSavedSettings(settings);
    // Display prefs are local-only; apply + persist before the backend
    // round-trip. (Table font size already applies live on input; persisted
    // here too.)
    applyCheckboxCol(el("set-checkbox-col").checked);
    applyZebraRows(el("set-zebra-rows").checked);
    setFitChipsEnabled(el("set-fit-chips-on").checked);
    setFitChipsHidden(fitChipsHiddenFromForm());
    setResumeEnabled(el("set-resume-session").checked);
    const output = el("set-audio-output");
    if (output.value !== audioOutput()) setAudioOutput(output.value, output.selectedOptions[0]?.textContent || "");
    // (Value font, like the theme, is a live control — already applied on click.)
    applyTableFont(parseInt(el("set-table-font").value, 10));
    await invoke("save_discogs_token", { token });
    await invoke("save_settings", { settings });
    if (codePageChanged) await hooks.refreshLibrary();
    // The cover settings decide whether the well offers Optimize (#940).
    hooks.refreshCoverWell();
    setBpmEnabled(settings.bpm_detection);
    updateSettingsDot();
    closeSettings();
    toast(t("toast.settings.saved"));
  } catch (e) {
    toast(String(e), true);
  }
}

// Discard unsaved edits: the token input is shared with the ONLINE search, so
// restore it to the saved value before closing.
async function cancelSettings() {
  try {
    el("discogs-token").value = (await invoke("saved_discogs_token", {})) || "";
  } catch (e) {
    /* leave as-is */
  }
  updateSettingsDot();
  closeSettings();
}

// ---- wire up ----
el("set-fit-chips-on").addEventListener("change", syncFitChipBoxes);
el("set-import-all").addEventListener("click", () => setAllImportFields(true));
el("set-import-none").addEventListener("click", () => setAllImportFields(false));
el("settings-open").addEventListener("click", openSettings);
el("update-check-now").addEventListener("click", checkUpdateNow);
el("settings-close").addEventListener("click", cancelSettings);
el("settings-cancel").addEventListener("click", cancelSettings);
el("settings-scrim").addEventListener("click", cancelSettings);
el("settings-save").addEventListener("click", saveSettings);
el("set-id3").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-id3]");
  if (btn) setId3Choice(btn.dataset.id3);
});
el("set-import-tags").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-import-tags]");
  if (btn) setImportTagsChoice(btn.dataset.importTags);
});
el("set-import-cover").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-import-cover]");
  if (btn) setImportCoverChoice(btn.dataset.importCover);
});
el("set-import-track").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-import-track]");
  if (btn) setImportTrackChoice(btn.dataset.importTrack);
});
el("set-lang").addEventListener("change", (e) => setLanguageChoice(e.target.value));
// Theme is a live control — switch immediately on click.
el("set-theme").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-theme-mode]");
  if (btn) setThemeChoice(btn.dataset.themeMode);
});
buildAccentSwatches();
el("set-accent").addEventListener("click", (e) => {
  const b = e.target.closest(".accent-swatch");
  if (b) setAccentChoice(b.dataset.accent);
});
el("set-accent-custom").addEventListener("input", (e) => setAccentChoice(e.target.value));
el("set-accent-reset").addEventListener("click", () => setAccentChoice(null));
// The mode switcher's look is live too, so the top bar changes behind the sheet.
el("set-tabs-style").addEventListener("change", (e) => {
  if (e.target.name === "tabs-style") setModeTabsChoice(e.target.value);
});
// Value font is live too — swap on click so the effect shows behind the sheet.
el("set-value-font").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-value-font]");
  if (btn) setValueFontChoice(btn.dataset.valueFont);
});
el("set-prio-reset").addEventListener("click", resetPriority);
el("set-shortcuts-reset").addEventListener("click", () => {
  endCapture();
  resetAllShortcuts();
  shortcutMessage("");
  renderShortcuts();
});
el("beatport-signin").addEventListener("click", beatportSignIn);
el("beatport-signout").addEventListener("click", beatportSignOut);
// Table font size is a live control: drag to apply (and persist) immediately so
// the effect is visible behind the settings sheet.
// LAB sliders/segments are live controls too — the effect shows behind the sheet.
el("set-tracklist-font").addEventListener("input", (e) => {
  const px = clampTracklistFont(parseInt(e.target.value, 10));
  applyTracklistFont(px);
  el("set-tracklist-font-val").textContent = `${px}px`;
});
el("set-badge-font").addEventListener("click", (e) => {
  const btn = e.target.closest("[data-badge-font]");
  if (btn) setBadgeFontChoice(btn.dataset.badgeFont);
});
// LAB media-glyph family: persist and repaint the Online badges live so the
// change shows behind the sheet (online.js listens for the event).
el("set-media-glyphs").addEventListener("change", (e) => {
  setMediaGlyphSet(e.target.value);
  document.dispatchEvent(new CustomEvent("tagrex:mediaglyphset"));
});
el("set-table-font").addEventListener("input", (e) => {
  const px = clampTableFont(parseInt(e.target.value, 10));
  applyTableFont(px);
  el("set-table-font-val").textContent = `${px}px`;
});

// ---- Reset to defaults, per group (#438) ----
//
// A group offers it only while something in it is off its default. The groups
// kept by Save (Network to Files) go back in the form and take effect with Save,
// like any edit there; Display and LAB are live controls, so theirs applies at
// once. The tokens and the Beatport account have no default and no reset, and
// the shortcuts keep their own Reset all.
const sameList = (a, b) => a.length === b.length && a.every((value, index) => value === b[index]);

initGroupResets([
  {
    id: "network",
    isDefault: () =>
      el("set-proxy").value.trim() === "" && (parseInt(el("set-rate").value, 10) || 0) === 0,
    reset: () => {
      el("set-proxy").value = "";
      el("set-rate").value = 0;
    },
  },
  {
    id: "tags",
    isDefault: () =>
      id3Choice === "v24" &&
      sameList(readPriority, PRIO_KEYS) &&
      el("set-multi-sep").value === "" &&
      el("set-code-page").value === "" &&
      (parseInt(el("set-cover-max").value, 10) || 0) === 0 &&
      (parseInt(el("set-cover-quality").value, 10) || 85) === 85 &&
      el("set-cover-format").value === "" &&
      (parseInt(el("set-cover-max-kb").value, 10) || 0) === 0 &&
      el("set-cover-square").value === "" &&
      el("set-bpm-range").value === "0" &&
      el("set-bpm-detection").checked &&
      bpmMaxFromForm() === BPM_MAX_MINUTES_DEFAULT,
    reset: () => {
      setId3Choice("v24");
      resetPriority();
      el("set-multi-sep").value = "";
      el("set-code-page").value = "";
      el("set-cover-max").value = 0;
      el("set-cover-quality").value = 85;
      el("set-cover-format").value = "";
      el("set-cover-max-kb").value = 0;
      el("set-cover-square").value = "";
      el("set-bpm-range").value = "0";
      el("set-bpm-detection").checked = true;
      el("set-bpm-max").value = BPM_MAX_MINUTES_DEFAULT;
    },
  },
  {
    id: "import",
    isDefault: () =>
      importSkipFromForm().length === 0 &&
      importTagsChoice === "always" &&
      importCoverChoice === "if-missing" &&
      importTrackChoice === "records" &&
      el("set-fit-chips-on").checked &&
      fitChipsHiddenFromForm().length === 0,
    reset: () => {
      setAllImportFields(true);
      el("set-fit-chips-on").checked = true;
      renderFitChips([]);
      syncFitChipBoxes();
      setImportTagsChoice("always");
      setImportCoverChoice("if-missing");
      setImportTrackChoice("records");
    },
  },
  {
    id: "files",
    isDefault: () =>
      sameList(parseSidecarExts(el("set-sidecar-exts").value), DEFAULT_SIDECAR_EXTS) &&
      el("set-portable-names").checked,
    reset: () => {
      el("set-sidecar-exts").value = DEFAULT_SIDECAR_EXTS.join(" ");
      el("set-portable-names").checked = true;
    },
  },
  {
    id: "general",
    isDefault: () =>
      langMode() === "auto" &&
      themeMode() === "auto" &&
      accentColor() === null &&
      modeTabsStyle() === MODE_TABS_STYLE_DEFAULT &&
      !el("set-checkbox-col").checked &&
      !el("set-zebra-rows").checked &&
      el("set-resume-session").checked &&
      el("set-audio-output").value === "" &&
      el("set-check-updates").checked &&
      panelWidthIsDefault(),
    reset: () => {
      setLanguageChoice("auto");
      setThemeChoice("auto");
      setAccentChoice(null);
      setModeTabsChoice(MODE_TABS_STYLE_DEFAULT);
      el("set-checkbox-col").checked = false;
      el("set-zebra-rows").checked = false;
      el("set-resume-session").checked = true;
      el("set-audio-output").value = "";
      el("set-check-updates").checked = true;
      resetPanelWidth();
    },
  },
  {
    id: "lab",
    isDefault: () =>
      mediaGlyphSet() === MEDIA_GLYPH_SET_DEFAULT &&
      valueFont() === VALUE_FONT_DEFAULT &&
      tableFontPx() === TABLE_FONT_DEFAULT &&
      tracklistFontPx() === TRACKLIST_FONT_DEFAULT &&
      badgeFont() === "mono",
    reset: () => {
      setMediaGlyphSet(MEDIA_GLYPH_SET_DEFAULT);
      el("set-media-glyphs").value = MEDIA_GLYPH_SET_DEFAULT;
      document.dispatchEvent(new CustomEvent("tagrex:mediaglyphset"));
      setValueFontChoice(VALUE_FONT_DEFAULT);
      applyTableFont(TABLE_FONT_DEFAULT);
      el("set-table-font").value = TABLE_FONT_DEFAULT;
      el("set-table-font-val").textContent = `${TABLE_FONT_DEFAULT}px`;
      applyTracklistFont(TRACKLIST_FONT_DEFAULT);
      el("set-tracklist-font").value = TRACKLIST_FONT_DEFAULT;
      el("set-tracklist-font-val").textContent = `${TRACKLIST_FONT_DEFAULT}px`;
      setBadgeFontChoice("mono");
    },
  },
]);
initSettingsSearch();

export { openSettings, cancelSettings, updateSettingsDot };

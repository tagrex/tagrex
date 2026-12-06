// Cover art (#41, #102, #133, #143 split it out of app.js).
//
// The cover well in EDITOR — what the selection currently carries, embedding a
// picked or dropped image, exporting one next to the files, and removing it.
// Every change goes through the ordinary preview/apply/undo path; only the
// export bypasses it, because it writes a new file and touches no track.
//
// A file can carry several images, each saying what it depicts (#56). The well
// stays about "the cover" — the front one, which is what a picked, dropped or
// fetched image means — and the strip below it is the rest of the set, editable
// only when every selected file carries the same one. Every edit there sends the
// WHOLE set, which is also what the plan stores and what undo writes back.
import { el, escapeHtml, ico, toast } from "./dom.js";
import { message, t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { hooks } from "./hooks.js";
import { enablePointerReorder } from "./reorder.js";
import { makeViewable } from "./coverview.js";
import { previewPlan, previewSource, selectedPaths, setPreviewPlan, setPreviewSource } from "./state.js";

const coverWell = el("cover-well");
const coverSetBox = el("cover-set");
const coverFileInput = el("cover-file");

// What an image can say it depicts. The backend's storage keys; anything it
// doesn't know reads back as "other", so this list is the whole menu.
const COVER_KINDS = [
  ["front", "cover.kind.front"],
  ["back", "cover.kind.back"],
  ["media", "cover.kind.media"],
  ["leaflet", "cover.kind.leaflet"],
  ["artist", "cover.kind.artist"],
  ["logo", "cover.kind.logo"],
  ["icon", "cover.kind.icon"],
  ["other", "cover.kind.other"],
];

// The set the strip is editing — the one every selected file carries. Replaced
// on every refresh, so it is never stale against the disk.
let coverSet = [];
// Whether the next picked file joins the set rather than becoming the front
// cover. Set by "Add image…", cleared as soon as the picker answers.
let pickAppends = false;

// ---- cover art ----
function chooseCover() {
  if (selectedPaths().length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  coverFileInput.value = ""; // allow re-picking the same file
  coverFileInput.click();
}

async function onCoverChosen() {
  const file = coverFileInput.files[0];
  const appending = pickAppends;
  pickAppends = false;
  if (!file) return;
  if (appending) await addCoverFile(file);
  else await embedCoverFile(file);
}

// Read an image File into a cover DTO ({ mime, data_base64 }).
async function readImageFile(file) {
  const dataUrl = await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = reject;
    reader.readAsDataURL(file);
  });
  // dataUrl is "data:<mime>;base64,<data>"
  const comma = dataUrl.indexOf(",");
  return {
    mime: dataUrl.slice(5, dataUrl.indexOf(";")),
    data_base64: dataUrl.slice(comma + 1),
  };
}

// Read an image File, base64-encode it, and preview embedding it as the front
// cover of the selection. Used by the file picker and the well's HTML5 drop
// (browser-dev). In the packaged app a dropped cover arrives as a path instead
// — see embedCoverFromPath (#133).
async function embedCoverFile(file) {
  if (!file.type.startsWith("image/")) {
    toast(t("toast.cover.dropImage"), true);
    return;
  }
  if (selectedPaths().length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  await embedCoverDto(await readImageFile(file));
}

// Add a picked image to the set rather than replacing the front cover (#56).
// New images join as "other": the front one is what the well is for, and
// guessing a type from a file name would be worse than asking.
async function addCoverFile(file) {
  if (!file.type.startsWith("image/")) {
    toast(t("toast.cover.pickImage"), true);
    return;
  }
  const image = await readImageFile(file);
  await previewCoverSet([...coverSet, { ...image, kind: "other", description: "" }]);
}

// Stage a whole image set onto the selection (#56) — the one call behind add,
// remove, reorder and retype.
async function previewCoverSet(covers) {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectImages"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_cover_set", { paths, covers }));
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    // The strip shows the staged set (#893), so the next edit builds on it.
    refreshCoverWell();
    toast(
      previewPlan.changes.length
        ? t("toast.cover.previewImages", {
            images: tn("unit.image", covers.length),
            files: tn("unit.file", previewPlan.changes.length),
          })
        : t("toast.cover.sameImages")
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Embed an image dropped onto the cover well in the packaged app (#133): the
// drag-drop event gives a path, which the backend reads into a cover DTO.
async function embedCoverFromPath(path) {
  if (selectedPaths().length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  try {
    const cover = await invoke("read_cover_image", { path });
    await embedCoverDto(cover);
  } catch (e) {
    toast(String(e), true);
  }
}

// Preview embedding a cover DTO ({ mime, data_base64 }) as the front cover of
// the current selection — the shared tail of every cover-embed source (picker,
// HTML5 drop, native drop, and the release card).
async function embedCoverDto(cover) {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_cover_embed", { paths, cover }));
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    refreshCoverWell();
    toast(
      previewPlan.changes.length
        ? t("toast.cover.preview", { files: tn("unit.file", previewPlan.changes.length) })
        : t("toast.cover.sameCover")
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Preview removing the embedded cover from the selection, through the normal
// preview/apply/undo path.
async function previewCoverRemove() {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectRemove"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_cover_remove", { paths }));
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    refreshCoverWell();
    toast(
      previewPlan.changes.length
        ? t("toast.cover.previewRemoval", { files: tn("unit.file", previewPlan.changes.length) })
        : t("toast.cover.noneHaveCover")
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Preview wiping every text tag from the selection for a fresh start (#94),
// through the normal preview/apply/undo path. The cover and DJ cue points are
// kept; the diff is the review, and undo reverses it.
async function previewClearTags() {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectClear"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_clear_tags", { paths }));
    setPreviewSource("clear");
    hooks.renderPreview(previewPlan);
    toast(
      previewPlan.changes.length
        ? t("toast.cover.previewClear", { files: tn("unit.file", previewPlan.changes.length) })
        : t("toast.cover.nothingToClear")
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- cover well (#editor design pass) ----
// A thumbnail + state + actions that replaces the two bare Embed/Export buttons.
// Reflects the selection's cover state: none / one shared / mixed.
//
// Refreshes are numbered (#924): an apply starts two in a row, and one that
// finishes after a newer one has started must draw nothing, or both add their
// folder-image button to the newer drawing and an older read paints over a
// newer one.
let wellRefresh = 0;
async function refreshCoverWell() {
  const mine = ++wellRefresh;
  const latest = () => mine === wellRefresh;
  const paths = selectedPaths();
  if (paths.length === 0) {
    coverWell.className = "cover-well empty";
    coverWell.innerHTML = `<div class="cover-thumb inert"></div>
      <div class="cover-body"><div class="cover-title">${escapeHtml(t("cover.noSelection"))}</div>
      <div class="cover-hint">${escapeHtml(t("cover.selectToEdit"))}</div></div>`;
    coverSetBox.hidden = true;
    coverSet = [];
    return;
  }
  try {
    const summary = await invoke("read_cover_summary", { paths });
    if (!latest()) return;
    renderCoverWell(summary);
    // Any cover shown in the well opens at full size (#811).
    coverWell.querySelectorAll("img.cover-thumb").forEach(makeViewable);
    renderCoverSet(summary);
    await showExternalCoverAction(paths, latest);
  } catch (e) {
    toast(String(e), true);
  }
}

// An image in the tracks' folders (cover.jpg, folder.jpg, one named like the
// track or the album), when there is one, offered as a one-click embed under
// the well (#41). Each track gets the image from its own folder (#824).
async function showExternalCoverAction(paths, latest) {
  let found;
  try {
    found = await invoke("has_folder_cover", { paths });
  } catch (e) {
    return; // best-effort; the well already rendered
  }
  if (!found || !latest()) return;
  // Join the action row so it flows with Replace…/Remove/Export as an equal
  // button (#134), not a full-width slab. Falls back to the body in the no-cover
  // state, which has no action row.
  const host = coverWell.querySelector(".cover-actions") || coverWell.querySelector(".cover-body");
  if (!host) return;
  const note = document.createElement("button");
  note.className = "btn cover-external";
  note.dataset.cover = "external";
  note.textContent = t("cover.useFolder");
  note.title = t("cover.useFolderTitle");
  host.appendChild(note);
}

// Embed each selected track's folder image into it (#41, #824), through the
// same preview/apply/undo path as any other cover.
async function embedExternalCover() {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_folder_covers", { paths }));
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    refreshCoverWell();
    toast(
      previewPlan.changes.length
        ? t("toast.cover.previewFolderImage", {
            files: tn("unit.file", previewPlan.changes.length),
          })
        : t("toast.cover.sameCover"),
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Bring the images already in the selection to the cover settings: size
// (#934), format (#940), file size (#941), through the same
// preview/apply/undo path as any other cover. The plan's own message names
// the settings and a note says how many bytes it saves.
async function previewShrinkCovers() {
  const paths = selectedPaths();
  if (paths.length === 0) return;
  try {
    const plan = await invoke("preview_shrink_covers", { paths });
    if (!plan.changes.length) {
      // Left outside the settings only by images that could not be changed:
      // the plan's note (#706) says so, which "nothing to change" would
      // contradict.
      const note = (plan.notes || []).map(message).find(Boolean);
      toast(note || t("toast.cover.nothingToShrink"), Boolean(note));
      refreshCoverWell();
      return;
    }
    setPreviewPlan(plan);
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    refreshCoverWell();
    toast(
      t("toast.cover.previewShrink", {
        files: tn("unit.file", plan.changes.length),
        n: plan.changes.length,
      }),
    );
  } catch (e) {
    toast(String(e), true);
  }
}

function coverThumbImg(cover, cls) {
  // The MIME type comes from a file or a server, so it is escaped like any
  // other outside text (#603).
  return `<img class="cover-thumb${cls ? " " + cls : ""}" alt="${escapeHtml(t("cover.altFront"))}" src="${escapeHtml(`data:${cover.mime};base64,${cover.data_base64}`)}" />`;
}

function renderCoverWell(summary) {
  const { total, with_cover, distinct, samples } = summary;
  const n = total;
  const drop = `<div class="cover-drop-cue">${escapeHtml(t("cover.dropCue", { files: tn("unit.file", n) }))}</div>`;

  if (with_cover === 0) {
    // No cover anywhere — the well itself is the click/drop target.
    coverWell.className = "cover-well empty";
    coverWell.innerHTML = `<div class="cover-thumb inert"></div>
      <div class="cover-body">
        <div class="cover-title">${escapeHtml(t("cover.noCover"))}</div>
        ${drop}
        <div class="cover-hint">${t("cover.embedHint")}</div>
      </div>`;
    return;
  }

  if (!distinct && samples.length === 1) {
    // One cover shared across the whole selection.
    coverWell.className = "cover-well";
    coverWell.innerHTML = `${coverThumbImg(samples[0])}
      <div class="cover-body">
        <div class="cover-title">${escapeHtml(t("cover.frontCover"))}</div>
        <div class="cover-meta">${escapeHtml(t("cover.sharedAcross", { files: tn("unit.file", n) }))}</div>
        ${drop}
        <div class="cover-actions">
          <button class="btn" data-cover="replace">${escapeHtml(t("cover.replace"))}</button>
          <button class="btn" data-cover="remove">${escapeHtml(t("action.remove"))}</button>
          <button class="btn" data-cover="export">${escapeHtml(t("cover.export"))}</button>
          ${shrinkButton(summary)}
        </div>
      </div>`;
    return;
  }

  // Mixed — files carry different covers (or some have none). A small fan, never
  // implying one shared image.
  const fan = samples.map((c) => coverThumbImg(c)).join("");
  coverWell.className = "cover-well";
  coverWell.innerHTML = `<div class="cover-stack">${fan || '<div class="cover-thumb inert"></div>'}</div>
    <div class="cover-body">
      <div class="cover-title">${escapeHtml(t("cover.multiple"))}</div>
      <div class="cover-meta">${escapeHtml(t("cover.withCover", { with_cover, n }))}</div>
      ${drop}
      <div class="cover-actions">
        <button class="btn" data-cover="replace">${escapeHtml(t("cover.setOne"))}</button>
        <button class="btn" data-cover="remove">${escapeHtml(t("cover.removeAll"))}</button>
        <button class="btn" data-cover="export">${escapeHtml(t("cover.export"))}</button>
        ${shrinkButton(summary)}
      </div>
    </div>`;
}

// Optimize, offered while any selected file carries an image the cover
// settings would change (#934, #940, #941); never while every setting is
// off, since there is then nothing to bring the images to.
function shrinkButton(summary) {
  if (!summary.oversized || !summary.rules) return "";
  const title = t("cover.shrinkTitle", {
    rules: summary.rules,
    files: tn("unit.file", summary.oversized),
    n: summary.oversized,
  });
  return `<button class="btn" data-cover="shrink" title="${escapeHtml(title)}">${escapeHtml(t("cover.shrink"))}</button>`;
}

// The image set a cover change staged from this panel puts on the selection
// (#893), or null when no such change is in the preview. Only one set counts:
// every staged file must get the same images, and a file left out of the plan
// must already carry them, which holds when the selection shared one set to
// begin with (`shared`) or the plan covers every selected file.
function stagedCoverSet(paths, shared) {
  if (previewSource !== "cover" || !previewPlan || !previewPlan.changes.length) return null;
  const sets = previewPlan.changes.map((change) => change.cover_change && change.cover_change.new);
  if (sets.some((set) => !set)) return null;
  const key = JSON.stringify(sets[0]);
  if (sets.some((set) => JSON.stringify(set) !== key)) return null;
  const selected = new Set(paths);
  if (!previewPlan.changes.every((change) => selected.has(change.path))) return null;
  if (!shared && previewPlan.changes.length !== selected.size) return null;
  return sets[0];
}

// One image of the set turned by a quarter turn (#893): `turns` is 1 clockwise
// or -1 counter-clockwise. The turned set is staged like any other set edit;
// the backend re-encodes the image, so the preview holds the bytes Apply
// writes.
async function rotateCoverImage(index, turns) {
  const image = coverSet[index];
  if (!image) return;
  try {
    const turned = await invoke("rotate_cover", { cover: image, turns });
    await previewCoverSet(coverSet.map((c, at) => (at === index ? turned : c)));
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- the image set (#56) ----
// One row per image: a thumbnail, what it depicts, a grip to reorder and a ✕.
// Only shown when every selected file carries the SAME set — with nothing
// shared there is no single set to edit, and the well's mixed state already
// says so. Each edit sends the whole revised set.
function renderCoverSet(summary) {
  // While a cover change from this panel is staged, the strip is that change's
  // set, not the files' (#893): what is rotated, retyped or reordered next is
  // what Apply would write, so an image can be turned before it is embedded.
  const staged = stagedCoverSet(selectedPaths(), !summary.distinct);
  const base = staged || (summary.distinct ? null : summary.shared_set);
  coverSet = base ? base.map((image) => ({ ...image })) : [];
  // Nothing to manage until there is at least one image; the well's own
  // "Embed cover…" is the way in, and Add image… appears once there is a set.
  if (!base || coverSet.length === 0) {
    coverSetBox.hidden = true;
    coverSetBox.innerHTML = "";
    return;
  }
  coverSetBox.hidden = false;
  coverSetBox.innerHTML = "";

  coverSet.forEach((image, index) => {
    const row = document.createElement("div");
    row.className = "cover-row";
    row.dataset.key = String(index);

    const grip = document.createElement("span");
    grip.className = "cover-grip";
    grip.innerHTML = ico("grip");
    grip.title = t("action.dragToReorder");
    // Order is what the file stores, and some players show the first picture
    // rather than the front-typed one. Pointer events, not HTML5 DnD (#88).
    enablePointerReorder(grip, row, coverSetBox, ".cover-row", (draggedKey, targetKey, below) => {
      const from = Number(draggedKey);
      let to = Number(targetKey);
      if (Number.isNaN(from) || Number.isNaN(to)) return;
      const next = coverSet.slice();
      const [moved] = next.splice(from, 1);
      if (from < to) to -= 1;
      if (below) to += 1;
      next.splice(Math.max(0, Math.min(next.length, to)), 0, moved);
      previewCoverSet(next);
    });

    const thumb = document.createElement("img");
    thumb.className = "cover-thumb cover-row-thumb";
    thumb.alt = image.description || t("cover.altEmbedded");
    thumb.src = `data:${image.mime};base64,${image.data_base64}`;
    makeViewable(thumb);

    const kind = document.createElement("select");
    kind.className = "cover-kind";
    kind.title = t("cover.kindTitle");
    for (const [value, label] of COVER_KINDS) {
      const option = document.createElement("option");
      option.value = value;
      option.textContent = t(label);
      option.selected = (image.kind || "front") === value;
      kind.appendChild(option);
    }
    kind.addEventListener("change", () => {
      const next = coverSet.map((c, at) => (at === index ? { ...c, kind: kind.value } : c));
      previewCoverSet(next);
    });

    const meta = document.createElement("span");
    meta.className = "cover-row-meta";
    meta.textContent = image.description || image.mime.replace("image/", "");

    const remove = document.createElement("button");
    remove.className = "icon cover-row-rm";
    remove.type = "button";
    remove.innerHTML = ico("close");
    remove.title = t("cover.removeImage");
    remove.setAttribute("aria-label", t("cover.removeImage"));
    remove.addEventListener("click", () =>
      previewCoverSet(coverSet.filter((_, at) => at !== index))
    );

    const rotate = (turns, icon, label) => {
      const button = document.createElement("button");
      button.className = "icon cover-row-rotate";
      button.type = "button";
      button.innerHTML = ico(icon);
      button.title = t(label);
      button.setAttribute("aria-label", t(label));
      button.addEventListener("click", () => rotateCoverImage(index, turns));
      return button;
    };

    row.append(
      grip,
      thumb,
      kind,
      meta,
      rotate(-1, "rotate-ccw", "cover.rotateLeft"),
      rotate(1, "rotate-cw", "cover.rotateRight"),
      remove,
    );
    coverSetBox.appendChild(row);
  });

  const add = document.createElement("button");
  add.className = "btn cover-add";
  add.type = "button";
  add.textContent = t("cover.addImage");
  add.title = t("cover.addImageTitle");
  add.addEventListener("click", () => {
    pickAppends = true;
    coverFileInput.value = ""; // allow re-picking the same file
    coverFileInput.click();
  });
  coverSetBox.appendChild(add);
}

// Export the embedded cover of the selected files to disk (cover.<ext> next to
// each file). Read-only for the audio: no preview/apply, it just writes.
async function exportCover() {
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectExport"), true);
    return;
  }
  try {
    const result = await invoke("export_cover", { paths, basename: "cover" });
    const wrote = result.written.length;
    const skipped = result.skipped_no_cover.length;
    if (wrote === 0) {
      toast(
        t(skipped ? "toast.cover.noneEmbedded" : "toast.cover.nothingToExport"),
        true
      );
      return;
    }
    const skipNote = skipped ? " " + t("toast.cover.skippedNote", { skipped }) : "";
    toast(t("toast.cover.exported", { files: tn("unit.coverFile", wrote) }) + skipNote);
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- wire up ----
coverFileInput.addEventListener("change", onCoverChosen);
// Cover well: action buttons (delegated) + drag-and-drop embed.
coverWell.addEventListener("click", (e) => {
  const btn = e.target.closest("[data-cover]");
  const act = btn ? btn.dataset.cover : coverWell.classList.contains("empty") ? "replace" : null;
  if (act === "replace") chooseCover();
  else if (act === "remove") previewCoverRemove();
  else if (act === "export") exportCover();
  else if (act === "external") embedExternalCover();
  else if (act === "shrink") previewShrinkCovers();
});
coverWell.addEventListener("dragover", (e) => {
  e.preventDefault();
  coverWell.classList.add("dragover");
});
coverWell.addEventListener("dragleave", (e) => {
  if (!coverWell.contains(e.relatedTarget)) coverWell.classList.remove("dragover");
});
coverWell.addEventListener("drop", (e) => {
  e.preventDefault();
  coverWell.classList.remove("dragover");
  const file = e.dataTransfer.files[0];
  if (file) embedCoverFile(file);
});

export {
  chooseCover,
  previewCoverSet,
  embedCoverFile,
  embedCoverFromPath,
  embedExternalCover,
  exportCover,
  onCoverChosen,
  previewClearTags,
  previewCoverRemove,
  refreshCoverWell,
};

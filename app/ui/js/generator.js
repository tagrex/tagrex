// The GENERATOR mode (#143 split it out of app.js).
//
// Everything that mass-produces values for the selection: the transformation
// rule chain (#34), auto-numbering (#39) and the vinyl side -> disc mapping
// (#105). The chain itself and the named action groups behind it (#57) are a
// component shared with TAGGER › FROM NAME (#144) and live in chain.js;
// what stays here is this panel's instance of it and how the panel runs it.
//
// "How the panel runs it" has two cases since #142. With nothing staged the
// chain reads the files. With a plan staged it reads THE PLAN — the values it
// proposes — and gives back a revised plan, so producing values and cleaning
// them up stay one Apply and one undo entry instead of two.
import { el, escapeHtml, toast } from "./dom.js";
import { t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { hooks } from "./hooks.js";
import { createPresetChecklist, renderAllGroupsMenus } from "./chain.js";
import { onPresetsChanged, openPresetEditor } from "./presets.js";
import { currentFieldValue } from "./editor.js";
import { bindFillEmptySwitch, fillEmptyPlan } from "./fillempty.js";
import { groupKeyOf } from "./grouping.js";
import { layoutVinylPositions, sideOfPosition, vinylNumberingOf } from "./vinyl.js";
import {
  currentMode,
  groupBy,
  edits,
  previewPlan,
  savedSettings,
  selectedPaths,
  setPreviewPlan,
  setPreviewSource,
  tracks,
} from "./state.js";
import {
  activeRuleCount,
  isPresetActive,
  notifyChainChanged,
  presetAppliesTo,
  presetRuleCount,
  presetsFor,
  renameActivePreset,
  setPresetActive,
} from "./chains.js";

// ---- transformations (#34) ----
// This panel runs the ticked presets (#392) over the selection — all of their
// rules, tags and file names alike, since its own button is the whole point.
// The presets themselves are made in the preset editor (#391).

// Whether the chain is about to act on a staged plan rather than on the files
// (#142). One question, asked everywhere, so the block's wording and what the
// run actually does can never disagree.
function overStagedPlan() {
  return !!previewPlan && previewPlan.changes.length > 0;
}

// Refresh the GENERATOR panel for the current selection (called on entering the
// mode). The rule chain persists across mode switches within a session.
function refreshGenerator() {
  const count = selectedPaths().length;
  const on = generatorBlocks();
  // A staged plan is only what the run acts on when the transform runs alone.
  const staged = overStagedPlan() && transformAlone(on);
  // In the dialog the chain has no button, so the note about acting on a staged
  // plan would be describing a press that cannot happen there (#237).
  const inDialog = !el("transform-modal").hidden;
  el("transform-count").textContent = staged
    ? `— ${tn("count.stagedFiles", previewPlan.changes.length)}`
    : count
      ? `— ${tn("count.selected", count)}`
      : "";
  el("transform-over-plan").hidden = !staged || inDialog;
  // The label only: the icon before it stays (#857).
  el("gen-run").querySelector("span").textContent = t(staged ? "generator.cleanUpStaged" : "generator.previewChanges");
  el("gen-run-note").textContent = runNote(on);
  paintBlocks(on);
  el("autonum-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
  el("vinyl-count").textContent = count ? `— ${tn("count.selected", count)}` : "";
  presetChecklist.render();
}

// Stage the plan a run produced and report it. Shared by the single-chain and
// the checklist paths, and by both the on-disk and the over-a-plan cases (#142).
//
// `scopes` are the scopes that ran: a file name or extension makes this a
// rename, which has to apply through the rename path. Over a staged plan the
// source is the one already there — the plan is still the import / FROM NAME /
// rename it started as, and apply() branches on that to decide what to do with
// the pending-edits buffer — unless a file scope has now put a rename in it.
function stageRun(plan, scopes, wasStaged) {
  const renames = scopes.some((scope) => ["filename", "fileext"].includes(scope));
  setPreviewPlan(plan);
  if (!wasStaged) {
    setPreviewSource(renames ? "rename" : "transform");
  } else if (renames) {
    setPreviewSource("rename");
  }
  // Nothing to dismiss any more: the chain is pinned beside the table rather
  // than floating over it (#233), so the result lands in full view with the
  // rules that produced it still on screen to adjust.
  hooks.renderPreview(plan);
}

// What a run reports when it changed nothing — the staged case has its own
// wording, since "the selection" is not what it looked at.
function nothingChanged(wasStaged, subjectKey) {
  return t(wasStaged ? "toast.nothingChangedStaged" : "toast.nothingChangedSelection", {
    subject: t(subjectKey),
  });
}

// ---- auto-number selected tracks (#39) ----
// A "meaningful non-numeric position" — a vinyl side like "A1"/"B2" or a bare
// side letter — that we preserve rather than flatten: non-empty and not a plain
// run of digits.
function isVinylSide(value) {
  const v = (value || "").trim();
  return v !== "" && !/^\d+$/.test(v);
}

// The field map `into` holds for `path`, made on first use.
function fieldsOf(into, path) {
  if (!into.has(path)) into.set(path, new Map());
  return into.get(path);
}

// Fill TrackNumber across the selection (mapping order) into `into`. Options:
// start value, optional TrackTotal + disc, per-group restart when a grouping is
// active, and preserving existing vinyl-side positions. Gives back how many
// files got a number and whether the numbering restarted per group, or null
// after saying why it cannot run. A position `into` already holds (a vinyl side
// split in the same run) counts over the one on disk.
function collectNumbers(paths, into) {
  const start = Math.max(0, Math.floor(Number(el("autonum-start").value) || 1));
  const writeTotal = el("autonum-total").checked;
  const perGroup = el("autonum-per-group").checked && !!groupBy;
  const keepSides = el("autonum-keep-sides").checked;
  const discRaw = el("autonum-disc").value.trim();
  if (discRaw && !/^\d+$/.test(discRaw)) {
    toast(t("generator.discWhole"), true);
    return null;
  }
  const disc = discRaw ? String(Number(discRaw)) : "";

  const trackByPath = new Map(tracks.map((t) => [t.path, t]));
  // Assign a number to each writable file. A preserved vinyl side neither gets a
  // number nor consumes one, so the rest stay contiguous.
  const assigned = []; // { path, number, gkey }
  const groupNext = new Map(); // groupKey -> next number
  let flat = start;
  for (const path of paths) {
    const track = trackByPath.get(path);
    if (!track) continue;
    if (keepSides && isVinylSide(into.get(path)?.get("track") ?? track.tags.track)) continue;
    const gkey = perGroup ? groupKeyOf(track) : "";
    let n;
    if (perGroup) {
      n = groupNext.has(gkey) ? groupNext.get(gkey) : start;
      groupNext.set(gkey, n + 1);
    } else {
      n = flat++;
    }
    assigned.push({ path, number: n, gkey });
  }

  // TrackTotal (unpadded): per group when restarting, else the whole run.
  const groupTotals = new Map();
  if (writeTotal && perGroup) {
    for (const a of assigned) groupTotals.set(a.gkey, (groupTotals.get(a.gkey) || 0) + 1);
  }

  // The track-number tag is stored as a plain integer on every format (lofty
  // normalizes it), so zero-padding can't persist here — pad file names instead
  // via the RENAMER (%track:2%). We write the plain number.
  for (const a of assigned) {
    const fields = fieldsOf(into, a.path);
    fields.set("track", String(a.number));
    if (writeTotal) fields.set("tracktotal", String(perGroup ? groupTotals.get(a.gkey) : assigned.length));
    if (disc) fields.set("disc", disc);
  }
  return { count: assigned.length, perGroup };
}

// The extensions of an MP4 container, whose track number is an integer.
const MP4_EXTENSION = /\.(m4a|m4b|m4p|m4r|m4v|mp4)$/i;

// Number the selection from its vinyl positions, into `into`, and give back how
// many files it touched. A file's position is its track value when that names a
// side ("A1", hand-tagged or kept as is) and otherwise the POSITION field an
// import stored (#797), so a release imported as 1, 2, 1, 2 is repaired here.
// The numbering is the Settings choice (#795): by record (disc = record, the
// number running on across its sides) or side = disc, both from the selection
// in its order, with DiscTotal counting what it found; or the position as is,
// written into the track number where the file can hold it.
function collectVinylSides(paths, into) {
  const numbering = vinylNumberingOf(savedSettings);
  const found = [];
  for (const path of paths) {
    const track = currentFieldValue(path, "track").trim();
    const stored = currentFieldValue(path, "custom:POSITION").trim();
    const position = sideOfPosition(track) ? track : sideOfPosition(stored) ? stored : null;
    if (position) found.push({ path, position });
  }
  if (numbering === "position") {
    let changed = 0;
    for (const { path, position } of found) {
      // An MP4 stores the track number as an integer and cannot take "A1".
      if (MP4_EXTENSION.test(path) || currentFieldValue(path, "track").trim() === position) continue;
      fieldsOf(into, path).set("track", position);
      changed += 1;
    }
    return changed;
  }
  const { places, discs } = layoutVinylPositions(
    found.map((entry) => entry.position),
    numbering
  );
  found.forEach(({ path, position }, k) => {
    const fields = fieldsOf(into, path);
    fields.set("track", places[k].track);
    fields.set("disc", places[k].disc);
    fields.set("disctotal", String(discs));
    // Keep the position verbatim in POSITION, the tag an online import fills
    // (#352), so %position% renaming works for hand-split files too (#353).
    fields.set("custom:POSITION", position);
  });
  return found.length;
}

// ---- the panel's blocks and its one run (#788) ----
// Each block has a switch, and one button runs every switched-on block as one
// plan: vinyl sides, then numbering, then the ticked presets over the selection
// with those values already in place, so the rules see the new numbers and the
// rest of each file alike. Numbering hand-tagged files and title-casing them
// used to be two plans and two Apply presses: a transform over the staged
// numbering only revised the values that plan proposed (#142).
const GEN_BLOCKS_KEY = "tagrex.generatorBlocks";
const GEN_BLOCKS_DEFAULT = { transform: true, number: false, vinyl: false };
// In run order, for the note under the blocks.
const GEN_BLOCK_TITLES = [
  ["vinyl", "generator.vinylSides"],
  ["number", "generator.numberTracks"],
  ["transform", "generator.transform"],
];

function generatorBlocks() {
  try {
    return { ...GEN_BLOCKS_DEFAULT, ...JSON.parse(localStorage.getItem(GEN_BLOCKS_KEY) || "{}") };
  } catch (e) {
    return { ...GEN_BLOCKS_DEFAULT };
  }
}

function setGeneratorBlock(name, on) {
  try {
    localStorage.setItem(GEN_BLOCKS_KEY, JSON.stringify({ ...generatorBlocks(), [name]: on }));
  } catch (e) {
    // Not remembered, but the run below still reads the switches on screen.
  }
}

// The transform on its own is the one run that acts on a staged plan (#142):
// the other blocks read the files.
function transformAlone(on) {
  return on.transform && !on.number && !on.vinyl;
}

// Switches, dimming and inertness from the remembered set. The Transform window
// borrows the transform block (#239) for another job, so there it is never off.
function paintBlocks(on) {
  for (const block of document.querySelectorAll("[data-gen-block]")) {
    const name = block.dataset.genBlock;
    const off = !on[name] && !block.classList.contains("in-dialog");
    block.classList.toggle("gen-off", off);
    for (const child of block.children) {
      if (child.tagName !== "H2") child.inert = off;
    }
    const toggle = block.querySelector("[data-gen-switch]");
    if (toggle) toggle.checked = !!on[name];
  }
}

function runNote(on) {
  const names = GEN_BLOCK_TITLES.filter(([name]) => on[name]).map(([, key]) => t(key));
  return names.length ? t("generator.runNote", { blocks: names.join(" → ") }) : t("generator.noneOn");
}

async function runGenerator() {
  const on = generatorBlocks();
  if (!on.transform && !on.number && !on.vinyl) {
    toast(t("generator.noneOn"), true);
    return;
  }
  if (transformAlone(on)) {
    await previewTransform();
    return;
  }
  const paths = selectedPaths(); // mapping order; reads `selection`, survives re-render
  if (paths.length === 0) {
    toast(t("toast.selectOneFile"), true);
    return;
  }
  const produced = new Map();
  const split = on.vinyl ? collectVinylSides(paths, produced) : 0;
  const numbered = on.number ? collectNumbers(paths, produced) : { count: 0, perGroup: false };
  if (numbered === null) return;

  if (!on.transform) {
    // Only the empty fields, when the switch says so (#1002). These values go
    // into the pending edits rather than a plan, so the value the table shows
    // decides: an edit already typed counts as a value.
    let kept = 0;
    if (el("gen-fill-empty").checked) {
      for (const [path, fields] of [...produced]) {
        for (const field of [...fields.keys()]) {
          if (String(currentFieldValue(path, field) ?? "").trim() === "") continue;
          fields.delete(field);
          kept += 1;
        }
        if (fields.size === 0) produced.delete(path);
      }
    }
    if (produced.size === 0) {
      toast(t(kept ? "fillEmpty.nothingEmpty" : on.number ? "generator.nothingToNumber" : "generator.noSides"));
      return;
    }
    // Through the pending-edits buffer, as each block did on its own button.
    for (const [path, fields] of produced) {
      const into = fieldsOf(edits, path);
      for (const [field, value] of fields) into.set(field, value);
    }
    hooks.renderTracks();
    await hooks.previewEdits();
    if (kept) {
      toast(
        t("toast.previewing", { files: tn("unit.file", produced.size) }) + " · " + tn("plan.filledKept", kept)
      );
    } else if (split && numbered.count) {
      toast(t("toast.previewing", { files: tn("unit.file", produced.size) }));
    } else if (numbered.count) {
      toast(
        t("toast.numbered", { tracks: tn("unit.track", numbered.count) }) +
          (numbered.perGroup ? t("toast.numbered.perGroup") : "")
      );
    } else {
      toast(t("toast.splitSides", { positions: tn("unit.vinylPosition", split) }));
    }
    return;
  }

  const groups = presetsFor("generator");
  if (!groups.length) {
    toast(t("presets.noneTicked"), true);
    return;
  }
  const base = [...produced].flatMap(([path, fields]) =>
    [...fields].map(([field, value]) => ({ path, field, value: value ?? null }))
  );
  try {
    const { plan, kept } = fillEmptyPlan(
      el("gen-fill-empty").checked,
      await invoke("preview_transform_groups", { paths, groups, base }),
    );
    stageRun(
      plan,
      groups.flatMap((g) => g.rules.map((r) => r.scope)),
      false,
    );
    toast(
      plan.changes.length
        ? t("toast.previewing", { files: tn("unit.file", plan.changes.length) })
        : kept
          ? t("fillEmpty.nothingEmpty")
          : nothingChanged(false, "subject.theseGroups"),
      plan.changes.length === 0
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Run the ticked presets over the selection, or over the staged plan when there
// is one (#142). Order is the preset list's, so a preset that rewrites the file
// name and one that rewrites its extension compose into a single rename instead
// of the second undoing the first.
async function previewTransform() {
  const groups = presetsFor("generator");
  if (!groups.length) {
    toast(t("presets.noneTicked"), true);
    return;
  }
  const wasStaged = overStagedPlan();
  const paths = selectedPaths();
  if (!wasStaged && !paths.length) {
    toast(t("toast.selectOneFile"), true);
    return;
  }
  try {
    // Reported from the plan just built, not from the staged one (#145): an
    // empty plan makes renderPreview leave the diff state, which clears the
    // staged plan out from under the message below.
    const { plan, kept } = fillEmptyPlan(
      el("gen-fill-empty").checked,
      wasStaged
        ? await invoke("preview_transform_over_plan", { plan: previewPlan, groups })
        : await invoke("preview_transform_groups", { paths, groups }),
    );
    stageRun(
      plan,
      groups.flatMap((g) => g.rules.map((r) => r.scope)),
      wasStaged,
    );
    toast(
      plan.changes.length
        ? t("toast.previewing", { files: tn("unit.file", plan.changes.length) })
        : kept
          ? t("fillEmpty.nothingEmpty")
          : nothingChanged(wasStaged, "subject.theseGroups"),
      plan.changes.length === 0
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- the chain, reachable from any mode (#149, #239) ----
//
// The cleanup a chain does is almost always cleanup after something done in
// another mode — tags just read out of file names, a just-finished import — so
// requiring a trip into GENERATOR to set one up is backwards.
//
// It has been three things: a popover over the table, which covered the rows it
// was about to change; then a panel pinned to the side column, which took a
// third of the room the mode's own panel needed. The same mistake in two sizes
// — permanent space beside the work for something you configure once and then
// never touch. It is a dialog now: the chain runs by itself as part of each
// action (#237), so this is only where it is set up.
//
// The mechanism has not changed and is the whole trick: `#transform-block` is
// MOVED, not copied, so there is one chain, one set of elements and one set of
// listeners, and no two entry points can drift. In GENERATOR it stays in the
// panel that owns it — that mode IS the transform panel and has the room.
// (FROM NAME's chain is a different chain over different values — #144 — not a
// third entry point to this one.)

// Which job's chain the block is holding (#236). Null in the modes that produce
// no values at all. EDITOR has a chain of its own since #789: hand-typed values
// need cleaning as much as imported ones, and its set starts empty, so a value
// still comes out exactly as typed until a preset is ticked there.
function chainContext() {
  if (currentMode === "generator") return "generator";
  if (currentMode === "renamer") return "renamer";
  if (currentMode !== "tagger") return null;
  const sub = document.querySelector(".subtab.active")?.dataset.subtab;
  // FROM TEXT (#61) reads values out of a string with a mask too, and takes
  // FROM NAME's chain rather than a third one.
  if (sub === "filename" || sub === "fromtext") return "fromname";
  if (sub === "online") return "online";
  if (sub === "editor") return "editor";
  return null;
}

// The job the block is showing the checklist for, so each row can say whether
// its preset has anything for that job.
let shownContext = null;

function swapChainTo(context) {
  if (context === shownContext) return;
  shownContext = context;
  presetChecklist.render();
}

// What each job's chain says about itself in the dialog, since it has no button
// of its own to say it.
const CONTEXT_NOTES = {
  online: "generator.note.online",
  fromname: "generator.note.fromname",
  renamer: "generator.note.renamer",
  editor: "generator.note.editor",
};
const CONTEXT_TITLES = {
  online: "generator.title.online",
  fromname: "generator.title.fromname",
  renamer: "generator.title.renamer",
  editor: "generator.title.editor",
};

function transformModalOpen() {
  return !el("transform-modal").hidden;
}

function openTransformModal() {
  const context = chainContext();
  if (!context || context === "generator") return;
  el("transform-modal-title").textContent = t(CONTEXT_TITLES[context]);
  paintContextNote(context);
  el("transform-context-note").hidden = false;
  // No run button here: the context's own action runs the chain (#237), and
  // the GENERATOR switch is in the heading the dialog hides (#788).
  el("transform-block").classList.add("in-dialog");
  el("transform-modal-body").append(el("transform-block"));
  el("transform-modal").hidden = false;
  refreshGenerator();
}

// The job's note, then what runs for it (#556): how many ticked presets and
// rules, the same count the wand shows.
function paintContextNote(context) {
  const presets = presetsFor(context).length;
  const rules = activeRuleCount(context);
  const runs = escapeHtml(t("generator.note.runs", { presets: "\u0001", rules: "\u0002" }))
    .replace("\u0001", `<b>${escapeHtml(tn("unit.preset", presets))}</b>`)
    .replace("\u0002", `<b>${escapeHtml(tn("unit.rule", rules))}</b>`);
  el("transform-context-note").innerHTML = `${escapeHtml(t(CONTEXT_NOTES[context]))} ${runs}`;
}

function closeTransformModal() {
  if (!transformModalOpen()) return;
  el("transform-modal").hidden = true;
  el("transform-context-note").hidden = true;
  el("transform-block").classList.remove("in-dialog");
  el("transform-home").after(el("transform-block"));
  paintBlocks(generatorBlocks());
  refreshTransformButton();
}

// Where the block belongs when no dialog holds it, and whether the button that
// opens the dialog is offered at all.
function syncTransformPlacement() {
  const context = chainContext();
  // The dialog edits the context it was opened for; leaving that context closes
  // it rather than quietly retargeting what is being typed into it.
  if (transformModalOpen() && context !== shownContext) {
    closeTransformModal();
  } else if (!transformModalOpen()) {
    swapChainTo(context);
    el("transform-home").after(el("transform-block"));
  }
  // Offered only where a chain applies (#236): not in EDITOR, not in the modes
  // that produce no values, and not in GENERATOR, where the block is already on
  // screen and the button would pull it out of the panel it sits in.
  el("transform-btn").hidden = !context || context === "generator";
  refreshTransformButton();
}

// The button carries what the dialog would otherwise have to be opened to learn
// (#239): a dot while this job has rules, and how many in the tooltip. The
// chain runs on its own now, so "is anything going to happen to my values?"
// has to be answerable without opening anything.
function refreshTransformButton() {
  const btn = el("transform-btn");
  const context = chainContext();
  const count = context ? activeRuleCount(context) : 0;
  btn.classList.toggle("has-rules", count > 0);
  btn.title = count
    ? t("generator.chainBtn.some", { rules: tn("unit.rule", count) })
    : t("generator.chainBtn.none");
  btn.setAttribute("aria-label", btn.title);
  // The title is off the element while the pointer is on it (#230).
  if (btn.dataset.tipText) btn.dataset.tipText = btn.title;
}

// ---- wire up ----
// The checklist inside the block (#392): which presets run. A tick takes effect
// at once — the job's own read-out and any plan staged from it redo themselves
// (#248), and the wand button's dot follows.
const presetChecklist = createPresetChecklist({
  menu: "groups-menu",
  context: () => shownContext || "generator",
  // The set of the job the checklist is showing (#555).
  isActive: (group) => isPresetActive(group, shownContext || "generator"),
  setActive: (group, on) => {
    setPresetActive(group, on, shownContext || "generator");
    refreshTransformButton();
    if (transformModalOpen()) paintContextNote(shownContext);
    presetChecklist.render();
  },
  appliesTo: presetAppliesTo,
  ruleCount: presetRuleCount,
  // › on a row opens that preset in the editor, over this window (#556).
  onOpen: (group) => openPresetEditor(group.name),
});
// A preset changed in the editor: keep a renamed one ticked, then let every job
// see the new rules.
onPresetsChanged((renamed) => {
  if (renamed) renameActivePreset(renamed.from, renamed.to);
  renderAllGroupsMenus();
  refreshTransformButton();
  notifyChainChanged();
});
el("gen-run").addEventListener("click", runGenerator);
bindFillEmptySwitch(el("gen-fill-empty"), "tagrex.fillEmpty.generator");
for (const toggle of document.querySelectorAll("[data-gen-switch]")) {
  toggle.addEventListener("change", () => {
    setGeneratorBlock(toggle.dataset.genSwitch, toggle.checked);
    refreshGenerator();
  });
}
el("presets-edit").addEventListener("click", () => openPresetEditor());
el("transform-btn").addEventListener("click", () =>
  transformModalOpen() ? closeTransformModal() : openTransformModal()
);
el("transform-modal-close").addEventListener("click", closeTransformModal);
// Backdrop click and Escape, the way every other dialog here closes.
el("transform-modal").addEventListener("click", (e) => {
  if (e.target === el("transform-modal")) closeTransformModal();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && transformModalOpen()) closeTransformModal();
});
// Rule reorder is wired per-card by the chain component via enablePointerReorder
// (grip drag), with ↑/↓ as the fallback — no container-level HTML5 DnD (#88).

export {
  openTransformModal,
  syncTransformPlacement,
  refreshTransformButton,
  previewTransform,
  refreshGenerator,
  runGenerator,
};

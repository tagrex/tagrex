// The lyrics files next to the audio (#1036): the two actions under EDITOR's
// Lyrics field.
//
// The import only stages: the backend finds the files, reads them and returns a
// plan, which is previewed, applied and undone like any other. The export writes
// new `.txt` files and never touches the audio, so it has no preview; it asks
// before it replaces a file.
import { beginActivity } from "./activity.js";
import { confirmDialog, fileName, report, toast } from "./dom.js";
import { hooks } from "./hooks.js";
import { message, t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { previewPlan, selectedPaths, setPreviewPlan, setPreviewSource } from "./state.js";

// How many names the question about existing files lists.
const NAMES_SHOWN = 5;

export async function importLyrics() {
  const paths = selectedPaths();
  if (!paths.length) {
    toast(t("toast.selectOneTrack"), true);
    return;
  }
  try {
    const plan = await invoke("preview_import_lyrics", { paths });
    if (!plan.changes.length) {
      // A lock that kept the field: the preview says so itself (#48).
      if (plan.locked_skipped?.length) {
        hooks.renderPreview(plan);
        return;
      }
      const notes = (plan.notes || []).map(message).filter(Boolean);
      toast(notes.join(" · ") || t("lyrics.nothingNew"), notes.length > 0);
      return;
    }
    setPreviewPlan(plan);
    setPreviewSource("lyrics");
    hooks.renderPreview(previewPlan);
    toast(t("lyrics.previewing", { files: tn("unit.file", plan.changes.length) }));
  } catch (e) {
    toast(String(e), true);
  }
}

const EXPORT_EVENT = "tagrex://lyrics-progress";
let exporting = false;
let stopping = false;
// The running export's handle on the activity card (#1039). Null until the
// first file is written, so the question about existing files comes first and
// an export of one file does not flash a card.
let activity = null;

function paintProgress({ done, total }) {
  if (!exporting || total < 2) return;
  if (!activity) activity = beginActivity({ title: t("activity.lyrics"), stop: stopLyricsExport });
  activity.progress({
    percent: (done / total) * 100,
    detail: t("activity.countOf", { done, total }),
  });
}

async function listen(callback) {
  const events = window.__TAURI__ && window.__TAURI__.event;
  if (events) return events.listen(EXPORT_EVENT, (e) => callback(e.payload));
  // The browser mock has no event bus: it dispatches the same on the document.
  const listener = (e) => callback(e.detail);
  document.addEventListener(EXPORT_EVENT, listener);
  return () => document.removeEventListener(EXPORT_EVENT, listener);
}

/// Whether an export is writing files and can be stopped, from its card or with
/// Escape.
export function lyricsExportStoppable() {
  return Boolean(activity) && !stopping;
}

export function stopLyricsExport() {
  if (!lyricsExportStoppable()) return;
  stopping = true;
  activity.stopping(t("bpm.stopping"));
  invoke("cancel_export_lyrics", {});
}

export async function exportLyrics() {
  if (exporting) return;
  const paths = selectedPaths();
  if (!paths.length) {
    toast(t("toast.selectOneTrack"), true);
    return;
  }
  exporting = true;
  stopping = false;
  let unlisten = null;
  try {
    unlisten = await listen(paintProgress);
    let result = await invoke("export_lyrics", { paths, overwrite: false });
    if (result.conflicts.length) {
      const names = result.conflicts.slice(0, NAMES_SHOWN).map(fileName).join(", ");
      const more = result.conflicts.length > NAMES_SHOWN ? ", …" : "";
      const ok = await confirmDialog(
        tn("lyrics.conflicts", result.conflicts.length, { files: names + more }),
        t("online.overwrite"),
      );
      if (!ok) return;
      result = await invoke("export_lyrics", { paths, overwrite: true });
    }
    const notes = [];
    if (result.cancelled) {
      notes.push({ text: t("toast.bpm.stopped", { done: result.written.length, total: result.total }), problem: false });
    }
    if (result.skipped_no_lyrics.length) {
      notes.push({ text: tn("lyrics.without", result.skipped_no_lyrics.length), problem: false });
    }
    for (const path of result.same_name) {
      notes.push({ text: t("lyrics.sameName", { file: fileName(path) }), problem: true });
    }
    for (const failure of result.failed) {
      notes.push({ text: `${fileName(failure.path)}: ${failure.message}`, problem: true });
    }
    const title = result.written.length
      ? t("lyrics.exported", { files: tn("unit.file", result.written.length) })
      : t("lyrics.nothingExported");
    if (notes.length) report(title, notes);
    else toast(title);
  } catch (e) {
    toast(String(e), true);
  } finally {
    if (unlisten) unlisten();
    exporting = false;
    // The report says how it went; the card just goes.
    if (activity) activity.finish();
    activity = null;
  }
}

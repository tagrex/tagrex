// The lyrics files next to the audio (#1036): the two actions under EDITOR's
// Lyrics field.
//
// The import only stages: the backend finds the files, reads them and returns a
// plan, which is previewed, applied and undone like any other. The export writes
// new `.txt` files and never touches the audio, so it has no preview; it asks
// before it replaces a file.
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

export async function exportLyrics() {
  const paths = selectedPaths();
  if (!paths.length) {
    toast(t("toast.selectOneTrack"), true);
    return;
  }
  try {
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
  }
}

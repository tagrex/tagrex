// Listing a folder with its progress on the activity card (#926).
//
// Opening or re-reading a large library walks thousands of folders and reads
// every file's tags, which can take hours on a slow disk. The backend reports
// how far it has got, and here that goes on the activity card (#843): first
// how many files have been found, then how many of how many have been read,
// with Stop. The card only comes up once a listing has run for a moment, so a
// small folder opens without a flash.
import { beginActivity } from "./activity.js";
import { currentLang, t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";

const EVENT = "tagrex://list-progress";
const SHOW_AFTER_MS = 500;

function count(n) {
  return new Intl.NumberFormat(currentLang()).format(n);
}

function view(folder, step) {
  if (step.stage === "finding") {
    return {
      title: t("listing.finding", { folder }),
      detail: tn("listing.found", step.done, { n: count(step.done) }),
      percent: null,
    };
  }
  return {
    title: t("listing.reading", { folder }),
    detail: t("activity.countOf", { done: count(step.done), total: count(step.total) }),
    percent: step.total ? (step.done / step.total) * 100 : null,
  };
}

// The Stop of the listing on the card, while there is one to press: Escape
// presses it too (#929).
let stopCurrent = null;

/// Whether a listing is on the card and can still be stopped.
export function listingStoppable() {
  return stopCurrent !== null;
}

/// Stop the listing on the card, as its Stop does (#929).
export function stopListing() {
  if (stopCurrent) stopCurrent();
}

/// List the open files, showing the progress for `folder` (a name, not a
/// path). Resolves to `{ tracks, complete, total }`: stopped, `complete` is
/// false and `tracks` holds the files read before the stop (#930).
export async function listTracksWatched(folder) {
  let activity = null;
  let latest = null;
  let stopping = false;
  const stop = () => {
    if (stopping || !activity) return;
    stopping = true;
    stopCurrent = null;
    activity.stopping(t("listing.stopping"));
    invoke("stop_listing", {});
  };
  const onStep = (step) => {
    latest = step;
    if (activity && !stopping) activity.progress(view(folder, step));
  };
  const timer = setTimeout(() => {
    activity = beginActivity({ title: t("listing.finding", { folder }), stop });
    stopCurrent = stop;
    if (latest) activity.progress(view(folder, latest));
  }, SHOW_AFTER_MS);
  // The native event bus, or the document event the browser mock sends.
  const events = window.__TAURI__ && window.__TAURI__.event;
  const onDocument = (e) => onStep(e.detail);
  const unlisten = events ? await events.listen(EVENT, (e) => onStep(e.payload)) : null;
  if (!events) document.addEventListener(EVENT, onDocument);
  try {
    return await invoke("list_tracks_watched", {});
  } finally {
    clearTimeout(timer);
    if (stopCurrent === stop) stopCurrent = null;
    if (unlisten) unlisten();
    else document.removeEventListener(EVENT, onDocument);
    if (activity) activity.finish();
  }
}

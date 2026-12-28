// The ONLINE sub-tab of TAGGER (#27, #143 split it out of app.js).
//
// A metadata source: the provider search, its paging and the interruptible
// per-release prefetch, the release cards with their lazy tracklists and cover
// browser, the query presets that build a search string from the selection, and
// the import that merges a release onto the selected files. Everything it
// stages goes through the ordinary preview/apply/undo path.
import { choiceDialog, confirmDialog, el, escapeHtml, fileName, ico, placeFloating, toast } from "./dom.js";
import { t, tn } from "./i18n.js";
import { invoke } from "./invoke.js";
import { runChainOverPlan } from "./chains.js";
import { hooks } from "./hooks.js";
import { fmtTime } from "./player.js";
import { refreshFieldEditor } from "./editor.js";
import { updateSettingsDot } from "./settings.js";
import { askDiscogsToken } from "./tokenprompt.js";
import { MEDIA_GLYPH_SETS } from "./mediaglyphs.js";
import { fitChipsEnabled, fitChipsHidden, mediaGlyphSet } from "./prefs.js";
import { mediaKind } from "./vinyl.js";
import { catnoQuery, compactCatno, hitsCarryCatno, parseFolderName, splitCatnoQuery } from "./foldername.js";
import { cutsUnsure, fitChips, fitScore, pairingCounts, sharedYear } from "./releasefit.js";
import { fillEmptyPlan } from "./fillempty.js";
import { releaseTrackRefs } from "./releaserefs.js";
import {
  edits,
  placeByMatch,
  previewPlan,
  savedSettings,
  selectedPaths,
  selection,
  setManualOrder,
  setPreviewPlan,
  setPendingImportCover,
  setPreviewSource,
  setTracks,
  tag,
  trackAt,
  trackByPath,
  tracks,
} from "./state.js";

// ---- Discogs import (release picker cards, #27 step 2) ----
// Each search hit is a card; expanding it lazily fetches the release (tracklist)
// and its cover. Import / auto-match / embed-cover are per-card and route
// through the same preview/apply/undo path as before.
let releaseCandidates = []; // last search results (CandidateDto[])
// Which provider produced the current results (#33). Captured at search time so
// every follow-up fetch (release, cover) hits the same source even if the user
// changes the Source dropdown afterward.
let releaseSource = "discogs";
const releaseCache = new Map(); // releaseId -> fetched ReleaseDto (with tracks)
const coverCache = new Map(); // releaseId -> CoverArtDto (full cover, for embed)
// Fetched images as data URIs, so re-rendering (layout toggle) never re-fetches.
const imageCache = new Map(); // releaseId -> { thumb?, cover? }
const expandedIds = new Set(); // cards currently expanded — survive a re-render

// Paged search (#95/#96): results come in batches of `searchPerPage`; "Load
// more" pulls the next page and appends. `searchGen` is bumped on every new
// search and on Stop, so any in-flight page fetch or background count sweep from
// an older batch bails instead of writing stale cards.
// Batch size; mirrors the #search-per-page select. A display preference,
// persisted and defaulting to 5 (#108).
const PERPAGE_STORAGE_KEY = "tagrex.searchPerPage";
function searchPerPagePref() {
  try {
    const v = parseInt(localStorage.getItem(PERPAGE_STORAGE_KEY), 10);
    return [5, 10, 15].includes(v) ? v : 5;
  } catch (e) {
    return 5;
  }
}
let searchPerPage = searchPerPagePref();
// The order of the cards (#1049): "found", as the source answered, or "fit",
// the release that fits the selected files best first.
const SORT_STORAGE_KEY = "tagrex.releaseSort";
function releaseSortPref() {
  try {
    return localStorage.getItem(SORT_STORAGE_KEY) === "fit" ? "fit" : "found";
  } catch (e) {
    return "found";
  }
}
let releaseSort = releaseSortPref();
let foundCount = 0; // numbers the hits in the order the source gave them
let searchPage = 0; // last page fetched (0 = none yet)
let searchHasMore = false; // provider likely has another page
let searchGen = 0; // generation token
let loadingResults = false; // a page fetch is in flight
let prefetching = false; // the background per-release detail sweep is running
// Scrolling near the end loads the next page (#812). Paused after Stop or a
// failed page, where the button takes over, and armed only by a scroll since
// the last page, so a list that fits never chain-loads on its own.
let autoMorePaused = false;
let scrolledSinceLoad = false;
const AUTO_MORE_DISTANCE = 240; // px from the end of the list
// A list that fits the panel has nothing to scroll, so a wheel or trackpad
// scroll down over it asks for the next page instead (#814). The quiet gap
// keeps the momentum of that one gesture from pulling the page after it.
const WHEEL_QUIET_MS = 700;
let wheelQuietUntil = 0;
let wheelPending = false;

// Whether a search is doing background work the user might want to interrupt
// (#108) — a page fetch or the per-release prefetch sweep.
function searchBusy() {
  return loadingResults || prefetching;
}

async function discogsSearch() {
  return runSearch(true);
}

async function loadMoreResults() {
  if (loadingResults || !searchHasMore) return;
  return runSearch(false);
}

function onlineScroller() {
  return document.querySelector("#panel-tagger .online-scroll");
}

function listOverflows() {
  const scroller = onlineScroller();
  return !!scroller && scroller.scrollHeight > scroller.clientHeight + 1;
}

// Whether the list would scroll with the footer gone (#964). The footer takes
// its height from the list, so judged with the footer shown, a list that fits
// only without it flipped the "keep scrolling" hint on and off without end.
function listOverflowsWithoutFooter() {
  const scroller = onlineScroller();
  if (!scroller) return false;
  const footer = el("release-more");
  let room = scroller.clientHeight;
  if (footer && !footer.hidden) {
    room += footer.getBoundingClientRect().bottom - scroller.getBoundingClientRect().bottom;
  }
  return scroller.scrollHeight > room + 1;
}

// The next page, when the user has scrolled close to the end of a list that
// scrolls (#812). Waits for the card lookups of the last page, as the button did.
function maybeLoadMoreOnScroll() {
  if (autoMorePaused || !scrolledSinceLoad || !searchHasMore || searchBusy()) return;
  const scroller = onlineScroller();
  if (!scroller || !listOverflows()) return;
  if (scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight > AUTO_MORE_DISTANCE) return;
  scrolledSinceLoad = false;
  loadMoreResults();
}

// Stop the background loading (#96) without discarding what's already shown:
// bumping the generation makes in-flight workers bail; the "Load more" button
// stays available so the user can resume.
function stopLoading() {
  if (!searchBusy()) return;
  searchGen++;
  loadingResults = false;
  prefetching = false;
  autoMorePaused = true; // stopped on purpose: scrolling does not restart it
  updateLoadMoreUi();
  scheduleFitPairing(); // compare and sort what did load (#1049)
  toast(t("toast.online.stopped"));
}

// The credential the given source needs (#162). Discogs takes the personal
// token from settings; Beatport takes an OAuth access token the backend keeps
// fresh behind `beatport_token`; MusicBrainz takes none. An empty string means
// "no usable credential" — the caller decides whether that is worth a message,
// and a request sent without one fails with the provider's own auth error,
// which is what the user needs to read anyway.
async function providerToken(source) {
  if (source !== "beatport") return el("discogs-token").value.trim();
  try {
    return await invoke("beatport_token", {});
  } catch (e) {
    return "";
  }
}

async function runSearch(reset) {
  const source = el("online-source").value;
  const token = await providerToken(source);
  const query = el("discogs-query").value.trim();
  // `catno:AA 8815` searches the catalog number field (#978) where the source
  // has one; a source without one gets the bare value as text.
  const parts = splitCatnoQuery(query);
  const searchQuery = parts.catno
    ? CATNO_SOURCES.has(source)
      ? { album: null, catalog_number: parts.catno }
      : { album: parts.catno }
    : { album: parts.text };
  // Only Discogs needs a token; MusicBrainz is unauthenticated (#33).
  // Without a token, ask for it in place (#995) and search once it is saved.
  if (source === "discogs" && !token) {
    if (await askDiscogsToken()) return runSearch(reset);
    return;
  }
  if (source === "beatport" && !token) {
    toast(t("toast.online.needBeatport"), true);
    return;
  }
  // Remember the token locally so it's prefilled next time — the Discogs one
  // only: the Beatport token is an OAuth token the backend already stores, and
  // writing it into the Discogs token file would break the next Discogs search.
  if (source === "discogs" && token) invoke("save_discogs_token", { token }).catch(() => {});

  if (reset) {
    releaseSource = source;
    searchPerPage = Number(el("search-per-page").value) || 5;
    searchPage = 0;
    searchHasMore = false;
    releaseCandidates = [];
    releaseCache.clear();
    fitPairings.clear();
    fitPairingsFor = "";
    coverCache.clear();
    imageCache.clear();
    expandedIds.clear();
    searchGen++;
    autoMorePaused = false;
    scrolledSinceLoad = false;
  }
  const gen = searchGen;
  const page = searchPage + 1;
  loadingResults = true;
  updateLoadMoreUi();
  let ok = false;
  try {
    const searchFor = (query) =>
      invoke("provider_search", {
        source: releaseSource,
        token,
        query: { ...query, format: el("search-format").value || null, page, per_page: searchPerPage },
      });
    let hits = await searchFor(searchQuery);
    if (gen !== searchGen) return; // a newer search / Stop superseded this
    // A catalog number no hit carries is searched once more without its
    // spaces (#1000): a source that splits the field into words misses
    // `WARP CD 55` but finds `WARPCD55`. The box then shows what found it,
    // so further pages ask for the same.
    const compact = searchQuery.catalog_number ? compactCatno(searchQuery.catalog_number) : "";
    if (reset && compact && compact !== searchQuery.catalog_number && !hitsCarryCatno(hits, compact)) {
      const retry = await searchFor({ ...searchQuery, catalog_number: compact });
      if (gen !== searchGen) return;
      if (hitsCarryCatno(retry, compact)) {
        hits = retry;
        el("discogs-query").value = catnoQuery(compact);
        toast(t("toast.online.catnoCompact", { catno: searchQuery.catalog_number, compact }));
      }
    }
    searchPage = page;
    ok = true;
    // A full page back suggests there's more to fetch.
    searchHasMore = hits.length >= searchPerPage;
    // Append, skipping ids already shown in case pages overlap.
    const seen = new Set(releaseCandidates.map((c) => c.id));
    const added = hits.filter((c) => !seen.has(c.id));
    for (const c of added) c.foundAt = foundCount++;
    releaseCandidates.push(...added);
    renderReleaseList();
    prefetchReleaseCounts(added, gen); // count only the newly added page
  } catch (e) {
    toast(String(e), true);
    // A failed further page is not retried by scrolling: the button does it.
    if (!reset) autoMorePaused = true;
  } finally {
    if (gen === searchGen) {
      loadingResults = false;
      updateLoadMoreUi();
    }
  }
  return ok;
}

// Show/hide the Load more / Stop footer to match the current loading state.
function updateLoadMoreUi() {
  const busy = searchBusy();
  // The search button is one toggling slot (#111): magnifier ⇄ Stop square.
  const btn = el("discogs-search");
  btn.classList.toggle("busy", busy);
  btn.title = busy ? t("online.stopLoading") : t("online.search");
  btn.setAttribute("aria-label", btn.title);
  const wrap = el("release-more");
  if (!wrap) return;
  // Scrolling loads further pages (#812), a wheel over a list that fits too
  // (#814). A list that fits says so with a hint (#815); the button is for
  // where scrolling deliberately does not load, after Stop or a failed page.
  const button = !busy && searchHasMore && autoMorePaused;
  const scrollHint = !busy && searchHasMore && !autoMorePaused && !listOverflowsWithoutFooter();
  const loadingMore = loadingResults && searchPage > 0;
  el("load-more").hidden = !button;
  el("scroll-for-more").hidden = !scrollHint;
  el("loading-more").hidden = !loadingMore;
  wrap.hidden = releaseCandidates.length === 0 || (!button && !scrollHint && !loadingMore);
  if (!busy) maybeLoadMoreOnScroll();
}

async function loadSavedToken() {
  try {
    const token = await invoke("saved_discogs_token", {});
    if (token) el("discogs-token").value = token;
  } catch (e) {
    /* no saved token yet */
  }
  updateSettingsDot();
}


// Meta line "Country · Year · Format" from whatever fields the candidate carries.
function candidateMeta(c) {
  return [c.country, c.year, c.format].filter(Boolean).join(" · ");
}

// Fill what a search hit did not state from its fetched release, and redraw
// the card's meta line (#998): a Bandcamp hit has no year until its page is
// read. Only empty fields are filled, so a search that stated them keeps them.
function fillMetaFromRelease(c, release) {
  if (!release) return;
  let changed = false;
  for (const key of ["country", "year", "format"]) {
    if (!c[key] && release[key]) {
      c[key] = release[key];
      changed = true;
    }
  }
  if (!changed) return;
  const card = releaseList().querySelector(`[data-id="${cssEscape(c.id)}"]`);
  if (!card) return;
  const meta = candidateMeta(c);
  let line = card.querySelector(".release-meta");
  if (!line) {
    line = document.createElement("span");
    line.className = "release-meta";
    card.querySelector(".release-title")?.after(line);
  }
  line.textContent = meta;
}

function releaseList() {
  return el("release-list");
}

function cardEl(id) {
  return releaseList().querySelector(`.release-card[data-id="${cssEscape(id)}"]`);
}

function coverElOf(id) {
  return releaseList().querySelector(`[data-id="${cssEscape(id)}"] .release-cover`);
}

// The track/disc-count pill, whichever layout this release is shown in.
function countPillOf(id) {
  return releaseList().querySelector(`[data-id="${cssEscape(id)}"] .tk-count`);
}

// "N tracks", or "N tracks · M discs" once the release is fetched; a dash before.
function countLabel(id) {
  const release = releaseCache.get(id);
  if (!release) return t("online.tracksUnknown");
  const discs = discCount(release);
  const tracks = tn("unit.track", release.tracks.length);
  // Name the unit by medium (#341): a cassette set is "N cassettes", not discs.
  // Only physical media reach `discs > 1` (digital is guarded out in discCount),
  // and a vinyl record is a disc, so everything else stays `unit.disc`.
  const unit = mediaKind(release.format) === "cassette" ? "unit.cassette" : "unit.disc";
  return discs > 1 ? `${tracks} · ${tn(unit, discs)}` : tracks;
}

// Highest disc number across track positions ("2-1" -> disc 2); 1 if unmarked.
function discCount(release) {
  // `disc_total` is a real disc/record count only for physical media (CD, Vinyl,
  // Cassette): a multi-record vinyl set (a 2×LP) numbers its tracks by side
  // letter (A1, B2, C1, D3), so the record count can only come from there. For a
  // DIGITAL release Discogs states the FILE count in `disc_total` instead — a
  // 4-track "File, FLAC, EP" is 4, a hard-drive compilation thousands — so honour
  // it as discs only when the medium is physical (#337). The position-derived
  // count still covers a multi-disc CD numbered "1-…"/"2-…".
  let max = isPhysicalMedia(release.format) && release.disc_total > 1 ? release.disc_total : 1;
  for (const t of release.tracks) {
    const m = /^(\d+)-/.exec(t.position || "");
    if (m) max = Math.max(max, Number(m[1]));
  }
  return max;
}

// ---- media-type badge on the cover (#98, per the Design spec) ----
// The medium is inferred from the provider's `format` text by `mediaKind`
// (vinyl.js, #803).

// What is WRITTEN to the MEDIA tag (see mediaTagValue): data, so it stays as it is
// in every language. What the badge's tooltip says is `mediaTitle`.
const MEDIA_LABEL = { vinyl: "Vinyl", cd: "CD", cassette: "Cassette", digital: "Digital", generic: "" };

function mediaTitle(kind) {
  return kind === "cd" ? "CD" : t(`media.${kind}`);
}

// Whether the medium is a physical disc/record set, so a Discogs format quantity
// is a disc count rather than a file count (#337, #339): true for vinyl / CD /
// cassette, false for a digital "File" release (where the quantity is files).
function isPhysicalMedia(format) {
  const kind = mediaKind(format);
  return kind === "vinyl" || kind === "cd" || kind === "cassette";
}

// The value written to the MEDIA tag on import (#106): a clean normalized label,
// or the raw provider format string when the kind is unrecognised (so nothing is
// lost). Drives the vinyl side notation (%side% / Position column).
function mediaTagValue(format) {
  const label = MEDIA_LABEL[mediaKind(format)];
  return label || (format || "").trim() || null;
}

// The inline SVG glyphs (currentColor, CSP-safe) come from mediaglyphs.js, which
// holds the shipped hand-drawn set plus the icon families being trialled in the
// LAB. The chosen family is a display pref; an unknown value falls back to the
// shipped set.
function activeGlyphs() {
  return MEDIA_GLYPH_SETS[mediaGlyphSet()] || MEDIA_GLYPH_SETS.ours;
}

// The badge for a candidate. The media glyph is known up front (from `format`);
// the ×N disc count only appears once the release is fetched (disc count needs
// its tracklist), so re-render it via `updateMediaBadge` after the prefetch.
function mediaBadgeMarkup(c) {
  const kind = mediaKind(c.format);
  const release = releaseCache.get(c.id);
  const discs = release ? discCount(release) : 1;
  const n = discs > 1 ? `<span class="n">×${discs}</span>` : "";
  const label = MEDIA_LABEL[kind] && mediaTitle(kind);
  return `<span class="media-badge"${label ? ` title="${escapeHtml(label)}"` : ""}>${activeGlyphs()[kind]}${n}</span>`;
}

// Swap every visible card's glyph when the LAB glyph-set pref changes, without a
// full re-render — the pref is read fresh by mediaBadgeMarkup, so re-emitting the
// badges is enough.
document.addEventListener("tagrex:mediaglyphset", () => {
  for (const c of releaseCandidates) updateMediaBadge(c);
});

// Refresh the badge (its ×N) for one release after its tracklist is fetched.
function updateMediaBadge(c) {
  const badge = coverElOf(c.id)?.querySelector(".media-badge");
  if (badge) badge.outerHTML = mediaBadgeMarkup(c);
}

function renderReleaseList() {
  const list = releaseList();
  // The buttons about to be rebuilt carry their default label again (#191).
  armedByLength.clear();
  list.innerHTML = "";
  el("release-toolbar").hidden = releaseCandidates.length === 0;
  // The whole phrase, not just the number: "Found 1 entries" was the same
  // disagreement as the card counts (#167).
  el("release-found").textContent = t("online.found", {
    entries: tn("unit.entry", releaseCandidates.length),
  });
  el("discogs-empty").hidden = releaseCandidates.length > 0;
  if (releaseCandidates.length === 0) {
    // Named, so the static repaint of a language switch finds the right text.
    el("discogs-empty").dataset.i18n = "online.noReleases";
    el("discogs-empty").textContent = t("online.noReleases");
    return;
  }
  for (const c of releaseCandidates) {
    list.insertAdjacentHTML("beforeend", cardMarkup(c));
  }
  // Restore images (from cache) and any expanded tracklists after the re-render.
  for (const c of releaseCandidates) {
    applyImage(c);
    const card = cardEl(c.id);
    if (card && expandedIds.has(c.id) && releaseCache.has(c.id)) {
      card.setAttribute("aria-expanded", "true");
      card.querySelector(".release-caret").innerHTML = ico("caret-down");
      renderTracklist(card, releaseCache.get(c.id));
      card.querySelector(".release-tracklist").dataset.loaded = "1";
    }
  }
  paintAllFits();
  scheduleFitPairing();
  updateLoadMoreUi();
}

// ---- query presets (#97) ----
// Fill the search box from the current selection instead of only manual typing.
function baseNameNoExt(path) {
  const base = fileName(path);
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(0, dot) : base;
}

function folderNameOf(path) {
  const i = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  const dir = i >= 0 ? path.slice(0, i) : "";
  const j = Math.max(dir.lastIndexOf("/"), dir.lastIndexOf("\\"));
  return j >= 0 ? dir.slice(j + 1) : dir;
}

// The track a preset draws from: the first selected row, else the first loaded.
function presetSourceTrack() {
  const byPath = trackByPath();
  const first = selectedPaths()[0];
  return (first && byPath.get(first)) || tracks[0] || null;
}

// A name off the disk, made searchable (#158). Downloaded music is routinely
// filed with underscores for spaces, and a provider asked for
// `various_-_la_bush_-_music_from_the_temple_of_house` matches nothing — which
// reads as "this release isn't in the database" rather than "that isn't a query".
//
// Underscores only. A dot carries meaning in real titles (`Ltd.`, `Vol. 2`,
// `M.I.A.`), so rewriting those would break as many queries as it fixed;
// an underscore in a release title is essentially unheard of.
function searchableName(name) {
  return name.replace(/_/g, " ").replace(/\s+/g, " ").trim();
}

// The sources whose search takes a catalog number (#978): Discogs and
// MusicBrainz as a field of its own, Beatport as words of its text search.
const CATNO_SOURCES = new Set(["discogs", "musicbrainz", "beatport"]);

function queryFromPreset(kind) {
  const t = presetSourceTrack();
  if (!t) return "";
  switch (kind) {
    // The two path-derived presets normalise; the tag-derived ones below don't —
    // an underscore in a tag was put there on purpose, and cleaning tag values
    // up is what GENERATOR is for.
    // The artist and title of the folder name, without its catalog number,
    // year, media, format and group tags (#978).
    case "folder":
      return parseFolderName(folderNameOf(t.path)).text;
    // The folder's catalog number, for the sources that search one (#978).
    case "catno": {
      if (!CATNO_SOURCES.has(el("online-source").value)) return "";
      const { catno } = parseFolderName(folderNameOf(t.path));
      return catno ? catnoQuery(catno) : "";
    }
    case "filename":
      return searchableName(baseNameNoExt(t.path));
    case "album":
      return (t.tags.album || "").trim();
    case "artist-title":
      return [t.tags.artist, t.tags.title].filter(Boolean).join(" ").trim();
    default:
      return "";
  }
}

// The queries the current selection can build (#193). They hang off a caret on
// the field rather than off a dropdown beside it: a source is not a mode the box
// is in, it is one more query on offer — so each row shows the TEXT it would
// search for, with where it came from as a hint, and "manual" stops being a
// thing to choose (an empty field is already that).
// The catalog number comes first: it is the most precise key a source has.
const QUERY_SOURCES = [
  { kind: "catno", label: "online.srcCatno" },
  { kind: "folder", label: "online.srcFolder" },
  { kind: "filename", label: "online.srcFile" },
  { kind: "album", label: "field.album" },
  { kind: "artist-title", label: "online.srcArtistTitle" },
];

function closeQueryPresets() {
  el("query-preset-menu").hidden = true;
  // The caret shows its menu is open, the field tools' "on" state (#547).
  el("query-presets").setAttribute("aria-expanded", "false");
}

// What the menu offers: every source with something to say, and one row per
// distinct query — two sources that produce the same text (a folder named after
// the album) are one offer wearing both labels, not two identical rows.
function queryOffers() {
  const byText = new Map();
  for (const source of QUERY_SOURCES) {
    const text = queryFromPreset(source.kind);
    if (!text) continue;
    const seen = byText.get(text);
    if (seen) seen.labels.push(t(source.label));
    else byText.set(text, { text, labels: [t(source.label)] });
  }
  return [...byText.values()];
}

function toggleQueryPresets() {
  const menu = el("query-preset-menu");
  if (!menu.hidden) {
    closeQueryPresets();
    return;
  }
  menu.innerHTML = "";
  const offers = queryOffers();
  if (offers.length === 0) {
    const empty = document.createElement("div");
    empty.className = "col-menu-row muted query-empty";
    empty.textContent = t("online.pickTrackForQuery");
    menu.appendChild(empty);
  }
  for (const offer of offers) {
    const row = document.createElement("button");
    row.type = "button";
    row.className = "col-menu-row tk-menu-item query-row";
    row.innerHTML =
      `<span class="query-text">${escapeHtml(offer.text)}</span>` +
      `<span class="query-source">${escapeHtml(offer.labels.join(" · "))}</span>`;
    row.title = offer.text;
    row.addEventListener("click", () => {
      closeQueryPresets();
      el("discogs-query").value = offer.text;
      discogsSearch();
    });
    menu.appendChild(row);
  }
  menu.hidden = false;
  el("query-presets").setAttribute("aria-expanded", "true");
  // `floating` neutralizes .col-menu's own absolute placement so the inline
  // offsets from placeFloating are the ones that count (#160).
  menu.classList.add("floating");
  placeQueryPresets();
}

// Search for the selection (#855): the first query it offers, in the menu's
// order, or the empty box to type into when it offers none.
// A catalog number that finds nothing falls back to the next query (#978):
// the number may be written another way at the source, and the name still
// finds the release. Results that do not carry the number count as nothing
// (#1000): a source that matches words returns other releases of the label.
async function findOnline() {
  closeQueryPresets();
  const [offer, next] = queryOffers();
  if (!offer) {
    el("discogs-query").focus();
    return;
  }
  el("discogs-query").value = offer.text;
  const ok = await discogsSearch();
  const { catno } = splitCatnoQuery(offer.text);
  if (!ok || !next || !catno || hitsCarryCatno(releaseCandidates, catno)) return;
  toast(t("toast.online.catnoNone", { catno }));
  el("discogs-query").value = next.text;
  await discogsSearch();
}

// As wide as the query box it drops from (#408), the way the recent-folders
// list follows the path box (#407), not as wide as its longest suggestion.
function placeQueryPresets() {
  const box = el("query-box");
  placeFloating(el("query-preset-menu"), box, {
    align: "left",
    width: box.getBoundingClientRect().width,
  });
}
window.addEventListener("resize", () => {
  if (!el("query-preset-menu").hidden) placeQueryPresets();
});

// The catalogue-number + track-count match key as one segmented badge (#124):
// a single unified border wraps both, the catalogue segment accent-filled and
// the count segment neutral, split by a divider in the same border colour. The
// catalogue segment is omitted when the release has no catalogue number; the
// count segment keeps the `tk-count` class so prefetchReleaseCounts can fill it
// in once the release is fetched.
function releaseBadge(c) {
  // The catalogue segment doubles as a link to the release's provider page (#92);
  // the click is caught in the release-list handler, which reads the card's id.
  const catno = c.catalog_number
    ? `<span class="rb-catno" title="${escapeHtml(t("online.openRelease"))}">${escapeHtml(c.catalog_number)}</span>`
    : "";
  return `<span class="rel-badge">${catno}<span class="rb-count tk-count">${escapeHtml(countLabel(c.id))}</span></span>`;
}

// Open a candidate's provider release page (#92). Source is the committed search
// source (all shown candidates share it); the backend builds + validates the URL.
async function openReleasePage(id) {
  try {
    await invoke("open_release_page", { source: releaseSource, id });
  } catch (e) {
    toast(String(e), true);
  }
}

function cardMarkup(c) {
  // Four lines, top to bottom (#98): (1) the catalogue-no. + track-count match
  // key (one segmented badge, #124) and the fit chips after it (#990), (2) album
  // artist, (3) album title, (4) the rest (country · year · format). The cover
  // fills the header's full height, so it spans all four lines, and the chips
  // never add a fifth: every card in the list keeps the cover's height.
  const artist = c.artist ? `<span class="release-artist" title="${escapeHtml(c.artist)}">${escapeHtml(c.artist)}</span>` : "";
  const meta = candidateMeta(c);
  const metaLine = meta ? `<span class="release-meta">${escapeHtml(meta)}</span>` : "";
  return `
    <article class="release-card" data-id="${escapeHtml(c.id)}" aria-expanded="false">
      <div class="release-header-row" data-tip-beside>
        <button class="release-head" type="button">
          <span class="release-cover">${mediaBadgeMarkup(c)}</span>
          <span class="release-info">
            <span class="release-line1">${releaseBadge(c)}<span class="release-fit" hidden></span></span>
            ${artist}
            <span class="release-title" title="${escapeHtml(c.title)}">${escapeHtml(c.title)}</span>
            ${metaLine}
          </span>
          <span class="release-caret" aria-hidden="true">${ico("chevron-right")}</span>
        </button>
        <button class="release-import icon" type="button" data-act="import" title="${escapeHtml(t("online.importTitle"))}" aria-label="${escapeHtml(t("online.importTitle"))}"><svg class="ico"><use href="#i-import"/></svg></button>
      </div>
      <div class="release-tracklist"></div>
    </article>`;
}

// Put an image into a card's cover well without wiping the media badge (#98)
// that shares it, and say whether it is round label art (#397).
function setCoverImage(cover, src) {
  cover.querySelector("img")?.remove();
  // Built through the DOM: the data URI carries a server's MIME type (#603).
  const img = document.createElement("img");
  img.alt = "";
  img.src = src;
  cover.prepend(img);
  markRoundArt(cover, src);
}

// Round label art (#397): a record label drawn as a circle on a white square —
// a whole label's catalogue is often sleeved that way. In the framed square
// well the white corners read as a box the circle was forced into, so the well
// drops its frame and clips the image to the circle (style.css): the white is
// cut away rather than blended, which WKWebView won't do inside the card's
// button, and a clip works the same in both themes.
//
// Told apart from an ordinary cover by sampling a small copy of the image: all
// four corners near-white, and the middle of all four edges NOT — the circle
// reaches (almost) to the edges, a square cover on a white background doesn't.
// How far in it starts is measured too, so the clip lands on the circle's own
// edge and leaves no white rim. The image is a data URI fetched by the backend,
// so reading its pixels is never cross-origin.
const roundArtCache = new Map(); // src -> inset fraction, or null when not round

function markRoundArt(cover, src) {
  const apply = (inset) => {
    cover.classList.toggle("round-art", inset != null);
    if (inset != null) cover.style.setProperty("--art-inset", `${(inset * 100).toFixed(2)}%`);
    else cover.style.removeProperty("--art-inset");
  };
  if (roundArtCache.has(src)) {
    apply(roundArtCache.get(src));
    return;
  }
  apply(null);
  const img = new Image();
  img.onload = () => {
    const inset = roundArtInset(img);
    roundArtCache.set(src, inset);
    // The well may hold a newer image by now (the full cover replacing the
    // thumbnail); only the one that was measured gets the verdict.
    if (cover.querySelector("img")?.getAttribute("src") === src) apply(inset);
  };
  img.src = src;
}

// How far in from the image's edge its circle starts, as a fraction of the
// width — or null when the image is not a circle on white.
function roundArtInset(img) {
  const n = 100;
  if (!img.naturalWidth || Math.abs(img.naturalWidth - img.naturalHeight) > 2) return null;
  const canvas = document.createElement("canvas");
  canvas.width = n;
  canvas.height = n;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return null;
  ctx.drawImage(img, 0, 0, n, n);
  const { data } = ctx.getImageData(0, 0, n, n);
  const white = (x, y) => {
    const i = (y * n + x) * 4;
    const [r, g, b] = [data[i], data[i + 1], data[i + 2]];
    return Math.min(r, g, b) >= 232 && Math.max(r, g, b) - Math.min(r, g, b) <= 12;
  };
  const last = n - 1;
  const mid = n >> 1;
  const corners = [
    [0, 0], [3, 3], [last, 0], [last - 3, 3],
    [0, last], [3, last - 3], [last, last], [last - 3, last - 3],
  ];
  if (!corners.every(([x, y]) => white(x, y))) return null;
  // Walk in from the middle of each edge to the first non-white pixel. A
  // circle is there within a few percent on all four sides; anything further
  // in is a square cover with a white border, not a label.
  const steps = [
    (k) => white(k, mid), (k) => white(last - k, mid),
    (k) => white(mid, k), (k) => white(mid, last - k),
  ];
  const maxInset = 8;
  let inset = maxInset;
  for (const isWhite of steps) {
    let k = 0;
    while (k <= maxInset && isWhite(k)) k += 1;
    if (k > maxInset) return null;
    inset = Math.min(inset, k);
  }
  return inset / n;
}

// Sources whose search hits cannot say whether a release has cover art (#748).
// Their thumbnail URL is only where the art would be, so a card loads it once
// the release lookup (the count sweep runs one per card) confirms a front cover;
// a release without art then costs no request that could only answer 404.
const THUMB_AFTER_LOOKUP = new Set(["musicbrainz"]);

// Show the release's cover thumbnail, fetching + caching it once. Cached data
// URIs are reused, so a re-render never re-hits Discogs.
async function applyImage(c) {
  const kind = "thumb";
  const url = c.thumb_url || c.cover_url;
  if (!url) return;
  const cached = imageCache.get(c.id) || {};
  let dataUri = cached[kind];
  if (!dataUri && THUMB_AFTER_LOOKUP.has(releaseSource)) {
    const release = releaseCache.get(c.id);
    if (!release || !release.cover_image_url) return;
  }
  if (!dataUri) {
    const token = await providerToken(releaseSource);
    try {
      const img = await invoke("provider_fetch_image", { source: releaseSource, token, url });
      dataUri = `data:${img.mime};base64,${img.data_base64}`;
      cached[kind] = dataUri;
      imageCache.set(c.id, cached);
    } catch (e) {
      return; // leave the striped placeholder
    }
    // A thumbnail that arrives after the card was expanded must not cover up
    // the full-size image that came in first (#748 loads thumbnails later).
    if (coverCache.has(c.id)) return;
  }
  const cover = coverElOf(c.id);
  if (cover) setCoverImage(cover, dataUri);
}

// Fetch each release once, in the background, to fill the track/disc count on
// every card up front. A small pool fetches several at a time (the commands are
// async/off-main-thread) so counts appear quickly without bursting past Discogs'
// 60/min limit. Cached, so expanding a card and toggling layout are then instant.
const PREFETCH_CONCURRENCY = 4;

// A rate limit (HTTP 429) pauses every worker of the sweep for as long as the
// provider asks, then the release it hit is tried again. The backend only reports
// the limit, it does not wait; the sweep used to skip to the next release at once,
// so the rest of the page went out straight into the limit and kept it in force.
// At least a second, so a stated wait of 0 is not a burst, and at most two
// minutes, so a page left open does not sit dark for an hour.
const PREFETCH_MIN_PAUSE_MS = 1000;
const PREFETCH_MAX_PAUSE_MS = 120_000;
// A server that is down answers everything this way too (MusicBrainz and Soundeo
// report a 503 as a rate limit). This many limits with nothing fetched between
// them ends the sweep, three rounds of all the workers, and the cards keep their
// dash; expanding a card still fetches it.
const PREFETCH_MAX_LIMITS_IN_A_ROW = 12;

// The wait a rate-limit error asks for, in ms, or null for any other error.
function rateLimitPauseMs(e) {
  const failure = e && e.failure && e.failure.message;
  if (!failure || failure.code !== "error.provider.rateLimited") return null;
  const seconds = Number(failure.args && failure.args.seconds);
  const ms = Number.isFinite(seconds) ? seconds * 1000 : PREFETCH_MAX_PAUSE_MS;
  return Math.min(Math.max(ms, PREFETCH_MIN_PAUSE_MS), PREFETCH_MAX_PAUSE_MS);
}

async function prefetchReleaseCounts(items, gen) {
  const token = await providerToken(releaseSource);
  const queue = (items || releaseCandidates).filter((c) => !releaseCache.has(c.id));
  if (queue.length === 0) return;
  // The sweep is interruptible background work — show Stop while it runs (#108).
  prefetching = true;
  updateLoadMoreUi();
  // When the sweep may send its next request: later than now while a rate limit holds.
  let resumeAt = 0;
  let limitsInARow = 0;
  async function worker() {
    while (queue.length) {
      // A newer search, or Stop (#96), bumps the generation → bail.
      if (gen !== undefined && gen !== searchGen) return;
      // Wait out a rate limit, then look at the generation again.
      const wait = resumeAt - Date.now();
      if (wait > 0) {
        await new Promise((resolve) => setTimeout(resolve, wait));
        continue;
      }
      const c = queue.shift();
      if (!c || releaseCache.has(c.id)) continue;
      try {
        releaseCache.set(c.id, await invoke("provider_fetch_release", { source: releaseSource, token, releaseId: c.id }));
        const pill = countPillOf(c.id);
        if (pill) pill.textContent = countLabel(c.id);
        updateMediaBadge(c); // fill the badge's ×N now that disc count is known
        applyImage(c); // a thumbnail that waited for this lookup (#748)
        fillMetaFromRelease(c, releaseCache.get(c.id)); // a year the search lacked (#998)
        paintFit(c); // the tracklist is here: the chips that need it (#990)
        scheduleFitPairing();
        limitsInARow = 0;
      } catch (e) {
        // A rate limit pauses the sweep and retries this release after it.
        const pause = rateLimitPauseMs(e);
        if (pause !== null) {
          limitsInARow += 1;
          if (limitsInARow >= PREFETCH_MAX_LIMITS_IN_A_ROW) {
            queue.length = 0;
            return;
          }
          queue.unshift(c);
          resumeAt = Math.max(resumeAt, Date.now() + pause);
        }
        /* anything else: skip this one; the card just keeps its dash */
      }
    }
  }
  await Promise.all(Array.from({ length: PREFETCH_CONCURRENCY }, worker));
  // Only the sweep for the current generation owns the flag (Stop / a newer
  // search may have moved on already).
  if (gen === undefined || gen === searchGen) {
    prefetching = false;
    updateLoadMoreUi();
    scheduleFitPairing(); // everything is loaded: the cards can take their order (#1049)
  }
}

// CSS.escape isn't guaranteed in every webview; ids are numeric strings anyway.
function cssEscape(s) {
  return String(s).replace(/["\\]/g, "\\$&");
}

// Expand/collapse a card; on first expand, fetch the release + render its
// tracklist and pull the full cover for embedding.
async function toggleCard(card) {
  const id = card.dataset.id;
  const expanded = card.getAttribute("aria-expanded") === "true";
  card.setAttribute("aria-expanded", expanded ? "false" : "true");
  card.querySelector(".release-caret").innerHTML = ico(expanded ? "chevron-right" : "caret-down");
  if (expanded) {
    expandedIds.delete(id);
    sortIfWaiting();
    return;
  }
  expandedIds.add(id);
  const body = card.querySelector(".release-tracklist");
  if (body.dataset.loaded === "1") {
    // Drawn for wherever the list stood when it was last open. A card closed
    // while its release was loading had no rows to measure its width from.
    renderWindow(card, true);
    fixTrackColumnWidth(card);
    return;
  }
  // Skeleton while the release fetch is in flight (inert stripe motif).
  body.innerHTML = `<div style="padding: 8px 10px">
      <div class="skeleton-line w-80"></div>
      <div class="skeleton-line w-60"></div>
      <div class="skeleton-line w-40"></div>
    </div>`;
  const token = await providerToken(releaseSource);
  try {
    let release = releaseCache.get(id);
    if (!release) {
      release = await invoke("provider_fetch_release", { source: releaseSource, token, releaseId: id });
      releaseCache.set(id, release);
    }
    renderTracklist(card, release);
    body.dataset.loaded = "1";
    const tkPill = countPillOf(id); if (tkPill) tkPill.textContent = countLabel(id);
    const candidate = releaseCandidates.find((c) => c.id === id);
    if (candidate) {
      fillMetaFromRelease(candidate, release); // a year the search lacked (#998)
      paintFit(candidate);
    }
    scheduleFitPairing();
    loadFullCover(id, release.cover_image_url, card);
  } catch (e) {
    body.innerHTML = "";
    body.dataset.loaded = "";
    expandedIds.delete(id);
    toast(String(e), true);
  }
}

// ---- length match against the selection (#188) ----
// A release card says what each track should run to; the table already knows
// what the selected files really run to. The difference between the two is what
// tells a CD rip filed under a vinyl catalogue number from the vinyl itself —
// and it has to be readable BEFORE an import, because after one the wrong
// lengths are already written as tags.
//
// Both sides are in memory (the release carries its durations, every row of the
// table carries the file's), so this is arithmetic, not I/O, and it can follow
// the selection as it changes.

// Within this many seconds two lengths are the same recording; up to `NEAR` a
// plausible other master or fade-out; past that a different recording. Nothing
// is paired at all beyond `PAIR_LIMIT` — a number that far out invites reading
// meaning into a coincidence.
const MATCH_SECS = 2;
const NEAR_SECS = 10;
const PAIR_LIMIT_SECS = 120;

// Pair each release track with the selected file closest to it in length, one
// file to one track, closest pairs claimed first. Deliberately NOT the import's
// positional pairing: three files of a five-track release line up against
// tracks 1-3 there, which is exactly the case this is meant to see through.
// Returns the map track index -> { delta (file minus track), path, secs }, and
// how many selected files could take part at all — an empty map means "nothing
// to compare" or "nothing close enough", and the tally says different things
// about the two.
//
// `offset` (#772) is a difference every file shares with the release, taken off
// a file's length before pairing; the deltas reported stay the real ones.
function durationPairs(release, offset = 0) {
  const files = [];
  for (const path of selectedPaths()) {
    const t = trackAt(path);
    if (t && t.duration_secs) files.push({ path, secs: t.duration_secs - offset, real: t.duration_secs });
  }
  const byTrack = new Map();
  if (files.length === 0) return { pairs: byTrack, files: 0 };
  const whole = release.tracks.every((t) => !t.duration_secs || Number.isInteger(t.duration_secs))
    && files.every((f) => Number.isInteger(f.secs));
  const pairing = whole ? pairByClosestLength(release.tracks, files) : pairByClosestLengthSorted(release.tracks, files);
  for (const [i, j] of pairing) {
    byTrack.set(i, {
      delta: files[j].real - release.tracks[i].duration_secs,
      path: files[j].path,
      secs: files[j].real,
    });
  }
  return { pairs: byTrack, files: files.length };
}

// Each track with a length takes the free file closest to it in length, within
// PAIR_LIMIT_SECS: the closest pairs of all are settled first, a tie goes to the
// earlier track, then to the earlier file. Returns track index -> file index.
//
// Built by listing every track-file pair and sorting them, this ran on each change
// of the selection: with a release of 3,353 tracks open and 1,000 files selected
// that was 2 million pairs and a second's freeze per click. Lengths are whole
// seconds, so the same settling walks the distance up from 0 instead, taking for
// each open track the earliest free file of a length that far off; the files of
// one length are taken in order, so the earliest free one is always the next.
function pairByClosestLength(tracks, files) {
  const byLength = new Map(); // length -> { indices of the files of that length, the next free one }
  files.forEach((f, j) => {
    let bucket = byLength.get(f.secs);
    if (!bucket) byLength.set(f.secs, (bucket = { files: [], next: 0 }));
    bucket.files.push(j);
  });
  const free = (secs) => {
    const bucket = byLength.get(secs);
    return bucket && bucket.next < bucket.files.length ? bucket : null;
  };
  const pairing = new Map();
  let open = [];
  tracks.forEach((t, i) => {
    if (t.duration_secs) open.push(i);
  });
  for (let distance = 0; distance <= PAIR_LIMIT_SECS && open.length; distance++) {
    const still = [];
    for (const i of open) {
      const secs = tracks[i].duration_secs;
      const shorter = free(secs - distance);
      const longer = distance > 0 ? free(secs + distance) : null;
      let bucket = shorter;
      if (longer && (!bucket || longer.files[longer.next] < bucket.files[bucket.next])) bucket = longer;
      if (bucket) pairing.set(i, bucket.files[bucket.next++]);
      else still.push(i);
    }
    open = still;
  }
  return pairing;
}

// The same pairing by listing and sorting every pair: what a length that is not
// a whole number of seconds needs, which the backend does not send today.
function pairByClosestLengthSorted(tracks, files) {
  const pairs = [];
  tracks.forEach((t, i) => {
    if (!t.duration_secs) return;
    files.forEach((f, j) => {
      const delta = f.secs - t.duration_secs;
      if (Math.abs(delta) <= PAIR_LIMIT_SECS) pairs.push({ i, j, delta });
    });
  });
  pairs.sort((a, b) => Math.abs(a.delta) - Math.abs(b.delta));
  const pairing = new Map();
  const takenFiles = new Set();
  for (const p of pairs) {
    if (pairing.has(p.i) || takenFiles.has(p.j)) continue;
    pairing.set(p.i, p.j);
    takenFiles.add(p.j);
  }
  return pairing;
}

// A difference shared by every pair is the files' own, not evidence against
// the pairing (#772): another master, or silence trimmed from every track. It
// counts when at least two pairs agree on it within OFFSET_SPREAD_SECS, and no
// further out than OFFSET_LIMIT_SECS, where it would be another edit rather
// than the same recording. Returns the offset in seconds, 0 when there is none.
const OFFSET_SPREAD_SECS = 4;
const OFFSET_LIMIT_SECS = 30;

function commonOffset(pairs) {
  const deltas = [...pairs.values()].map((pair) => pair.delta).sort((a, b) => a - b);
  if (deltas.length < 2) return 0;
  if (deltas[deltas.length - 1] - deltas[0] > OFFSET_SPREAD_SECS) return 0;
  const middle = deltas.length >> 1;
  const median =
    deltas.length % 2 ? deltas[middle] : Math.round((deltas[middle - 1] + deltas[middle]) / 2);
  return Math.abs(median) > MATCH_SECS && Math.abs(median) <= OFFSET_LIMIT_SECS ? median : 0;
}

function deltaBand(delta) {
  const d = Math.abs(delta);
  if (d <= MATCH_SECS) return "match";
  if (d <= NEAR_SECS) return "near";
  return "off";
}

// "+2s" / "-1:14" — seconds while they read as seconds, m:ss beyond a minute.
function deltaLabel(delta) {
  const d = Math.abs(delta);
  const sign = delta > 0 ? "+" : delta < 0 ? "-" : "";
  return `${sign}${d < 60 ? t("unit.secondsShort", { n: d }) : fmtTime(d)}`;
}

// The duration cell of one track row: the release's own time, plus the
// difference to the file paired with it when there is one.
function durationCell(track, pair) {
  const base = track.duration_secs ? fmtTime(track.duration_secs) : "—";
  if (!pair) return base;
  const title = t("online.runs", { file: fileName(pair.path), time: fmtTime(pair.secs) });
  const band = deltaBand(pair.delta);
  return `${base}<span class="tk-delta ${band}" title="${escapeHtml(title)}">${deltaGlyph(band)}${deltaLabel(
    pair.delta,
  )}</span>`;
}

// A shape for the two outer bands (#782), so a match and an off value differ by
// more than green and red, which a red-green colour-vision deficiency folds into
// one colour. Near is the in-between band and keeps no glyph.
function deltaGlyph(band) {
  if (band === "match") return ico("check");
  if (band === "off") return ico("close");
  return "";
}

// Re-derive the pairing for one rendered tracklist and write it into the rows.
// Rows are rendered in `release.tracks` order, so the index is the row.
function applyDurationDeltas(card, release) {
  const { pairs, files } = durationPairs(release);
  // The pairing is kept with the tracklist, not in the rows: only the rows in
  // view are drawn, and the ones drawn later must show it too.
  const state = tracklistState.get(card);
  if (state) {
    state.pairs = pairs;
    renderWindow(card, true);
  }
  const fit = card.querySelector(".tk-fit");
  if (!fit) return;
  // The tally answers the question the rows only imply — is this the edition? —
  // and says nothing at all when there was nothing to compare, rather than
  // reporting a miss the user never asked for.
  const stated = release.tracks.filter((t) => t.duration_secs).length;
  const hits = [...pairs.values()].filter((p) => deltaBand(p.delta) === "match").length;
  const comparable = files > 0 && stated > 0;
  fit.textContent = !comparable
    ? ""
    : hits
      ? t("online.lengthsMatch", { hits, stated })
      : t("online.noLengthsMatch");
  fit.classList.toggle("hit", comparable && hits > 0);
  fit.classList.toggle("miss", comparable && hits === 0);
}

// Follow the selection: the deltas are about the files the user has picked, so
// they go stale the moment that changes (app.js calls this from paintSelection).
function refreshReleaseMatches() {
  // The second press answers about the selection it was armed for (#191); a
  // different selection is a different question.
  if (armedByLength.size && selectionSignature() !== armedSelection) disarmLengthMatch();
  for (const id of expandedIds) {
    const card = cardEl(id);
    const release = releaseCache.get(id);
    // A pairing is about the files it was made for (pairing.rs).
    const state = card && tracklistState.get(card);
    if (state?.match && state.match.selection !== selectionSignature()) dropEngineMatch(card);
    if (card && release && card.querySelector(".release-tracklist")?.dataset.loaded === "1") {
      applyDurationDeltas(card, release);
    }
  }
  // Every card's chips are about the selection too, open or not (#990).
  paintAllFits();
  scheduleFitPairing();
}

// ---- why a card fits the selection (#990) ----
// Each card says, as chips, what agrees with the selected files and what does
// not: the folder's catalog number and year, the file count, and once the
// release is loaded the pairing engine's titles, the lengths and the pairs it
// cannot settle (releasefit.js decides the chips). The cards already load
// every release in the background for the track count, so the chips cost no
// provider request; the engine runs locally, one card at a time.

// Past this many selected files the lengths and the engine are skipped: a
// release is not compared with a whole library, and the chips must follow the
// selection as it changes.
const FIT_MAX_FILES = 200;
// A release this long (a USB "edition" of thousands of tracks) is not paired
// on every selection change.
const FIT_MAX_TRACKS = 400;
// The engine's counts per release, for the selection they were made for.
const fitPairings = new Map(); // release id -> { titled, isrc, waits }
let fitPairingsFor = "";
let fitTimer = 0;
let fitRunning = false;
let fitAgain = false;

// What the chips compare against: the selected files, and the catalog number
// and year of the folder the query presets read (the first selected file's),
// the year falling back to the one every selected file states.
function fitContext() {
  const paths = selectedPaths();
  const source = presetSourceTrack();
  const folder = source ? parseFolderName(folderNameOf(source.path)) : { catno: null, year: null };
  const year =
    folder.year || (paths.length > 0 && paths.length <= FIT_MAX_FILES
      ? sharedYear(paths.map((path) => trackAt(path)?.tags.year))
      : null);
  return { paths, catno: folder.catno, year };
}

// How many selected files run as long as a track (within MATCH_SECS), out of
// how many could: the same pairing the tracklist's tally uses.
function lengthFit(release) {
  const stated = release.tracks.filter((t) => t.duration_secs).length;
  if (stated === 0) return { hits: 0, total: 0 };
  const { pairs, files } = durationPairs(release);
  if (files === 0) return { hits: 0, total: 0 };
  const hits = [...pairs.values()].filter((p) => deltaBand(p.delta) === "match").length;
  return { hits, total: Math.min(files, stated) };
}

const FIT_ICONS = { hit: "check", miss: "close" };

function fitText(chip) {
  switch (chip.kind) {
    case "catno":
      return t("online.fit.catno");
    case "year":
      return t("online.fit.year");
    case "files":
      return t("online.fit.files", { n: chip.n, of: chip.of });
    case "titles":
      return t("online.fit.titles", { n: chip.n, of: chip.of });
    case "lengths":
      return t("online.fit.lengths", { n: chip.n, of: chip.of });
    case "isrc":
      return t("online.fit.isrc", { n: chip.n });
    case "waits":
      return t("online.fit.waits", { n: chip.n });
    default:
      return "";
  }
}

function fitTitle(chip, ctx, releaseCatnos) {
  switch (chip.kind) {
    case "catno":
      return chip.state === "hit"
        ? t("online.fit.catnoHit", { catno: ctx.catno })
        : t("online.fit.catnoMiss", { catno: ctx.catno, release: releaseCatnos.join(", ") });
    case "year":
      return chip.state === "hit"
        ? t("online.fit.yearHit", { year: chip.year })
        : t("online.fit.yearMiss", { year: chip.year, want: chip.want });
    case "files":
      return t("online.fit.filesTitle", {
        files: tn("unit.file", chip.n),
        tracks: tn("unit.releaseTrack", chip.of),
      });
    case "titles":
      return t("online.fit.titlesTitle");
    case "lengths":
      return t("online.fit.lengthsTitle");
    case "isrc":
      return t("online.fit.isrcTitle");
    case "waits":
      return t("online.fit.waitsTitle");
    default:
      return "";
  }
}

// What is known about how a release fits the selection, and its catalog numbers.
function fitFacts(c, ctx) {
  const release = releaseCache.get(c.id);
  const releaseCatnos = [c.catalog_number, ...(release?.labels || []).map((label) => label.catalog_number)].filter(
    Boolean,
  );
  const facts = {
    folderCatno: ctx.catno,
    releaseCatnos,
    wantYear: ctx.year,
    releaseYear: release?.year ?? c.year,
  };
  if (release && ctx.paths.length > 0) {
    facts.files = ctx.paths.length;
    facts.tracks = release.tracks.length;
    if (ctx.paths.length <= FIT_MAX_FILES) {
      const lengths = lengthFit(release);
      facts.lengthHits = lengths.hits;
      facts.lengthTotal = lengths.total;
      if (fitPairingsFor === selectionSignature()) Object.assign(facts, fitPairings.get(c.id) || {});
    }
  }
  return { facts, releaseCatnos };
}

function paintFit(c, ctx = fitContext()) {
  const line = cardEl(c.id)?.querySelector(".release-fit");
  if (!line) return;
  // Chips switched off in Settings: the card shows only what the release says.
  if (!fitChipsEnabled()) {
    line.innerHTML = "";
    line.hidden = true;
    paintCountFit(c.id, null);
    return;
  }
  const { facts, releaseCatnos } = fitFacts(c, ctx);
  const hidden = new Set(fitChipsHidden());
  const chips = fitChips(facts).filter((chip) => !hidden.has(chip.kind));
  const shown = [...new Set(releaseCatnos)];
  // The file count joins the track count in the badge: the two numbers say one
  // thing, and a chip of its own repeated the badge right beside it.
  const files = chips.find((chip) => chip.kind === "files");
  paintCountFit(c.id, files, ctx, shown);
  // The pairs that wait come first: of all the chips they are the one that
  // asks for something, so they are the last to fold into the overflow.
  const rest = chips.filter((chip) => chip.kind !== "files");
  rest.sort((a, b) => (b.kind === "waits") - (a.kind === "waits"));
  line.innerHTML = rest
    .map((chip) => {
      const icon = chip.kind === "waits" ? ico("alert") : FIT_ICONS[chip.state] ? ico(FIT_ICONS[chip.state]) : "";
      return `<span class="fit-chip ${chip.state}" data-kind="${chip.kind}" title="${escapeHtml(fitTitle(chip, ctx, shown))}">${icon}${escapeHtml(fitText(chip))}</span>`;
    })
    .join("");
  line.hidden = rest.length === 0;
  foldFitLine(line);
}

// The badge's count segment, with the selected file count in front of the
// track count when the files chip is on ("1/4 tracks"), coloured like a chip.
function paintCountFit(id, chip, ctx, releaseCatnos) {
  const pill = countPillOf(id);
  if (!pill) return;
  pill.classList.remove("hit", "miss", "part");
  if (!chip) {
    pill.textContent = countLabel(id);
    pill.removeAttribute("title");
    return;
  }
  pill.classList.add(chip.state);
  const icon = FIT_ICONS[chip.state] ? ico(FIT_ICONS[chip.state]) : "";
  pill.innerHTML = `${icon}${escapeHtml(`${chip.n}/${countLabel(id)}`)}`;
  pill.title = fitTitle(chip, ctx, releaseCatnos);
}

// Keep the chips on the badge's line: the ones that do not fit fold, from the
// end, into a "+N" chip that names them on hover. A chip is never cut in half.
function foldFitLine(line) {
  line.querySelector(".fit-more")?.remove();
  const chips = [...line.querySelectorAll(".fit-chip")];
  for (const chip of chips) chip.hidden = false;
  // Not laid out (the panel is closed): the resize observer folds it later.
  // A line squeezed to no width by a long badge is laid out, and folds.
  if (line.hidden || line.getClientRects().length === 0 || line.scrollWidth <= line.clientWidth) return;
  const more = document.createElement("span");
  more.className = "fit-chip fit-more";
  line.appendChild(more);
  let folded = 0;
  while (folded < chips.length) {
    chips[chips.length - 1 - folded].hidden = true;
    folded++;
    more.textContent = `+${folded}`;
    if (line.scrollWidth <= line.clientWidth) break;
  }
  more.title = chips
    .filter((chip) => chip.hidden)
    .map(foldedChipLine)
    .join("\n");
}

// One folded chip as a line of the "+N" tooltip. The colour is gone once a
// chip folds, so the line carries the chip's mark and its own explanation:
// "Year" alone would not say whether the year agrees.
const FOLD_MARKS = { hit: "\u2713 ", miss: "\u2715 " };
function foldedChipLine(chip) {
  const state = ["hit", "miss"].find((s) => chip.classList.contains(s));
  const mark = chip.dataset.kind === "waits" ? "! " : FOLD_MARKS[state] || "";
  const why = chip.title ? `: ${chip.title}` : "";
  return `${mark}${chip.textContent}${why}`;
}

// The cards change width with the panel: fold their chips again. Only a new
// width matters; the list grows taller with every card.
let fitFoldWidth = 0;
const fitFoldObserver = new ResizeObserver(() => {
  const width = releaseList().clientWidth;
  if (width === fitFoldWidth) return;
  fitFoldWidth = width;
  for (const line of releaseList().querySelectorAll(".release-fit")) foldFitLine(line);
});
fitFoldObserver.observe(releaseList());

// Settings switched chips on or off.
document.addEventListener("tagrex:fit-chips", () => {
  paintAllFits();
  scheduleFitPairing();
});

function paintAllFits() {
  if (releaseCandidates.length === 0) return;
  const ctx = fitContext();
  for (const c of releaseCandidates) paintFit(c, ctx);
}

// Run the engine for the loaded cards soon: a burst of selection changes or
// background loads becomes one run.
function scheduleFitPairing() {
  clearTimeout(fitTimer);
  if (!fitChipsEnabled() && releaseSort !== "fit") return; // nothing would show what it finds
  fitTimer = setTimeout(runFitPairing, 250);
}

// One card at a time, so the engine never queues ahead of what the user does.
// Each pass takes the next loaded card without counts for the current
// selection; a selection that changed during a call drops that call's answer.
async function runFitPairing() {
  if (fitRunning) {
    fitAgain = true;
    return;
  }
  fitRunning = true;
  try {
    for (;;) {
      fitAgain = false;
      const paths = selectedPaths();
      if (paths.length === 0 || paths.length > FIT_MAX_FILES) break;
      const signature = selectionSignature();
      if (fitPairingsFor !== signature) {
        fitPairings.clear();
        fitPairingsFor = signature;
      }
      const next = releaseCandidates.find((c) => {
        const release = releaseCache.get(c.id);
        return release && release.tracks.length > 0 && release.tracks.length <= FIT_MAX_TRACKS && !fitPairings.has(c.id);
      });
      if (!next) break;
      let counts;
      try {
        const pairing = await invoke("pair_release", { paths, tracks: releaseTrackRefs(releaseCache.get(next.id)) });
        counts = pairingCounts(pairing.pairs);
      } catch {
        counts = {}; // the card goes without the engine's chips
      }
      if (fitPairingsFor !== signature || selectionSignature() !== signature) continue;
      fitPairings.set(next.id, counts);
      paintFit(next);
    }
  } finally {
    fitRunning = false;
  }
  if (fitAgain) runFitPairing();
  else sortReleaseCards();
}

// ---- the order of the cards (#1049) ----
// Whether the user is working in the list: a card is open, or the pointer or
// the keyboard focus is in it. A card must not move away from under them.
function releaseListInUse() {
  const scroll = releaseList().parentElement;
  // A click leaves the focus on what it pressed; only a keyboard's focus counts.
  return expandedIds.size > 0 || scroll.matches(":hover") || !!scroll.querySelector(":focus-visible");
}

// Put the cards in the chosen order. On its own it waits for the background
// loads and for the list to be free; `now` is the user asking for the order.
let sortWaits = false;
function sortReleaseCards(now = false) {
  if (releaseCandidates.length < 2 || (releaseSort !== "fit" && !now)) return;
  if (!now && (loadingResults || prefetching)) return; // their end comes back here
  sortWaits = !now && releaseListInUse();
  if (sortWaits) return;
  const ctx = fitContext();
  const score = new Map(
    releaseCandidates.map((c) => [c, releaseSort === "fit" ? fitScore(fitFacts(c, ctx).facts) : 0]),
  );
  const order = [...releaseCandidates].sort((a, b) => score.get(b) - score.get(a) || a.foundAt - b.foundAt);
  if (order.every((c, i) => c === releaseCandidates[i])) return;
  releaseCandidates = order;
  // The cards move as they are, so an open tracklist keeps its ticks and pairs.
  releaseList().append(...order.map((c) => cardEl(c.id)).filter(Boolean));
  scheduleTracklistWindows();
}

// The list is free again: do the move that waited for it.
function sortIfWaiting() {
  if (sortWaits) sortReleaseCards();
}
releaseList().parentElement.addEventListener("pointerleave", sortIfWaiting);
// The new focus is known only after the event.
releaseList().parentElement.addEventListener("focusout", () => setTimeout(sortIfWaiting, 0));

// ---- the drawn window of a tracklist ----
// A release can list thousands of tracks (USB "editions" of 1,017 and 3,353),
// and every row carries two sticky cells, the number and the duration. Drawn
// whole, that was about 7,000 composited layers and 34,000 nodes, and the list
// scrolled at 15 fps. Only the rows in and near view are in the DOM; a spacer
// row of the exact height stands for the rows above and another for those
// below. The ticks and the length pairs live in the state below, not in the
// rows, so they hold for the rows not drawn.
const tracklistState = new WeakMap(); // card element -> { release, rows, checked, pairs, ... }
const WINDOW_MARGIN_PX = 1000; // drawn beyond each edge of the view
const WINDOW_CHUNK = 32; // the window moves this many rows at a time

// The tooltip of a track row whose pair waits. Outside trackRowHtml, where
// `t` names the track rather than the translation.
function waitRowTitle() {
  return t("pair.rowTitle");
}

function trackRowHtml(state, i, even = false) {
  const { release } = state;
  const t = release.tracks[i];
  // Show the per-track artist only when it differs from the album artist —
  // otherwise it's noise on every row; it truncates before the title.
  const differs = t.artist && t.artist !== release.artist;
  const artistEl = differs ? `<span class="tk-a">${escapeHtml(t.artist)}</span>` : "";
  // A pair that waits for the user (pairing.rs) is marked, and a click on it
  // shows it in the wait bar above the list.
  const waits = state.waits.has(i);
  const waitCls = waits ? ` tk-wait${state.focus === i ? " focus" : ""}` : "";
  const waitAttr = waits ? ` data-wait="${i}" title="${escapeHtml(waitRowTitle())}"` : "";
  return `<tr class="tk-row${even ? " even" : ""}${waitCls}">
    <td class="tk-lead"><span class="tk-lead-inner"><input type="checkbox"${state.checked[i] ? " checked" : ""} data-i="${i}" /><span class="tk-num">${escapeHtml(t.position)}</span></span></td>
    <td class="tk-track"${waitAttr}><span class="tk-track-inner"><span class="tk-t" title="${escapeHtml(t.title)}">${escapeHtml(t.title)}</span>${artistEl}</span></td>
    <td class="tk-dur">${durationCell(t, state.pairs.get(i))}</td>
  </tr>`;
}

// `k` is the heading's place in the drawn rows: clicking it ticks or unticks the
// tracks under it (#794), and a heading text can repeat, so the place says which.
function sectionRowHtml(section, k) {
  const title = `${section}\n${t("online.sectionTickTitle")}`;
  return `<tr class="tk-section" data-k="${k}"><td colspan="3"><span class="tk-section-label" role="button" tabindex="0" title="${escapeHtml(title)}">${escapeHtml(section)}</span></td></tr>`;
}

// The tracks under the heading at row `k`: every track row down to the next
// heading (#794).
function sectionTracks(state, k) {
  const out = [];
  for (let r = k + 1; r < state.rows.length && state.rows[r].section === undefined; r++) out.push(state.rows[r].i);
  return out;
}

// Tick every track under the heading at row `k`, or untick them all when they
// are all ticked already (#794).
function toggleSection(card, k) {
  const state = tracklistState.get(card);
  if (!state || state.rows[k]?.section === undefined) return;
  const under = sectionTracks(state, k);
  if (!under.length) return;
  const on = under.some((i) => !state.checked[i]) ? 1 : 0;
  for (const i of under) state.checked[i] = on;
  renderWindow(card, true);
  updateTracklistCount(card);
}

function spacerRowHtml(px) {
  return `<tr class="tk-spacer" aria-hidden="true"><td colspan="3" style="height: ${px}px"></td></tr>`;
}

// The index of the drawn row that covers `y` px below the top of the rows.
function rowAt(offsets, y) {
  let lo = 0;
  let hi = offsets.length - 2;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (offsets[mid] <= y) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

// Measure a drawn row of each kind and lay out where every row starts. A row
// after the first has a 1 px rule above it, so the first row is measured apart.
function measureRows(tbody, state) {
  const drawn = [...tbody.children].filter((tr) => !tr.classList.contains("tk-spacer"));
  const heights = { track: 0, section: 0, firstTrack: 0, firstSection: 0 };
  drawn.forEach((tr, k) => {
    const h = tr.getBoundingClientRect().height;
    const kind = tr.classList.contains("tk-section") ? "section" : "track";
    const index = state.start + k;
    if (index === 0) heights[kind === "track" ? "firstTrack" : "firstSection"] = h;
    else if (!heights[kind]) heights[kind] = h;
  });
  if (!heights.track && !heights.section) return;
  heights.track ||= heights.firstTrack || 22;
  heights.section ||= heights.firstSection || heights.track;
  heights.firstTrack ||= heights.track;
  heights.firstSection ||= heights.section;
  const offsets = new Float64Array(state.rows.length + 1);
  state.rows.forEach((row, k) => {
    const h = row.section !== undefined
      ? (k === 0 ? heights.firstSection : heights.section)
      : (k === 0 ? heights.firstTrack : heights.track);
    offsets[k + 1] = offsets[k] + h;
  });
  state.heights = heights;
  state.offsets = offsets;
}

// Draw the rows of `card`'s tracklist that are in and near view. Unless forced,
// nothing is drawn while the window has not moved by a chunk.
function renderWindow(card, force = false, remeasured = false) {
  const state = tracklistState.get(card);
  const tbody = card.querySelector(".release-tracklist tbody");
  if (!state || !tbody || card.getAttribute("aria-expanded") !== "true") return;
  const n = state.rows.length;
  let start = 0;
  let end = Math.min(n, WINDOW_CHUNK * 2);
  const scroller = card.closest(".online-scroll");
  // A hidden panel has no size to go by, and a selection change can redraw the
  // list while another tab is open: the rows stay where the panel will show them.
  const hidden = !scroller || scroller.clientHeight === 0;
  if (hidden && state.end > 0) {
    start = state.start;
    end = state.end;
  } else if (state.offsets && !hidden) {
    const view = scroller.getBoundingClientRect();
    const top = tbody.getBoundingClientRect().top;
    const from = rowAt(state.offsets, view.top - top - WINDOW_MARGIN_PX);
    const to = rowAt(state.offsets, view.bottom - top + WINDOW_MARGIN_PX);
    start = Math.floor(from / WINDOW_CHUNK) * WINDOW_CHUNK;
    end = Math.min(n, (Math.floor(to / WINDOW_CHUNK) + 1) * WINDOW_CHUNK);
  }
  if (!force && state.offsets && start === state.start && end === state.end) return;
  // Scrolling moves the window a chunk or two at a time: the rows still in it
  // stay, only the ones leaving and arriving change, and nothing is measured.
  // Rebuilding the whole window each time cost a dropped frame on a fast scroll.
  const overlaps = !force && state.offsets && start < state.end && end > state.start;
  if (overlaps) {
    shiftWindow(tbody, state, start, end);
    return;
  }
  state.start = start;
  state.end = end;
  let html = "";
  if (state.offsets && start > 0) html += spacerRowHtml(state.offsets[start]);
  html += rowsHtml(state, start, end);
  if (state.offsets && end < n) html += spacerRowHtml(state.offsets[n] - state.offsets[end]);
  tbody.innerHTML = html;
  if (hidden) return;
  // Lay the rows out from what was drawn: the first time, and again whenever
  // the drawn total strays from the layout, so the spacers never drift from the
  // rows they stand for.
  if (tracklistDrift(card) > 2) {
    const before = state.offsets;
    measureRows(tbody, state);
    const moved = state.offsets && (!before || Math.abs(before[n] - state.offsets[n]) > 2);
    if (moved && !remeasured) renderWindow(card, true, true);
  }
}

// How far the drawn table is from the height its layout says it should be.
function tracklistDrift(card) {
  const state = tracklistState.get(card);
  const tbody = card.querySelector(".release-tracklist tbody");
  if (!state?.offsets || !tbody) return Infinity;
  return Math.abs(tbody.getBoundingClientRect().height - state.offsets[state.rows.length]);
}

function rowsHtml(state, from, to) {
  let html = "";
  for (let k = from; k < to; k++) {
    const row = state.rows[k];
    html += row.section !== undefined ? sectionRowHtml(row.section, k) : trackRowHtml(state, row.i, row.even);
  }
  return html;
}

// Move the drawn window from [state.start, state.end) to [start, end), which
// overlap: take the rows that left off each end, add the ones that arrived, and
// give the two spacers their new heights.
function shiftWindow(tbody, state, start, end) {
  const n = state.rows.length;
  const spacer = (px) => {
    const tr = document.createElement("tr");
    tr.className = "tk-spacer";
    tr.setAttribute("aria-hidden", "true");
    tr.innerHTML = `<td colspan="3" style="height: ${px}px"></td>`;
    return tr;
  };
  let top = tbody.firstElementChild?.classList.contains("tk-spacer") ? tbody.firstElementChild : null;
  let bottom = tbody.lastElementChild?.classList.contains("tk-spacer") && tbody.lastElementChild !== top
    ? tbody.lastElementChild
    : null;
  // Rows that left the top, then the bottom.
  for (let k = state.start; k < Math.min(start, state.end); k++) (top ? top.nextElementSibling : tbody.firstElementChild).remove();
  for (let k = Math.max(end, state.start); k < state.end; k++) (bottom ? bottom.previousElementSibling : tbody.lastElementChild).remove();
  // Rows that arrived at the top, then the bottom.
  if (start < state.start) {
    const html = rowsHtml(state, start, state.start);
    if (top) top.insertAdjacentHTML("afterend", html);
    else tbody.insertAdjacentHTML("afterbegin", html);
  }
  if (end > state.end) {
    const html = rowsHtml(state, state.end, end);
    if (bottom) bottom.insertAdjacentHTML("beforebegin", html);
    else tbody.insertAdjacentHTML("beforeend", html);
  }
  // The spacers: present only when rows stand above or below the window.
  if (start > 0) {
    if (!top) {
      top = spacer(0);
      tbody.prepend(top);
    }
    top.firstElementChild.style.height = `${state.offsets[start]}px`;
  } else if (top) top.remove();
  if (end < n) {
    if (!bottom) {
      bottom = spacer(0);
      tbody.append(bottom);
    }
    bottom.firstElementChild.style.height = `${state.offsets[n] - state.offsets[end]}px`;
  } else if (bottom) bottom.remove();
  state.start = start;
  state.end = end;
}

// Every open tracklist follows the panel as it scrolls, once a frame.
let windowFrame = 0;
function scheduleTracklistWindows() {
  if (windowFrame) return;
  windowFrame = requestAnimationFrame(() => {
    windowFrame = 0;
    for (const id of expandedIds) {
      const card = cardEl(id);
      if (card) renderWindow(card);
    }
  });
}
const onlineScroll = document.querySelector(".online-scroll");
onlineScroll?.addEventListener("scroll", scheduleTracklistWindows, { passive: true });
// The panel's size changes with the window, and from nothing when its tab opens.
if (onlineScroll) new ResizeObserver(scheduleTracklistWindows).observe(onlineScroll);

// A table that stops matching its layout has changed row height with no scroll
// to notice it by: a font size set in Settings, a zoom. It is laid out again.
const tracklistResize = new ResizeObserver((entries) => {
  for (const entry of entries) {
    const card = entry.target.closest(".release-card");
    if (!card || !entry.contentRect.height || tracklistDrift(card) <= 2) continue;
    renderWindow(card, true);
    fixTrackColumnWidth(card);
  }
});

// The table took the width of its longest row, which with only some rows drawn
// would change as the list scrolls. The widest title and section label are
// measured in their own fonts instead and set as the column's minimum.
let measureCanvas = null;
function fixTrackColumnWidth(card) {
  const state = tracklistState.get(card);
  const table = card.querySelector(".release-tracklist table");
  const sample = card.querySelector(".release-tracklist .tk-t");
  if (!state || !table || !sample) return;
  // A face first used by these rows is still loading, and a canvas would measure
  // its fallback. Measured again once it is in.
  if (document.fonts.status === "loading") document.fonts.ready.then(() => fixTrackColumnWidth(card));
  measureCanvas ||= document.createElement("canvas");
  const ctx = measureCanvas.getContext("2d");
  const fontOf = (el) => {
    const style = getComputedStyle(el);
    return `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  };
  ctx.font = fontOf(sample);
  const dot = ctx.measureText("·").width;
  const { release } = state;
  let track = 0;
  for (const t of release.tracks) {
    let w = ctx.measureText(t.title || "").width;
    // Title, a 5 px gap, then "·", 5 px and the artist (.tk-a and its ::before).
    if (t.artist && t.artist !== release.artist) w += 5 + dot + 5 + ctx.measureText(t.artist).width;
    track = Math.max(track, w);
  }
  table.style.setProperty("--tk-track-min", `${Math.ceil(track) + 1}px`);
  const sectionLabel = card.querySelector(".release-tracklist .tk-section-label");
  if (sectionLabel) {
    ctx.font = fontOf(sectionLabel);
    let widest = 0;
    for (const row of state.rows) if (row.section !== undefined) widest = Math.max(widest, ctx.measureText(row.section).width);
    table.style.setProperty("--tk-section-min", `${Math.ceil(widest) + 1}px`);
  }
}

function renderTracklist(card, release) {
  // A sub-section header row (#328) precedes the first track of each labelled
  // run — a Discogs heading or a MusicBrainz medium title. It carries no
  // checkbox and no duration, and stands in the list of rows to draw on its own.
  const rows = [];
  let lastSection = null;
  // Zebra rows (#915): every second track under a heading, counted from
  // it, so the stripes stay put while the window moves.
  let stripe = 0;
  release.tracks.forEach((t, i) => {
    const section = t.section || null;
    if (section && section !== lastSection) {
      rows.push({ section });
      stripe = 0;
    }
    lastSection = section;
    rows.push({ i, even: stripe % 2 === 1 });
    stripe += 1;
  });
  tracklistState.set(card, {
    release,
    rows,
    // Every track starts ticked; the ticks live here, not in the rows.
    checked: new Uint8Array(release.tracks.length).fill(1),
    pairs: new Map(),
    // The last Auto-match (pairing.rs): every pair it made, the ones that wait
    // for the user (track index -> why), the one shown in the wait bar, and
    // the selection and file order it was made for.
    match: null, // { pairs: [{ path, track }], unmatched: [path], selection, order }
    waits: new Map(),
    focus: -1,
    offsets: null, // where each drawn row starts, once a row of each kind is measured
    heights: null,
    start: -1,
    end: -1,
  });
  // Label / catalogue-number picker (#90): a release can list several pairs
  // (even from one label); the user picks the single one to write. One pair (or
  // none) needs no picker — importRelease falls back to the first.
  const labels = release.labels || [];
  const labelPicker =
    labels.length > 1
      ? `<div class="tracklist-label"><label>${t("online.labelCat")}
          <select class="label-picker" title="${escapeHtml(t("online.labelPickerTitle"))}">${labels
            .map(
              (l, i) =>
                `<option value="${i}">${escapeHtml(l.name)}${l.catalog_number ? " — " + escapeHtml(l.catalog_number) : ""}</option>`,
            )
            .join("")}</select></label></div>`
      : "";
  // Cover controls (#102): resolution + image count (from the release JSON's
  // images, dimensions when the provider states them), and save-to-disk actions.
  const images = release.images || [];
  const primary = images[0];
  const res = primary && primary.width && primary.height ? `${primary.width}×${primary.height}` : "";
  // The resolution describes the PRIMARY image specifically — provider.rs orders
  // `images` primary-first and `cover_image_url` is that first entry, so it's the
  // exact file "Save as folder.jpg" writes and "Embed cover" embeds. It used to
  // sit in the row as "600×594 · 12 images", where it read as a property of the
  // whole set; it now hangs off the action it actually qualifies (and the button
  // tooltip), which also frees the row of a text block.
  const resNote = res ? `<span class="tk-menu-note">${res}</span>` : "";
  const artTitle =
    t("online.saveArtworkTitle") +
    (res ? ` — ${t("online.frontCover", { res })}` : "") +
    (images.length > 1 ? ` · ${tn("unit.image", images.length)}` : "");
  const artCount = images.length > 1 ? `<span class="tk-art-count">${images.length}</span>` : "";
  // Saving artwork is one call with a boolean (saveReleaseImages), so it reads as
  // ONE control rather than two competing buttons: a plain button when the
  // release carries a single image, a split button whose caret offers "all N"
  // when there are more. The count stays in the menu item and the adjacent
  // "N images" readout instead of being stamped on the button face.
  const saveBtn = !images.length
    ? ""
    : images.length === 1
      ? `<button class="btn-sm io tk-art-btn" data-act="save-cover" aria-label="${escapeHtml(t("online.saveCoverAria"))}" title="${escapeHtml(artTitle)}">${ico("image")}</button>`
      : `<div class="col-picker tk-save">
           <button class="btn-sm io tk-art-btn" data-act="save-menu" aria-label="${escapeHtml(t("online.saveMenuAria"))}" title="${escapeHtml(artTitle)}">${ico("image")}${artCount}${ico("caret-down")}</button>
           <div class="col-menu tk-save-menu" hidden>
             <button type="button" class="col-menu-row tk-menu-item" data-act="save-cover">${t("online.saveAsFolder")}${resNote}</button>
             <button type="button" class="col-menu-row tk-menu-item" data-act="save-all">${t("online.saveAll", { images: tn("unit.image", images.length) })}</button>
           </div>
         </div>`;
  // Said, not asked: the pairs and the import are the same with it (#1048).
  const cutsNote = cutsUnsure(release)
    ? `<p class="tk-cutsnote">${ico("alert")}<span>${escapeHtml(t("online.cutsUnsure"))}</span></p>`
    : "";
  card.querySelector(".release-tracklist").innerHTML = `
    <div class="tracklist-actions">
      <button class="btn-sm" data-act="automatch" title="${escapeHtml(t("online.automatchTitle"))}">${t("online.automatch")}</button>
      <button class="btn-sm" data-act="embed" title="${escapeHtml(t("online.embedTitle"))}">${t("online.embed")}</button>
      ${saveBtn}
    </div>
    ${cutsNote}
    <div class="tk-waitbar" hidden></div>
    ${labelPicker}
    <div class="tracklist-scroll"><table>
      <thead><tr class="tk-head">
        <th class="tk-lead"><label class="tk-selall" title="${escapeHtml(t("online.selectAllTitle"))}"><input type="checkbox" class="tk-selall-box" aria-label="${escapeHtml(t("online.selectAllAria"))}" /></label></th>
        <th class="tk-selcount muted" colspan="2"><span class="tk-readout"><span class="tk-fit" title="${escapeHtml(t("online.fitTitle"))}"></span><span class="tk-tally"></span></span></th>
      </tr></thead>
      <tbody></tbody></table></div>`;
  // The import action moved to a header icon button (shown once loaded + expanded).
  card.classList.add("tracklist-loaded");
  renderWindow(card, true);
  fixTrackColumnWidth(card);
  tracklistResize.observe(card.querySelector(".release-tracklist table"));
  updateTracklistCount(card);
  // The rows above carry the release's own durations; the difference to the
  // selected files is written in afterwards, by the one path that also keeps it
  // current as the selection changes (#188).
  applyDurationDeltas(card, release);
}

function updateTracklistCount(card) {
  const state = tracklistState.get(card);
  if (!state) return;
  const total = state.checked.length;
  const on = state.checked.reduce((sum, v) => sum + v, 0);
  const label = card.querySelector(".tk-tally");
  if (label) label.textContent = t("online.tally", { on, total });
  // Mirror the tally onto the master checkbox that replaced the Enable/Disable
  // all pair — same tri-state contract as the file table's #select-all, so the
  // control shows the current scope instead of just offering two commands.
  const master = card.querySelector(".tk-selall-box");
  if (master) {
    master.checked = total > 0 && on === total;
    master.indeterminate = on > 0 && on < total;
  }
}

// The enabled tracks of a card, shaped for import / auto-align.
function enabledTracksOf(card) {
  const state = tracklistState.get(card);
  if (!state) return [];
  const { release } = state;
  const ticked = [];
  state.checked.forEach((on, i) => {
    if (on) ticked.push(i);
  });
  return ticked.map((i) => importTrack(release, release.tracks[i]));
}

// One release track as an import takes it.
function importTrack(release, t) {
  return {
    position: t.position,
    // The disc the release puts this track on (#146), when it says.
    disc: t.disc ?? null,
    artist: t.artist || release.artist,
    title: t.title,
    duration_secs: t.duration_secs ?? null,
    isrc: t.isrc ?? null,
    // Tempo and key (#162) — stated only by a source that measures them.
    bpm: t.bpm ?? null,
    key: t.key ?? null,
    // Who the release credits with the music, words and remix (#966). An
    // empty list writes nothing.
    composers: t.composers || [],
    lyricists: t.lyricists || [],
    remixers: t.remixers || [],
    // The title of the track's disc on a set that names its discs (#1003).
    disc_subtitle: t.disc_subtitle || null,
  };
}

// Fetch the full-size cover once (for embedding) and upgrade the card thumbnail.
async function loadFullCover(id, url, card, source = releaseSource) {
  if (!url || coverCache.has(id)) return;
  const token = await providerToken(source);
  try {
    const cover = await invoke("provider_fetch_image", { source, token, url });
    coverCache.set(id, cover);
    // An assistant's import (#839) has no card to show it on.
    const coverEl = card && card.querySelector(".release-cover");
    // Swap in the full-res cover without wiping the media badge (#98).
    if (coverEl) setCoverImage(coverEl, `data:${cover.mime};base64,${cover.data_base64}`);
  } catch (e) {
    /* embedding just won't be available for this card */
  }
}

// ---- applying a match (#185, shared by both presses of #191) ----
// A match is only usable if the ticks agree with it: the import pairs the i-th
// ENABLED track with the i-th file, so tick exactly the tracks that matched,
// untick the rest, and put the files in the order of the tracks they matched.
// Then the dense pairing is right by construction, including when the folder
// holds fewer files than the release has tracks.
function applyMatchOrder(card, paths, matchedPairs, unmatched) {
  matchedPairs.sort((a, b) => a.track - b.track);
  const wanted = new Set(matchedPairs.map((p) => p.track));
  const state = tracklistState.get(card);
  if (state) {
    state.checked.forEach((_, i) => (state.checked[i] = wanted.has(i) ? 1 : 0));
    // A new order is a new pairing: what waited for the user belonged to the
    // last one. Auto-match sets its own waits after this.
    state.match = null;
    state.waits = new Map();
    state.focus = -1;
    renderWindow(card, true);
    renderWaitBar(card);
  }
  updateTracklistCount(card);
  // Matched files first, in release order; anything unmatched keeps its own
  // order after them, where the untouched tail of the tracklist is.
  const order = [...matchedPairs.map((p) => p.path), ...unmatched];
  const byPath = new Map(tracks.map((t) => [t.path, t]));
  const selected = new Set(paths);
  let next = 0;
  setTracks(tracks.map((t) => (selected.has(t.path) ? byPath.get(order[next++]) : t)));
  // The match orders the files it was given, and says so — it does not cancel
  // the column sort (#198). Cancelling it also released the folder order, so
  // lining up three files reshuffled every folder in the library.
  setManualOrder(true);
  placeByMatch(paths); // this order is used as it is, across the groups (#1059)
  hooks.renderTracks();
}

// ---- the second press: match by length (#191) ----
// Two lengths this close are the same number as far as ordering goes, so a
// release with two tracks within this many seconds of each other cannot say
// which file is which — and the honest answer is to leave those alone rather
// than to pick one.
const AMBIGUOUS_SECS = 2;

// Which cards currently offer "Match by length" instead of "Auto-match": armed
// by a match on names, disarmed by a match on lengths (#199) and whenever the
// selection or the results change, because the answer it would give is about
// THIS selection.
const armedByLength = new Set();
let armedSelection = "";

function selectionSignature() {
  return [...selection].sort().join("\n");
}

function setMatchButton(card, byLength) {
  const btn = card.querySelector('[data-act="automatch"]');
  if (!btn) return;
  btn.textContent = byLength ? t("online.matchByLength") : t("online.automatch");
  btn.title = byLength ? t("online.matchByLengthTitle") : t("online.automatchTitle");
}

function armLengthMatch(card) {
  armedByLength.add(card.dataset.id);
  armedSelection = selectionSignature();
  setMatchButton(card, true);
}

function disarmLengthMatch() {
  for (const id of armedByLength) {
    const card = cardEl(id);
    if (card) setMatchButton(card, false);
  }
  armedByLength.clear();
}

// One card back to offering the names (#199), leaving any other card's offer
// alone — the two rules alternate, so a length match that crossed the wrong two
// files is undone by the next press rather than by clearing the selection.
function disarmCard(card) {
  armedByLength.delete(card.dataset.id);
  setMatchButton(card, false);
}

// ---- what the lengths say about a match by name (#192) ----
// A title that matches wins outright, and that is usually right: lengths differ
// for innocent reasons — a fade, a different master, a listing rounded by hand.
// A minute of disagreement is not innocent, though, and reporting it with the
// same confidence as a clean match is how a whole folder gets tagged one title
// out of step. This much apart is worth saying out loud.
const NAME_MATCH_TOLERANCE_SECS = 10;

function gapLabel(secs) {
  return secs < 60 ? `${secs}s` : fmtTime(secs);
}

// The total the pairing is out by, over the pairs where both sides know their
// length, plus the worst single one.
function lengthDisagreement(release, pairsByTrack) {
  let total = 0;
  let worst = 0;
  let off = 0;
  for (const [track, path] of pairsByTrack) {
    const file = trackAt(path)?.duration_secs;
    const listed = release.tracks[track]?.duration_secs;
    if (!file || !listed) continue;
    const gap = Math.abs(file - listed);
    total += gap;
    if (gap > worst) worst = gap;
    if (gap > NAME_MATCH_TOLERANCE_SECS) off += 1;
  }
  return { total, worst, off };
}

// What the names produced, weighed against what the lengths would have. When
// the lengths put different files against the same tracks AND fit markedly
// better, that is the crossed case — the one worth pointing at, because the
// second press (#191) is exactly the fix.
function lengthVerdict(release, matchedPairs) {
  const byName = new Map(matchedPairs.map((p) => [p.track, p.path]));
  const mine = lengthDisagreement(release, byName);
  const { pairs } = durationPairs(release);
  // Compare on the tracks both rules claimed, so the totals are about the same
  // question.
  const shared = [...pairs.entries()].filter(([track]) => byName.has(track));
  const differs = shared.some(([track, pair]) => pair.path !== byName.get(track));
  const theirs = lengthDisagreement(
    release,
    new Map(shared.map(([track, pair]) => [track, pair.path])),
  );
  const mineShared = lengthDisagreement(
    release,
    new Map(shared.map(([track]) => [track, byName.get(track)])),
  );
  return {
    off: mine.off,
    worst: mine.worst,
    // A wide margin, so an ordinary second of rounding never reads as a
    // different order being better.
    suggestsOther: differs && mineShared.total - theirs.total > NAME_MATCH_TOLERANCE_SECS * 2,
  };
}

// Order the files by the lengths the release lists rather than by their names.
// This is the same pairing the card's deltas already show — one file to one
// track, closest pairs claimed first — and it may CROSS, which is the case
// names cannot express: two tracks whose names are swapped against their
// lengths. The core's duration alignment preserves order and would refuse to
// cross, so it is deliberately not what this uses.
async function matchByLength(card) {
  const release = releaseCache.get(card.dataset.id);
  const paths = selectedPaths();
  if (!release || paths.length === 0) {
    toast(t("online.selectTracksFirst"), true);
    return;
  }
  // Every file off by the same amount is paired with that amount taken off
  // (#772): two files 11 s shorter than their listing are still in no doubt.
  const offset = commonOffset(durationPairs(release).pairs);
  const { pairs } = durationPairs(release, offset);
  // Only claim a pairing the lengths actually support: a delta past the "near"
  // band is a different recording, not a file out of order.
  const claimed = [...pairs.entries()].filter(
    ([, pair]) => Math.abs(pair.delta - offset) <= NEAR_SECS,
  );
  // And drop the ones the lengths can't tell apart. The rival is any OTHER
  // track of nearly the same length, matched or not: if two tracks run the same
  // time, saying which of them a file is remains a guess even when only one of
  // them has a file to claim.
  const ambiguous = new Set();
  for (const [i] of claimed) {
    const mine = release.tracks[i].duration_secs;
    const rival = release.tracks.some(
      (t, k) => k !== i && t.duration_secs && Math.abs(t.duration_secs - mine) <= AMBIGUOUS_SECS,
    );
    if (rival) ambiguous.add(i);
  }
  const matchedPairs = claimed
    .filter(([i]) => !ambiguous.has(i))
    .map(([track, pair]) => ({ path: pair.path, track }));
  // Where two tracks are too alike in length to choose, the names choose (#529).
  if (ambiguous.size) {
    try {
      const byName = await invoke("auto_align", { paths, tracks: releaseTrackRefs(release) });
      resolveSameLengths(release, paths, ambiguous, matchedPairs, byName, offset);
    } catch (e) {
      /* the names are a help here, not a requirement */
    }
  }
  if (matchedPairs.length === 0) {
    toast(
      ambiguous.size
        ? t("online.sameLength")
        : t("online.noCloseLengths"),
      true,
    );
    return;
  }
  const taken = new Set(matchedPairs.map((p) => p.path));
  const unmatched = paths.filter((path) => !taken.has(path));
  applyMatchOrder(card, paths, matchedPairs, unmatched);
  // The lengths have had their say; the button now offers the names again
  // (#199). A press that changed nothing returned above with the offer intact.
  disarmCard(card);
  const dropped = release.tracks.length - matchedPairs.length;
  const placed = new Set(matchedPairs.map((p) => p.track));
  const stillAmbiguous = [...ambiguous].filter((track) => !placed.has(track)).length;
  const notes = [];
  if (stillAmbiguous)
    notes.push(t("match.sameLength", { tracks: tn("unit.track", stillAmbiguous) }));
  if (dropped > 0) notes.push(t("match.leftOut", { tracks: tn("unit.releaseTrack", dropped) }));
  if (offset) notes.push(t("match.offset", { delta: deltaLabel(offset) }));
  toast(
    t("toast.match.byLength", {
      matched: matchedPairs.length,
      files: tn("unit.file", paths.length),
    }) + (notes.length ? ` (${notes.join(", ")})` : ""),
  );
}

// Settle the tracks the lengths could not tell apart (#529), adding to
// `matchedPairs` in place. First the names: a file whose name points at such a
// track, and whose length is near it, takes it. Then whatever that left: a
// track none of whose same-length rivals is still free is no longer ambiguous,
// and takes the one free file near its length.
function resolveSameLengths(release, paths, ambiguous, matchedPairs, byName, offset = 0) {
  const taken = new Set(matchedPairs.map((p) => p.path));
  const placed = new Set(matchedPairs.map((p) => p.track));
  const secsOf = (path) => trackAt(path)?.duration_secs;
  const listed = (track) => release.tracks[track]?.duration_secs;
  const near = (path, track) =>
    secsOf(path) && listed(track) && Math.abs(secsOf(path) - offset - listed(track)) <= NEAR_SECS;
  const place = (path, track) => {
    matchedPairs.push({ path, track });
    taken.add(path);
    placed.add(track);
  };
  paths.forEach((path, i) => {
    const track = byName[i] ? byName[i].track : null;
    if (track === null || !ambiguous.has(track) || placed.has(track) || taken.has(path)) return;
    if (near(path, track)) place(path, track);
  });
  for (const track of ambiguous) {
    if (placed.has(track)) continue;
    const mine = listed(track);
    const rivalFree = release.tracks.some(
      (t, k) => k !== track && !placed.has(k) && t.duration_secs && Math.abs(t.duration_secs - mine) <= AMBIGUOUS_SECS,
    );
    if (rivalFree) continue;
    const free = paths.filter((path) => !taken.has(path) && near(path, track));
    if (free.length === 1) place(free[0], track);
  }
}

async function autoMatchToRelease(card) {
  const paths = selectedPaths();
  const release = releaseCache.get(card.dataset.id);
  if (!release || paths.length === 0) {
    toast(t("online.selectTracksFirst"), true);
    return;
  }
  const releaseTracks = releaseTrackRefs(release);
  try {
    // The pairing rules (pairing.rs): one entry per file, null or
    // { track, basis, waits, by_length, by_title, partner }. A pair the
    // evidence does not settle comes back with `waits`, and the import stays
    // shut until the user has kept or undone it.
    const pairing = await invoke("pair_release", { paths, tracks: releaseTracks });
    const aligned = pairing.pairs;
    // The import pairs the i-th ENABLED track with the i-th file, so a match is
    // only usable if the ticks agree with it (#185). Tick exactly the tracks
    // that matched, untick the rest, and put the files in the order of the
    // tracks they matched — then the dense pairing is right by construction,
    // including when the folder holds fewer files than the release has tracks.
    // Without this, a file matching track 5 of 5 in a folder of three had
    // nowhere to go and was silently demoted to filler.
    const matchedPairs = [];
    const unmatched = [];
    const waits = new Map();
    paths.forEach((path, i) => {
      const pair = aligned[i];
      if (!pair) {
        unmatched.push(path);
        return;
      }
      matchedPairs.push({ path, track: pair.track });
      if (pair.waits) {
        waits.set(pair.track, {
          path,
          basis: pair.basis,
          byLength: pair.by_length ?? null,
          byTitle: pair.by_title ?? null,
          noDisc: !!pair.no_disc,
          sameTitle: !!pair.same_title,
          lengthFar: !!pair.length_far,
          sameFileTitle: !!pair.same_file_title,
          partner: pair.partner != null ? paths[pair.partner] : null,
        });
      }
    });
    const hits = aligned.filter((m) => m);
    const matched = hits.length;
    if (matched) setEngineMatch(card, paths, matchedPairs, unmatched, waits);
    // Names have had their say, whatever they said; the button now offers the
    // other rule (#191) — for names that match perfectly while the lengths
    // disagree, and for names that matched nothing at all.
    armLengthMatch(card);
    const byIsrc = hits.filter((m) => m.basis === "isrc").length;
    // Surface *why* — an ISRC match is exact, worth calling out (#54).
    const isrcNote = byIsrc ? " " + t("match.byIsrc", { count: byIsrc }) : "";
    // Say when the release carries tracks this folder doesn't, so the ticks
    // that just went off are not a surprise.
    const dropped = release.tracks.length - matched;
    const droppedNote =
      matched && dropped > 0
        ? ", " + t("match.leftOut", { tracks: tn("unit.releaseTrack", dropped) })
        : "";
    // The names decided; the lengths still get to say whether they agree (#192).
    const verdict = matched ? lengthVerdict(release, matchedPairs) : { off: 0, suggestsOther: false };
    const lengthNote = verdict.off
      ? ". " +
        t("match.lengthsDisagree", {
          lengths: tn("unit.lengthDisagrees", verdict.off),
          gap: gapLabel(verdict.worst),
        }) +
        (verdict.suggestsOther ? t("match.pressAgain") : "")
      : "";
    // Pairs that wait for the user are said first: nothing imports until they
    // are settled.
    const waitNote = waits.size ? ". " + t("match.waiting", { pairs: tn("unit.pair", waits.size) }) : "";
    toast(
      matched
        ? t("toast.match.byName", {
            matched,
            files: tn("unit.file", paths.length),
            isrc: isrcNote,
            dropped: droppedNote,
            lengths: lengthNote,
          }) + waitNote
        : t("toast.match.none"),
      matched === 0 || verdict.off > 0 || waits.size > 0,
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- pairs that wait for the user (pairing.rs) ----
// Auto-match pairs every file it can, but a pair the evidence does not settle
// (a track number alone, a length that fits one track while the title fits
// another, a vinyl pair by length at another position) is held: the track row
// is marked, the wait bar above the list says why and offers the choices, and
// the import refuses to run until every such pair is kept or undone. No pair
// may be silently wrong.

// Put an Auto-match's pairs in place: tick and order as any match does, then
// remember the pairs and which of them wait.
function setEngineMatch(card, paths, pairs, unmatched, waits) {
  applyMatchOrder(card, paths, pairs.slice(), unmatched.slice());
  const state = tracklistState.get(card);
  if (!state) return;
  state.match = {
    pairs: pairs.map((p) => ({ ...p })),
    unmatched: unmatched.slice(),
    paths: paths.slice(),
    selection: selectionSignature(),
    order: selectedPaths().join("\n"),
  };
  state.waits = waits;
  state.focus = waits.size ? Math.min(...waits.keys()) : -1;
  renderWindow(card, true);
  renderWaitBar(card);
}

// Forget a card's pairing: the selection it was made for has changed.
function dropEngineMatch(card) {
  const state = tracklistState.get(card);
  if (!state || (!state.match && !state.waits.size)) return;
  state.match = null;
  state.waits = new Map();
  state.focus = -1;
  renderWindow(card, true);
  renderWaitBar(card);
}

function waitReason(state, i, wait) {
  const pos = (k) => state.release.tracks[k]?.position || String(k + 1);
  if (wait.sameTitle) return t("pair.why.sameTitle");
  if (wait.lengthFar) return t("pair.why.lengthFar");
  if (wait.sameFileTitle) return t("pair.why.sameFileTitle");
  switch (wait.basis) {
    case "number":
      return t("pair.why.number");
    case "length-moved":
      return t(wait.noDisc ? "pair.why.lengthNoDisc" : "pair.why.lengthMoved");
    case "disagree":
      return t("pair.why.disagree", { length: pos(wait.byLength), title: pos(wait.byTitle) });
    default:
      return t("pair.why.moved");
  }
}

function fileLabel(path) {
  const track = trackAt(path);
  const title = track?.tags?.title;
  const name = path.split(/[\\/]/).pop();
  return title ? `${title} · ${name}` : name;
}

function renderWaitBar(card) {
  const state = tracklistState.get(card);
  const bar = card.querySelector(".tk-waitbar");
  if (!state || !bar) return;
  const waiting = [...state.waits.keys()].sort((a, b) => a - b);
  if (!waiting.length) {
    bar.hidden = true;
    bar.innerHTML = "";
    return;
  }
  if (!state.waits.has(state.focus)) state.focus = waiting[0];
  const i = state.focus;
  const wait = state.waits.get(i);
  const track = state.release.tracks[i];
  const file = trackAt(wait.path);
  const lengths =
    file?.duration_secs && track.duration_secs
      ? ` · ${fmtTime(file.duration_secs)} / ${fmtTime(track.duration_secs)}`
      : "";
  const choices =
    wait.basis === "disagree"
      ? `<button class="btn-sm" data-act="wait-length">${t("pair.byLength")}</button>
         <button class="btn-sm" data-act="wait-title">${t("pair.byTitle")}</button>`
      : `<button class="btn-sm" data-act="wait-keep">${t("pair.keep")}</button>
         <button class="btn-sm" data-act="wait-unpair">${t("pair.unpair")}</button>`;
  const nav =
    waiting.length > 1
      ? `<span class="tk-wait-nav">
           <button class="btn-sm io" data-act="wait-prev" aria-label="${escapeHtml(t("pair.prev"))}"><span class="tk-flip">${ico("chevron-right")}</span></button>
           <span class="tk-wait-pos">${t("pair.nOf", { n: waiting.indexOf(i) + 1, total: waiting.length })}</span>
           <button class="btn-sm io" data-act="wait-next" aria-label="${escapeHtml(t("pair.next"))}">${ico("chevron-right")}</button>
         </span>`
      : "";
  bar.hidden = false;
  bar.innerHTML = `
    <div class="tk-wait-head">
      <span class="tk-wait-count">${t("pair.waitCount", { pairs: tn("unit.pair", waiting.length) })}</span>
      ${nav}
    </div>
    <div class="tk-wait-track"><span class="tk-wait-num">${escapeHtml(track.position)}</span>
      <span class="tk-wait-title" title="${escapeHtml(track.title)}">${escapeHtml(track.title)}</span></div>
    <div class="tk-wait-why">${escapeHtml(waitReason(state, i, wait))}${lengths}</div>
    <div class="tk-wait-file" title="${escapeHtml(wait.path)}">${escapeHtml(t("pair.file", { name: fileLabel(wait.path) }))}</div>
    <div class="tk-wait-acts">${choices}</div>`;
}

// Show the waiting pair of track `i` in the bar and bring its row into view.
function focusWait(card, i) {
  const state = tracklistState.get(card);
  if (!state || !state.waits.has(i)) return;
  state.focus = i;
  renderWindow(card, true);
  renderWaitBar(card);
}

function stepWait(card, by) {
  const state = tracklistState.get(card);
  if (!state || !state.waits.size) return;
  const waiting = [...state.waits.keys()].sort((a, b) => a - b);
  const at = Math.max(0, waiting.indexOf(state.focus));
  focusWait(card, waiting[(at + by + waiting.length) % waiting.length]);
}

// Lay the files out again from the card's pairs after the user changed one.
function reapplyEngineMatch(card) {
  const state = tracklistState.get(card);
  if (!state?.match) return;
  const { pairs, unmatched, paths } = state.match;
  const waits = state.waits;
  const focus = state.focus;
  applyMatchOrder(card, paths, pairs.slice(), unmatched.slice());
  state.match = { pairs, unmatched, paths, selection: selectionSignature(), order: selectedPaths().join("\n") };
  state.waits = waits;
  state.focus = waits.has(focus) ? focus : waits.size ? Math.min(...waits.keys()) : -1;
  renderWindow(card, true);
  renderWaitBar(card);
}

// The user settles the waiting pair of track `i`.
//   keep    the pair stays as it is
//   unpair  the file takes no track and keeps its tags
//   length / title   a pair whose length and title disagree goes to the track
//           that one points to; a file already there takes the track this one
//           leaves, and waits in turn unless that is exactly its own other choice
function resolveWait(card, i, how) {
  const state = tracklistState.get(card);
  const wait = state?.waits.get(i);
  if (!state?.match || !wait) return;
  const { match } = state;
  if (how === "keep") {
    state.waits.delete(i);
    // A swap is one question about two files: keeping one keeps both.
    if (wait.partner) {
      for (const [k, w] of state.waits) if (w.path === wait.partner && w.partner === wait.path) state.waits.delete(k);
    }
  } else if (how === "unpair") {
    state.waits.delete(i);
    match.pairs = match.pairs.filter((p) => p.track !== i);
    match.unmatched.push(wait.path);
  } else {
    const target = how === "length" ? wait.byLength : wait.byTitle;
    state.waits.delete(i);
    if (target !== i && target != null) {
      const mine = match.pairs.find((p) => p.track === i);
      const other = match.pairs.find((p) => p.track === target);
      mine.track = target;
      if (other) {
        other.track = i;
        const theirs = state.waits.get(target);
        state.waits.delete(target);
        // The other file was asked the mirror question (a swap, or two pairs
        // whose length and title cross): this answer settles it too.
        const settled =
          theirs && theirs.basis === "disagree" && (theirs.byLength === i || theirs.byTitle === i);
        if (!settled) state.waits.set(i, { path: other.path, basis: "moved", byLength: null, byTitle: null, partner: null });
      }
    } else if (wait.partner) {
      // The file stays; so does its partner in the swap, unless another answer
      // has moved the partner and it waits for that now (#1066).
      for (const [k, w] of state.waits) if (w.path === wait.partner && w.partner === wait.path) state.waits.delete(k);
    }
  }
  reapplyEngineMatch(card);
  if (!state.waits.size) toast(t("pair.allSettled"));
}

async function embedCoverFrom(card) {
  const cover = coverCache.get(card.dataset.id);
  if (!cover) {
    toast(t("toast.online.noCover"), true);
    return;
  }
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.cover.selectEmbed"), true);
    return;
  }
  try {
    setPreviewPlan(await invoke("preview_cover_embed", { paths, cover }));
    setPreviewSource("cover");
    hooks.renderPreview(previewPlan);
    toast(
      previewPlan.changes.length
        ? t("toast.online.previewCover", { files: tn("unit.file", previewPlan.changes.length) })
        : t("toast.cover.sameCover"),
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// Save a release's image(s) to disk next to the selected tracks (#102). `all`
// saves every image (primary -> folder.jpg, then cover.jpg, cover-1.jpg…);
// otherwise just the primary. If the backend reports existing files, confirm
// before overwriting.
async function saveReleaseImages(card, all) {
  const id = card.dataset.id;
  const release = releaseCache.get(id);
  const images = (release && release.images) || [];
  if (!images.length) {
    toast(t("toast.online.noImages"), true);
    return;
  }
  const paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.online.selectSaveImages"), true);
    return;
  }
  const urls = all ? images.map((i) => i.url) : [images[0].url];
  const token = await providerToken(releaseSource);
  const args = { source: releaseSource, token, path: paths[0], urls, overwrite: false };
  try {
    let res = await invoke("save_release_images", args);
    if (res.conflicts && res.conflicts.length) {
      const ok = await confirmDialog(
        tn("online.conflicts", res.conflicts.length, { files: res.conflicts.join(", ") }),
        t("online.overwrite"),
      );
      if (!ok) return;
      res = await invoke("save_release_images", { ...args, overwrite: true });
    }
    toast(t("toast.online.savedImages", { images: tn("unit.image", res.written.length) }));
  } catch (e) {
    toast(String(e), true);
  }
}

// ---- the import's order against the lengths (#774) ----
// The import pairs the i-th ticked track with the i-th selected file, in table
// order. When nothing lined the files up first, the titles can land a step off,
// and the only hint was the delta on each track row. Returns the order of the
// selected files the lengths ask for, or null when the order as it stands is
// not contradicted: lengths unknown, close enough, or unable to tell.
//
// A pair is contradicted when its file is past the "near" band of its track
// while another selected file is within it, and no other track of the release
// runs close enough to the same time to make that a guess. A length every file
// shares as an offset (#772) is taken off first.
function orderTheLengthsAskFor(card, release, paths) {
  const state = tracklistState.get(card);
  if (!state) return null;
  const ticked = [];
  state.checked.forEach((on, i) => {
    if (on) ticked.push(i);
  });
  const tracks = ticked.map((i) => release.tracks[i]);
  if (!tracks.length || tracks.some((track) => !track.duration_secs)) return null;
  const files = paths.map((path) => ({ path, secs: trackAt(path)?.duration_secs }));
  if (files.some((file) => !file.secs)) return null;
  const whole =
    tracks.every((track) => Number.isInteger(track.duration_secs)) &&
    files.every((file) => Number.isInteger(file.secs));
  const pair = (list) =>
    whole ? pairByClosestLength(tracks, list) : pairByClosestLengthSorted(tracks, list);
  const deltas = new Map(
    [...pair(files)].map(([k, j]) => [k, { delta: files[j].secs - tracks[k].duration_secs }]),
  );
  const offset = commonOffset(deltas);
  const shifted = files.map((file) => ({ path: file.path, secs: file.secs - offset }));
  const near = (j, k) => Math.abs(shifted[j].secs - tracks[k].duration_secs) <= NEAR_SECS;
  const alike = (k) =>
    release.tracks.some(
      (other, n) =>
        n !== ticked[k] &&
        other.duration_secs &&
        Math.abs(other.duration_secs - tracks[k].duration_secs) <= AMBIGUOUS_SECS,
    );
  const byLength = pair(shifted);
  const assigned = new Map(); // ticked slot -> file index the lengths are sure of
  let contradicted = 0;
  for (const [k, j] of byLength) {
    // A track past the last file has no slot to move a file into.
    if (k >= files.length || !near(j, k) || alike(k)) continue;
    assigned.set(k, j);
    if (j !== k && !near(k, k)) contradicted += 1;
  }
  if (!contradicted) return null;
  // The files the lengths are sure of go to their tracks; every other file
  // keeps its turn in the slots left, the ones past the ticked tracks included.
  const taken = new Set(assigned.values());
  const rest = files.map((_, j) => j).filter((j) => !taken.has(j));
  const order = [];
  for (let slot = 0; slot < files.length; slot++) {
    order.push(files[assigned.has(slot) ? assigned.get(slot) : rest.shift()].path);
  }
  return { order, contradicted };
}

// Put the selected files in `order`, in the table slots they hold now (#774).
function orderSelectedFiles(paths, order) {
  const byPath = new Map(tracks.map((track) => [track.path, track]));
  const selected = new Set(paths);
  let next = 0;
  setTracks(tracks.map((track) => (selected.has(track.path) ? byPath.get(order[next++]) : track)));
  setManualOrder(true);
  placeByMatch(paths);
  hooks.renderTracks();
}

async function importRelease(card) {
  let paths = selectedPaths();
  if (paths.length === 0) {
    toast(t("toast.online.selectImport"), true);
    return;
  }
  const release = releaseCache.get(card.dataset.id);
  // Pairs Auto-match could not settle wait for the user (pairing.rs): the
  // import stays shut until each is kept or undone.
  const state = tracklistState.get(card);
  if (state?.waits.size) {
    focusWait(card, state.waits.has(state.focus) ? state.focus : Math.min(...state.waits.keys()));
    card.querySelector(".tk-waitbar")?.scrollIntoView({ block: "nearest" });
    toast(t("pair.decideFirst", { pairs: tn("unit.pair", state.waits.size) }), true);
    return;
  }
  // A pairing the user has just settled is the order; the lengths had their
  // say in it already, so they do not ask again (#774).
  const settled = state?.match && state.match.order === paths.join("\n");
  const asked = settled ? null : orderTheLengthsAskFor(card, release, paths);
  if (asked) {
    const choice = await choiceDialog(
      t("import.orderContradicts", { files: tn("unit.file", asked.contradicted) }),
      { primary: t("import.orderByLength"), secondary: t("import.asItStands") },
    );
    if (!choice) return;
    if (choice === "primary") {
      orderSelectedFiles(paths, asked.order);
      paths = selectedPaths();
    }
  }
  // The chosen label / catalogue-number pair (#90): the picker's selection, or
  // the first pair when there's no picker (0 or 1 label).
  const labels = release.labels || [];
  const picker = card.querySelector(".label-picker");
  const chosen = labels[picker ? Number(picker.value) : 0];
  try {
    const selection = await importSelection(release, releaseSource, enabledTracksOf(card), chosen);
    const { merged, covered, kept } = await stageImport(paths, selection, {
      id: card.dataset.id,
      url: release.cover_image_url,
      card,
    });
    const coverNote = covered ? ", " + t("import.coverOn", { files: tn("unit.file", covered) }) : "";
    const keptNote = kept ? " · " + tn("plan.filledKept", kept) : "";
    toast(
      (merged || covered
        ? t("toast.import.merged", {
            changes: tn("unit.fieldChange", merged),
            cover: coverNote,
          })
        : t(kept ? "fillEmpty.nothingEmpty" : "toast.import.nothingNew")) + (merged || covered ? keptNote : ""),
    );
  } catch (e) {
    toast(String(e), true);
  }
}

// What an import of `release` writes (#27), for `tracks` in file order and the
// chosen label pair. Shared with an assistant's import (#839), so both fill
// the same fields the same way.
async function importSelection(release, source, tracks, chosen) {
  // Prefer Discogs "styles" over the coarse "genres" for the genre tag (#26),
  // joined with "/" to match the user's library convention.
  const genreValues = release.styles.length ? release.styles : release.genres;
  return {
    album: release.title,
    album_artist: release.artist,
    year: release.year ? String(release.year) : null,
    genre: genreValues.join("/") || null,
    tracks,
    // Store the release id so the table can group by release (#20).
    release_id: release.id || null,
    source,
    label: chosen ? chosen.name : null,
    catalog_number: chosen ? chosen.catalog_number || null : null,
    country: release.country || null,
    // Total tracks on the release (album-level), so a file reads as N/total.
    track_total: release.tracks && release.tracks.length ? String(release.tracks.length) : null,
    // Discs in the set (album-level), so a file reads as N/total (#146). Only for
    // physical media: for a digital release `disc_total` holds the file count, not
    // a disc count, so writing it would put a bogus DiscTotal on every file (#339).
    disc_total:
      isPhysicalMedia(release.format) && release.disc_total ? String(release.disc_total) : null,
    url: release.url || null,
    // Physical medium → drives the vinyl side view (#106).
    media_type: mediaTagValue(release.format),
    // The whole tracklist's positions, ticked or not: a vinyl release is
    // numbered by record from all of it (#795).
    release_positions: (release.tracks || []).map((track) => track.position || ""),
    // When the music first came out, what kind of release it is and whether
    // it is a compilation (#1003).
    original_date: release.original_date || (await masterYear(release, source)),
    release_types: release.release_types || [],
    compilation: !!release.compilation,
  };
}

// The original year of a Discogs release (#1003): its master release's year,
// asked once per master and only at import time, so the background loading of
// the cards sends no extra requests. Not asked when the import setting leaves
// the original date out. A failed lookup imports without it.
const masterYears = new Map();
async function masterYear(release, source) {
  const master = release.master_id;
  if (source !== "discogs" || !master) return null;
  if ((savedSettings?.import_skip_fields || []).includes("custom:ORIGINALDATE")) return null;
  if (!masterYears.has(master)) {
    try {
      const year = await invoke("provider_master_year", {
        token: await providerToken("discogs"),
        masterId: master,
      });
      masterYears.set(master, year ? String(year) : null);
    } catch {
      return null;
    }
  }
  return masterYears.get(master);
}

// Stage an import (#27): the plan, through the ONLINE chain, merged into the
// pending edits with the release cover, and previewed. `cover` names the
// release's image: its id, url, the card showing it if any, and the source.
// Returns how many field changes were merged and how many files gain a cover.
async function stageImport(paths, selection, cover) {
  const imported = await invoke("preview_import", { paths, selection });
  // ONLINE's chain runs on what the provider gave, before any of it reaches
  // the edit buffer (#237). This is where the shipped "Discogs cleanup" group
  // was always meant to be used: trusting a source is not the same as taking
  // its disambiguators verbatim.
  // Only the empty fields, when Settings › Online import says so (#1002).
  const { plan, kept } = fillEmptyPlan(
    !!savedSettings?.import_fill_empty,
    await runChainOverPlan(imported, "online"),
  );
  // Merge into the pending-edits buffer; a field the user already edited by
  // hand wins (we don't overwrite an existing entry).
  let merged = 0;
  for (const change of plan.changes) {
    if (!edits.has(change.path)) edits.set(change.path, new Map());
    const fields = edits.get(change.path);
    for (const tc of change.tag_changes) {
      if (!fields.has(tc.field)) {
        fields.set(tc.field, tc.new ?? "");
        merged += 1;
      }
    }
    if (fields.size === 0) edits.delete(change.path);
  }
  // Hand the release's cover to the staging step (#207) so the tags and the
  // artwork become ONE plan — one Apply, one undo. Whether any of it is
  // written is the backend's call: the import-cover setting decides, per
  // file, and "only when the file has none" is the default.
  //
  // Awaited, unlike the fire-and-forget fetch that expanding a card starts:
  // importing straight after expanding would otherwise race it and drop the
  // artwork silently, which is the one failure this feature must not have.
  await loadFullCover(cover.id, cover.url, cover.card || null, cover.source || releaseSource);
  // Only for the files the import paired with a track (#773): another file
  // with an edit pending is not on the release. With no track ticked, the
  // album-only import goes to every selected file, and so does the cover.
  const image = coverCache.get(cover.id) || null;
  const paired = selection.tracks.length ? paths.slice(0, selection.tracks.length) : paths;
  setPendingImportCover(image ? { cover: image, paths: paired } : null);
  // No plain render here: `previewEdits` stages the plan and repaints the
  // table as a diff a moment later, so rendering first only builds a few
  // thousand rows to throw them away (#186).
  refreshFieldEditor();
  await hooks.previewEdits();
  // The cover has to be named. The table shows changes per column and
  // artwork has none, so a file that only gains a cover is a staged row that
  // says nothing — this line is the only place a few hundred KB about to be
  // written gets announced (#207).
  const covered = (previewPlan?.changes || []).filter((c) => c.cover_change).length;
  return { merged, covered, kept };
}

// ---- wire up ----
// The one search/stop button toggles by state (#111): stop while a search is
// working, otherwise start one. Enter always starts a search.
el("discogs-search").addEventListener("click", () => {
  if (searchBusy()) stopLoading();
  else discogsSearch();
});
el("discogs-query").addEventListener("keydown", (e) => e.key === "Enter" && discogsSearch());
el("query-presets").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleQueryPresets();
});
document.addEventListener("click", (e) => {
  const menu = el("query-preset-menu");
  if (!menu.hidden && !menu.contains(e.target)) closeQueryPresets();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") closeQueryPresets();
});
el("load-more").addEventListener("click", () => {
  autoMorePaused = false; // asked for again: scrolling may take over once more
  loadMoreResults();
});
{
  const scroller = onlineScroller();
  if (scroller) {
    scroller.addEventListener(
      "scroll",
      () => {
        scrolledSinceLoad = true;
        maybeLoadMoreOnScroll();
      },
      { passive: true },
    );
    scroller.addEventListener(
      "wheel",
      (e) => {
        if (e.deltaY <= 0 || e.ctrlKey) return; // up, or a pinch zoom
        const now = Date.now();
        const quiet = now >= wheelQuietUntil;
        wheelQuietUntil = now + WHEEL_QUIET_MS;
        if (!quiet || wheelPending || autoMorePaused || !searchHasMore || searchBusy()) return;
        if (listOverflows()) return; // the scroll path above handles it
        wheelPending = true;
        Promise.resolve(loadMoreResults()).finally(() => {
          wheelPending = false;
          wheelQuietUntil = Date.now() + WHEEL_QUIET_MS;
        });
      },
      { passive: true },
    );
    // A card opening or the panel resizing decides whether the list scrolls,
    // and so whether the button is needed.
    if (window.ResizeObserver) new ResizeObserver(() => updateLoadMoreUi()).observe(el("release-list"));
  }
}
el("search-per-page").addEventListener("change", (e) => {
  const v = parseInt(e.target.value, 10);
  try {
    localStorage.setItem(PERPAGE_STORAGE_KEY, String(v));
  } catch (err) {
    /* localStorage unavailable — preference just won't persist */
  }
  // Re-run from page 1 at the new page size if we already have results.
  if (releaseCandidates.length) discogsSearch();
});

el("release-sort").value = releaseSort;
el("release-sort").addEventListener("change", (e) => {
  releaseSort = e.target.value === "fit" ? "fit" : "found";
  try {
    localStorage.setItem(SORT_STORAGE_KEY, releaseSort);
  } catch (err) {
    /* localStorage unavailable — preference just won't persist */
  }
  sortReleaseCards(true);
  // With the chips off nothing was compared so far.
  if (releaseSort === "fit") scheduleFitPairing();
});

// Media-type filter (#103): re-run the search from page 1 when it changes and
// there's already a query in play.
el("search-format").addEventListener("change", () => {
  if (releaseCandidates.length || el("discogs-query").value.trim()) discogsSearch();
});

// One delegated handler for every card interaction (they're re-rendered often).
el("release-list").addEventListener("click", (e) => {
  // The catalogue chip opens the release's provider page (#92) in both layouts;
  // caught before the tile/card handlers so it never also expands/switches.
  if (e.target.closest(".rb-catno")) {
    const host = e.target.closest("[data-id]");
    if (host) openReleasePage(host.dataset.id);
    return;
  }
  const card = e.target.closest(".release-card");
  if (!card) return;
  const act = e.target.closest("[data-act]")?.dataset.act;
  if (act === "save-menu") {
    // Split-button caret: toggle this card's save menu, closing any other.
    const menu = card.querySelector(".tk-save-menu");
    e.stopPropagation();
    document.querySelectorAll(".tk-save-menu").forEach((m) => {
      if (m !== menu) m.hidden = true;
    });
    if (menu) menu.hidden = !menu.hidden;
  } else if (act === "automatch") {
    // One button, two rules (#191), alternating (#199): the label is the rule
    // the next press will use, and each press offers the other one back.
    if (armedByLength.has(card.dataset.id)) matchByLength(card);
    else autoMatchToRelease(card);
  } else if (act === "embed") {
    embedCoverFrom(card);
  } else if (act === "save-cover" || act === "save-all") {
    // Reached either from the plain single-image button or a menu item; dismiss
    // the menu so it doesn't hang open over the toast.
    const menu = card.querySelector(".tk-save-menu");
    if (menu) menu.hidden = true;
    saveReleaseImages(card, act === "save-all");
  } else if (act === "import") {
    importRelease(card);
  } else if (act === "wait-keep" || act === "wait-unpair" || act === "wait-length" || act === "wait-title") {
    const state = tracklistState.get(card);
    if (state) resolveWait(card, state.focus, act.slice(5));
  } else if (act === "wait-prev" || act === "wait-next") {
    stepWait(card, act === "wait-next" ? 1 : -1);
  } else if (e.target.closest(".release-tracklist td[data-wait]")) {
    // A marked row shows its waiting pair in the bar above the list.
    focusWait(card, Number(e.target.closest("td[data-wait]").dataset.wait));
  } else if (e.target.closest(".release-tracklist tr.tk-section")) {
    // A disc heading ticks or unticks the tracks under it (#794).
    toggleSection(card, Number(e.target.closest("tr.tk-section").dataset.k));
  } else if (e.target.closest(".release-head")) {
    toggleCard(card);
  }
});

// Enter or Space on a disc heading does what a click does (#794).
el("release-list").addEventListener("keydown", (e) => {
  if (e.key !== "Enter" && e.key !== " ") return;
  const label = e.target.closest?.(".release-tracklist .tk-section-label");
  const card = label?.closest(".release-card");
  if (!card) return;
  e.preventDefault();
  const k = label.closest("tr.tk-section").dataset.k;
  toggleSection(card, Number(k));
  // The rows were drawn again, so the focus goes back to the same heading.
  card.querySelector(`.release-tracklist tr.tk-section[data-k="${k}"] .tk-section-label`)?.focus();
});

// Live "N / M selected" as track checkboxes toggle, plus the master checkbox
// that replaced the Enable all / Disable all pair: it drives every row from one
// control and re-derives its own tri-state from the tally.
el("release-list").addEventListener("change", (e) => {
  const card = e.target.closest(".release-card");
  if (!card) return;
  const state = tracklistState.get(card);
  if (!state) return;
  if (e.target.matches(".tk-selall-box")) {
    state.checked.fill(e.target.checked ? 1 : 0);
    renderWindow(card, true);
    updateTracklistCount(card);
  } else if (e.target.matches(".release-tracklist tbody .tk-lead input")) {
    const i = Number(e.target.dataset.i);
    // Unticking a track whose pair waits is the same answer as Unpair: the
    // file leaves the pairing instead of sliding onto the next ticked track.
    if (!e.target.checked && state.waits.has(i)) {
      resolveWait(card, i, "unpair");
      return;
    }
    state.checked[i] = e.target.checked ? 1 : 0;
    updateTracklistCount(card);
  }
});

// Outside-click closes an open save menu, matching the Columns/Presets popovers.
document.addEventListener("click", (e) => {
  document.querySelectorAll(".tk-save-menu:not([hidden])").forEach((menu) => {
    if (!menu.contains(e.target) && !e.target.closest('[data-act="save-menu"]')) menu.hidden = true;
  });
});

// A language switch: the cards and their open tracklists are built at run time, so
// they are drawn again from the cache (#476).
function retranslateOnline() {
  if (releaseCandidates.length > 0) renderReleaseList();
}

export { findOnline, importSelection, importTrack, stageImport, loadSavedToken, refreshReleaseMatches, retranslateOnline, searchBusy, searchPerPage, stopLoading };

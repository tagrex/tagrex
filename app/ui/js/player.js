// The preview player (#30, #143 split it out of app.js).
//
// Playback is native (rodio backend): this module sends commands and polls the
// backend's status, and everything about the transport — the queued next track,
// repeat, volume, the seek drag — is its own business. The rest of the UI only
// asks it to start a track or show the bar.
import { el, fileName, ico, placeFloating, toast } from "./dom.js";
import { t } from "./i18n.js";
import { hooks } from "./hooks.js";
import { invoke } from "./invoke.js";
import { tracks, selection, activeRowPath } from "./state.js";

const tracksBody = el("tracks-body");
const playerBar = el("player");
const plToggle = el("pl-toggle");
const plStop = el("pl-stop");
const plTitle = el("pl-title");
const plSeek = el("pl-seek");
const plTime = el("pl-time");
const plWave = el("pl-wave");
const plCover = el("pl-cover");
const plCoverImg = el("pl-cover-img");

// Playback runs in the native (rodio) backend; the UI mirrors its polled
// status. `playingPath` is the track the backend reports as current, `plPaused`
// its pause state, `plDuration` the current track's length (for the seek math).
let playingPath = null;
let plPaused = false;
let plDuration = 0;
// True while the user is dragging the seek slider, so status polls don't fight
// the drag.
let plSeeking = false;
// The track a refused seek was already reported for (#190), so the message is
// shown once rather than on every poll.
let seekRefusedFor = null;
// Poll timer handle (one interval once a library is open).
let plPollTimer = null;
// The waveform behind the seek bar (#101): the buckets themselves, and which
// track they are for. The backend decodes the file to get them, which takes
// long enough to matter, so an answer that arrives after the track has moved on
// is thrown away rather than painted over the wrong track.
let wavePeaks = null;
let waveFor = null;
// Where the playhead is, kept because the canvas is redrawn on resize and on a
// drag, not only when a status poll brings a new position.
let plPosition = 0;

/// How opaque the part of the track that has not played yet is drawn.
const UNPLAYED_ALPHA = 0.5;

// What the system's Now Playing was last told (#218): the track, its state and
// where playback was at that moment. The system runs its own clock from there,
// so it is told again only when the picture would otherwise go wrong.
let published = null;

// Ask for the waveform of `path`, and paint it if it is still the track playing
// when it arrives. A failure is silent: a missing picture is cosmetic, and a
// file that cannot be decoded here is one the player has already complained
// about.
async function loadWaveform(path) {
  waveFor = path;
  try {
    const peaks = await invoke("waveform", { path });
    if (waveFor !== path || playingPath !== path) return;
    wavePeaks = peaks;
    drawWave();
  } catch {
    if (waveFor === path) wavePeaks = null;
  }
}

// A different track is now the current one: drop the old picture before asking
// for the new one, so the bar is never showing one track's envelope under
// another's playhead.
//
// Called from BOTH places a track can change, which is not one place: starting
// one from the UI sets `playingPath` optimistically (see `playTrack`), so the
// poll's own change branch never fires for it and only sees the backend
// advancing the queue by itself.
function beginWaveform(path) {
  wavePeaks = null;
  plPosition = 0;
  drawWave();
  loadWaveform(path);
}

// One CSS custom property, resolved now. Read at draw time rather than cached:
// the theme can change under the player, and this runs a few times a second at
// most.
function themeColor(name, fallback) {
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return value || fallback;
}

// Paint the envelope, the played part of it, and the playhead.
//
// Mirrored around the middle, one bar every two device-independent pixels, each
// bar the loudest bucket it covers — so widening the window shows more detail
// and narrowing it never drops a peak. With no peaks (still decoding, or a file
// that would not decode) it draws the centre line alone, which reads as "no
// picture" rather than as an empty track.
function drawWave() {
  const wrap = plWave.parentElement;
  const width = Math.max(1, Math.round(wrap.clientWidth));
  const height = Math.max(1, Math.round(wrap.clientHeight));
  const dpr = window.devicePixelRatio || 1;
  // Drawn in DEVICE pixels (#469). Bars one logical pixel wide, placed at logical
  // multiples of two, landed between device pixels on a scale such as 1.25 or
  // 1.5 and came out at uneven widths and brightness. Here a bar and the gap
  // after it are the same whole number of device pixels, and so is the playhead.
  const pw = Math.max(1, Math.round(width * dpr));
  const ph = Math.max(1, Math.round(height * dpr));
  if (plWave.width !== pw || plWave.height !== ph) {
    plWave.width = pw;
    plWave.height = ph;
  }
  const ctx = plWave.getContext("2d");
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, pw, ph);

  const unit = Math.max(1, Math.round(dpr));
  const played = plDuration > 0 ? Math.min(1, Math.max(0, plPosition / plDuration)) : 0;
  const middle = Math.round(ph / 2);
  // The unplayed half is drawn in the muted TEXT colour rather than the border
  // colour: a border is meant to be barely there, and at bar width it left the
  // rest of the track nearly invisible in both themes. Half opacity keeps it
  // quieter than the played part without disappearing into the panel.
  const behind = themeColor("--muted", "#454c58");
  const ahead = themeColor("--accent", "#0b6b53");

  if (!wavePeaks || !wavePeaks.length) {
    ctx.globalAlpha = UNPLAYED_ALPHA;
    ctx.fillStyle = behind;
    ctx.fillRect(0, middle - Math.floor(unit / 2), pw, unit);
    ctx.globalAlpha = 1;
    if (played > 0) {
      ctx.fillStyle = ahead;
      ctx.fillRect(0, middle - Math.floor(unit / 2), Math.round(pw * played), unit);
    }
    return;
  }

  // Mirrored around the middle, one bar every two units, each bar the loudest
  // bucket it covers.
  const pitch = unit * 2;
  const bars = Math.max(1, Math.floor(pw / pitch));
  const playedX = pw * played;
  for (let bar = 0; bar < bars; bar += 1) {
    const from = Math.floor((bar * wavePeaks.length) / bars);
    const to = Math.max(from + 1, Math.floor(((bar + 1) * wavePeaks.length) / bars));
    let peak = 0;
    for (let i = from; i < to && i < wavePeaks.length; i += 1) {
      if (wavePeaks[i] > peak) peak = wavePeaks[i];
    }
    // A bar of at least one unit each side of the middle, so a silent passage is
    // still a line rather than a gap in the bar.
    const half = Math.max(unit, Math.round((peak / 255) * (ph / 2 - unit)));
    const x = bar * pitch;
    // A bar counts as played once the playhead has ENTERED it. Requiring the
    // whole bar to be behind the head left the one under it grey, which read as
    // the colour lagging a couple of pixels behind the cursor.
    const done = x < playedX;
    ctx.globalAlpha = done ? 1 : UNPLAYED_ALPHA;
    ctx.fillStyle = done ? ahead : behind;
    ctx.fillRect(x, middle - half, unit, half * 2);
  }
  ctx.globalAlpha = 1;
  // The playhead itself, so the boundary is readable even where the envelope is
  // flat and the two colours meet mid-bar.
  ctx.fillStyle = ahead;
  ctx.fillRect(Math.min(pw - unit, Math.round(playedX)), 0, unit, ph);
}

// ---- preview player ----
// Playback is native (rodio backend, #30): the UI sends commands and polls the
// backend's status. Gapless + auto-advance happen in the backend, which keeps
// the current + next track queued in one sink; the UI just feeds the next track
// whenever the current one changes.

function fmtTime(seconds) {
  if (!isFinite(seconds) || seconds < 0) seconds = 0;
  const m = Math.floor(seconds / 60);
  const s = Math.floor(seconds % 60);
  return `${m}:${String(s).padStart(2, "0")}`;
}

// Stop/seek only make sense with a loaded track; the play/pause button stays
// enabled even when idle so it can start the current track (#99 redesign).
function setPlayerControlsEnabled(on) {
  plTitle.disabled = !on; // nothing loaded, nothing to find in the table
  plStop.disabled = !on;
  plSeek.disabled = !on;
  el("pl-prev").disabled = !on;
  el("pl-next").disabled = !on;
}

// Playback volume: a pure display-side preference like the theme/font ones, so
// it lives in localStorage and is pushed to the backend on startup and on every
// change (the audio thread keeps it across sink rebuilds — see player.rs). Mute
// remembers the pre-mute level so unmuting returns where you were.
const VOLUME_STORAGE_KEY = "tagrex.volume";
let volumeBeforeMute = 1;
function storedVolume() {
  try {
    const v = parseFloat(localStorage.getItem(VOLUME_STORAGE_KEY));
    if (Number.isFinite(v)) return Math.min(1, Math.max(0, v));
  } catch (e) {
    /* fall through to the default */
  }
  return 1;
}
function applyVolume(level, { persist = true } = {}) {
  const v = Math.min(1, Math.max(0, level));
  invoke("player_set_volume", { level: v });
  el("pl-volume").value = String(Math.round(v * 100));
  el("pl-mute").innerHTML = ico(v === 0 ? "volume-off" : "volume");
  const label = v === 0 ? t("player.unmute") : t("player.mute");
  el("pl-mute").title = label;
  el("pl-mute").setAttribute("aria-label", label);
  // The button on the bar carries the same glyph: the slider is folded away, so
  // this is the only place muted can be read without opening anything.
  el("pl-volume-btn").innerHTML = ico(v === 0 ? "volume-off" : "volume");
  const barLabel = v === 0 ? t("player.volumeMuted") : t("player.volumeLevel", { percent: Math.round(v * 100) });
  el("pl-volume-btn").title = barLabel;
  el("pl-volume-btn").setAttribute("aria-label", barLabel);
  if (v > 0) volumeBeforeMute = v;
  if (persist) {
    try {
      localStorage.setItem(VOLUME_STORAGE_KEY, String(v));
    } catch (e) {
      /* localStorage unavailable — preference just won't persist */
    }
  }
}

// What the player row calls the current track. Tags beat the file name — the
// point of playing a track here is usually to check it against its tags, and
// "Wish Mountain — Radio" answers that where "102_wish_mountain_-_radio.mp3"
// doesn't. Falls back to the file name when the tags are empty or the row isn't
// in the current table (a filtered-out or already-closed library).
function playerLabel(path) {
  const t = tracks.find((x) => x.path === path);
  const artist = ((t && t.tags && t.tags.artist) || "").trim();
  const title = ((t && t.tags && t.tags.title) || "").trim();
  if (artist && title) return `${artist} — ${title}`;
  return title || fileName(path);
}

// The player row is on screen at all times (#884), idle with its controls
// disabled while nothing is loaded, so the bottom of the window keeps its shape
// when playback starts and stops. (#31 kept it up too; for a while it came and
// went with a track, a Play stand-in taking its place in the status bar.)

// Arm the player (once a library is open): its Play button becomes available
// and status polling starts.
function showPlayerBar() {
  playerIdle();
  plToggle.disabled = false; // usable even when idle: starts the current track
  if (!plPollTimer) plPollTimer = setInterval(pollPlayerStatus, 300);
}

// Reset the UI to its idle, no-track state: controls disabled, placeholder
// title, zeroed time. The bar stays visible (#31). Used on stop, end of list,
// and when opening a library.
function playerIdle() {
  playingPath = null;
  plPaused = false;
  plDuration = 0;
  plTitle.textContent = t("player.noTrack");
  // On screen while idle, so a language switch has to repaint it.
  plTitle.dataset.i18n = "player.noTrack";
  plTitle.title = "";
  plTime.textContent = "0:00 / 0:00";
  plSeek.value = "0";
  plToggle.innerHTML = ico("play");
  // Nothing loaded, nothing to draw (#101).
  wavePeaks = null;
  waveFor = null;
  plPosition = 0;
  drawWave();
  clearPlayerCover(); // #275
  publishNowPlaying(0); // #218: nothing is playing any more
  playerBar.classList.add("idle");
  setPlayerControlsEnabled(false);
  markPlayingRow();
}

// The path of the next visible row after `path` in the current table order
// (respecting sort/filter/manual reorder), or null if `path` is the last one.
// The table is windowed (#189), so the rows are no longer the list — the
// renderer's model is, and it already excludes group headers (which carry no
// path) and the files inside a collapsed folder.
function stepVisiblePath(path, delta) {
  const paths = hooks.navigablePaths();
  const i = paths.indexOf(path);
  if (i < 0) return null;
  return paths[i + delta] ?? null;
}
function nextVisiblePath(path) {
  return stepVisiblePath(path, 1);
}
function prevVisiblePath(path) {
  return stepVisiblePath(path, -1);
}
function firstVisiblePath() {
  return hooks.navigablePaths()[0] ?? null;
}

// Repeat: off / all (wrap at the end of the list) / one (loop this track). It
// works by changing what gets primed as the gapless "next" rather than by
// intercepting the end of playback, so the backend queue stays the single
// mechanism for continuing.
const REPEAT_STORAGE_KEY = "tagrex.repeat";
const REPEAT_MODES = ["off", "all", "one"];
let repeatMode = (() => {
  try {
    const v = localStorage.getItem(REPEAT_STORAGE_KEY);
    return REPEAT_MODES.includes(v) ? v : "off";
  } catch (e) {
    return "off";
  }
})();
function queuedAfter(path) {
  if (repeatMode === "one") return path;
  return nextVisiblePath(path) || (repeatMode === "all" ? firstVisiblePath() : null);
}
function applyRepeatMode(mode) {
  repeatMode = REPEAT_MODES.includes(mode) ? mode : "off";
  const btn = el("pl-repeat");
  btn.classList.toggle("active", repeatMode !== "off");
  btn.innerHTML = ico("repeat") + (repeatMode === "one" ? `<span class="pl-repeat-one">1</span>` : "");
  const label =
    repeatMode === "off"
      ? t("player.repeatOff")
      : repeatMode === "all"
        ? t("player.repeatAll")
        : t("player.repeatOne");
  btn.title = label;
  btn.setAttribute("aria-label", label);
  try {
    localStorage.setItem(REPEAT_STORAGE_KEY, repeatMode);
  } catch (e) {
    /* localStorage unavailable — preference just won't persist */
  }
}

// Start playing `path`. Clicking the already-current track toggles play/pause.
// Also primes the next visible track so the backend can play it gaplessly.
// The now-playing cover (#275). Reading it is async and a fast Next/auto-advance
// can start a second read before the first returns, so a generation token drops
// any answer that a newer track has superseded — the bar never shows the cover of
// a track that is no longer playing.
let coverGen = 0;
async function setPlayerCover(path) {
  const gen = ++coverGen;
  // The cover SLOT is always reserved (#289): only its art is toggled, so the
  // transport never shifts as covers come and go. Clear immediately so a switch
  // never shows the previous track's cover, then reveal this track's art if any.
  plCover.classList.remove("has-art");
  plCoverImg.removeAttribute("src");
  try {
    // The track's EMBEDDED front cover (read_cover_image reads an external image
    // file to embed, not a track's own art). Its own call, off the library's
    // queue: through the editor's read_cover_summary it waited behind every
    // other library command and showed up seconds into the track (#942).
    const front = await invoke("read_track_cover", { path });
    if (gen !== coverGen) return; // a newer track took over
    if (front && front.data_base64) {
      plCoverImg.src = `data:${front.mime};base64,${front.data_base64}`;
      plCover.classList.add("has-art");
    }
  } catch (e) {
    /* leave the slot transparent */
  }
}
function clearPlayerCover() {
  coverGen++; // cancel any in-flight read
  plCover.classList.remove("has-art");
  plCoverImg.removeAttribute("src");
}

function playTrack(path) {
  if (path === playingPath) {
    togglePlay();
    return;
  }
  invoke("player_play", { path });
  // No eager priming: the backend raises wants_next near the end of the track
  // and the poll answers it then, so a Repeat/queue change made mid-track still
  // decides what plays next (an appended source can't be taken back).
  // Optimistic UI; the next poll confirms from the backend.
  playingPath = path;
  plPaused = false;
  plTitle.textContent = playerLabel(path);
  delete plTitle.dataset.i18n;
  plTitle.title = `${path}\n${t("player.findTrack")}`;
  playerBar.classList.remove("idle");
  setPlayerControlsEnabled(true);
  markPlayingRow();
  beginWaveform(path); // #101 — and this is the path most tracks start on
  setPlayerCover(path); // #275
}

function togglePlay() {
  if (!playingPath) return;
  plPaused = !plPaused;
  invoke(plPaused ? "player_pause" : "player_resume", {});
  markPlayingRow();
}

// Manual stop returns the bar to its idle state (still visible, #31).
function stopPlayback() {
  invoke("player_stop", {});
  playerIdle();
}

// Reflect the active track + play/pause state in the table without a full
// re-render (which would drop pending edits mid-typing).
function markPlayingRow() {
  // DEDUPLICATOR's results play their copies too (#981).
  document.querySelectorAll("#tracks-body tr, #dup-results tr.dup-file").forEach((tr) => {
    tr.classList.toggle("playing", tr.dataset.path === playingPath);
  });
  plToggle.innerHTML = ico(playingPath && !plPaused ? "pause" : "play");
}

// Poll the backend and mirror its state. When the current track changes (a
// gapless transition, i.e. auto-advance #29), update the UI and feed the next
// track; when it wants a next track but none is queued, feed it too.
async function pollPlayerStatus() {
  let st;
  try {
    st = await invoke("player_status", {});
  } catch (e) {
    return;
  }
  const changed = st.path !== playingPath;
  playingPath = st.path;
  plPaused = st.is_paused;

  if (!st.path) {
    // Backend drained (end of list or stopped): go idle unless already idle.
    if (!playerBar.classList.contains("idle")) playerIdle();
    return;
  }

  if (changed) {
    plTitle.textContent = playerLabel(st.path);
    delete plTitle.dataset.i18n;
    plTitle.title = `${st.path}\n${t("player.findTrack")}`;
    playerBar.classList.remove("idle");
    setPlayerControlsEnabled(true);
    markPlayingRow();
    beginWaveform(st.path); // the backend advanced the queue on its own (#101)
    setPlayerCover(st.path); // #275
  }
  // Keep the queue primed for gapless continuation.
  if (st.wants_next) {
    const next = queuedAfter(st.path);
    if (next) invoke("player_set_next", { path: next });
  }
  // A decoder that refuses to seek leaves the clock where the audio actually is
  // (#190), so the bar snaps back on the next poll by itself — all that is
  // missing is why, said once per track rather than on every poll.
  if (st.seek_refused && seekRefusedFor !== st.path) {
    seekRefusedFor = st.path;
    toast(t("toast.player.noSeek"), true);
  } else if (!st.seek_refused && seekRefusedFor === st.path) {
    seekRefusedFor = null;
  }
  plDuration = st.duration_secs || 0;
  if (!plSeeking) {
    plPosition = st.position_secs || 0;
    plSeek.value = plDuration
      ? String(Math.round((st.position_secs / plDuration) * 1000))
      : "0";
    drawWave();
  }
  plTime.textContent = `${fmtTime(st.position_secs)} / ${fmtTime(plDuration)}`;
  plToggle.innerHTML = ico(plPaused ? "play" : "pause");
  if (nowPlayingStale(st.position_secs)) publishNowPlaying(st.position_secs);
}

// The system media session (#218): the Mac's media keys, the Now Playing widget
// and headphone controls. The system only sends those to the app that says what
// it is playing, so every change of track, state or position is reported here,
// from the same poll that keeps the bar in step.
function nowPlayingTags() {
  const track = tracks.find((x) => x.path === playingPath);
  const tags = (track && track.tags) || {};
  return {
    title: (tags.title || "").trim() || fileName(playingPath),
    artist: (tags.artist || "").trim(),
    album: (tags.album || "").trim(),
  };
}

function publishNowPlaying(position) {
  if (!playingPath) {
    if (published && published.path === null) return;
    published = { path: null };
    invoke("media_session_update", {
      now: { state: "stopped", path: null, title: "", artist: "", album: "", duration_secs: 0, position_secs: 0 },
    }).catch(() => {});
    return;
  }
  const tags = nowPlayingTags();
  published = {
    path: playingPath,
    paused: plPaused,
    duration: plDuration,
    label: `${tags.title}\n${tags.artist}\n${tags.album}`,
    position,
    at: performance.now(),
  };
  invoke("media_session_update", {
    now: {
      state: plPaused ? "paused" : "playing",
      path: playingPath,
      ...tags,
      duration_secs: plDuration,
      position_secs: position,
    },
  }).catch(() => {});
}

// Whether the system's picture has drifted from the player's: another track, a
// pause, a length that was not known yet, edited tags, or a position that jumped
// — a seek, from the bar or from the system's own widget.
function nowPlayingStale(position) {
  if (!published || published.path !== playingPath) return true;
  if (published.paused !== plPaused || published.duration !== plDuration) return true;
  const tags = nowPlayingTags();
  if (published.label !== `${tags.title}\n${tags.artist}\n${tags.album}`) return true;
  const expected = published.position + (plPaused ? 0 : (performance.now() - published.at) / 1000);
  return Math.abs(position - expected) > 2;
}

// A remote command from the system, handled as the matching control would be —
// except that Play resumes the paused track. The bar's button plays the selected
// row when paused, which is a choice made on screen; a media key is pressed
// without looking, and after Next the selection is still the first track.
function onMediaControl(control) {
  switch (control && control.action) {
    case "toggle":
      if (playingPath) togglePlay();
      else playPauseFromBar();
      break;
    case "play":
      if (playingPath && plPaused) togglePlay();
      else if (!playingPath) playPauseFromBar();
      break;
    case "pause":
      if (playingPath && !plPaused) togglePlay();
      break;
    case "stop":
      if (playingPath) stopPlayback();
      break;
    case "next":
      el("pl-next").click();
      break;
    case "previous":
      el("pl-prev").click();
      break;
    case "seek":
      if (playingPath && Number.isFinite(control.position_secs)) {
        seekTo(control.position_secs);
      }
      break;
  }
}

// The track the bottom Play button starts when nothing is playing: the active
// (last-clicked / keyboard) row, else the first selected, else the top of the
// list — then the backend auto-advances down the list to the end (#99 redesign,
// the per-row play button was removed).
function currentPlayTarget() {
  const paths = hooks.navigablePaths();
  if (!paths.length) return null;
  if (activeRowPath && paths.includes(activeRowPath)) return activeRowPath;
  return paths.find((path) => selection.has(path)) ?? paths[0];
}

function playPauseFromBar() {
  // While actually playing, the button is a pause button — pause the current
  // track (don't jump to whatever row is selected).
  if (playingPath && !plPaused) {
    togglePlay();
    return;
  }
  // Paused or idle, the button is a play button: play the current target.
  // playTrack() resumes when the target IS the paused track, and switches to it
  // otherwise — so pausing A, selecting B, then Play now plays B (not A).
  const path = currentPlayTarget();
  if (path) playTrack(path);
  else if (playingPath) togglePlay();
}

plToggle.addEventListener("click", playPauseFromBar);
plStop.addEventListener("click", stopPlayback);
// While dragging, show the target time locally and suppress poll overrides;
// commit the seek to the backend on release.
plSeek.addEventListener("input", () => {
  plSeeking = true;
  const target = (Number(plSeek.value) / 1000) * plDuration;
  plTime.textContent = `${fmtTime(target)} / ${fmtTime(plDuration)}`;
  // The playhead follows the drag rather than waiting for the release: the
  // point of a waveform is aiming at something you can see.
  plPosition = target;
  drawWave();
});
// Prev/Next step through the same playable files the gapless queue uses. At an
// end they wrap only when Repeat all is on, matching what auto-advance does.
el("pl-prev").addEventListener("click", () => {
  if (!playingPath) return;
  const target =
    prevVisiblePath(playingPath) || (repeatMode === "all" ? hooks.navigablePaths().at(-1) ?? null : null);
  if (target) playTrack(target);
});
el("pl-next").addEventListener("click", () => {
  if (!playingPath) return;
  const target = nextVisiblePath(playingPath) || (repeatMode === "all" ? firstVisiblePath() : null);
  if (target) playTrack(target);
});
el("pl-repeat").addEventListener("click", () => {
  applyRepeatMode(REPEAT_MODES[(REPEAT_MODES.indexOf(repeatMode) + 1) % REPEAT_MODES.length]);
});
el("pl-volume").addEventListener("input", (e) => {
  applyVolume(Number(e.target.value) / 100);
});

// ---- the volume popover ----
// The slider held a fixed strip of the row to be used for a few seconds at a
// time, and the row is where the waveform wants every pixel it can get. Folded
// behind its own button, placed with the same helper every other popover uses.
const volumePop = el("pl-volume-pop");

function closeVolume() {
  volumePop.hidden = true;
  el("pl-volume-btn").setAttribute("aria-expanded", "false");
}

function toggleVolume() {
  if (!volumePop.hidden) {
    closeVolume();
    return;
  }
  volumePop.hidden = false;
  el("pl-volume-btn").setAttribute("aria-expanded", "true");
  // Left-aligned now that the volume control sits with the transport on the left
  // of the bar (#290), so the popover opens rightward into the player, not off
  // the window's left edge.
  placeFloating(volumePop, el("pl-volume-btn"), { align: "left" });
  el("pl-volume").focus();
}

// The title answers "which row is this?" — a real question after a few minutes
// of listening, and the bar is the only thing that knows. Selects the track and
// scrolls it into view; says so when the file is not in the open library, which
// happens after opening a different folder while playback carries on.
plTitle.addEventListener("click", () => {
  if (!playingPath) return;
  if (!hooks.revealPath(playingPath)) {
    toast(t("toast.player.gone"));
  }
});

el("pl-volume-btn").addEventListener("click", (e) => {
  e.stopPropagation();
  toggleVolume();
});
document.addEventListener("mousedown", (e) => {
  if (!volumePop.hidden && !e.target.closest(".pl-vol")) closeVolume();
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !volumePop.hidden) {
    closeVolume();
    el("pl-volume-btn").focus();
  }
});
window.addEventListener("resize", () => {
  if (!volumePop.hidden) placeFloating(volumePop, el("pl-volume-btn"), { align: "right" });
});
el("pl-mute").addEventListener("click", () => {
  const cur = Number(el("pl-volume").value) / 100;
  applyVolume(cur > 0 ? 0 : volumeBeforeMute || 1);
});
plSeek.addEventListener("change", () => {
  const secs = (Number(plSeek.value) / 1000) * plDuration;
  seekTo(secs);
  plSeeking = false;
});

// How close to the end the backend starts asking for the next track
// (`PRIME_LEAD_SECS` in crates/player).
const PRIME_LEAD_SECS = 5;

// Seek within the current track (#528). The next track is queued when a status
// poll sees the end coming, and a seek into the last fraction of a second — the
// waveform's last slice — can end the track before that poll comes round, which
// left nothing to play and stopped. So a seek that close to the end queues the
// next track itself first; the backend ignores it when one is already queued.
async function seekTo(secs) {
  if (playingPath && plDuration && plDuration - secs <= PRIME_LEAD_SECS) {
    const next = queuedAfter(playingPath);
    if (next) await invoke("player_set_next", { path: next });
  }
  invoke("player_seek", { secs });
}

// Whether `path` is the track the backend reports as playing. The file table
// tints that row as it renders, and the transport state is this module's.
function isPlayingPath(path) {
  return path === playingPath;
}

// A canvas keeps its pixels, not its layout, so the picture is redrawn whenever
// the bar's width changes. An observer on the element rather than a window
// resize listener: the bar also grows when the mode panel is collapsed or the
// splitter is dragged, and neither of those is a window resize.

// The same goes for a colour change: the picture is made of --muted and --accent
// read at draw time, so a new theme or accent repaints it at once (#433).
document.addEventListener("tagrex:appearance", drawWave);

if (window.ResizeObserver) {
  new ResizeObserver(() => drawWave()).observe(plWave.parentElement);
} else {
  window.addEventListener("resize", drawWave);
}

// The transport's own persisted state, restored as the module loads — it used
// to sit in app.js's start-up block, but nothing outside needs to know that a
// repeat mode or a volume was remembered.
applyRepeatMode(repeatMode);
applyVolume(storedVolume(), { persist: false });

const tauriEvents = window.__TAURI__ && window.__TAURI__.event;
if (tauriEvents) tauriEvents.listen("tagrex://media-control", (e) => onMediaControl(e.payload));

// On screen from launch (#884), idle until a library is open; showPlayerBar
// then arms its Play button.
playerBar.classList.add("idle");
plTitle.textContent = t("player.noTrack");
plTitle.dataset.i18n = "player.noTrack";
setPlayerControlsEnabled(false);
plToggle.disabled = true;

// The output device (#999): a choice of this machine, like the volume, so it
// lives in localStorage and is pushed to the backend at startup and on change.
// Empty means the system's default output.
const OUTPUT_STORAGE_KEY = "tagrex.audioOutput";
// Its name, kept beside it to name a device that is not connected.
const OUTPUT_NAME_STORAGE_KEY = "tagrex.audioOutputName";
function audioOutputName() {
  try {
    return localStorage.getItem(OUTPUT_NAME_STORAGE_KEY) || "";
  } catch (e) {
    return "";
  }
}
function audioOutput() {
  try {
    return localStorage.getItem(OUTPUT_STORAGE_KEY) || "";
  } catch (e) {
    return "";
  }
}
function setAudioOutput(id, name = "") {
  try {
    if (id) localStorage.setItem(OUTPUT_STORAGE_KEY, id);
    else localStorage.removeItem(OUTPUT_STORAGE_KEY);
    if (id && name) localStorage.setItem(OUTPUT_NAME_STORAGE_KEY, name);
    else localStorage.removeItem(OUTPUT_NAME_STORAGE_KEY);
  } catch (e) {
    /* localStorage unavailable: the choice lasts until the app quits */
  }
  invoke("player_set_output", { id: id || null });
}
if (audioOutput()) invoke("player_set_output", { id: audioOutput() });

export { fmtTime, showPlayerBar, playTrack, isPlayingPath, audioOutput, audioOutputName, setAudioOutput };

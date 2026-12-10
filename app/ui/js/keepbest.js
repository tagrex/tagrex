// Which copy of a duplicate set to keep (#983).
//
// DEDUPLICATOR marks every copy of an exact set but the best one. The best is
// decided point by point, the first difference winning:
//   1. the copy in the most complete album folder, the one holding more of the
//      other tracks of its album, so a track is not pulled out of an assembled
//      release;
//   2. lossless over lossy;
//   3. the higher bitrate;
//   4. the longer;
//   5. more tag fields filled;
//   6. with a cover;
//   7. the shorter path.
// Copies equal on every point have no best, and their set is left unmarked.
//
// No imports, so the unit tests load it as it is. dedup.js gathers the facts.

// Formats that keep the whole signal. MP4 can hold either kind, so it is not
// counted here.
const LOSSLESS = new Set(["FLAC", "WAV", "AIFF", "APE", "WAVPACK"]);

// A copy's standing as numbers, higher is better, compared in order.
// `copy`: { albumFolder, format, bitrate, duration, tagsFilled, hasCover, path }.
function rankCopy(copy) {
  return [
    copy.albumFolder || 0,
    LOSSLESS.has(String(copy.format || "").toUpperCase()) ? 1 : 0,
    copy.bitrate || 0,
    copy.duration || 0,
    copy.tagsFilled || 0,
    copy.hasCover ? 1 : 0,
    -String(copy.path || "").length,
  ];
}

function compareRanks(a, b) {
  for (let i = 0; i < a.length; i += 1) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
}

// The index of the copy to keep, or -1 when there are fewer than two copies or
// the best ones are equal on every point.
function keepBest(copies) {
  if (copies.length < 2) return -1;
  const ranked = copies.map((copy, index) => ({ index, rank: rankCopy(copy) }));
  ranked.sort((x, y) => compareRanks(y.rank, x.rank));
  if (compareRanks(ranked[0].rank, ranked[1].rank) === 0) return -1;
  return ranked[0].index;
}

export { LOSSLESS, compareRanks, keepBest, rankCopy };

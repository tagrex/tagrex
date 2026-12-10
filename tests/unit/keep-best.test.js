import { test } from 'node:test';
import assert from 'node:assert/strict';

// keepbest.js has no imports, so it loads as it is.
const { keepBest, rankCopy } = await import('../../app/ui/js/keepbest.js');

const base = {
  albumFolder: 0,
  format: 'MP3',
  bitrate: 320,
  duration: 300,
  tagsFilled: 10,
  hasCover: true,
  path: '/music/a/track.mp3',
};
const copy = (over) => ({ ...base, ...over });

test('the copy in the more complete album folder is kept first (#983)', () => {
  // A lossless loose copy loses to the one inside its assembled release.
  const copies = [
    copy({ albumFolder: 0, format: 'FLAC', bitrate: 1000 }),
    copy({ albumFolder: 11, format: 'MP3', bitrate: 192 }),
  ];
  assert.equal(keepBest(copies), 1);
});

test('lossless beats lossy, then the higher bitrate (#983)', () => {
  assert.equal(keepBest([copy({ format: 'MP3', bitrate: 320 }), copy({ format: 'flac', bitrate: 900 })]), 1);
  assert.equal(keepBest([copy({ bitrate: 192 }), copy({ bitrate: 320 })]), 1);
  // MP4 may hold either kind, so it does not count as lossless.
  assert.equal(rankCopy(copy({ format: 'MP4' }))[1], 0);
  assert.equal(rankCopy(copy({ format: 'WavPack' }))[1], 1);
});

test('then the longer, more tags, a cover, the shorter path (#983)', () => {
  assert.equal(keepBest([copy({ duration: 299 }), copy({ duration: 300 })]), 1);
  assert.equal(keepBest([copy({ tagsFilled: 12 }), copy({ tagsFilled: 9 })]), 0);
  assert.equal(keepBest([copy({ hasCover: false }), copy({ hasCover: true })]), 1);
  assert.equal(keepBest([copy({ path: '/music/a/b/c/track.mp3' }), copy({ path: '/music/track.mp3' })]), 1);
});

test('an earlier point decides before a later one (#983)', () => {
  // A higher bitrate wins over more tags and a cover.
  const copies = [copy({ bitrate: 256, tagsFilled: 20 }), copy({ bitrate: 320, tagsFilled: 2, hasCover: false })];
  assert.equal(keepBest(copies), 1);
});

test('no best when the best copies are equal on every point (#983)', () => {
  assert.equal(keepBest([copy({}), copy({})]), -1);
  // Equal at the top, though a third copy is worse: still no clear best.
  assert.equal(keepBest([copy({}), copy({}), copy({ bitrate: 128 })]), -1);
  assert.equal(keepBest([copy({})]), -1);
  assert.equal(keepBest([]), -1);
});

test('missing facts count as the least (#983)', () => {
  assert.equal(keepBest([{ path: '/a/x.mp3' }, { path: '/a/x.mp3', bitrate: 128 }]), 1);
});

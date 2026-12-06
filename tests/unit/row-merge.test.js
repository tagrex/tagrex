import { test } from 'node:test';
import assert from 'node:assert/strict';

// rowmerge.js has no imports, so it loads as it is.
const { mergeTrackRows, naturalCompare } = await import('../../app/ui/js/rowmerge.js');

test('paths order the way the backend orders them (#943)', () => {
  // The same case as the backend's natural_cmp test.
  const paths = [
    '/m/CD2/1 Audio Track.aiff',
    '/m/CD1/10 Throw.aiff',
    '/m/CD1/2 Fired Up!.aiff',
    '/m/CD1/1 Five Moments.aiff',
    '/m/CD1/01 Intro.aiff',
    '/m/cd1/3 lower.aiff',
    '/m/CD10/1 x.aiff',
  ];
  assert.deepEqual([...paths].sort(naturalCompare), [
    // Equal numbers, so what follows them decides.
    '/m/CD1/1 Five Moments.aiff',
    '/m/CD1/01 Intro.aiff',
    '/m/CD1/2 Fired Up!.aiff',
    '/m/cd1/3 lower.aiff',
    '/m/CD1/10 Throw.aiff',
    '/m/CD2/1 Audio Track.aiff',
    '/m/CD10/1 x.aiff',
  ]);
  assert.equal(naturalCompare('a', 'a'), 0);
});

const row = (path, title = '') => ({ path, tags: { title } });
const paths = (list) => list.map((r) => r.path);

test('a row read again replaces the old one where it stands (#943)', () => {
  const list = [row('/m/b.mp3', 'old'), row('/m/a.mp3'), row('/m/c.mp3')];
  const merged = mergeTrackRows(list, ['/m/b.mp3'], [row('/m/b.mp3', 'new')]);
  assert.deepEqual(paths(merged), ['/m/b.mp3', '/m/a.mp3', '/m/c.mp3']);
  assert.equal(merged[0].tags.title, 'new');
  assert.equal(merged[1], list[1]);
});

test('a renamed file leaves its old path and takes its natural place (#943)', () => {
  const list = [row('/m/1 a.mp3'), row('/m/2 b.mp3'), row('/m/10 c.mp3')];
  const merged = mergeTrackRows(list, ['/m/1 a.mp3', '/m/9 a.mp3'], [row('/m/9 a.mp3')]);
  assert.deepEqual(paths(merged), ['/m/2 b.mp3', '/m/9 a.mp3', '/m/10 c.mp3']);
  // Undone, it comes back at the front.
  const back = mergeTrackRows(merged, ['/m/1 a.mp3', '/m/9 a.mp3'], [row('/m/1 a.mp3')]);
  assert.deepEqual(paths(back), ['/m/1 a.mp3', '/m/2 b.mp3', '/m/10 c.mp3']);
});

test('under a column sort new rows are left for the sort to place (#943)', () => {
  const list = [row('/m/c.mp3'), row('/m/a.mp3')];
  const merged = mergeTrackRows(list, ['/m/a.mp3', '/m/b.mp3'], [row('/m/a.mp3'), row('/m/b.mp3')], {
    natural: false,
  });
  assert.deepEqual(paths(merged), ['/m/c.mp3', '/m/a.mp3', '/m/b.mp3']);
});

test('a copy taken back leaves the list (#943)', () => {
  const list = [row('/m/a.mp3'), row('/out/a.mp3')];
  const merged = mergeTrackRows(list, ['/m/a.mp3', '/out/a.mp3'], [row('/m/a.mp3')]);
  assert.deepEqual(paths(merged), ['/m/a.mp3']);
});

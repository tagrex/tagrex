import { test } from 'node:test';
import assert from 'node:assert/strict';

// shownorder.js has no imports, so it loads as it is.
const { groupOrder, shownOrder } = await import('../../app/ui/js/shownorder.js');

const ROOT = '/m/Velvet Harbour';
const folderOf = (track) => track.path.slice(0, track.path.lastIndexOf('/'));
const sameLabel = (key) => key;
const baseName = (path) => path.slice(path.lastIndexOf('/') + 1);

// Frozen, so a function that sorts or edits the list it was given throws.
const listOf = (paths) => Object.freeze(paths.map((path) => Object.freeze({ path, tags: Object.freeze({}) })));
const pathsOf = (list) => list.map((track) => track.path);

const grouped = (over) => ({
  keyOf: folderOf,
  labelOf: sameLabel,
  sortDir: 0,
  placed: new Map(),
  ...over,
});
const matched = (id, paths) => paths.map((path) => [path, id]);

// Every selection of `paths`, each Set filled from the last file to the first,
// so an order taken from the Set is not the right one by luck.
function* selections(paths) {
  for (let bits = 0; bits < 2 ** paths.length; bits += 1) {
    yield new Set(paths.filter((_, i) => bits & (1 << i)).reverse());
  }
}

const numbers = (count) => Array.from({ length: count }, (_, i) => String(i + 1).padStart(2, '0'));

// Two discs whose files have the same numbers, as a sort by file name leaves
// them: the discs alternate, and which one comes first changes from row to row.
function twoDiscs() {
  const name = (n) => `${n} - Pier.mp3`;
  const mixed = numbers(17).flatMap((n, i) => {
    const pair = [`${ROOT}/cd2/${name(n)}`, `${ROOT}/cd1/${name(n)}`];
    return i % 3 === 2 ? pair.reverse() : pair;
  });
  const disc = (d) => numbers(17).map((n) => `${ROOT}/${d}/${name(n)}`);
  return { mixed, cd1: disc('cd1'), cd2: disc('cd2') };
}

test('a two-disc album sorted by file is taken disc after disc (#1059)', () => {
  const { mixed, cd1, cd2 } = twoDiscs();
  const list = listOf(mixed);
  assert.deepEqual(groupOrder(list, folderOf, sameLabel, 1), [`${ROOT}/cd1`, `${ROOT}/cd2`]);
  assert.deepEqual(shownOrder(list, new Set(mixed), grouped({ sortDir: 1 })), [...cd1, ...cd2]);
});

test('a descending sort turns the groups and keeps the rows of the list (#1059)', () => {
  const { mixed, cd1, cd2 } = twoDiscs();
  const list = listOf(mixed.toReversed());
  assert.deepEqual(groupOrder(list, folderOf, sameLabel, -1), [`${ROOT}/cd2`, `${ROOT}/cd1`]);
  assert.deepEqual(shownOrder(list, new Set(mixed), grouped({ sortDir: -1 })), [
    ...cd2.toReversed(),
    ...cd1.toReversed(),
  ]);
});

test('the rows of a group are never sorted again (#1059)', () => {
  // Sorted by another column, or moved by hand: the names say nothing.
  const list = listOf(['/m/B/03.mp3', '/m/A/09.mp3', '/m/B/01.mp3', '/m/A/02.mp3', '/m/B/02.mp3']);
  const all = new Set(pathsOf(list));
  const a = ['/m/A/09.mp3', '/m/A/02.mp3'];
  const b = ['/m/B/03.mp3', '/m/B/01.mp3', '/m/B/02.mp3'];
  assert.deepEqual(shownOrder(list, all, grouped({ sortDir: 1 })), [...a, ...b]);
  assert.deepEqual(shownOrder(list, all, grouped({ sortDir: -1 })), [...b, ...a]);
  assert.deepEqual(shownOrder(list, all, grouped({ sortDir: 0 })), [...b, ...a]);
});

test('sorted groups go by label in natural order (#1059)', () => {
  const dirs = ['/m/cd10', '/m/cd2', '/m/cd1', '/m/cd11'];
  const list = listOf(dirs.map((dir) => `${dir}/01.mp3`));
  const natural = ['/m/cd1', '/m/cd2', '/m/cd10', '/m/cd11'];
  assert.deepEqual(groupOrder(list, folderOf, sameLabel, 1), natural);
  assert.deepEqual(groupOrder(list, folderOf, sameLabel, -1), natural.toReversed());
  assert.deepEqual(
    shownOrder(list, new Set(pathsOf(list)), grouped({ sortDir: 1 })),
    natural.map((dir) => `${dir}/01.mp3`),
  );
});

test('natural order holds for case, accents and Cyrillic (#1059)', () => {
  const byAlbum = (names) =>
    groupOrder(
      names.map((album, i) => ({ path: `/m/${i}.mp3`, album })),
      (track) => track.album,
      sameLabel,
      1,
    );
  assert.deepEqual(byAlbum(['Zenith Yard', 'ember lane', 'Drift']), ['Drift', 'ember lane', 'Zenith Yard']);
  assert.deepEqual(byAlbum(['Zenith Yard', 'Élan Vert', 'Drift']), ['Drift', 'Élan Vert', 'Zenith Yard']);
  assert.deepEqual(byAlbum(['Диск 10', 'Диск 2', 'Альбом']), ['Альбом', 'Диск 2', 'Диск 10']);
});

test('the label decides the place of a sorted group, not the key (#1059)', () => {
  const labels = new Map([
    ['k1', 'Zenith Yard'],
    ['k2', 'Drift'],
    ['', 'No album'],
  ]);
  const list = [
    { path: '/m/1.mp3', key: 'k1' },
    { path: '/m/2.mp3', key: '' },
    { path: '/m/3.mp3', key: 'k2' },
    { path: '/m/4.mp3', key: '' },
  ];
  const keyOf = (track) => track.key;
  const labelOf = (key) => labels.get(key);
  assert.deepEqual(groupOrder(list, keyOf, labelOf, 1), ['k2', '', 'k1']);
  assert.deepEqual(groupOrder(list, keyOf, labelOf, -1), ['k1', '', 'k2']);
  assert.deepEqual(shownOrder(list, new Set(pathsOf(list)), grouped({ keyOf, labelOf, sortDir: 1 })), [
    '/m/3.mp3',
    '/m/2.mp3',
    '/m/4.mp3',
    '/m/1.mp3',
  ]);
});

test('with no sorted column the groups are in the order they first appear (#1059)', () => {
  const list = listOf(['/m/C/1.mp3', '/m/A/1.mp3', '/m/C/2.mp3', '/m/B/1.mp3', '/m/A/2.mp3']);
  assert.deepEqual(groupOrder(list, folderOf, sameLabel, 0), ['/m/C', '/m/A', '/m/B']);
  assert.deepEqual(shownOrder(list, new Set(pathsOf(list)), grouped()), [
    '/m/C/1.mp3',
    '/m/C/2.mp3',
    '/m/A/1.mp3',
    '/m/A/2.mp3',
    '/m/B/1.mp3',
  ]);
});

test('the first file of a group counts also when it is not selected (#1059)', () => {
  // A comes first in the list only by a file that is not selected: hidden by
  // the filter, left out by hand, or one the table cannot select.
  const list = listOf(['/m/A/1.mp3', '/m/B/1.mp3', '/m/A/2.mp3']);
  assert.deepEqual(shownOrder(list, new Set(['/m/B/1.mp3', '/m/A/2.mp3']), grouped()), [
    '/m/A/2.mp3',
    '/m/B/1.mp3',
  ]);
});

test('a part of the selection keeps the order of the whole table (#1059)', () => {
  // The two X folders have one label, as two short release ids can have.
  const list = listOf([
    '/m/two/X/1.mp3',
    '/m/B/1.mp3',
    '/m/one/X/1.mp3',
    '/m/A/1.mp3',
    '/m/two/X/2.mp3',
    '/m/one/X/2.mp3',
    '/m/A/2.mp3',
    '/m/B/2.mp3',
  ]);
  const paths = pathsOf(list);
  for (const sortDir of [1, -1, 0]) {
    const options = grouped({ labelOf: baseName, sortDir });
    const table = groupOrder(list, folderOf, baseName, sortDir).flatMap((key) =>
      paths.filter((path) => path.startsWith(`${key}/`)),
    );
    assert.equal(table.length, paths.length);
    for (const selected of selections(paths)) {
      assert.deepEqual(
        shownOrder(list, selected, options),
        table.filter((path) => selected.has(path)),
        `sortDir ${sortDir}: ${[...selected]}`,
      );
    }
  }
});

test('two groups with the same label are not merged or mixed (#1059)', () => {
  const list = listOf(['/m/two/X/1.mp3', '/m/one/X/1.mp3', '/m/two/X/2.mp3', '/m/one/X/2.mp3', '/m/A/1.mp3']);
  for (const sortDir of [1, -1]) {
    const keys = groupOrder(list, folderOf, baseName, sortDir);
    assert.deepEqual(keys.toSorted(), ['/m/A', '/m/one/X', '/m/two/X']);
    assert.equal(keys.indexOf('/m/A'), sortDir === 1 ? 0 : 2);
    const order = shownOrder(list, new Set(pathsOf(list)), grouped({ labelOf: baseName, sortDir }));
    assert.deepEqual(
      order.map((path) => path.slice(0, path.lastIndexOf('/'))),
      keys.flatMap((key) => (key === '/m/A' ? [key] : [key, key])),
    );
  }
});

test('group keys that look like numbers or object members are plain keys (#1059)', () => {
  const albums = ['10', 'constructor', '2', '__proto__', '10', '2'];
  const list = albums.map((album, i) => ({ path: `/m/${i}.mp3`, album }));
  const keyOf = (track) => track.album;
  assert.deepEqual(groupOrder(list, keyOf, sameLabel, 0), ['10', 'constructor', '2', '__proto__']);
  assert.deepEqual(
    shownOrder(list, new Set(pathsOf(list)), grouped({ keyOf })),
    ['/m/0.mp3', '/m/4.mp3', '/m/1.mp3', '/m/2.mp3', '/m/5.mp3', '/m/3.mp3'],
  );
});

test('without grouping the order is the order of the list (#1059)', () => {
  const { mixed } = twoDiscs();
  const list = listOf(mixed);
  const some = new Set(mixed.filter((_, i) => i % 4 !== 1).reverse());
  for (const sortDir of [1, -1, 0]) {
    for (const placed of [new Map(), new Map([...matched(1, mixed.slice(0, 5)), ...matched(2, mixed.slice(5, 9))])]) {
      const options = grouped({ keyOf: null, sortDir, placed });
      assert.deepEqual(shownOrder(list, new Set(mixed.toReversed()), options), mixed);
      assert.deepEqual(
        shownOrder(list, some, options),
        mixed.filter((path) => some.has(path)),
      );
    }
  }
});

// The list as a match left it: the release runs across the two folders.
const MATCHED = ['/m/B/x.mp3', '/m/A/z.mp3', '/m/B/w.mp3', '/m/A/y.mp3'];

test('files placed by one match keep its order across the groups (#1059)', () => {
  const list = listOf(['/m/C/0.mp3', ...MATCHED]);
  for (const sortDir of [1, -1, 0]) {
    const options = grouped({ sortDir, placed: new Map(matched(1, MATCHED)) });
    // All of them, and any part of them.
    for (const selected of selections(MATCHED)) {
      assert.deepEqual(
        shownOrder(list, selected, options),
        MATCHED.filter((path) => selected.has(path)),
        `sortDir ${sortDir}: ${[...selected]}`,
      );
    }
  }
});

test('any id names a match, also 0 (#1059)', () => {
  const list = listOf(MATCHED);
  for (const id of [0, 7, 'm1']) {
    const options = grouped({ sortDir: 1, placed: new Map(matched(id, MATCHED)) });
    assert.deepEqual(shownOrder(list, new Set(MATCHED), options), MATCHED);
  }
});

test('a file that no match placed brings the table order back (#1059)', () => {
  const list = listOf(['/m/C/0.mp3', ...MATCHED]);
  const options = grouped({ sortDir: 1, placed: new Map(matched(1, MATCHED)) });
  assert.deepEqual(shownOrder(list, new Set(pathsOf(list)), options), [
    '/m/A/z.mp3',
    '/m/A/y.mp3',
    '/m/B/x.mp3',
    '/m/B/w.mp3',
    '/m/C/0.mp3',
  ]);
});

test('files outside the match do not share a match with each other (#1059)', () => {
  // None of the selected files has an id, which is not the same as one id.
  const list = listOf(['/m/D/1.mp3', '/m/C/1.mp3', '/m/D/2.mp3', '/m/C/2.mp3', ...MATCHED]);
  const options = grouped({ sortDir: 1, placed: new Map(matched(1, MATCHED)) });
  assert.deepEqual(
    shownOrder(list, new Set(['/m/D/1.mp3', '/m/C/1.mp3', '/m/D/2.mp3', '/m/C/2.mp3']), options),
    ['/m/C/1.mp3', '/m/C/2.mp3', '/m/D/1.mp3', '/m/D/2.mp3'],
  );
});

test('a match of other files does not end the order of the first one (#1059)', () => {
  const other = ['/m/D/2.mp3', '/m/C/1.mp3', '/m/D/1.mp3'];
  const list = listOf([...MATCHED, ...other]);
  const options = grouped({ sortDir: 1, placed: new Map([...matched(1, MATCHED), ...matched(2, other)]) });
  assert.deepEqual(shownOrder(list, new Set(MATCHED), options), MATCHED);
  assert.deepEqual(shownOrder(list, new Set(MATCHED.slice(1)), options), MATCHED.slice(1));
  assert.deepEqual(shownOrder(list, new Set(other), options), other);
  // Files of two matches together are in no one match: the table decides.
  assert.deepEqual(shownOrder(list, new Set([...MATCHED, ...other]), options), [
    '/m/A/z.mp3',
    '/m/A/y.mp3',
    '/m/B/x.mp3',
    '/m/B/w.mp3',
    '/m/C/1.mp3',
    '/m/D/2.mp3',
    '/m/D/1.mp3',
  ]);
});

test('a second match of some files takes only those out of the first (#1059)', () => {
  const again = ['/m/A/z.mp3', '/m/B/w.mp3'];
  const list = listOf(MATCHED);
  const placed = new Map([...matched(1, MATCHED), ...matched(2, again)]);
  const options = grouped({ sortDir: 1, placed });
  assert.deepEqual(shownOrder(list, new Set(['/m/A/y.mp3', '/m/B/x.mp3']), options), ['/m/B/x.mp3', '/m/A/y.mp3']);
  assert.deepEqual(shownOrder(list, new Set(again), options), again);
  assert.deepEqual(shownOrder(list, new Set(MATCHED), options), [
    '/m/A/z.mp3',
    '/m/A/y.mp3',
    '/m/B/x.mp3',
    '/m/B/w.mp3',
  ]);
});

test('the order of a match lives through a new read of the list and a rename (#1059)', () => {
  const placed = new Map(matched(1, MATCHED));
  // The same files, read again: other track objects.
  assert.deepEqual(shownOrder(listOf(MATCHED), new Set(MATCHED), grouped({ sortDir: 1, placed })), MATCHED);
  // Renamed, one into another folder; the caller renames the keys.
  const renamed = ['/m/B/01.mp3', '/m/C/02.mp3', '/m/B/03.mp3', '/m/A/04.mp3'];
  const after = grouped({ sortDir: 1, placed: new Map(matched(1, renamed)) });
  assert.deepEqual(shownOrder(listOf(renamed), new Set(renamed), after), renamed);
});

test('a sort by a column ends the order of a match (#1059)', () => {
  // The caller sorts the list and empties `placed`.
  const list = listOf(['/m/B/w.mp3', '/m/B/x.mp3', '/m/A/y.mp3', '/m/A/z.mp3']);
  assert.deepEqual(shownOrder(list, new Set(MATCHED), grouped({ sortDir: 1 })), [
    '/m/A/y.mp3',
    '/m/A/z.mp3',
    '/m/B/w.mp3',
    '/m/B/x.mp3',
  ]);
});

test('nothing the caller passed is changed (#1059)', () => {
  const list = MATCHED.map((path) => ({ path, tags: {} }));
  const before = structuredClone(list);
  const selected = new Set(MATCHED.toReversed());
  for (const ids of [[], matched(1, MATCHED), matched(1, MATCHED.slice(0, 2))]) {
    for (const sortDir of [1, -1, 0]) {
      const placed = new Map(ids);
      groupOrder(list, folderOf, sameLabel, sortDir);
      shownOrder(list, selected, grouped({ sortDir, placed }));
      assert.deepEqual(list, before);
      assert.deepEqual([...selected], MATCHED.toReversed());
      assert.deepEqual([...placed], ids);
    }
  }
});

test('an empty list and an empty selection give nothing (#1059)', () => {
  assert.deepEqual(groupOrder([], folderOf, sameLabel, 1), []);
  assert.deepEqual(shownOrder([], new Set(), grouped()), []);
  for (const keyOf of [folderOf, null]) {
    const options = grouped({ keyOf, sortDir: 1, placed: new Map(matched(1, MATCHED)) });
    assert.deepEqual(shownOrder(listOf(MATCHED), new Set(), options), []);
  }
});

test('a selected path that the list does not hold is left out (#1059)', () => {
  const list = listOf(['/m/B/1.mp3', '/m/A/1.mp3']);
  const selected = new Set(['/m/A/gone.mp3', '/m/A/1.mp3', '/m/B/1.mp3']);
  assert.deepEqual(shownOrder(list, selected, grouped({ sortDir: 1 })), ['/m/A/1.mp3', '/m/B/1.mp3']);
  assert.deepEqual(shownOrder(list, selected, grouped({ keyOf: null })), ['/m/B/1.mp3', '/m/A/1.mp3']);
});

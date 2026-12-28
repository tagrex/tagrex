import { test } from 'node:test';
import assert from 'node:assert/strict';

// state.js needs no window, so it loads as it is. Each test takes a copy of its
// own: a match or a cached group left by one test cannot help the next.
let copies = 0;
const loadState = () => import(`../../app/ui/js/state.js?table-order=${(copies += 1)}`);

const folderOf = (path) => path.slice(0, path.lastIndexOf('/'));
const nameOf = (path) => path.slice(path.lastIndexOf('/') + 1);
const file = (path, tags = {}) => ({ path, tags: { ...tags } });
const pathsOf = (list) => list.map((track) => track.path);

// The table: the folder or a tag, read from the live `groupBy` as the app does.
async function openTable(files, { groupBy = 'folder', sortKey = 'file', sortDir = 1 } = {}) {
  const s = await loadState();
  const asked = { keys: 0 };
  s.setGroupView({
    keyOf: (track) => {
      asked.keys += 1;
      return s.groupBy === 'folder' ? folderOf(track.path) : track.tags[s.groupBy] || '';
    },
    labelOf: (key) => key || 'No value',
  });
  s.setGroupByValue(groupBy);
  s.setTracks(files);
  s.setSortKey(sortKey);
  s.setSortDir(sortDir);
  sortList(s);
  return { s, asked };
}

function sortList(s) {
  if (!s.sortKey) return;
  const value = (track) => (s.sortKey === 'file' ? nameOf(track.path) : track.tags[s.sortKey] || '');
  s.tracks.sort((a, b) => value(a).localeCompare(value(b), undefined, { numeric: true }) * s.sortDir);
}

// A click on a column header.
function sortBy(s, key, dir) {
  s.setSortKey(key);
  s.setSortDir(dir);
  s.setManualOrder(false);
  sortList(s);
}

// A match: the files take the places they hold in the list, in the new order.
function match(s, order) {
  const byPath = new Map(s.tracks.map((track) => [track.path, track]));
  const wanted = new Set(order);
  let next = 0;
  s.setTracks(s.tracks.map((track) => (wanted.has(track.path) ? byPath.get(order[next++]) : track)));
  s.setManualOrder(true);
  s.placeByMatch(order);
}

// A drag of one row above another.
function drag(s, path, above) {
  const moved = s.tracks.find((track) => track.path === path);
  const rest = s.tracks.filter((track) => track !== moved);
  rest.splice(rest.findIndex((track) => track.path === above), 0, moved);
  s.tracks.splice(0, s.tracks.length, ...rest);
  s.reindexTracks();
  s.setManualOrder(true);
}

// The list comes back from disk: new objects, in the order of the scan.
function reread(s, fresh, renamed) {
  const order = s.handOrder(renamed);
  s.setTracks(fresh);
  if (s.sortKey) s.setManualOrder(false);
  sortList(s);
  s.restoreHandOrder(order);
}

function select(s, paths) {
  s.selection.clear();
  // Last file first: the order must not come from the selection.
  for (const path of paths.toReversed()) s.selection.add(path);
  return s.selectedPaths();
}

// The order of a table grouped by folder and sorted upwards by a column, from
// the list as it is now.
function folderTable(s, paths) {
  const picked = pathsOf(s.tracks).filter((path) => paths.includes(path));
  return [...new Set(picked.map(folderOf))].sort().flatMap((dir) => picked.filter((path) => folderOf(path) === dir));
}

const DISCS = ['/m/cd1/01.mp3', '/m/cd1/02.mp3', '/m/cd2/01.mp3', '/m/cd2/02.mp3'];
const EXTRA = ['/m/ex/01.mp3', '/m/ex/02.mp3'];
const ALL = [...DISCS, ...EXTRA];
const scan = (paths = ALL) => paths.map((path) => file(path));
// Not the order of the list, of the table or of the names, and it crosses the folders.
const MATCH = ['/m/cd2/02.mp3', '/m/cd1/01.mp3', '/m/cd2/01.mp3', '/m/cd1/02.mp3'];

test('the selection is taken group after group, not in the order of the list (#1059)', async () => {
  const { s } = await openTable(scan());
  // The sort by file name mixes the discs.
  assert.deepEqual(pathsOf(s.tracks).slice(0, 3), ['/m/cd1/01.mp3', '/m/cd2/01.mp3', '/m/ex/01.mp3']);
  assert.deepEqual(select(s, ALL), ALL);
  assert.deepEqual(s.shownGroups(s.tracks), ['/m/cd1', '/m/cd2', '/m/ex']);
  assert.deepEqual(select(s, []), []);
});

test('a sort in place is seen by the next question (#1059)', async () => {
  const { s } = await openTable(scan());
  assert.deepEqual(select(s, ALL), ALL);
  sortBy(s, 'file', -1);
  assert.deepEqual(s.shownGroups(s.tracks), ['/m/ex', '/m/cd2', '/m/cd1']);
  assert.deepEqual(s.selectedPaths(), ALL.toReversed());
  sortBy(s, 'file', 1);
  assert.deepEqual(s.selectedPaths(), ALL);
});

test('with no sorted column a drag can change which group comes first (#1059)', async () => {
  const { s } = await openTable(scan(['/m/B/1.mp3', '/m/A/1.mp3', '/m/B/2.mp3']), { sortKey: null });
  // `sortDir` is 1 here too; without a sorted column it says nothing.
  assert.deepEqual(select(s, ['/m/B/1.mp3', '/m/A/1.mp3', '/m/B/2.mp3']), ['/m/B/1.mp3', '/m/B/2.mp3', '/m/A/1.mp3']);
  drag(s, '/m/A/1.mp3', '/m/B/1.mp3');
  assert.deepEqual(s.shownGroups(s.tracks), ['/m/A', '/m/B']);
  assert.deepEqual(s.selectedPaths(), ['/m/A/1.mp3', '/m/B/1.mp3', '/m/B/2.mp3']);
});

test('a filter, a partial selection and a collapsed group keep the order of the groups (#1059)', async () => {
  // B is first in the list only by B/0, which the filter hides.
  const { s } = await openTable(scan(['/m/B/0.mp3', '/m/A/1.mp3', '/m/B/2.mp3', '/m/C/3.mp3']), { sortKey: null });
  const visible = s.tracks.filter((track) => track.path !== '/m/B/0.mp3');
  assert.deepEqual(s.shownGroups(visible), ['/m/B', '/m/A', '/m/C']);
  // A group with no visible file has no heading.
  assert.deepEqual(s.shownGroups(visible.slice(0, 1)), ['/m/A']);
  assert.deepEqual(select(s, pathsOf(visible)), ['/m/B/2.mp3', '/m/A/1.mp3', '/m/C/3.mp3']);
  s.collapsedGroups.add('/m/B');
  assert.deepEqual(s.selectedPaths(), ['/m/B/2.mp3', '/m/A/1.mp3', '/m/C/3.mp3']);
});

test('groups with one label have the same order in the table and in the selection (#1059)', async () => {
  const paths = ['/m/two/X/1.mp3', '/m/one/X/1.mp3', '/m/two/X/2.mp3', '/m/one/X/2.mp3'];
  for (const sortDir of [1, -1]) {
    const { s } = await openTable(scan(paths), { sortDir });
    s.setGroupView({ keyOf: (track) => folderOf(track.path), labelOf: nameOf });
    const keys = s.shownGroups(s.tracks);
    assert.deepEqual(keys.toSorted(), ['/m/one/X', '/m/two/X']);
    for (const part of [paths, paths.slice(1), paths.slice(1, 3), [paths[0], paths[3]]]) {
      const order = select(s, part);
      assert.deepEqual([...new Set(order.map(folderOf))], keys);
      assert.deepEqual(s.shownGroups(s.tracks.filter((track) => part.includes(track.path))), keys);
    }
  }
});

test('another grouping key and no grouping are seen at once (#1059)', async () => {
  const { s } = await openTable([
    file('/m/a/1.mp3', { album: 'Zenith Yard' }),
    file('/m/b/2.mp3', { album: 'Drift' }),
    file('/m/a/3.mp3', { album: 'Drift' }),
  ]);
  const list = pathsOf(s.tracks);
  assert.deepEqual(select(s, list), ['/m/a/1.mp3', '/m/a/3.mp3', '/m/b/2.mp3']);
  assert.equal(s.groupKey(s.tracks[0]), '/m/a');
  s.setGroupByValue('album');
  assert.equal(s.groupKey(s.tracks[0]), 'Zenith Yard');
  assert.deepEqual(s.shownGroups(s.tracks), ['Drift', 'Zenith Yard']);
  assert.deepEqual(s.selectedPaths(), ['/m/b/2.mp3', '/m/a/3.mp3', '/m/a/1.mp3']);
  s.setGroupByValue('');
  assert.deepEqual(s.selectedPaths(), list);
  // Grouping never moved a file in the list.
  assert.deepEqual(pathsOf(s.tracks), list);
});

test('a match gives its own order, whole and in part, until the user sorts (#1059)', async () => {
  const { s } = await openTable(scan());
  match(s, MATCH);
  assert.deepEqual(select(s, MATCH), MATCH);
  assert.deepEqual(select(s, MATCH.slice(1, 3)), MATCH.slice(1, 3));
  // One file of no match with them: the table decides.
  assert.deepEqual(select(s, [...MATCH, EXTRA[0]]), folderTable(s, [...MATCH, EXTRA[0]]));
  assert.deepEqual(select(s, EXTRA), EXTRA);
  sortBy(s, 'file', 1);
  assert.deepEqual(select(s, MATCH), DISCS);
});

test('a match that a sort ended does not come back (#1059)', async () => {
  const { s } = await openTable(scan());
  match(s, MATCH);
  sortBy(s, 'file', 1);
  // By a new read of the list.
  reread(s, scan());
  assert.deepEqual(select(s, MATCH), DISCS);
  // By a drag of another file, which makes the order a manual one again.
  drag(s, EXTRA[1], EXTRA[0]);
  assert.deepEqual(select(s, MATCH), DISCS);
  // By a match of other files.
  match(s, EXTRA);
  assert.deepEqual(select(s, MATCH), DISCS);
  assert.deepEqual(select(s, EXTRA), EXTRA);
});

test('a library opened again does not keep the last match (#1059)', async () => {
  const { s } = await openTable(scan());
  match(s, MATCH);
  // Opened, not read again: nothing carries the order over.
  s.setTracks(scan());
  sortBy(s, null, 1);
  assert.deepEqual(select(s, DISCS), DISCS);
  sortBy(s, 'file', 1);
  assert.deepEqual(select(s, DISCS), DISCS);
});

test('two matches stand side by side, also after a new read (#1059)', async () => {
  const first = ['/m/cd2/01.mp3', '/m/cd1/01.mp3'];
  const second = ['/m/ex/02.mp3', '/m/cd1/02.mp3', '/m/ex/01.mp3'];
  const { s } = await openTable(scan());
  match(s, first);
  match(s, second);
  for (let round = 0; round < 3; round += 1) {
    assert.deepEqual(select(s, first), first);
    assert.deepEqual(select(s, second), second);
    const both = [...first, ...second];
    assert.deepEqual(select(s, both), folderTable(s, both));
    reread(s, scan());
  }
});

test('a new read of the list keeps the order of a match (#1059)', async () => {
  for (const sortKey of ['file', null]) {
    const { s } = await openTable(scan(), { sortKey });
    match(s, MATCH);
    // One file of the match is gone, and there is a new one in its folder.
    const fresh = scan(['/m/cd1/00.mp3', ...ALL.filter((path) => path !== '/m/cd2/01.mp3')]);
    reread(s, fresh);
    const left = MATCH.filter((path) => path !== '/m/cd2/01.mp3');
    assert.deepEqual(select(s, left), left);
    assert.equal(s.manualOrder, true);
    // Nothing is lost, doubled or left out of the index.
    assert.deepEqual(pathsOf(s.tracks).toSorted(), pathsOf(fresh).toSorted());
    assert.ok(fresh.every((track) => s.trackAt(track.path) === track));
    // The new file was placed by no match.
    const all = [...left, '/m/cd1/00.mp3'];
    assert.deepEqual(select(s, all), folderTable(s, all));
  }
});

test('a rename keeps the order of a match, also when names are swapped (#1059)', async () => {
  const renames = [
    // Every file, and the names say another order than the match.
    { '/m/cd2/02.mp3': '/m/cd2/n3.mp3', '/m/cd1/01.mp3': '/m/cd1/n1.mp3', '/m/cd2/01.mp3': '/m/cd2/n2.mp3', '/m/cd1/02.mp3': '/m/cd1/n4.mp3' },
    // Two files change names with each other.
    { '/m/cd1/01.mp3': '/m/cd2/01.mp3', '/m/cd2/01.mp3': '/m/cd1/01.mp3' },
    // A file goes to another folder.
    { '/m/cd1/02.mp3': '/m/ex/09.mp3' },
  ];
  for (const names of renames) {
    const now = (path) => names[path] ?? path;
    const { s } = await openTable(scan());
    match(s, MATCH);
    reread(s, scan(ALL.map(now).sort()), new Map(Object.entries(names)));
    assert.deepEqual(select(s, MATCH.map(now)), MATCH.map(now));
    assert.deepEqual(select(s, MATCH.map(now).slice(1)), MATCH.map(now).slice(1));
    sortBy(s, 'file', 1);
    assert.deepEqual(select(s, MATCH.map(now)), folderTable(s, MATCH.map(now)));
  }
});

// The issue lets an undo or a redo lose the place of a file. Then the order is
// that of the table; it is never the list with its folders mixed.
function matchOrTable(s, order, what) {
  const got = select(s, order);
  const table = folderTable(s, order);
  const same = (other) => got.length === other.length && got.every((path, i) => path === other[i]);
  assert.ok(same(order) || same(table), `${what}: ${got}\nmatch: ${order}\ntable: ${table}`);
}

test('after an undo and a redo of a rename the order is the match or the table (#1059)', async () => {
  const names = {
    '/m/cd2/02.mp3': '/m/cd2/n3.mp3',
    '/m/cd1/01.mp3': '/m/cd1/n1.mp3',
    '/m/cd2/01.mp3': '/m/cd2/n2.mp3',
    '/m/cd1/02.mp3': '/m/cd1/n4.mp3',
  };
  // All files of the match are renamed, or only the first two of them.
  for (const count of [4, 2]) {
    const renamed = new Map(Object.entries(names).slice(0, count));
    const now = (path) => renamed.get(path) ?? path;
    const after = MATCH.map(now);
    const { s } = await openTable(scan());
    match(s, MATCH);
    reread(s, scan(ALL.map(now).sort()), renamed);
    assert.deepEqual(select(s, after), after);
    for (let round = 1; round <= 2; round += 1) {
      reread(s, scan());
      matchOrTable(s, MATCH, `undo ${round} of ${count}`);
      matchOrTable(s, MATCH.slice(1), `undo ${round} of ${count}, a part`);
      reread(s, scan(ALL.map(now).sort()));
      matchOrTable(s, after, `redo ${round} of ${count}`);
      matchOrTable(s, after.slice(1), `redo ${round} of ${count}, a part`);
    }
  }
});

test('an undo and a redo that say what they renamed keep the order (#1075)', async () => {
  const names = [
    ['/m/cd2/02.mp3', '/m/cd2/n3.mp3'],
    ['/m/cd1/01.mp3', '/m/cd1/n1.mp3'],
    // Two files change names with each other.
    ['/m/cd2/01.mp3', '/m/cd1/02.mp3'],
    ['/m/cd1/02.mp3', '/m/cd2/01.mp3'],
  ];
  const redo = new Map(names);
  const undo = new Map(names.map(([from, to]) => [to, from]));
  const now = (path) => redo.get(path) ?? path;
  const after = MATCH.map(now);
  for (const sortKey of ['file', null]) {
    const { s } = await openTable(scan(), { sortKey });
    match(s, MATCH);
    drag(s, EXTRA[1], EXTRA[0]);
    reread(s, scan(ALL.map(now).sort()), redo);
    const rows = pathsOf(s.tracks);
    for (let round = 1; round <= 2; round += 1) {
      reread(s, scan(), undo);
      assert.deepEqual(select(s, MATCH), MATCH, `undo ${round}`);
      assert.deepEqual(select(s, MATCH.slice(1)), MATCH.slice(1), `undo ${round}, a part`);
      assert.deepEqual(select(s, EXTRA), EXTRA.toReversed(), `undo ${round}, the drag`);
      reread(s, scan(ALL.map(now).sort()), redo);
      assert.deepEqual(select(s, after), after, `redo ${round}`);
      assert.deepEqual(pathsOf(s.tracks), rows, `redo ${round}, the whole list`);
    }
    // Without an order made by hand there is nothing to keep.
    sortBy(s, 'file', 1);
    reread(s, scan(), undo);
    assert.deepEqual(select(s, MATCH), DISCS);
  }
});

test('a rename of the open folder takes along the files that its batch does not name (#1075)', async () => {
  const cases = [
    ['/m/New Seed', '/m/Old Seed', '/'],
    ['/m/x', '/m/x x', '/'],
    ['C:\\m\\New', 'C:\\m\\Old', '\\'],
  ];
  for (const [from, to, sep] of cases) {
    const inside = [`cd1${sep}01.mp3`, `cd1${sep}added.mp3`, 'added.mp3'];
    const paths = inside.map((name) => from + sep + name);
    const outside = `${from}er${sep}01.mp3`;
    const { s } = await openTable(scan([...paths, outside]), { groupBy: '' });
    const order = [paths[2], paths[0], paths[1]];
    match(s, order);
    const renamed = s.withWholeFolder(new Map([[paths[0], to + sep + inside[0]]]));
    const wanted = paths.map((path, i) => [path, to + sep + inside[i]]);
    assert.deepEqual([...renamed].toSorted(), wanted.toSorted());
    const now = order.map((path) => renamed.get(path));
    reread(s, scan([outside, ...now.toSorted()]), renamed);
    assert.deepEqual(select(s, now), now);
    // The folder was back already: nothing was renamed.
    assert.equal(s.withWholeFolder(new Map()).size, 0);
  }
});

test('an undo keeps the place of the files it does not rename (#1059)', async () => {
  const renamed = new Map([
    ['/m/cd1/01.mp3', '/m/cd1/n1.mp3'],
    ['/m/cd1/02.mp3', '/m/cd1/n4.mp3'],
  ]);
  const order = ['/m/cd2/01.mp3', '/m/cd1/01.mp3', '/m/ex/02.mp3', '/m/cd1/02.mp3', '/m/ex/01.mp3'];
  const kept = ['/m/cd2/01.mp3', '/m/ex/02.mp3', '/m/ex/01.mp3'];
  const { s } = await openTable(scan());
  match(s, order);
  const after = ALL.map((path) => renamed.get(path) ?? path);
  reread(s, scan(after), renamed);
  assert.deepEqual(select(s, kept), kept);
  reread(s, scan());
  assert.deepEqual(select(s, kept), kept);
  reread(s, scan(after));
  assert.deepEqual(select(s, kept), kept);
});

test('an order made by a drag lives through a new read and a rename (#1059)', async () => {
  // No match here: the groups stay, the rows in them are as dragged (#776).
  const { s } = await openTable(scan());
  drag(s, '/m/cd2/02.mp3', '/m/cd2/01.mp3');
  const dragged = ['/m/cd1/01.mp3', '/m/cd1/02.mp3', '/m/cd2/02.mp3', '/m/cd2/01.mp3'];
  assert.deepEqual(select(s, DISCS), dragged);
  reread(s, scan());
  assert.deepEqual(select(s, DISCS), dragged);
  const names = new Map([['/m/cd2/02.mp3', '/m/cd2/zz.mp3']]);
  reread(s, scan(ALL.map((path) => names.get(path) ?? path)), names);
  const now = dragged.map((path) => names.get(path) ?? path);
  assert.deepEqual(select(s, now), now);
});

test('without grouping every order is the order of the list (#1059)', async () => {
  const { s } = await openTable(scan(), { groupBy: '' });
  const inList = () => assert.deepEqual(select(s, ALL), pathsOf(s.tracks));
  inList();
  match(s, MATCH);
  inList();
  assert.deepEqual(select(s, MATCH), MATCH);
  reread(s, scan());
  inList();
  sortBy(s, 'file', -1);
  inList();
});

const albums = () => [
  file('/m/1.mp3', { album: 'Drift' }),
  file('/m/2.mp3', { album: 'Zenith Yard' }),
  file('/m/3.mp3', { album: 'Drift' }),
  file('/m/4.mp3', { album: 'Ember Lane' }),
];

test('a value written in a cell leaves the row in place until the table is built again (#1059)', async () => {
  const cases = [
    { sortKey: 'file', before: ['1', '3', '4', '2'], after: ['3', '4', '1', '2'], groups: ['Drift', 'Ember Lane', 'Zenith Yard'] },
    { sortKey: null, before: ['1', '3', '2', '4'], after: ['1', '2', '3', '4'], groups: ['Zenith Yard', 'Drift', 'Ember Lane'] },
  ];
  for (const { sortKey, before, after, groups } of cases) {
    const { s } = await openTable(albums(), { groupBy: 'album', sortKey });
    const full = (names) => names.map((name) => `/m/${name}.mp3`);
    const shown = s.shownGroups(s.tracks);
    // The table asked for the group of every row when it was built.
    for (const track of s.tracks) s.groupKey(track);
    const track = s.trackAt('/m/1.mp3');
    Object.assign(track, file('/m/1.mp3', { album: 'Zenith Yard' }));
    assert.equal(s.groupKey(track), 'Drift');
    assert.deepEqual(s.shownGroups(s.tracks), shown);
    assert.deepEqual(select(s, pathsOf(albums())), full(before));
    assert.deepEqual(select(s, full(['1', '2'])), full(['1', '2']));
    s.forgetGroups();
    assert.equal(s.groupKey(track), 'Zenith Yard');
    assert.deepEqual(s.shownGroups(s.tracks), groups);
    assert.deepEqual(select(s, pathsOf(albums())), full(after));
  }
});

test('the only file of a group stays there after a cell edit (#1059)', async () => {
  const { s } = await openTable(albums(), { groupBy: 'album' });
  for (const track of s.tracks) s.groupKey(track);
  Object.assign(s.trackAt('/m/4.mp3'), file('/m/4.mp3', { album: 'Zulu Tide' }));
  assert.deepEqual(s.shownGroups(s.tracks), ['Drift', 'Ember Lane', 'Zenith Yard']);
  assert.deepEqual(select(s, pathsOf(albums())), ['/m/1.mp3', '/m/3.mp3', '/m/4.mp3', '/m/2.mp3']);
  s.forgetGroups();
  assert.deepEqual(s.shownGroups(s.tracks), ['Drift', 'Zenith Yard', 'Zulu Tide']);
  assert.deepEqual(s.selectedPaths(), ['/m/1.mp3', '/m/3.mp3', '/m/2.mp3', '/m/4.mp3']);
});

test('a cell edit and a new build of the table do not end a match (#1059)', async () => {
  const { s } = await openTable(albums(), { groupBy: 'album' });
  const order = ['/m/4.mp3', '/m/1.mp3', '/m/2.mp3', '/m/3.mp3'];
  match(s, order);
  for (const track of s.tracks) s.groupKey(track);
  Object.assign(s.trackAt('/m/1.mp3'), file('/m/1.mp3', { album: 'Zenith Yard' }));
  assert.deepEqual(select(s, order), order);
  s.forgetGroups();
  assert.deepEqual(select(s, order), order);
});

test('a list read again shows its files in the groups of their new tags (#1059)', async () => {
  const { s } = await openTable(albums(), { groupBy: 'album' });
  for (const track of s.tracks) s.groupKey(track);
  const fresh = albums();
  fresh[0].tags.album = 'Zenith Yard';
  reread(s, fresh);
  assert.equal(s.groupKey(s.trackAt('/m/1.mp3')), 'Zenith Yard');
  assert.deepEqual(select(s, pathsOf(fresh)), ['/m/3.mp3', '/m/4.mp3', '/m/1.mp3', '/m/2.mp3']);
});

test('on 50,000 files a question about the selection does not go through all groups (#1059)', async () => {
  const COUNT = 50000;
  const paths = Array.from({ length: COUNT }, (_, i) => `/m/${String(i % 2500).padStart(4, '0')}/${String(i).padStart(5, '0')}.mp3`);
  for (const sortKey of ['file', null]) {
    const { s, asked } = await openTable(scan(paths), { sortKey });
    // The first question may go through the list once.
    select(s, paths.slice(0, 3));
    asked.keys = 0;
    for (let i = 0; i < 20; i += 1) {
      const part = [paths[i], paths[i + 2500], paths[i + 1]];
      assert.deepEqual(select(s, part), [paths[i], paths[i + 2500], paths[i + 1]]);
    }
    assert.ok(asked.keys < COUNT, `20 small selections asked for ${asked.keys} groups`);
    assert.equal(select(s, paths).length, COUNT);
    asked.keys = 0;
    for (let i = 0; i < 3; i += 1) s.selectedPaths();
    assert.ok(asked.keys < COUNT, `the same selection asked for ${asked.keys} groups`);
  }
});

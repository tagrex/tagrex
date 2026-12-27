import { test } from 'node:test';
import assert from 'node:assert/strict';

// dropgroup.js has no imports, so it loads as it is.
const { dropGroupDir, dropGroupName } = await import('../../app/ui/js/dropgroup.js');

// The names of the groups that `paths` fall in, in order; null for loose files.
const groups = (paths, folders) => [
  ...new Set(
    paths.map((path) => {
      const dir = dropGroupDir(path, folders);
      return dir === null ? null : dropGroupName(dir, folders);
    }),
  ),
];

test('the discs of two dropped folders are separate groups', () => {
  const folders = ["/m/Kiss '96", "/m/Kiss '97"];
  assert.deepEqual(
    groups(
      ["/m/Kiss '96/cd1/01.mp3", "/m/Kiss '96/cd2/01.mp3", "/m/Kiss '97/cd1/01.mp3"],
      folders,
    ),
    ["Kiss '96/cd1", "Kiss '96/cd2", "Kiss '97/cd1"],
  );
  // The same name in two folders is still two groups.
  assert.notEqual(
    dropGroupDir("/m/Kiss '96/cd1/01.mp3", folders),
    dropGroupDir("/m/Kiss '97/cd1/01.mp3", folders),
  );
});

test('a folder without subfolders is one group with its own name', () => {
  assert.deepEqual(groups(['/m/A/01.mp3', '/m/A/02.mp3', '/m/B/01.mp3'], ['/m/A', '/m/B']), ['A', 'B']);
});

test('files beside the subfolders are under the name of the dropped folder', () => {
  assert.deepEqual(groups(['/m/A/00.mp3', '/m/A/cd1/01.mp3'], ['/m/A', '/m/B']), ['A', 'A/cd1']);
});

test('deeper folders keep the whole path below the dropped one', () => {
  assert.deepEqual(groups(['/m/A/x/y/01.mp3'], ['/m/A']), ['A/x/y']);
});

test('loose files have no folder, also beside a folder with a longer name', () => {
  assert.deepEqual(groups(['/m/01.mp3', '/m/AB/01.mp3'], ['/m/A']), [null]);
  assert.deepEqual(groups(['/m/01.mp3'], []), [null]);
  assert.deepEqual(groups(['/m/01.mp3'], null), [null]);
});

test('a folder dropped along with its parent keeps its own name', () => {
  assert.deepEqual(
    groups(['/m/A/cd1/01.mp3', '/m/A/cd2/01.mp3'], ['/m/A', '/m/A/cd1']),
    ['cd1', 'A/cd2'],
  );
});

test('Windows paths, a drive root and a trailing separator', () => {
  assert.deepEqual(
    groups(['D:\\m\\A\\cd1\\01.mp3', 'D:\\m\\A\\cd2\\01.mp3'], ['D:\\m\\A\\', 'D:\\m\\B']),
    ['A/cd1', 'A/cd2'],
  );
  assert.deepEqual(groups(['E:\\01.mp3', 'E:\\cd1\\01.mp3'], ['E:\\']), ['E:', 'E:/cd1']);
});

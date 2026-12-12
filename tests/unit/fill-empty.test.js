import { test } from 'node:test';
import assert from 'node:assert/strict';

// fillempty.js has no imports, so it loads as it is.
const { keepEmptyFields, fillEmptyPlan } = await import('../../app/ui/js/fillempty.js');

const plan = {
  description: 'Tags from file names',
  message: { code: 'plan.fromName', args: {} },
  notes: [],
  changes: [
    {
      path: '/m/a.mp3',
      rename_to: null,
      tag_changes: [
        { field: 'artist', old: 'Kept Artist', new: 'Name Artist' },
        { field: 'title', old: null, new: 'Name Title' },
        { field: 'album', old: '   ', new: 'Name Album' },
      ],
    },
    {
      path: '/m/b.mp3',
      rename_to: null,
      tag_changes: [{ field: 'artist', old: 'Kept', new: 'Other' }],
    },
    {
      path: '/m/c.mp3',
      rename_to: '/m/c2.mp3',
      tag_changes: [{ field: 'title', old: 'Kept Title', new: 'Other' }],
    },
  ],
};

test('only the changes to empty fields stay (#1002)', () => {
  const { plan: out, kept } = keepEmptyFields(plan);
  assert.equal(kept, 3);
  assert.deepEqual(
    out.changes.map((change) => [change.path, change.tag_changes.map((tc) => tc.field)]),
    [
      ['/m/a.mp3', ['title', 'album']],
      ['/m/c.mp3', []],
    ],
  );
});

test('a file left with nothing to write drops out, unless it renames (#1002)', () => {
  const { plan: out } = keepEmptyFields(plan);
  assert.ok(!out.changes.some((change) => change.path === '/m/b.mp3'));
  assert.equal(out.changes.find((change) => change.path === '/m/c.mp3').rename_to, '/m/c2.mp3');
});

test('a file that gains a cover or changes a tag block stays (#1002)', () => {
  const { plan: out } = keepEmptyFields({
    changes: [
      { path: '/m/d.mp3', tag_changes: [{ field: 'artist', old: 'X', new: 'Y' }], cover_change: { new: 'img' } },
      { path: '/m/e.mp3', tag_changes: [{ field: 'artist', old: 'X', new: 'Y' }], block_changes: [{ kind: 'ape' }] },
    ],
  });
  assert.deepEqual(out.changes.map((change) => change.path), ['/m/d.mp3', '/m/e.mp3']);
});

test('the plan notes how many fields with a value were kept (#1002)', () => {
  const { plan: out } = keepEmptyFields(plan);
  assert.deepEqual(out.notes, [{ code: 'plan.filledKept', args: {}, count: 3 }]);
  assert.deepEqual(plan.notes, [], 'the plan passed in is left as it is');
});

test('a plan with nothing filled comes back as it is (#1002)', () => {
  const empty = { changes: [{ path: '/m/f.mp3', tag_changes: [{ field: 'title', old: '', new: 'T' }] }] };
  const { plan: out, kept } = keepEmptyFields(empty);
  assert.equal(kept, 0);
  assert.equal(out, empty);
});

test('the switch off leaves the plan alone (#1002)', () => {
  assert.deepEqual(fillEmptyPlan(false, plan), { plan, kept: 0 });
  assert.equal(fillEmptyPlan(true, plan).kept, 3);
  assert.deepEqual(keepEmptyFields(null), { plan: null, kept: 0 });
});

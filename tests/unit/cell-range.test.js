import { test } from 'node:test';
import assert from 'node:assert/strict';

// cellrange.js has no imports, so it loads as it is.
const { MAX_CELLS, encodeTsv, isBlock, parseTsv, planBlockPaste, planFill } = await import(
  '../../app/ui/js/cellrange.js'
);

test('spreadsheet text reads as rows of cells (#890)', () => {
  assert.deepEqual(parseTsv('A\tB\nC\tD\n'), [['A', 'B'], ['C', 'D']]);
  assert.deepEqual(parseTsv('A\tB\r\nC\tD\r\n'), [['A', 'B'], ['C', 'D']]);
  assert.deepEqual(parseTsv('one'), [['one']]);
  assert.deepEqual(parseTsv('a\t\tc'), [['a', '', 'c']]);
  assert.deepEqual(parseTsv('first\n\nthird'), [['first'], [''], ['third']]);
});

test('quoted cells keep their tabs, line breaks and quotes (#890)', () => {
  assert.deepEqual(parseTsv('"line 1\nline 2"\tx'), [['line 1\nline 2', 'x']]);
  assert.deepEqual(parseTsv('"say ""hi"""\ty'), [['say "hi"', 'y']]);
  assert.deepEqual(parseTsv('"a\tb"'), [['a\tb']]);
});

test('a value typed with its own quotes is not unwrapped (#890)', () => {
  assert.deepEqual(parseTsv('"Live" at Wembley'), [['"Live" at Wembley']]);
  assert.deepEqual(parseTsv('"unclosed'), [['"unclosed']]);
});

test('copied values come back unchanged (#890)', () => {
  const rows = [
    ['01 - Intro.flac', 'Artist', 'Title, "quoted"'],
    ['02.flac', 'Tab\there', 'Two\nlines'],
    ['"lead quote', '', 'plain'],
  ];
  assert.deepEqual(parseTsv(encodeTsv(rows)), rows);
  assert.equal(encodeTsv([['a', 'b'], ['c', 'd']]), 'a\tb\nc\td');
});

test('a paste too large is refused, not cut short (#890)', () => {
  const line = Array(101).fill('x').join('\t');
  assert.equal(parseTsv(Array(100).fill(line).join('\n')), null);
  const fits = Array(MAX_CELLS).fill('x').join('\n');
  assert.equal(parseTsv(fits).length, MAX_CELLS);
});

test('one value is not a block (#890)', () => {
  assert.equal(isBlock(parseTsv('just text')), false);
  assert.equal(isBlock(parseTsv('a\tb')), true);
  assert.equal(isBlock(parseTsv('a\nb')), true);
});

const ROWS = ['/m/1.mp3', '/m/2.mp3', '/m/3.mp3'];
const COLUMNS = ['title', 'length', 'year'];
const accept = (path, key, value) => {
  if (key === 'length' || path === '/m/2.mp3' && key === 'file') return 'readonly';
  if (key === 'year' && value && !/^\d{4}$/.test(value)) return 'invalid';
  return 'ok';
};

test('a block lands from its top-left cell, skipping cells that take no value (#890)', () => {
  const plan = planBlockPaste(parseTsv('T1\t3:00\t1999\nT2\t4:00\tnope'), ROWS, COLUMNS, accept);
  assert.deepEqual(plan.edits, [
    { path: '/m/1.mp3', field: 'title', value: 'T1' },
    { path: '/m/1.mp3', field: 'year', value: '1999' },
    { path: '/m/2.mp3', field: 'title', value: 'T2' },
  ]);
  assert.equal(plan.readonly, 2);
  assert.equal(plan.invalid, 1);
  assert.equal(plan.rowsLeft, 0);
  assert.equal(plan.colsLeft, 0);
});

test('what does not fit is counted, never wrapped (#890)', () => {
  const plan = planBlockPaste(parseTsv('a\tb\tc\td\ne\nf\ng'), ROWS.slice(1), ['title', 'year'], accept);
  assert.equal(plan.rowsLeft, 2);
  assert.equal(plan.colsLeft, 2);
  assert.deepEqual(
    plan.edits.map((e) => [e.path, e.field, e.value]),
    [['/m/2.mp3', 'title', 'a'], ['/m/3.mp3', 'title', 'e']],
  );
  assert.equal(plan.invalid, 1); // 'b' is not a year
});

test('values are trimmed like a typed cell (#890)', () => {
  const plan = planBlockPaste([['  Spaced  ']], ROWS, ['title'], accept);
  assert.equal(plan.edits[0].value, 'Spaced');
});

test('a fill gives every file the same value (#890)', () => {
  const plan = planFill(ROWS, 'year', '2001', accept);
  assert.deepEqual(plan.edits.map((e) => e.path), ROWS);
  assert.ok(plan.edits.every((e) => e.field === 'year' && e.value === '2001'));
  assert.equal(planFill(ROWS, 'year', 'abc', accept).invalid, 3);
});

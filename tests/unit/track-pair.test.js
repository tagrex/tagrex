import { test } from 'node:test';
import assert from 'node:assert/strict';

// trackpair.js has no imports, so it loads as it is.
const { pairEdits, pairFieldsOf, pairSortValue, parsePair, renderPair } = await import(
  '../../app/ui/js/trackpair.js'
);

test('a pair column names its number and total fields (#972)', () => {
  assert.deepEqual(pairFieldsOf('trackpair'), ['track', 'tracktotal']);
  assert.deepEqual(pairFieldsOf('discpair'), ['disc', 'disctotal']);
  assert.equal(pairFieldsOf('track'), null);
  assert.equal(pairFieldsOf('toString'), null);
});

test('the cell reads number/total, or the number alone (#972)', () => {
  assert.equal(renderPair('3', '12'), '3/12');
  assert.equal(renderPair('3', ''), '3');
  assert.equal(renderPair('3', undefined), '3');
  assert.equal(renderPair('', '12'), '/12');
  assert.equal(renderPair('', ''), '');
  assert.equal(renderPair(' 03 ', ' 12 '), '03/12');
  // A side position shows its total too.
  assert.equal(renderPair('B1', '9'), 'B1/9');
  assert.equal(renderPair('A1', ''), 'A1');
});

test('typed text changes only the parts it states (#972)', () => {
  assert.deepEqual(parsePair('4/12'), { number: '4', total: '12' });
  assert.deepEqual(parsePair(' 4 / 12 '), { number: '4', total: '12' });
  assert.deepEqual(parsePair('4'), { number: '4' });
  assert.deepEqual(parsePair('/12'), { total: '12' });
  assert.deepEqual(parsePair('4/'), { number: '4', total: '' });
  assert.deepEqual(parsePair('/'), { total: '' });
  assert.deepEqual(parsePair(''), { number: '' });
  assert.deepEqual(parsePair('A1'), { number: 'A1' });
  assert.equal(parsePair('1/2/3'), null);
});

test('edits are refused when a field refuses its part (#972)', () => {
  const integer = (field, value) => value === '' || /^\d+$/.test(value);
  assert.deepEqual(pairEdits('trackpair', '4/12', integer), [
    ['track', '4'],
    ['tracktotal', '12'],
  ]);
  assert.deepEqual(pairEdits('trackpair', '4', integer), [['track', '4']]);
  assert.deepEqual(pairEdits('trackpair', '/12', integer), [['tracktotal', '12']]);
  assert.deepEqual(pairEdits('trackpair', '', integer), [['track', '']]);
  assert.deepEqual(pairEdits('discpair', '1/2', integer), [
    ['disc', '1'],
    ['disctotal', '2'],
  ]);
  assert.equal(pairEdits('trackpair', 'x/12', integer), null);
  assert.equal(pairEdits('trackpair', '4/x', integer), null);
  assert.equal(pairEdits('trackpair', '1/2/3', integer), null);
  assert.equal(pairEdits('track', '4', integer), null);
  // The validator sees which field each part is for.
  const seen = [];
  pairEdits('trackpair', 'A1/12', (field, value) => seen.push([field, value]));
  assert.deepEqual(seen, [
    ['track', 'A1'],
    ['tracktotal', '12'],
  ]);
});

test('the sort goes by number, then total, in natural order (#972)', () => {
  const rows = [
    ['10', '12'],
    ['2', '12'],
    ['2', '9'],
    ['1', ''],
  ];
  const sorted = rows
    .map(([n, t]) => pairSortValue(n, t))
    .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
  assert.deepEqual(sorted, ['1/', '2/9', '2/12', '10/12']);
});

import { test } from 'node:test';
import assert from 'node:assert/strict';

// releasefit.js has no imports, so it loads as it is.
const { fitChips, fitScore, pairingCounts } = await import('../../app/ui/js/releasefit.js');

const pair = (basis, title_fits, waits = false) => ({ track: 0, basis, waits, title_fits });
const six = (make) => Array.from({ length: 6 }, make);
const titlesChip = (facts) => fitChips(facts).find((chip) => chip.kind === 'titles');

test('a pair by length counts as a title when its title fits (#1050)', () => {
  assert.deepEqual(pairingCounts([pair('length', true)]), { titled: 1, isrc: 0, waits: 0 });
  assert.deepEqual(pairingCounts([pair('length', false)]), { titled: 0, isrc: 0, waits: 0 });
});

test('title_fits counts whatever made the pair, and a waiting pair still waits (#1050)', () => {
  for (const [basis, waits] of [
    ['length-moved', false],
    ['length-moved', true],
    ['disagree', true],
    ['number', true],
  ]) {
    const waiting = waits ? 1 : 0;
    assert.deepEqual(pairingCounts([pair(basis, true, waits)]), { titled: 1, isrc: 0, waits: waiting }, basis);
    assert.deepEqual(pairingCounts([pair(basis, false, waits)]), { titled: 0, isrc: 0, waits: waiting }, basis);
  }
});

test('a pair by title or ISRC counts once, with or without title_fits (#1050)', () => {
  for (const basis of ['title', 'close-title', 'moved-title', 'isrc']) {
    const isrc = basis === 'isrc' ? 1 : 0;
    for (const fits of [true, false, undefined]) {
      assert.deepEqual(pairingCounts([pair(basis, fits)]), { titled: 1, isrc, waits: 0 }, `${basis} ${fits}`);
    }
  }
});

test('a mixed folder counts each file once and skips files without a pair (#1050)', () => {
  const pairs = [
    pair('length', true),
    pair('length', false),
    null,
    pair('title', true),
    pair('isrc', false),
    pair('number', false, true),
    pair('disagree', true, true),
    pair('disagree', false, true),
  ];
  assert.deepEqual(pairingCounts(pairs), { titled: 4, isrc: 1, waits: 3 });
});

test('no pairs count as nothing (#1050)', () => {
  const none = { titled: 0, isrc: 0, waits: 0 };
  assert.deepEqual(pairingCounts([null, null]), none);
  assert.deepEqual(pairingCounts([]), none);
  assert.deepEqual(pairingCounts(undefined), none);
});

test('the exact edition shows 6/6 titles and fits better than a reissue without lengths (#1050)', () => {
  const facts = (basis, lengths) => ({
    files: 6,
    tracks: 6,
    ...pairingCounts(six(() => pair(basis, true))),
    lengthHits: lengths,
    lengthTotal: lengths,
  });
  const exact = facts('length', 6);
  const reissue = facts('title', 0);
  assert.deepEqual(titlesChip(exact), { kind: 'titles', state: 'hit', n: 6, of: 6 });
  assert.deepEqual(titlesChip(reissue), { kind: 'titles', state: 'hit', n: 6, of: 6 });
  assert.ok(fitScore(exact) > fitScore(reissue));
});

test('a release where only the lengths agree still shows no titles (#1050)', () => {
  const counts = pairingCounts(six(() => pair('length', false)));
  assert.deepEqual(titlesChip({ files: 6, tracks: 6, ...counts }), { kind: 'titles', state: 'miss', n: 0, of: 6 });
});

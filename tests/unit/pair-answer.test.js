import { test } from 'node:test';
import assert from 'node:assert/strict';

// pairanswer.js has no imports, so it loads as it is.
const { answerPair } = await import('../../app/ui/js/pairanswer.js');

// Each file: [path, track, question or null].
function card(...files) {
  const waits = new Map();
  for (const [path, track, question] of files) if (question) waits.set(track, { path, ...question });
  return { match: { pairs: files.map(([path, track]) => ({ path, track })), unmatched: [] }, waits };
}
const number = (byLength, byNumber) => ({ basis: 'length-moved', byLength, byNumber, byTitle: null, partner: null });
const title = (byLength, byTitle, partner = null) => ({ basis: 'disagree', byLength, byTitle, byNumber: null, partner });

// Answers the question about a file, wherever the file is now.
function answer(state, path, how) {
  const { track } = state.match.pairs.find((p) => p.path === path);
  assert.ok(state.waits.has(track), `${path} waits`);
  answerPair(state, track, how);
}
const tracks = (state) => Object.fromEntries(state.match.pairs.map((p) => [p.path, p.track]));
const waiting = (state) => [...state.waits.values()].map((w) => w.path).sort();

test('by number moves the file to a free track (#1069)', () => {
  const state = card(['a', 0, number(0, 1)]);
  answer(state, 'a', 'number');
  assert.deepEqual(tracks(state), { a: 1 });
  assert.deepEqual(waiting(state), []);
});

test('by length keeps the file and settles only its own question (#1069)', () => {
  const state = card(['a', 1, number(1, 0)], ['b', 0, number(0, 1)]);
  answer(state, 'a', 'length');
  assert.deepEqual(tracks(state), { a: 1, b: 0 });
  assert.deepEqual(waiting(state), ['b']);
});

test('one answer by number settles two crossed files (#1069)', () => {
  const state = card(['a', 1, number(1, 0)], ['b', 0, number(0, 1)]);
  answer(state, 'a', 'number');
  assert.deepEqual(tracks(state), { a: 0, b: 1 });
  assert.deepEqual(waiting(state), []);
});

test('answers by number settle a ring of files, from each start (#1069)', () => {
  const orders = [['a', 'b'], ['a', 'c'], ['b', 'a'], ['b', 'c'], ['c', 'a'], ['c', 'b']];
  for (const [first, second] of orders) {
    const state = card(['a', 1, number(1, 0)], ['b', 2, number(2, 1)], ['c', 0, number(0, 2)]);
    answer(state, first, 'number');
    assert.equal(state.waits.size, 2, `${first}, ${second}`);
    // A file that the first answer moved can only keep the pair or drop it.
    const { track } = state.match.pairs.find((p) => p.path === second);
    if (state.waits.get(track).basis === 'moved') continue;
    answer(state, second, 'number');
    assert.deepEqual(tracks(state), { a: 0, b: 1, c: 2 }, `${first}, ${second}`);
    assert.deepEqual(waiting(state), [], `${first}, ${second}`);
  }
});

test('a file that an answer moves to a track that is not of its number waits (#1069)', () => {
  // "b" was paired without a question, or by its number alone.
  for (const question of [null, { basis: 'number', byLength: null, byTitle: null, byNumber: null, partner: null }]) {
    const state = card(['a', 0, number(0, 1)], ['b', 1, question]);
    answer(state, 'a', 'number');
    assert.deepEqual(tracks(state), { a: 1, b: 0 });
    assert.equal(state.waits.get(0).basis, 'moved');
  }
});

test('an answer by title does not settle the number of the other file (#1069)', () => {
  const state = card(['a', 0, title(0, 1)], ['b', 1, number(1, 0)]);
  answer(state, 'a', 'title');
  assert.deepEqual(tracks(state), { a: 1, b: 0 });
  assert.deepEqual(waiting(state), ['b']);
});

test('a file whose title names another track waits on the track of its number (#1069)', () => {
  const state = card(['a', 0, null], ['b', 2, title(2, 0)], ['c', 1, number(1, 2)]);
  answer(state, 'c', 'number');
  assert.deepEqual(tracks(state), { a: 0, b: 1, c: 2 });
  assert.deepEqual(waiting(state), ['b']);
});

test('a swap by title is one question, and unpair frees the track (#1066)', () => {
  const swap = () => card(['a', 0, title(0, 1, 'b')], ['b', 1, title(1, 0, 'a')]);
  let state = swap();
  answer(state, 'a', 'title');
  assert.deepEqual([tracks(state), waiting(state)], [{ a: 1, b: 0 }, []]);
  state = swap();
  answer(state, 'a', 'length');
  assert.deepEqual([tracks(state), waiting(state)], [{ a: 0, b: 1 }, []]);
  state = swap();
  answer(state, 'a', 'unpair');
  assert.deepEqual([tracks(state), waiting(state), state.match.unmatched], [{ b: 1 }, ['b'], ['a']]);
});

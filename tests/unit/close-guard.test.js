import { test } from 'node:test';
import assert from 'node:assert/strict';

// closeguard.js has no imports, so it loads as it is.
const { createCloseGuard } = await import('../../app/ui/js/closeguard.js');

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test('sends only when the overall answer changes', () => {
  const guard = createCloseGuard();
  const sent = [];
  guard.connect((on) => sent.push(on));
  guard.set('plan', true);
  guard.set('activity', true);
  guard.set('plan', false);
  assert.deepEqual(sent, [true]);
  guard.set('activity', false);
  assert.deepEqual(sent, [true, false]);
  guard.set('activity', false);
  assert.deepEqual(sent, [true, false]);
});

test('what was set before connecting goes out on connect', () => {
  const guard = createCloseGuard();
  guard.set('plan', true);
  const sent = [];
  guard.connect((on) => sent.push(on));
  assert.deepEqual(sent, [true]);
  assert.equal(guard.has('plan'), true);
  assert.equal(guard.has('activity'), false);
});

test('nothing goes out on connect when there is nothing to lose', () => {
  const guard = createCloseGuard();
  guard.set('plan', true);
  guard.set('plan', false);
  const sent = [];
  guard.connect((on) => sent.push(on));
  assert.deepEqual(sent, []);
});

test('a send that failed is tried again on the next change', async () => {
  const guard = createCloseGuard();
  const sent = [];
  let fail = true;
  guard.connect((on) => {
    sent.push(on);
    return fail ? Promise.reject(new Error('no backend')) : Promise.resolve();
  });
  guard.set('plan', true);
  await settle();
  fail = false;
  guard.set('activity', true);
  assert.deepEqual(sent, [true, true]);
});

import { test } from 'node:test';
import assert from 'node:assert/strict';

// openguard.js has no imports, so it loads as it is.
const { openDecision } = await import('../../app/ui/js/openguard.js');

test('nothing staged and nothing running opens at once', () => {
  assert.equal(openDecision({}), 'open');
  assert.equal(openDecision({ staged: false, running: false, sameFolder: false }), 'open');
});

test('the folder already open, with nothing staged, opens again as before', () => {
  assert.equal(openDecision({ sameFolder: true }), 'open');
});

test('a staged plan asks before another folder is opened', () => {
  assert.equal(openDecision({ staged: true }), 'ask');
});

test('a staged plan leaves the folder already open as it is', () => {
  assert.equal(openDecision({ staged: true, sameFolder: true }), 'same');
});

test('a running operation refuses any open, staged or not', () => {
  assert.equal(openDecision({ running: true }), 'running');
  assert.equal(openDecision({ running: true, staged: true }), 'running');
  assert.equal(openDecision({ running: true, staged: true, sameFolder: true }), 'running');
  assert.equal(openDecision({ running: true, sameFolder: true }), 'running');
});

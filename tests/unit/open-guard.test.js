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

test('a folder being read offers to stop it when another folder is opened (#975)', () => {
  assert.equal(openDecision({ listing: true, running: true }), 'stop');
  // Before its card is up, a listing is not yet an operation on the card.
  assert.equal(openDecision({ listing: true }), 'stop');
  // A staged plan is part of the same question, not a second one.
  assert.equal(openDecision({ listing: true, running: true, staged: true }), 'stop');
});

test('the folder being read, asked for again, is left reading (#975)', () => {
  assert.equal(openDecision({ listing: true, running: true, sameFolder: true }), 'reading');
  assert.equal(openDecision({ listing: true, staged: true, sameFolder: true }), 'reading');
});

test('an operation that is not a listing still refuses the open (#975)', () => {
  assert.equal(openDecision({ running: true, listing: false }), 'running');
  assert.equal(openDecision({ running: true, listing: false, staged: true }), 'running');
});

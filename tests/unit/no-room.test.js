import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

// #1093, criteria 2 and 10: the message about a disk with too little room names the
// disk or a file on it, the needed room and the free room, in each language of the
// interface.
const dir = new URL('../../app/ui/js/i18n/', import.meta.url);
const read = (code) => JSON.parse(readFileSync(new URL(`${code}.json`, dir), 'utf8'));
const languages = JSON.parse(
  readFileSync(new URL('../prefs.js', dir), 'utf8').match(/^const LANGUAGES = (\[.*\]);$/m)[1],
);
const english = read('en')['error.noRoom'];

for (const code of new Set(['en', ...languages])) {
  test(`${code}: the message about too little room has the path and both numbers (#1093)`, () => {
    const text = read(code)['error.noRoom'];
    assert.equal(typeof text, 'string');
    for (const mark of ['{path}', '{needed}', '{free}']) {
      assert.equal(text.split(mark).length, 2, `${mark} once in: ${text}`);
    }
    if (code !== 'en') assert.notEqual(text, english);
  });
}

// An undo that stops because the room got too small has changed files already, so it
// has a message of its own.
const englishUndo = read('en')['error.noRoomUndo'];

for (const code of new Set(['en', ...languages])) {
  test(`${code}: an undo that stopped half-way has a message of its own (#1093)`, () => {
    const messages = read(code);
    const text = messages['error.noRoomUndo'];
    assert.equal(typeof text, 'string');
    for (const mark of ['{path}', '{needed}', '{free}']) {
      assert.equal(text.split(mark).length, 2, `${mark} once in: ${text}`);
    }
    assert.notEqual(text, messages['error.noRoom']);
    if (code !== 'en') assert.notEqual(text, englishUndo);
  });
}

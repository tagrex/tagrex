import { test } from 'node:test';
import assert from 'node:assert/strict';

// lyricstext.js has no imports, so it loads as it is.
const { firstLine, keepLineBreaks, stagedTitle } = await import('../../app/ui/js/lyricstext.js');

test('a cell shows the first line with text and says that more follows (#1035)', () => {
  assert.equal(firstLine('One\nTwo'), 'One …');
  assert.equal(firstLine('\r\n\r\nOne\r\nTwo'), 'One …');
  assert.equal(firstLine('One\rTwo'), 'One …');
  assert.equal(firstLine('One\n\n'), 'One');
  assert.equal(firstLine('\n \n'), '');
});

test('a value of one line is shown as it is (#1035)', () => {
  assert.equal(firstLine(' One '), ' One ');
  assert.equal(firstLine(''), '');
  assert.equal(firstLine(null), '');
});

test('the tooltip of a staged cell holds the whole text (#1035)', () => {
  const long = 'word '.repeat(200);
  assert.equal(stagedTitle(long, 'was "x"', true), `${long}\n\nwas "x"`);
  assert.equal(stagedTitle(long, undefined, true), long);
  assert.equal(stagedTitle('One\nTwo', 'was "x"', false), 'One\nTwo\n\nwas "x"');
  // Any other value reads whole in the cell.
  assert.equal(stagedTitle('Title', 'was "x"', false), 'was "x"');
  assert.equal(stagedTitle('Title', undefined, false), '');
  assert.equal(stagedTitle('', 'cleared', true), 'cleared');
});

test('typed text keeps the line breaks the file has (#1035)', () => {
  assert.equal(keepLineBreaks('One\nThree', 'One\r\nTwo'), 'One\r\nThree');
  assert.equal(keepLineBreaks('One\nThree', 'One\rTwo'), 'One\rThree');
  assert.equal(keepLineBreaks('One\nThree', 'One\nTwo'), 'One\nThree');
  assert.equal(keepLineBreaks('One\nTwo', ''), 'One\nTwo');
  assert.equal(keepLineBreaks('One\nTwo', null), 'One\nTwo');
});

test('an edit taken back is the value the file had (#1035)', () => {
  assert.equal(keepLineBreaks('One\nTwo\nThree', 'One\r\nTwo\nThree'), 'One\r\nTwo\nThree');
});

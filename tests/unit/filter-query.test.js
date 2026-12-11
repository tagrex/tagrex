import { test } from 'node:test';
import assert from 'node:assert/strict';

// filterquery.js has no imports, so it loads as it is.
const {
  composeFilterQuery,
  exactValue,
  formatFilterTerm,
  inFilterRange,
  isPendingExact,
  leadingNumber,
  parseFilterQuery,
  parseFilterRange,
  typingFilterTerm,
} =
  await import(
  '../../app/ui/js/filterquery.js'
);

const KEYS = new Set(['artist', 'title', 'album', 'year', 'file']);
const isKey = (key) => KEYS.has(key);
const parse = (text) => parseFilterQuery(text, isKey);

test('a single-term query means what it always meant (#937)', () => {
  assert.deepEqual(parse('artist:aphex twin'), { free: '', terms: [{ key: 'artist', value: 'aphex twin' }] });
  assert.deepEqual(parse('ARTIST:aphex'), { free: '', terms: [{ key: 'artist', value: 'aphex' }] });
  assert.deepEqual(parse('aphex twin'), { free: 'aphex twin', terms: [] });
  // An unknown name is plain text, colon and all.
  assert.deepEqual(parse('foo:bar baz'), { free: 'foo:bar baz', terms: [] });
  // A colon inside a value does not start a term.
  assert.deepEqual(parse('title:a:b'), { free: '', terms: [{ key: 'title', value: 'a:b' }] });
  assert.deepEqual(parse(''), { free: '', terms: [] });
});

test('several terms each run to the next one (#937)', () => {
  assert.deepEqual(parse('artist:aphex twin title:xtal'), {
    free: '',
    terms: [
      { key: 'artist', value: 'aphex twin' },
      { key: 'title', value: 'xtal' },
    ],
  });
  assert.deepEqual(parse('rephlex  artist:aphex year:1992'), {
    free: 'rephlex',
    terms: [
      { key: 'artist', value: 'aphex' },
      { key: 'year', value: '1992' },
    ],
  });
  // A term still being typed has an empty value.
  assert.deepEqual(parse('artist:aphex title:'), {
    free: '',
    terms: [
      { key: 'artist', value: 'aphex' },
      { key: 'title', value: '' },
    ],
  });
});

test('a quoted value keeps a word-colon of its own (#937)', () => {
  assert.deepEqual(parse('title:"live year:1992" artist:x'), {
    free: '',
    terms: [
      { key: 'title', value: 'live year:1992' },
      { key: 'artist', value: 'x' },
    ],
  });
  assert.deepEqual(parse('title:"say \\"hi\\"" rest'), {
    free: 'rest',
    terms: [{ key: 'title', value: 'say "hi"' }],
  });
  // An unclosed quote is part of the value.
  assert.deepEqual(parse('title:"open'), { free: '', terms: [{ key: 'title', value: '"open' }] });
});

test('terms are quoted only when they would not read back (#937)', () => {
  assert.equal(formatFilterTerm({ key: 'artist', value: 'aphex twin' }), 'artist:aphex twin');
  assert.equal(formatFilterTerm({ key: 'title', value: 'a:b' }), 'title:a:b');
  assert.equal(formatFilterTerm({ key: 'title', value: 'live year:1992' }), 'title:"live year:1992"');
  assert.equal(formatFilterTerm({ key: 'title', value: '"q"' }), 'title:"\\"q\\""');
});

test('free text and terms compose into a query that parses back (#937)', () => {
  const cases = [
    ['', [{ key: 'artist', value: 'aphex twin' }]],
    ['rephlex', [{ key: 'artist', value: 'aphex' }, { key: 'title', value: 'live year:1992' }]],
    ['plain words', []],
    ['', [{ key: 'title', value: 'say "hi"' }, { key: 'year', value: '1992' }]],
  ];
  for (const [free, terms] of cases) {
    const query = composeFilterQuery(free, terms);
    assert.deepEqual(parse(query), { free, terms }, query);
  }
  assert.equal(composeFilterQuery('  x ', [{ key: 'year', value: '1992' }]), 'x year:1992');
});

test('empty quotes ask for an empty field, a bare key does not (#991)', () => {
  assert.deepEqual(parse('artist:x title:""'), {
    free: '',
    terms: [
      { key: 'artist', value: 'x' },
      { key: 'title', value: '', empty: true },
    ],
  });
  assert.deepEqual(parse('title:'), { free: '', terms: [{ key: 'title', value: '' }] });
  assert.equal(formatFilterTerm({ key: 'title', value: '', empty: true }), 'title:""');
  const terms = [{ key: 'title', value: '', empty: true }, { key: 'year', value: '1995-1999' }];
  assert.deepEqual(parse(composeFilterQuery('x', terms)), { free: 'x', terms });
});

test('a range has a start, an end or both, and a start not above the end (#991)', () => {
  assert.deepEqual(parseFilterRange('1995-1999'), { lo: 1995, hi: 1999 });
  assert.deepEqual(parseFilterRange(' 1995 - 1999 '), { lo: 1995, hi: 1999 });
  assert.deepEqual(parseFilterRange('128-'), { lo: 128, hi: null });
  assert.deepEqual(parseFilterRange('-2:00'), { lo: null, hi: 120 });
  assert.deepEqual(parseFilterRange('1:02:00-'), { lo: 3720, hi: null });
  assert.deepEqual(parseFilterRange('127.5-128.5'), { lo: 127.5, hi: 128.5 });
  assert.equal(parseFilterRange('1996-03'), null);
  assert.equal(parseFilterRange('1996'), null);
  assert.equal(parseFilterRange('-'), null);
  assert.equal(parseFilterRange('a-b'), null);
});

test('a field counts by its leading number (#991)', () => {
  assert.equal(leadingNumber('1996-03-01'), 1996);
  assert.equal(leadingNumber('03/12'), 3);
  assert.equal(leadingNumber('128.00'), 128);
  assert.equal(leadingNumber('A1'), null);
  assert.equal(leadingNumber(''), null);
  assert.equal(inFilterRange(1995, { lo: 1995, hi: 1999 }), true);
  assert.equal(inFilterRange(1999, { lo: 1995, hi: 1999 }), true);
  assert.equal(inFilterRange(2000, { lo: 1995, hi: 1999 }), false);
  assert.equal(inFilterRange(300, { lo: 128, hi: null }), true);
  assert.equal(inFilterRange(null, { lo: null, hi: 120 }), false);
});

test('the term at the caret is a value, a field name being typed, or nothing (#992)', () => {
  const at = (text, caret) => typingFilterTerm(text, caret, isKey);
  assert.deepEqual(at('artist:'), { kind: 'value', key: 'artist', start: 0, partial: '' });
  assert.deepEqual(at('x artist:aphex tw'), { kind: 'value', key: 'artist', start: 2, partial: 'aphex tw' });
  assert.deepEqual(at('artist:"hard t'), { kind: 'value', key: 'artist', start: 0, partial: 'hard t' });
  assert.deepEqual(at('aphex ar'), { kind: 'key', start: 6, partial: 'ar' });
  assert.deepEqual(at('жа'), { kind: 'key', start: 0, partial: 'жа' });
  // A closed quote finishes its term, and the word after it is free text.
  assert.deepEqual(at('title:"live year:1992" ar'), { kind: 'key', start: 23, partial: 'ar' });
  assert.equal(at('title:""'), null);
  assert.equal(at('aphex '), null);
  assert.equal(at(''), null);
  // Only the text before the caret counts.
  assert.deepEqual(at('artist:aphex title:x', 9), { kind: 'value', key: 'artist', start: 0, partial: 'ap' });
});

test('a value starting with = asks for the whole field (#993)', () => {
  assert.equal(exactValue('=Trance'), 'Trance');
  assert.equal(exactValue('= Hard Trance '), 'Hard Trance');
  assert.equal(exactValue('Trance'), null);
  assert.equal(exactValue('='), null);
  assert.equal(isPendingExact('='), true);
  assert.equal(isPendingExact('=x'), false);
  // An exact term round-trips through the query like any other.
  const terms = [{ key: 'artist', value: '=Aphex Twin' }];
  assert.equal(composeFilterQuery('', terms), 'artist:=Aphex Twin');
  assert.deepEqual(parse('artist:=Aphex Twin'), { free: '', terms });
});

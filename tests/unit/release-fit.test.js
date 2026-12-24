import { test } from 'node:test';
import assert from 'node:assert/strict';

// releasefit.js has no imports, so it loads as it is.
const { catnoKey, catnosOf, cutsUnsure, fitChips, fitScore, pairingCounts, sharedYear, yearOf } = await import(
  '../../app/ui/js/releasefit.js'
);

const kinds = (chips) => chips.map((chip) => `${chip.kind}:${chip.state}`);

test('a catalog number is compared as letters and digits only (#990)', () => {
  assert.equal(catnoKey('74321 24117 2'), catnoKey('74321_241172'));
  assert.equal(catnoKey('aa-8815'), 'AA8815');
  assert.deepEqual(catnosOf(['TOTH 006, TOTH 006CD', 'toth006', 'none', null]), ['TOTH006', 'TOTH006CD']);
});

test('years come from the start of a value and must all agree (#990)', () => {
  assert.equal(yearOf('1996-03-01'), '1996');
  assert.equal(yearOf(1999), '1999');
  assert.equal(yearOf(''), null);
  assert.equal(sharedYear(['1996', '1996-05']), '1996');
  assert.equal(sharedYear(['1996', '1997']), null);
  assert.equal(sharedYear(['1996', '']), null);
});

test('folder evidence: catalog number and year (#990)', () => {
  assert.deepEqual(
    kinds(fitChips({ folderCatno: '74321 241172', releaseCatnos: ['74321 24117 2'], wantYear: '1994', releaseYear: 1994 })),
    ['catno:hit', 'year:hit'],
  );
  assert.deepEqual(
    kinds(fitChips({ folderCatno: 'AA 8815', releaseCatnos: ['AA 8816'], wantYear: '1999', releaseYear: 2001 })),
    ['catno:miss', 'year:miss'],
  );
});

test('nothing to compare shows no chip, never a miss (#990)', () => {
  assert.deepEqual(fitChips({}), []);
  assert.deepEqual(fitChips({ folderCatno: 'AA 8815', releaseCatnos: [] }), []);
  assert.deepEqual(fitChips({ releaseCatnos: ['AA 8815'], releaseYear: 1999 }), []);
  assert.deepEqual(fitChips({ files: 3, tracks: 0 }), []);
  assert.deepEqual(fitChips({ files: 3, tracks: 5, lengthTotal: 0 }).map((c) => c.kind), ['files']);
});

test('file count: fewer files is part of the release, more is a miss (#990)', () => {
  assert.deepEqual(kinds(fitChips({ files: 12, tracks: 12 })), ['files:hit']);
  assert.deepEqual(kinds(fitChips({ files: 3, tracks: 12 })), ['files:part']);
  assert.deepEqual(kinds(fitChips({ files: 14, tracks: 12 })), ['files:miss']);
});

test('engine and lengths chips count against the comparable files (#990)', () => {
  const chips = fitChips({ files: 12, tracks: 12, titled: 11, isrc: 2, waits: 1, lengthHits: 12, lengthTotal: 12 });
  assert.deepEqual(kinds(chips), ['files:hit', 'titles:part', 'lengths:hit', 'isrc:hit', 'waits:miss']);
  assert.deepEqual(chips[1], { kind: 'titles', state: 'part', n: 11, of: 12 });
  // Three files of a twelve-track release: three titles out of three is all of them.
  assert.deepEqual(kinds(fitChips({ files: 3, tracks: 12, titled: 3 })), ['files:part', 'titles:hit']);
  assert.deepEqual(kinds(fitChips({ files: 3, tracks: 12, titled: 0, lengthHits: 0, lengthTotal: 3 })), [
    'files:part',
    'titles:miss',
    'lengths:miss',
  ]);
});

test('pairing counts: titles and ISRC pair, waits are counted apart (#990)', () => {
  const counts = pairingCounts([
    { basis: 'title', waits: false },
    { basis: 'close-title', waits: false },
    { basis: 'moved-title', waits: true },
    { basis: 'isrc', waits: false },
    { basis: 'length', waits: false },
    { basis: 'length', waits: false, title_fits: true },
    { basis: 'number', waits: true },
    null,
  ]);
  assert.deepEqual(counts, { titled: 5, isrc: 1, waits: 2 });
});

test('only a mix that states no length leaves the cuts unsure (#1048)', () => {
  const tracks = [{ title: 'A', duration_secs: null }, { title: 'B' }];
  const mix = { release_types: ['compilation', 'dj-mix'], tracks };
  assert.equal(cutsUnsure(mix), true);
  assert.equal(cutsUnsure({ ...mix, tracks: [tracks[0], { title: 'B', duration_secs: 200 }] }), false);
  assert.equal(cutsUnsure({ ...mix, release_types: ['compilation'] }), false);
  assert.equal(cutsUnsure({ ...mix, tracks: tracks.slice(0, 1) }), false);
  assert.equal(cutsUnsure({ tracks }), false);
  assert.equal(cutsUnsure(undefined), false);
});

test('the best fit ranks by the evidence of the chips (#1049)', () => {
  const ten = { files: 10, wantYear: '1998', releaseYear: '1998' };
  const better = (a, b, why) => assert.ok(fitScore(a) > fitScore(b), why);
  const album = { ...ten, tracks: 10, titled: 10 };
  better(album, { ...album, titled: 6 }, 'more titles');
  better({ ...album, titled: 9 }, { ...ten, tracks: 1, titled: 1 }, 'the album over a single with one of the files');
  better(album, { ...album, tracks: 25 }, 'as many tracks as files');
  better({ ...album, lengthHits: 10, lengthTotal: 10 }, { ...album, lengthHits: 2, lengthTotal: 10 }, 'lengths');
  better(album, { ...album, titled: 7, lengthHits: 7, lengthTotal: 10 }, 'all titles without lengths over some of both');
  better(album, { ...album, lengthHits: 0, lengthTotal: 10 }, 'no lengths over lengths that disagree');
  better(album, { ...album, waits: 4 }, 'no pairs to check');
  better(album, { ...album, releaseYear: '2004' }, 'the year');
  const withNumber = { ...album, folderCatno: 'AA 8815' };
  better({ ...withNumber, titled: 9, releaseCatnos: ['AA8815'] }, { ...withNumber, releaseCatnos: ['BB 1'] }, 'the edition by its number');
  better(
    { ...withNumber, releaseCatnos: ['BB 1'] },
    { ...withNumber, titled: 0, releaseCatnos: ['AA 8815'] },
    'the same number on another label is not enough',
  );
  assert.equal(fitScore({}), 0);
});

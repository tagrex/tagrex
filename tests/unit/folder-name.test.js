import { test } from 'node:test';
import assert from 'node:assert/strict';

// foldername.js has no imports, so it loads as it is.
const { parseFolderName, splitCatnoQuery, catnoQuery, catnoKey, compactCatno, hitsCarryCatno } = await import(
  '../../app/ui/js/foldername.js'
);

const cases = [
  ['(AA 8815) - DJ Don & Svenson - Carmina Disco (1999)', 'DJ Don & Svenson Carmina Disco', 'AA 8815', '1999'],
  ['3 Times 6 - Im_Gonna_Make_It-(0041815_CON)-CDM-1996-ZgbK [flac]', '3 Times 6 Im Gonna Make It', '0041815 CON', '1996'],
  ['3_Times_6-Im_Gonna_Make_It-(BESTBOY2309)-WEB-1996-DJ', '3 Times 6 Im Gonna Make It', 'BESTBOY2309', '1996'],
  ['3rd_Nation-I_Believe-(74321_241172)-CDM-1994-iDF', '3rd Nation I Believe', '74321 241172', '1994'],
  ['(1999) Bangin the Box Volume 4', 'Bangin the Box Volume 4', null, '1999'],
  ["VA - Three DJ's In A Box - Volume II (1997) [FLAC]", "Three DJ's In A Box Volume II", null, '1997'],
  ['Jay-Z - The Blueprint (2001)', 'Jay-Z The Blueprint', null, '2001'],
  ['[ISP 1185] Anita Adams - Got To Feel Good', 'Anita Adams Got To Feel Good', 'ISP 1185', null],
  ['[PLATMU2] Poltergeist - Vicious Circles', 'Poltergeist Vicious Circles', 'PLATMU2', null],
  ['Artist - Title [CAT_042] [2004] [FLAC]', 'Artist Title', 'CAT 042', '2004'],
  ['Boards of Canada - Music Has the Right to Children', 'Boards of Canada Music Has the Right to Children', null, null],
];

for (const [name, text, catno, year] of cases) {
  test(`a folder name reads into its parts: ${name} (#978)`, () => {
    assert.deepEqual(parseFolderName(name), { text, catno, year });
  });
}

test('a parenthesised word without a digit stays in the title (#978)', () => {
  assert.deepEqual(parseFolderName('Artist - Title (Remixes) (2004)'), {
    text: 'Artist Title (Remixes)',
    catno: null,
    year: '2004',
  });
});

test('a numbered part of the title is no catalog number (#978)', () => {
  for (const [name, text] of [
    ['Artist - Album (Vol. 2)', 'Artist Album (Vol. 2)'],
    ['Artist - Album (Part 1) (2001)', 'Artist Album (Part 1)'],
    ['Artist - Album (CD1)', 'Artist Album (CD1)'],
    ['Artist - Album (2CD)', 'Artist Album (2CD)'],
    ['Artist - Album (Remastered 2009)', 'Artist Album (Remastered 2009)'],
    ['Artist - Album [Vol. 2]', 'Artist Album [Vol. 2]'],
    ['Artist - Album (CD 2)', 'Artist Album (CD 2)'],
    ['Artist - Album (CD 12)', 'Artist Album (CD 12)'],
    ['Artist - Album (Bonus CD 2)', 'Artist Album (Bonus CD 2)'],
  ]) {
    assert.deepEqual({ text: parseFolderName(name).text, catno: parseFolderName(name).catno }, { text, catno: null }, name);
  }
});

test('only the first catalog number is taken (#978)', () => {
  assert.equal(parseFolderName('Artist - Title (CAT 1) (CAT 2)').catno, 'CAT 1');
  assert.equal(parseFolderName('[CAT 1] Artist - Title (CAT 2)').catno, 'CAT 1');
});

test('a media tag in square brackets goes, as a format tag does (#978)', () => {
  assert.equal(parseFolderName('Artist - Album [2CD]').text, 'Artist Album');
});

test('square brackets that are not format tags stay (#978)', () => {
  assert.equal(parseFolderName('Artist - Title [Deluxe]').text, 'Artist Title [Deluxe]');
});

test('an empty or missing name gives nothing to search (#978)', () => {
  assert.deepEqual(parseFolderName(''), { text: '', catno: null, year: null });
  assert.deepEqual(parseFolderName(undefined), { text: '', catno: null, year: null });
});

test('catno: searches the catalog number, anything else is text (#978)', () => {
  assert.deepEqual(splitCatnoQuery('catno:AA 8815'), { catno: 'AA 8815' });
  assert.deepEqual(splitCatnoQuery('  CatNo : AA 8815 '), { catno: 'AA 8815' });
  assert.deepEqual(splitCatnoQuery('catno:'), { text: '' });
  assert.deepEqual(splitCatnoQuery(' Carmina Disco '), { text: 'Carmina Disco' });
  assert.deepEqual(splitCatnoQuery('Title catno:AA'), { text: 'Title catno:AA' });
  assert.equal(catnoQuery('AA 8815'), 'catno:AA 8815');
});

test('one catalog number however it is spaced or punctuated (#1000)', () => {
  assert.equal(catnoKey('WARP CD 55'), 'warpcd55');
  assert.equal(catnoKey('warp-cd55'), 'warpcd55');
  assert.equal(catnoKey('74321 24117 2'), catnoKey('74321 241172'));
  assert.equal(catnoKey(null), '');
});

test('the second search drops the spaces only (#1000)', () => {
  assert.equal(compactCatno('WARP CD 55'), 'WARPCD55');
  assert.equal(compactCatno('OLE 299-2'), 'OLE299-2');
  assert.equal(compactCatno('WARPCD55'), 'WARPCD55');
});

test('hits carry the catalog number only when one of them has it (#1000)', () => {
  const wrong = [{ catalog_number: 'WARP CD 155' }, { catalog_number: 'WARP CD52' }, { catalog_number: null }];
  assert.equal(hitsCarryCatno(wrong, 'WARP CD 55'), false);
  assert.equal(hitsCarryCatno([...wrong, { catalog_number: 'warpcd55' }], 'WARP CD 55'), true);
  assert.equal(hitsCarryCatno([], 'WARP CD 55'), false);
  assert.equal(hitsCarryCatno(wrong, ''), false);
});

test('a CD word beside a label prefix or a long number is a catalog number (#1001)', () => {
  for (const [name, text, catno] of [
    ['Boards of Canada - Music Has the Right to Children (WARP CD 55) (1998)', 'Boards of Canada Music Has the Right to Children', 'WARP CD 55'],
    ['(CD NTH 8) - Artist - Title', 'Artist Title', 'CD NTH 8'],
    ['[WARP CD 55] Artist - Title', 'Artist Title', 'WARP CD 55'],
    ['Artist - Title (CD 1234)', 'Artist Title', 'CD 1234'],
    ['Artist_-_Title-(WARP_CD_55)-CD-1998-GRP', 'Artist Title', 'WARP CD 55'],
  ]) {
    const parts = parseFolderName(name);
    assert.deepEqual({ text: parts.text, catno: parts.catno }, { text, catno }, name);
  }
});

test('a date in brackets is the year, never the catalog number (#1045)', () => {
  for (const [name, text, catno, year] of [
    ['(2022-10-06) Lessons [KIWI025]', 'Lessons', 'KIWI025', '2022'],
    ['[2022.10.06] Artist - Title', 'Artist Title', null, '2022'],
    ['Artist - Title (06.10.2022)', 'Artist Title', null, '2022'],
    ['Artist - Title (10/25/2022)', 'Artist Title', null, '2022'],
    ['Artist - Title (2022 10 06)', 'Artist Title', null, '2022'],
    ['Artist - Title (20221006)', 'Artist Title', null, '2022'],
    ['Artist - Title (2022-10) (AA 8815)', 'Artist Title', 'AA 8815', '2022'],
    ['Artist_-_Title-(2022_10_06)-WEB-2022-GRP', 'Artist Title', null, '2022'],
  ]) {
    assert.deepEqual(parseFolderName(name), { text, catno, year }, name);
  }
});

test('a range of years stays in the title (#1045)', () => {
  assert.deepEqual(parseFolderName('Artist - Best Of (1990-1995) [CAT 1]'), {
    text: 'Artist Best Of (1990-1995)',
    catno: 'CAT 1',
    year: null,
  });
});

test('a number that only resembles a date is a catalog number (#1045)', () => {
  for (const catno of ['CAT-2001', '202210', '2022-13-06', '45.45.2022', '1234-10-06', '2001-2', '20221399']) {
    assert.equal(parseFolderName(`Artist - Title (${catno})`).catno, catno);
  }
});

test('a year or a date in front of the name is the year, the rest is the text (#1046)', () => {
  for (const [name, text, catno, year] of [
    ['2022 - Artist - Title', 'Artist Title', null, '2022'],
    ['2022 - Title', 'Title', null, '2022'],
    ['2022-10-06 - Artist - Title', 'Artist Title', null, '2022'],
    ['2022.10.06 - Artist - Title', 'Artist Title', null, '2022'],
    ['[CAT 1] 2022 - Artist - Title', 'Artist Title', 'CAT 1', '2022'],
    ['2022 - Artist - Title (AA 8815) [FLAC]', 'Artist Title', 'AA 8815', '2022'],
    ['1998-Artist_Name-Title', 'Artist Name Title', null, '1998'],
    ['2022-10-06-Artist_Name-Title', 'Artist Name Title', null, '2022'],
    ['2022 - Artist_Name-Title-WEB-2022-GRP', 'Artist Name Title', null, '2022'],
    ['2022 - 1984', '1984', null, '2022'],
  ]) {
    assert.deepEqual(parseFolderName(name), { text, catno, year }, name);
  }
});

test('a year after the title still ends the name (#1046)', () => {
  assert.equal(parseFolderName('Artist-Title-WEB-1996-GRP').text, 'Artist Title');
  assert.equal(parseFolderName('Artist - Title - 2022-10-06').text, 'Artist Title');
  assert.equal(parseFolderName('1349 - Title').text, '1349 Title');
});

test('a year between the artist and the title keeps the title (#1047)', () => {
  for (const [name, text, catno, year] of [
    ['Artist - 1998 - Title', 'Artist Title', null, '1998'],
    ['VA - 1998 - Title', 'Title', null, '1998'],
    ['Artist - 1998 - Title - Remixes', 'Artist Title Remixes', null, '1998'],
    ['Artist - 2022-10-06 - Title', 'Artist Title', null, '2022'],
    ['Artist - 2022.10.06 - Title', 'Artist Title', null, '2022'],
    ['[CAT 1] Artist - 1998 - Title [FLAC]', 'Artist Title', 'CAT 1', '1998'],
    ['Artist (CAT 1) - 1998 - Title', 'Artist Title', 'CAT 1', '1998'],
    ['Artist - 1998 - Some_Title-WEB-1998-GRP', 'Artist Some Title', null, '1998'],
    ['Artist - 2014 - 1989', 'Artist 1989', null, '2014'],
    ['2022 - Artist - 1984', 'Artist 1984', null, '2022'],
  ]) {
    assert.deepEqual(parseFolderName(name), { text, catno, year }, name);
  }
});

test('a tag after the year of a complete name is dropped (#1047)', () => {
  assert.equal(parseFolderName('Artist - Title - 1999 - GRP').text, 'Artist Title');
  assert.equal(parseFolderName('2022 - Artist - Title - 2022').text, 'Artist Title');
  assert.equal(parseFolderName('2022 - Title - 2022').text, 'Title');
  assert.equal(parseFolderName('Artist - 1998').text, 'Artist');
});

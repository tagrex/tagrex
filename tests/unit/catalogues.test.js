import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';

// What a translation has to keep (#1053). See docs/translating.md for the same
// rules in words. That every catalogue has the same keys, and has the codes the
// backend sends, is checked in app/tests/catalogue.rs.
const dir = new URL('../../app/ui/js/i18n/', import.meta.url);
const read = (code) => readFileSync(new URL(`${code}.json`, dir), 'utf8');
const languages = readdirSync(dir)
  .filter((name) => name.endsWith('.json'))
  .map((name) => name.slice(0, -5));

// The languages the app offers. A catalogue of any other language is a
// translation in progress (#1056): it may have gaps, but no mistakes.
const offered = JSON.parse(
  readFileSync(new URL('../prefs.js', dir), 'utf8').match(/^const LANGUAGES = (\[.*\]);$/m)[1],
);

const PLURALS = ['zero', 'one', 'two', 'few', 'many', 'other'];

// Texts where a translation says the same with other marks.
const EXCEPTIONS = {
  // Not a tag: "<multiple values>" is what the cell shows.
  'editor.multipleValues': { markup: true },
  // Called with `files` ("3 files") and `n` (3); Russian and Ukrainian use `n`.
  'toast.cover.previewShrink': { same: { '{n}': '{files}' } },
  'cover.shrinkTitle': { same: { '{n}': '{files}' } },
};

const forms = (value) => (typeof value === 'string' ? [value] : Object.values(value));

// The marks of one text that the app reads: what it fills in, what a mask
// understands, and markup. Sorted, because a translation may move them.
function marks(key, text) {
  const exception = EXCEPTIONS[key] || {};
  const found = [
    ...(text.match(/\{\w+\}/g) || []).map((mark) => (exception.same && exception.same[mark]) || mark),
    ...(text.match(/%[a-z_]+(?::\d+)?%/gi) || []),
    ...(text.match(/\$\w+\(/g) || []),
    ...(exception.markup ? [] : text.match(/<[a-z/!][^>]*>?|&#?\w+;/gi) || []),
  ];
  return found.sort();
}

// Every mistake in one catalogue, as readable lines. With `complete` a gap is a
// mistake too: a missing plural form or an empty text.
function problems(code, catalogue, english, complete = true) {
  const found = [];
  // A file name can have an underscore (pt_BR), a language tag cannot.
  const tag = code.replaceAll('_', '-');
  // For a language Node has no rules for, it would take those of the system.
  const known = Intl.PluralRules.supportedLocalesOf([tag]).length > 0;
  const rules = new Intl.PluralRules(known ? tag : 'en');
  const needed = new Set();
  // Forms that also stand for more than 0 and 1, such as the Russian `one` (21).
  const several = new Set();
  // A round million has a form of its own in Spanish, French and Italian (#1055).
  for (const n of [...Array(201).keys(), 1000000]) {
    needed.add(rules.select(n));
    if (n > 1) several.add(rules.select(n));
  }
  const allowed = new Set(known ? [...rules.resolvedOptions().pluralCategories, 'other'] : PLURALS);

  for (const [key, value] of Object.entries(catalogue)) {
    const say = (what) => found.push(`${code} ${key}: ${what}`);
    const source = english[key];
    if (source === undefined) {
      say('not in English');
      continue;
    }
    const plural = value !== null && typeof value === 'object' && !Array.isArray(value);
    if (!plural && typeof value !== 'string') {
      say('neither a text nor plural forms');
      continue;
    }
    if (plural !== (typeof source === 'object')) {
      say(plural ? 'has plural forms, English has none' : 'has no plural forms');
      continue;
    }
    if (!complete && forms(value).every((text) => text === '')) continue;
    if (plural) {
      if (complete) for (const form of needed) if (!(form in value)) say(`no form "${form}"`);
      for (const form of Object.keys(value)) {
        if (!PLURALS.includes(form) || !allowed.has(form)) say(`unknown form "${form}"`);
      }
    }
    if (forms(value).some((text) => typeof text !== 'string' || (!text.trim() && (complete || text !== '')))) {
      say('an empty text');
      continue;
    }
    // The other forms of English say the same as `other`, which is the general one.
    const want = marks(key, plural ? source.other : source);
    for (const [form, text] of plural ? Object.entries(value) : [['', value]]) {
      if (text === '') continue;
      const have = marks(key, text);
      // "This file has…" needs no number, as long as the form is for one thing.
      const free = plural && !(known && several.has(form)) && !have.includes('{n}');
      const expected = free ? want.filter((mark) => mark !== '{n}') : want;
      if (have.join(' ') !== expected.join(' ')) {
        say(`${form && `form "${form}" `}has [${have.join(' ')}], English has [${want.join(' ')}]`);
      }
    }
  }
  return found;
}

const english = JSON.parse(read('en'));

test('each language the app offers has a catalogue, and an entry in Settings (#1053)', () => {
  assert.deepEqual(offered.filter((code) => !languages.includes(code)), []);
  const page = readFileSync(new URL('../../index.html', dir), 'utf8');
  const select = page.match(/<select id="set-lang"[\s\S]*?<\/select>/)[0];
  const listed = [...select.matchAll(/<option value="([^"]+)"/g)].map((match) => match[1]);
  assert.deepEqual(listed.sort(), ['auto', ...offered].sort());
});

for (const code of languages) {
  // Written the way a translation platform writes it, so that its first change
  // is only the texts. It also finds a key that is there twice: reading keeps
  // the last one in silence.
  test(`${code}.json has the standard layout and no key twice (#1053)`, () => {
    const source = read(code);
    assert.ok(
      source === `${JSON.stringify(JSON.parse(source), null, 2)}\n`,
      `${code}.json: a key is there twice, or the indent is not 2 spaces, or the last line end is missing`,
    );
  });

  test(`${code}.json keeps placeholders, markup and plural forms (#1053)`, () => {
    assert.deepEqual(problems(code, JSON.parse(read(code)), english, offered.includes(code)), []);
  });
}

test('the check finds each kind of mistake (#1053)', () => {
  const source = {
    plain: 'Save {files} as <b>%artist%</b> with $upper(x)',
    count: { one: '{n} file', other: '{n} files' },
  };
  const good = {
    plain: 'Mit $upper(x) {files} als <b>%artist%</b> sichern',
    count: { one: '{n} Datei', other: '{n} Dateien' },
  };
  assert.deepEqual(problems('de', good, source), []);
  assert.deepEqual(problems('de', { count: { one: 'Diese Datei', other: '{n} Dateien' } }, source), []);
  const broken = [
    { plain: good.plain.replace('{files}', '') },
    { plain: good.plain.replace('{files}', '{Dateien}') },
    { plain: `${good.plain} {files}` },
    { plain: good.plain.replace('%artist%', '%interpret%') },
    { plain: good.plain.replace('$upper(', '$gross(') },
    { plain: good.plain.replace('</b>', '') },
    { plain: `${good.plain} <img src=x onerror=y>` },
    { plain: `${good.plain} <img src=x onerror=y` },
    { plain: ' ' },
    { plain: null },
    { plain: { one: 'a', other: 'b' } },
    { count: '{n} Dateien' },
    { count: { other: '{n} Dateien' } },
    { count: { one: '{n} Datei', other: 'Dateien' } },
    { count: { ...good.count, few: '{n} Dateien' } },
    { extra: 'Mehr' },
  ];
  for (const change of broken) {
    assert.equal(problems('de', { ...good, ...change }, source).length, 1, JSON.stringify(change));
  }
  // The Russian `one` is also 21, so the number has to stay.
  assert.equal(problems('ru', { count: { one: 'этот файл', few: '{n} файла', many: '{n} файлов' } }, source).length, 1);
  // Spanish without the form for round millions.
  assert.equal(problems('es', { count: { one: '{n} archivo', other: '{n} archivos' } }, source).length, 1);
  // Russian without its `few` form.
  assert.equal(problems('ru', { count: { one: '{n} файл', many: '{n} файлов' } }, source).length, 1);
});

test('a translation in progress may have gaps, but no mistakes (#1056)', () => {
  const source = { plain: 'Save {files} as <b>%artist%</b>', count: { one: '{n} file', other: '{n} files' } };
  const check = (catalogue, code = 'pl') => problems(code, catalogue, source, false);
  for (const gap of [
    {},
    { plain: '' },
    { plain: 'Zapisz {files} jako <b>%artist%</b>' },
    { count: { one: '', other: '' } },
    { count: { one: '{n} plik', few: '', many: '' } },
    { count: { one: '{n} plik' } },
  ]) {
    assert.deepEqual(check(gap), [], JSON.stringify(gap));
  }
  for (const mistake of [
    { plain: 'Zapisz jako <b>%artist%</b>' },
    { plain: 'Zapisz {files} jako %artist%' },
    { plain: ' ' },
    { plain: null },
    { count: '{n} pliki' },
    { count: { one: '{n} plik', few: 'pliki', many: '' } },
    { count: { one: '{n} plik', two: '{n} pliki' } },
    { extra: 'Więcej' },
  ]) {
    assert.equal(check(mistake).length, 1, JSON.stringify(mistake));
  }
  // A region in the file name, and a language without plural rules in Node.
  for (const code of ['pt_BR', 'pt-BR', 'tlh']) {
    assert.deepEqual(check({ count: { one: '{n} a', other: '{n} b' } }, code), [], code);
    assert.equal(check({ plain: 'x' }, code).length, 1, code);
  }
});

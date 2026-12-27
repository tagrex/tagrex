import { test } from 'node:test';
import assert from 'node:assert/strict';

// releaserefs.js has no imports, so it loads as it is.
const { releaseTrackRefs } = await import('../../app/ui/js/releaserefs.js');

/** A release track with every field the backend sends, as it sends them. */
const track = (position, title, fields = {}) => ({
  position,
  disc: null,
  artist: null,
  title,
  duration_secs: null,
  isrc: null,
  bpm: null,
  key: null,
  section: null,
  composers: [],
  lyricists: [],
  remixers: [],
  disc_subtitle: null,
  ...fields,
});

const release = (tracks, artist = 'The Paper Lanterns') => ({ id: '1', artist, title: 'Harbour Lights', tracks });

/** The entries as they arrive in Rust: JSON drops what is `undefined`. */
const sent = (rel) => JSON.parse(JSON.stringify(releaseTrackRefs(rel)));

/** The discs as Rust reads them: a missing `disc` and `null` both mean none. */
const discs = (rel) => sent(rel).map((entry) => entry.disc ?? null);

/** Whether Rust can read the entry as an `ImportTrackDto`: one entry it cannot
 * read fails the whole command, and then nothing pairs. */
function assertImportTrack(entry) {
  const whole = (max) => (value) => Number.isInteger(value) && value >= 0 && value <= max;
  const string = (value) => typeof value === 'string';
  const strings = (value) => Array.isArray(value) && value.every(string);
  for (const field of ['position', 'artist', 'title']) {
    assert.ok(string(entry[field]), `${field} must be a string: ${JSON.stringify(entry)}`);
  }
  const optional = {
    disc: whole(2 ** 32 - 1),
    duration_secs: whole(Number.MAX_SAFE_INTEGER),
    isrc: string,
    bpm: whole(65535),
    key: string,
    disc_subtitle: string,
  };
  for (const [field, fits] of Object.entries(optional)) {
    const value = entry[field] ?? null;
    assert.ok(value === null || fits(value), `${field}: ${JSON.stringify(entry)}`);
  }
  // A list may be left out, but not sent as null.
  for (const field of ['composers', 'lyricists', 'remixers']) {
    if (field in entry) assert.ok(strings(entry[field]), `${field}: ${JSON.stringify(entry)}`);
  }
}

test('each track goes with the disc the source states (#1060)', () => {
  const tracks = [
    track('1-1', 'Slow Ferry', { disc: 1 }),
    track('1-2', 'Copper Rain', { disc: 1 }),
    track('2-1', 'Night Market', { disc: 2 }),
    track('12-1', 'Last Tram', { disc: 12 }),
  ];
  assert.deepEqual(discs(release(tracks)), [1, 1, 2, 12]);
});

test('the disc is taken from the track, not from its position (#1060)', () => {
  // Each disc numbered from 1 again, with the disc stated beside the position.
  const tracks = [track('1', 'Slow Ferry', { disc: 1 }), track('1', 'Night Market', { disc: 2 })];
  assert.deepEqual(discs(release(tracks)), [1, 2]);
});

test('the one disc of a release is sent when the source states it (#1060)', () => {
  assert.deepEqual(discs(release([track('1', 'Slow Ferry', { disc: 1 }), track('2', 'Copper Rain', { disc: 1 })])), [1, 1]);
});

test('a track without a stated disc is sent without one (#1060)', () => {
  const noField = track('3', 'Night Market');
  delete noField.disc;
  const tracks = [track('1', 'Slow Ferry'), track('2', 'Copper Rain', { disc: undefined }), noField];
  assert.deepEqual(discs(release(tracks)), [null, null, null]);
  // A vinyl side is not a disc.
  const vinyl = ['A1', 'B1', 'C1', 'D1'].map((side) => track(side, `Tune ${side}`));
  assert.deepEqual(discs(release(vinyl)), [null, null, null, null]);
});

test('a track without a disc takes none from its neighbours (#1060)', () => {
  const tracks = [
    track('1-1', 'Slow Ferry', { disc: 1 }),
    track('Video', 'Copper Rain'),
    track('2-1', 'Night Market', { disc: 2 }),
    track('A1', 'Last Tram'),
  ];
  assert.deepEqual(discs(release(tracks)), [1, null, 2, null]);
});

test('one entry for each track, in the order of the release (#1060)', () => {
  // Neither sorted nor without doubles: the pairs come back as indexes.
  const tracks = [
    track('2-1', 'Intro', { disc: 2 }),
    track('1-2', 'Copper Rain', { disc: 1 }),
    track('1-1', 'Intro', { disc: 1 }),
    track('1-1', 'Intro', { disc: 1 }),
    track('', '', {}),
  ];
  assert.deepEqual(
    sent(release(tracks)).map((entry) => [entry.position, entry.title]),
    [['2-1', 'Intro'], ['1-2', 'Copper Rain'], ['1-1', 'Intro'], ['1-1', 'Intro'], ['', '']],
  );
  assert.deepEqual(releaseTrackRefs(release([])), []);
});

test('length and ISRC still go with the track (#1060)', () => {
  const [full, bare] = sent(
    release([track('1-1', 'Slow Ferry', { disc: 1, duration_secs: 245, isrc: 'QZABC2600001' }), track('1-2', 'Copper Rain', { disc: 1 })]),
  );
  assert.equal(full.duration_secs, 245);
  assert.equal(full.isrc, 'QZABC2600001');
  assert.equal(bare.duration_secs ?? null, null);
  assert.equal(bare.isrc ?? null, null);
});

test("a track without its own artist takes the release's (#1060)", () => {
  const tracks = [track('1', 'Slow Ferry', { artist: 'Mira Oduya' }), track('2', 'Copper Rain')];
  assert.deepEqual(
    sent(release(tracks)).map((entry) => entry.artist),
    ['Mira Oduya', 'The Paper Lanterns'],
  );
});

test('Rust can read every entry (#1060)', () => {
  const tracks = [
    track('1-1', 'Slow Ferry', {
      disc: 1,
      artist: 'Mira Oduya',
      duration_secs: 245,
      isrc: 'QZABC2600001',
      bpm: 124,
      key: 'F#m',
      section: 'CD1: Dusk',
      composers: ['Mira Oduya'],
      disc_subtitle: 'Dusk',
    }),
    track('B2', 'Ночной рынок'),
    { position: '3', artist: null, title: 'Only what a track must have', duration_secs: null },
  ];
  sent(release(tracks)).forEach(assertImportTrack);
  // A source can leave the artist of the release empty.
  sent(release([track('1', 'Slow Ferry')], '')).forEach(assertImportTrack);
});

test('the release is left as it was (#1060)', () => {
  // The card shows and imports the same object after the match.
  const rel = release([track('1-1', 'Slow Ferry', { disc: 1 }), track('2-1', 'Night Market', { disc: 2 })]);
  const before = structuredClone(rel);
  releaseTrackRefs(rel);
  assert.deepEqual(rel, before);
});

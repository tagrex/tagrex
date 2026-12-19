// The parts of a release folder name a search can use (#978).
//
// Downloaded releases are filed under names such as
//   (AA 8815) - Artist - Title (1999)
//   Artist - Title-(0041815_CON)-CDM-1996-GRP [flac]
//   Artist-Title-(BESTBOY2309)-WEB-1996-GRP
//   [ISP 1185] Artist - Title
// Sent whole, the catalog number, the media and format tags, the year and the
// group or collector tag all become search words, and each one narrows the
// search. Read apart, the catalog number is the most precise key a provider
// has, and the artist and title are what is left once the rest is dropped.
//
// No imports, so the unit tests load it as it is.

// Media tags: what the release was ripped from. Never part of a title here.
const MEDIA =
  /^(?:\d?cd[mrsa]?|mcd|cdep|web|vinyl|vls|\d?lp|ep|promo|dvd|bd|sat|fm|cable|line|dab|tape|mc|retail|bootleg)$/i;
// Format tags: what the files are.
const FORMAT =
  /^(?:flac|mp3|mp4|m4a|aac|ogg|opus|wav|alac|ape|wv|320|256|192|v0|v2|24bit|16bit|24-\d+|hi-?res)$/i;
const YEAR = /^(?:19[5-9]\d|20[0-4]\d)$/;
const VARIOUS = /^(?:va|v\.a\.|various(?: artists)?)$/i;
// Words that make a parenthesised group part of the title, not a catalog
// number, digits or not: (Vol. 2), (Part 1), (CD1), (Remastered 2009).
const TITLE_WORD =
  /^(?:vol|volume|part|pt|disc|disk|cd\d*|\d+cd|chapter|book|edition|remaster(?:ed)?|remix(?:es)?|mix|version|deluxe|live|feat|ft|ep|lp|single|bonus|reissue|anniversary|no)\.?$/i;

// A CD word: a disc marker in a title (CD1, CD 2, 2CD), and a common part of
// a catalog number too (WARP CD 55, CD NTH 8).
const CD_WORD = /^(?:cd\d*|\d+cd)$/i;

// The year of a date, or null (#1045): year first (2022-10-06, 2022.10.06,
// 20221006, 2022-10) or year last (06.10.2022, either of day and month first).
// The month and the day must exist, so a number that only has the shape of a
// date is not one.
function dateYear(value) {
  const first = value.match(/^(\d{4})([\s_.\/-]?)(\d\d)(?:\2(\d\d))?$/);
  if (first) {
    const [, year, separator, month, day] = first;
    // Six digits in a row are a number, not a year and a month.
    if (!separator && day === undefined) return null;
    return YEAR.test(year) && isMonthAndDay(month, day ?? "01") ? year : null;
  }
  const last = value.match(/^(\d{1,2})([\s_.\/-])(\d{1,2})\2(\d{4})$/);
  if (!last) return null;
  const [, a, , b, year] = last;
  return YEAR.test(year) && (isMonthAndDay(a, b) || isMonthAndDay(b, a)) ? year : null;
}

// The year that a part of a name states, as a year or as a date, or null.
function statedYear(value) {
  return YEAR.test(value) ? value : dateYear(value);
}

function isMonthAndDay(month, day) {
  return month >= 1 && month <= 12 && day >= 1 && day <= 31;
}

// 1990-1995: the years a compilation covers, a part of its title.
function isYearRange(value) {
  const years = value.split(/\s*-\s*/);
  return years.length === 2 && years.every((year) => YEAR.test(year));
}

// A catalog number: one to three words, a digit among them, none of them a
// title word or a year. A CD word counts as part of a catalog number only
// beside a label prefix in capitals or a number longer than a disc count
// (#1001); alone or with a disc count it is a title word, as before.
function looksLikeCatno(value) {
  const words = value.split(/[\s_]+/).filter(Boolean);
  if (words.length === 0 || words.length > 3 || !/\d/.test(value)) return false;
  if (words.some((word) => YEAR.test(word)) || isYearRange(value)) return false;
  const cdWords = words.filter((word) => CD_WORD.test(word));
  const rest = words.filter((word) => !CD_WORD.test(word));
  if (rest.some((word) => TITLE_WORD.test(word))) return false;
  if (cdWords.length === 0) return true;
  return cdWords.length === 1 && rest.some((word) => /^[A-Z]{2,}$/.test(word) || /^\d{3,}$/.test(word));
}

function tidy(text) {
  return text.replace(/_/g, " ").replace(/\s+/g, " ").trim();
}

// { text, catno, year } for a folder name. `text` is the artist and title as
// words to search for; `catno` and `year` are null when the name has none.
function parseFolderName(name) {
  let rest = String(name ?? "");
  let catno = null;
  let year = null;

  // Groups in parentheses or square brackets, left to right. [flac] and
  // [MP3 320] are format and media tags and go. A year is the year, and so is
  // the year of a date. A group
  // that looks like a catalog number, (AA 8815) or [ISP 1185], is the catalog
  // number, the first one only. Year and catalog number leave a separator
  // behind so the words on both sides stay apart.
  rest = rest.replace(/\[([^\]]*)\]|\(([^)]*)\)/g, (whole, square, round) => {
    const value = (square ?? round).trim();
    const words = value.split(/[\s_-]+/).filter(Boolean);
    if (square !== undefined && words.length > 0 && words.every((word) => FORMAT.test(word) || MEDIA.test(word))) {
      return " ";
    }
    const stated = statedYear(value);
    if (stated) {
      year ??= stated;
      return "-";
    }
    if (catno === null && looksLikeCatno(value)) {
      catno = tidy(value);
      return "-";
    }
    return whole;
  });

  // A year or a date in front of the name, "2022 - Artist - Title", is the
  // release year, and the name is what follows it (#1046).
  let yearTaken = false;
  const pieces = rest.split(/\s+-\s+/).filter((piece) => /[^\s-]/.test(piece));
  const pieceYear = (piece) => statedYear(piece.replace(/^[\s-]+|[\s-]+$/g, ""));
  while (pieces.length > 1) {
    const stated = pieceYear(pieces[0]);
    if (!stated) break;
    year ??= stated;
    yearTaken = true;
    pieces.shift();
  }
  // A year after one part only, "Artist - 1998 - Title", has the title behind
  // it (#1047). After two parts the name is complete, and a tag follows.
  if (pieces.length > 2) {
    const stated = pieceYear(pieces[1]);
    if (stated) {
      year ??= stated;
      yearTaken = true;
      pieces.splice(1, 1);
    }
  }

  // A spaced name splits on " - " only, so a hyphen inside a name (Jay-Z)
  // stays. A piece with no spaces is a scene name when it has underscores or
  // a year or a media tag among its parts, and splits on every hyphen.
  let parts = pieces
    .flatMap((piece) => {
      const trimmed = piece.trim();
      if (/\s/.test(trimmed)) return [trimmed];
      const sub = trimmed.split("-");
      const scene = /_/.test(trimmed) || sub.some((word) => YEAR.test(word) || MEDIA.test(word));
      return scene ? sub : [trimmed];
    })
    .map((part) => tidy(part).replace(/^[\s-]+|[\s-]+$/g, ""))
    .filter(Boolean);

  // The same in front of a scene name, where a date with hyphens is three parts.
  while (parts.length > 1) {
    const isDate = parts.length > 3 && dateYear(parts.slice(0, 3).join("-"));
    const stated = isDate || statedYear(parts[0]);
    if (!stated) break;
    year ??= stated;
    yearTaken = true;
    parts = parts.slice(isDate ? 3 : 1);
  }

  // A year between hyphens; whatever follows the last one is the release
  // group or the collector's tag. When the release year was found before it and
  // it stands where the title does, "Artist - 2014 - 1989", it is the title.
  const yearAt = parts.findLastIndex((part) => YEAR.test(part));
  const yearIsTitle =
    yearTaken && yearAt === parts.length - 1 && (yearAt === 0 || (yearAt === 1 && parts[1] !== year));
  if (yearAt >= 0 && !yearIsTitle) {
    year ??= parts[yearAt];
    parts = parts.slice(0, yearAt);
  }
  parts = parts.filter((part) => !MEDIA.test(part) && !FORMAT.test(part) && !VARIOUS.test(part));

  return { text: tidy(parts.join(" ")), catno, year };
}

// A query typed or offered as `catno:AA 8815` searches the catalog number
// field; anything else is free text. Returns { catno } or { text }.
const CATNO_PREFIX = /^\s*catno\s*:\s*/i;

function splitCatnoQuery(query) {
  const value = String(query ?? "");
  if (!CATNO_PREFIX.test(value)) return { text: value.trim() };
  const catno = value.replace(CATNO_PREFIX, "").trim();
  return catno ? { catno } : { text: "" };
}

function catnoQuery(catno) {
  return `catno:${catno}`;
}

// The same catalog number however it is spaced or punctuated (#1000):
// `WARP CD 55`, `WARPCD55` and `warp-cd55` are one number.
function catnoKey(catno) {
  return String(catno ?? "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "");
}

// The catalog number with its spaces taken out, for a second search (#1000).
// A source that splits the field into words finds `WARP CD55` from
// `WARPCD55` but not from `WARP CD 55`.
function compactCatno(catno) {
  return String(catno ?? "").replace(/\s+/g, "");
}

// Whether any search hit carries the catalog number (#1000).
function hitsCarryCatno(hits, catno) {
  const key = catnoKey(catno);
  return !!key && (hits || []).some((hit) => catnoKey(hit?.catalog_number) === key);
}

export { parseFolderName, splitCatnoQuery, catnoQuery, catnoKey, compactCatno, hitsCarryCatno };

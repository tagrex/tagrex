// The table filter's query language (#44, #937), with no imports so the unit
// tests load it as it is.
//
// A query is free text followed by `field:value` terms, all of which a row has
// to match. A term starts at a known field name followed by a colon, at the
// start of the query or after white space. Its value runs to the next term or
// the end, so `artist:aphex twin` means "Artist contains aphex twin", as it did
// when the filter took a single term. A value that itself holds a `word:` is
// written in double quotes, with `\"` and `\\` inside them.
//
// Two values mean more than "contains" (#991): `field:""` matches a file with
// nothing in that field, and on a number column `field:1995-1999`, `bpm:128-`
// or `length:-2:00` matches a value in that range, both ends included. A value
// that starts with `=` (#993) matches the whole field: `genre:=Trance`.
//
// The query string is the source of truth; the chips in the filter field are a
// view of its terms.

const TERM = /(?<=^|\s)([A-Za-z0-9_]+):/g;

// The next term at or after `from`, or null: where it starts, where its value
// starts, and its canonical (lower-case) field name.
function nextTerm(text, from, isKey) {
  TERM.lastIndex = from;
  for (let m = TERM.exec(text); m; m = TERM.exec(text)) {
    const key = m[1].toLowerCase();
    if (isKey(key)) return { start: m.index, valueStart: m.index + m[0].length, key };
  }
  return null;
}

// The index of the quote closing a value opened at `from - 1`, or -1.
function closingQuote(text, from) {
  for (let i = from; i < text.length; i++) {
    if (text[i] === "\\") i += 1;
    else if (text[i] === '"') return i;
  }
  return -1;
}

/// Split `text` into its free text and its terms. `isKey(key)` says whether a
/// lower-case name is a field the filter knows; any other `word:` is plain text.
export function parseFilterQuery(text, isKey) {
  const source = String(text || "");
  const terms = [];
  const free = [];
  let term = nextTerm(source, 0, isKey);
  free.push(term ? source.slice(0, term.start) : source);
  while (term) {
    let value = null;
    let end = 0;
    if (source[term.valueStart] === '"') {
      const close = closingQuote(source, term.valueStart + 1);
      if (close !== -1) {
        value = source.slice(term.valueStart + 1, close).replace(/\\(.)/g, "$1");
        end = close + 1;
      }
    }
    const next = nextTerm(source, value === null ? term.valueStart : end, isKey);
    if (value === null) {
      end = next ? next.start : source.length;
      value = source.slice(term.valueStart, end).trim();
    } else {
      // Whatever follows a closing quote, up to the next term, is free text.
      free.push(source.slice(end, next ? next.start : source.length));
    }
    // An empty pair of quotes asks for an empty field (#991). A bare `key:`
    // with nothing after it is a term still being typed, which matches anything.
    terms.push(value === "" && end > term.valueStart ? { key: term.key, value, empty: true } : { key: term.key, value });
    term = next;
  }
  return {
    free: free
      .map((part) => part.trim())
      .filter(Boolean)
      .join(" "),
    terms,
  };
}

/// One term as the query spells it, quoted only when its value would not read
/// back as itself.
export function formatFilterTerm({ key, value }) {
  if (value === "") return `${key}:""`;
  const plain = !/^\s|\s$|^"/.test(value) && !/\s[A-Za-z0-9_]+:/.test(value);
  return plain ? `${key}:${value}` : `${key}:"${value.replace(/[\\"]/g, "\\$&")}"`;
}

/// The query for free text and terms: the free text first, then each term.
export function composeFilterQuery(free, terms) {
  return [String(free || "").trim(), ...terms.map(formatFilterTerm)].filter(Boolean).join(" ");
}

// A number as a range end: `128`, `128.5`, or a time `2:00` / `1:02:00` in
// seconds.
const RANGE_END = String.raw`\d+(?:\.\d+)?|\d+(?::\d{1,2}){1,2}`;
const RANGE = new RegExp(`^\\s*(${RANGE_END})?\\s*-\\s*(${RANGE_END})?\\s*$`);

function rangeEnd(text) {
  if (text === undefined) return null;
  if (!text.includes(":")) return Number(text);
  return text.split(":").reduce((total, part) => total * 60 + Number(part), 0);
}

/// The range a term's value asks for (#991): `{ lo, hi }`, either end null when
/// open, or null when the value is not a range. A start above the end, as in
/// `1996-03`, is not a range either: the value stays a text search.
export function parseFilterRange(value) {
  const m = RANGE.exec(String(value ?? ""));
  if (!m || (m[1] === undefined && m[2] === undefined)) return null;
  const lo = rangeEnd(m[1]);
  const hi = rangeEnd(m[2]);
  if (lo !== null && hi !== null && lo > hi) return null;
  return { lo, hi };
}

/// The number a field's text starts with, or null: `1996-03-01` is 1996,
/// `03/12` is 3, `128.00` is 128.
export function leadingNumber(text) {
  const m = /^\s*(\d+(?:\.\d+)?)/.exec(String(text ?? ""));
  return m ? Number(m[1]) : null;
}

/// Whether `n` lies in `range`, both ends included. A missing number never does.
export function inFilterRange(n, { lo, hi }) {
  if (n === null || n === undefined || Number.isNaN(n)) return false;
  return (lo === null || n >= lo) && (hi === null || n <= hi);
}

/// The term being typed where the caret is (#992), for the suggestion list:
/// `{ kind: "value", key, start, partial }` inside an unfinished term's value,
/// `{ kind: "key", start, partial }` on a bare word that may become a field
/// name, or null. `start` is where the text a suggestion replaces begins; it
/// ends at the caret. A value opened with a quote is reported without it.
export function typingFilterTerm(text, caret, isKey) {
  const source = String(text || "");
  const head = source.slice(0, caret ?? source.length);
  let open = null;
  let freeFrom = 0;
  for (let term = nextTerm(head, 0, isKey); term; ) {
    open = term;
    let from = term.valueStart;
    if (head[from] === '"') {
      const close = closingQuote(head, from + 1);
      if (close === -1) break;
      // A closed quote finishes its term; what follows is free text again.
      open = null;
      from = close + 1;
      freeFrom = from;
    }
    term = nextTerm(head, from, isKey);
  }
  if (open) {
    const raw = head.slice(open.valueStart);
    const partial = raw.startsWith('"') ? raw.slice(1) : raw;
    return { kind: "value", key: open.key, start: open.start, partial };
  }
  const word = /(?<=^|\s)[\p{L}\p{N}_]+$/u.exec(head.slice(freeFrom));
  if (!word) return null;
  return { kind: "key", start: freeFrom + word.index, partial: word[0] };
}

/// The value an exact term asks for (#993): what follows a leading `=`, or
/// null when the value does not start with one. A lone `=` is a term still
/// being typed, so it asks for nothing and is null too; `isPendingExact` says so.
export function exactValue(value) {
  const text = String(value ?? "");
  if (!text.startsWith("=")) return null;
  const rest = text.slice(1).trim();
  return rest ? rest : null;
}

/// Whether a value is a bare `=`, an exact term with nothing typed yet.
export function isPendingExact(value) {
  return String(value ?? "").trim() === "=";
}

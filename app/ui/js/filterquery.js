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
    terms.push({ key: term.key, value });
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
  const plain = !/^\s|\s$|^"/.test(value) && !/\s[A-Za-z0-9_]+:/.test(value);
  return plain ? `${key}:${value}` : `${key}:"${value.replace(/[\\"]/g, "\\$&")}"`;
}

/// The query for free text and terms: the free text first, then each term.
export function composeFilterQuery(free, terms) {
  return [String(free || "").trim(), ...terms.map(formatFilterTerm)].filter(Boolean).join(" ");
}

// Columns that show a number and its total as one value, "3/12" (#972).
//
// The track and the disc each have a number and a total, and reading them
// together is the normal case: one column holding both saves the width of a
// second one. The pair is a view over the two fields, never a field of its
// own: what is written is always the number and the total, each validated as
// its own cell would be.
//
// No imports, so the unit tests load it as it is. app.js renders, sorts,
// edits, copies and pastes the column through these helpers.

const PAIR_COLUMNS = {
  trackpair: ["track", "tracktotal"],
  discpair: ["disc", "disctotal"],
};

// The [number, total] fields a pair column shows, or null for any other key.
function pairFieldsOf(key) {
  return Object.prototype.hasOwnProperty.call(PAIR_COLUMNS, key) ? PAIR_COLUMNS[key] : null;
}

// The cell text: "3/12", "3" without a total, "/12" with only a total. A side
// position reads the same way, "B1/9": the file holds both values, and a cell
// that hid one of them would look as if it were lost.
function renderPair(number, total) {
  const n = String(number ?? "").trim();
  const t = String(total ?? "").trim();
  if (!t) return n;
  return `${n}/${t}`;
}

// What typed or pasted text changes, as { number?, total? }: a part that is
// absent is left as the file has it. "4/12" sets both, "4" the number only,
// "/12" the total only, "4/" sets the number and clears the total, "" clears
// the number only. More than one slash is no pair at all: null.
function parsePair(text) {
  const value = String(text ?? "").trim();
  if (value === "") return { number: "" };
  const parts = value.split("/");
  if (parts.length === 1) return { number: value };
  if (parts.length > 2) return null;
  const [number, total] = parts.map((part) => part.trim());
  return number === "" ? { total } : { number, total };
}

// The edits `text` makes to one file, as [field, value] pairs, or null when
// the text is no pair or a field refuses its part. `valid(field, value)` is
// the same check the separate cell applies.
function pairEdits(key, text, valid) {
  const fields = pairFieldsOf(key);
  const parsed = fields && parsePair(text);
  if (!parsed) return null;
  const [numberField, totalField] = fields;
  const out = [];
  if (parsed.number !== undefined) out.push([numberField, parsed.number]);
  if (parsed.total !== undefined) out.push([totalField, parsed.total]);
  return out.every(([field, value]) => valid(field, value)) ? out : null;
}

// The sort key: the number, then the total, compared in natural order by the
// caller (localeCompare with `numeric`), so 2/12 comes before 10/12.
function pairSortValue(number, total) {
  return `${String(number ?? "").trim()}/${String(total ?? "").trim()}`.toLowerCase();
}

export { PAIR_COLUMNS, pairEdits, pairFieldsOf, pairSortValue, parsePair, renderPair };

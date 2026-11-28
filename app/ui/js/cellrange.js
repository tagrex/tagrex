// Copying and pasting blocks of tag values, and filling a value into the
// selected files (#890).
//
// The clipboard format is the one spreadsheets use: tab-separated values, one
// row per line, with a cell that holds a tab, a line break or a leading quote
// wrapped in double quotes (and its own quotes doubled). That is what a
// spreadsheet puts on the clipboard when a range is copied, and what it reads
// back when one is pasted, so values go both ways without an export.
//
// No imports, so the unit tests load it as it is. app.js supplies the rows and
// columns as the table shows them and decides which cells can take a value;
// this module only reads and writes the text and lays a block over the table.

// A paste larger than this is refused rather than half applied: it is far past
// any real tracklist, and building a plan that size would stall the window.
const MAX_CELLS = 10000;
const MAX_TEXT = 1024 * 1024;

// The text as rows of cells, or null when it is too large to paste. One line
// break at the end is the line a spreadsheet adds after its last row, not an
// empty row. A quote only opens a quoted cell at the start of a cell, and only
// when its closing quote ends the cell: a value like `"Live" at Wembley` typed
// with its own quotes stays as it is.
function parseTsv(text) {
  if (typeof text !== "string" || text.length > MAX_TEXT) return null;
  let src = text.replace(/\r\n?/g, "\n");
  if (src.endsWith("\n")) src = src.slice(0, -1);
  const rows = [];
  let row = [];
  let cells = 0;
  let i = 0;
  const endCell = (value) => {
    row.push(value);
    cells += 1;
  };
  for (;;) {
    let value = null;
    if (src[i] === '"') {
      // Find the closing quote: a quote not doubled. It must end the cell.
      let j = i + 1;
      let out = "";
      let closed = false;
      while (j < src.length) {
        if (src[j] === '"') {
          if (src[j + 1] === '"') {
            out += '"';
            j += 2;
            continue;
          }
          closed = true;
          break;
        }
        out += src[j];
        j += 1;
      }
      const after = src[j + 1];
      if (closed && (after === undefined || after === "\t" || after === "\n")) {
        value = out;
        i = j + 1;
      }
    }
    if (value === null) {
      // A plain cell: up to the next tab or line break.
      let j = i;
      while (j < src.length && src[j] !== "\t" && src[j] !== "\n") j += 1;
      value = src.slice(i, j);
      i = j;
    }
    endCell(value);
    if (cells > MAX_CELLS) return null;
    if (i >= src.length) {
      rows.push(row);
      break;
    }
    if (src[i] === "\n") {
      rows.push(row);
      row = [];
    }
    i += 1; // past the tab or the line break
  }
  return rows;
}

function encodeCell(value) {
  const text = String(value ?? "");
  if (!/[\t\n\r]/.test(text) && !text.startsWith('"')) return text;
  return `"${text.replace(/"/g, '""')}"`;
}

// Rows of cells as clipboard text.
function encodeTsv(rows) {
  return rows.map((cells) => cells.map(encodeCell).join("\t")).join("\n");
}

// More than one cell: a block to lay over the table rather than text for one
// cell.
function isBlock(matrix) {
  return !!matrix && (matrix.length > 1 || (matrix[0] && matrix[0].length > 1));
}

// Lay `matrix` over the table from its top-left cell. `rows` are the files from
// the anchor row down, in the order the table shows them; `columns` the column
// keys from the anchor column rightwards. `accept(path, key, value)` answers
// "ok", "readonly" (a column or file that takes no value: the file name, a
// derived or mask column, an unreadable file) or "invalid" (a value the field
// refuses, such as letters in a year).
//
// A cell that cannot take its value is skipped but still holds its place, so
// the rest of the block lands where it was aimed. What did not fit below the
// last row or right of the last column is counted, never wrapped.
function planBlockPaste(matrix, rows, columns, accept) {
  const edits = [];
  let readonly = 0;
  let invalid = 0;
  const height = Math.min(matrix.length, rows.length);
  let overflowCols = 0;
  for (let r = 0; r < height; r++) {
    const cells = matrix[r];
    overflowCols = Math.max(overflowCols, cells.length - columns.length);
    for (let c = 0; c < Math.min(cells.length, columns.length); c++) {
      const value = cells[c].trim();
      const verdict = accept(rows[r], columns[c], value);
      if (verdict === "ok") edits.push({ path: rows[r], field: columns[c], value });
      else if (verdict === "invalid") invalid += 1;
      else readonly += 1;
    }
  }
  return {
    edits,
    readonly,
    invalid,
    rowsLeft: Math.max(0, matrix.length - rows.length),
    colsLeft: Math.max(0, overflowCols),
  };
}

// One value into one column of every file in `paths`.
function planFill(paths, field, value, accept) {
  return planBlockPaste(
    paths.map(() => [value]),
    paths,
    [field],
    accept,
  );
}

export { MAX_CELLS, encodeTsv, isBlock, parseTsv, planBlockPaste, planFill };

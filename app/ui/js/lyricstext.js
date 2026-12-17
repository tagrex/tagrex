// What the table and EDITOR do with the text of the lyrics (#1035), with no
// imports so the unit tests load it as it is.

const LINE_BREAK = /\r\n|\r|\n/;

/// A value as one table cell shows it: its first line with text, and an
/// ellipsis when more follows. A value of one line is itself.
export function firstLine(value) {
  const text = String(value ?? "");
  if (!LINE_BREAK.test(text)) return text;
  const lines = text.split(LINE_BREAK);
  const at = lines.findIndex((line) => line.trim());
  if (at < 0) return "";
  return lines.slice(at + 1).some((line) => line.trim()) ? `${lines[at]} …` : lines[at];
}

/// The tooltip of a staged cell. A value of several lines, or one the column is
/// too narrow for (`long`), is whole in it, with the note on the old value under
/// it; for any other value the note alone is enough.
export function stagedTitle(value, note, long) {
  if (!value || (!long && firstLine(value) === value)) return note || "";
  return note ? `${value}\n\n${note}` : value;
}

/// The text typed in a text area, with the line breaks of the value it was
/// opened on. The area turns every kind into `\n`, so without this an edit of
/// one word would also rewrite the line breaks of a file that holds `\r\n`, and
/// an edit taken back would still count as a change.
export function keepLineBreaks(typed, original) {
  const kind = LINE_BREAK.exec(original ?? "")?.[0] ?? "\n";
  if (typed === String(original ?? "").replace(/\r\n?/g, "\n")) return original ?? "";
  return kind === "\n" ? typed : typed.replace(/\n/g, kind);
}

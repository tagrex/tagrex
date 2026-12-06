// Putting freshly read rows back into the table's list (#943), with no imports
// so the unit tests load it as it is.
//
// After an apply, an undo or a redo only the files the batch touched are read
// again. Their rows replace the old ones where they stand, rows of files that
// are gone (renamed away, a copy taken back) leave, and rows under paths the
// list did not hold take the place a full listing would have given them.

/// Order two paths the way the backend's `natural_cmp` does (#526): runs of
/// digits as numbers, letters without regard to case, and byte order between
/// paths that are equal under that rule.
export function naturalCompare(a, b) {
  const left = [...a];
  const right = [...b];
  let i = 0;
  let j = 0;
  const isDigit = (ch) => ch >= "0" && ch <= "9";
  for (;;) {
    if (i >= left.length && j >= right.length) return a < b ? -1 : a > b ? 1 : 0;
    if (i >= left.length) return -1;
    if (j >= right.length) return 1;
    if (isDigit(left[i]) && isDigit(right[j])) {
      let l = "";
      let r = "";
      while (i < left.length && isDigit(left[i])) l += left[i++];
      while (j < right.length && isDigit(right[j])) r += right[j++];
      l = l.replace(/^0+/, "");
      r = r.replace(/^0+/, "");
      if (l.length !== r.length) return l.length < r.length ? -1 : 1;
      if (l !== r) return l < r ? -1 : 1;
      continue;
    }
    const l = left[i].toLowerCase();
    const r = right[j].toLowerCase();
    if (l !== r) return l < r ? -1 : 1;
    i += 1;
    j += 1;
  }
}

/// `list` with the rows of the `touched` paths replaced by `fresh`, the rows
/// read for them again. A touched path with no fresh row is gone and leaves. A
/// fresh row under a path the list does not hold is placed in natural path
/// order when `natural` (the list has no column sort), else appended for the
/// caller's sort to place.
export function mergeTrackRows(list, touched, fresh, { natural = true } = {}) {
  const touchedPaths = new Set(touched);
  const byPath = new Map(fresh.map((row) => [row.path, row]));
  const merged = [];
  for (const row of list) {
    if (!touchedPaths.has(row.path)) {
      merged.push(row);
      continue;
    }
    const now = byPath.get(row.path);
    if (now) {
      merged.push(now);
      byPath.delete(row.path);
    }
  }
  for (const row of byPath.values()) {
    if (!natural) {
      merged.push(row);
      continue;
    }
    const at = merged.findIndex((other) => naturalCompare(row.path, other.path) < 0);
    merged.splice(at === -1 ? merged.length : at, 0, row);
  }
  return merged;
}

// The order an operation takes the selected files in (#1059): the one the table
// shows. Grouping is a view, the list under it keeps its own order, so a list
// sorted by file name mixes the discs of an album that the table shows one
// after the other. Whatever pairs or numbers files by position has to follow
// the table instead.
// No imports, so the unit tests load it as it is.

// `localeCompare` in natural order; one collator, because it is asked for
// thousands of groups on a change of the selection.
const byNumber = new Intl.Collator(undefined, { numeric: true });

// The keys of the groups of `list` in the order the table shows them. With a
// sorted column (`sortDir` 1 or -1) the groups follow their labels (#196); two
// groups with one label are told apart by their keys, so their order does not
// depend on which files are asked about. With nothing sorted (0) it is the
// order the groups first appear in.
function groupOrder(list, keyOf, labelOf, sortDir) {
  const keys = [...new Set(list.map(keyOf))];
  if (!sortDir) return keys;
  const labels = new Map(keys.map((key) => [key, labelOf(key)]));
  const natural = byNumber.compare;
  const exact = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  return keys.sort(
    (a, b) => (natural(labels.get(a), labels.get(b)) || natural(a, b) || exact(a, b)) * sortDir,
  );
}

// The paths of the `selected` files of `list`, in the order the table shows
// them. `keyOf` is null without grouping. `placed` says which match put a file
// where it is (path -> id): files placed by one match keep the order of the
// list, because that order is the match, and it may cross the groups. `groups`
// gives the order of all groups when the caller already knows it.
function shownOrder(list, selected, { keyOf, labelOf, sortDir, placed, groups: known = null }) {
  const files = list.filter((track) => selected.has(track.path));
  const paths = files.map((track) => track.path);
  if (!keyOf || files.length < 2) return paths;
  const match = placed.get(paths[0]);
  if (match !== undefined && paths.every((path) => placed.get(path) === match)) return paths;
  const groups = new Map();
  for (const track of files) {
    const key = keyOf(track);
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(track.path);
  }
  if (groups.size === 1) return paths;
  // The labels order the groups of the selection as they order all of them;
  // first appearance is about the whole list, not about the selected files.
  const order = known ? known() : groupOrder(sortDir ? files : list, keyOf, labelOf, sortDir);
  return order.flatMap((key) => groups.get(key) || []);
}

export { groupOrder, shownOrder };

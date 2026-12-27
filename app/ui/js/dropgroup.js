// Which group a file of a file set belongs to (#127, #1058): a drop of several
// folders, or a folder added to the open one (#846).
//
// A file goes under the folder it is in, and that group is named from the
// dropped folder down ("Album/CD1"), the same names one folder opens with.
// No imports, so the unit tests load it as it is.

// The dropped folders as a set without trailing separators, built once for each
// list: the table asks for every file it draws.
const known = new WeakMap();
function folderSet(folders) {
  let set = known.get(folders);
  if (!set) {
    set = new Set(folders.map((folder) => folder.replace(/[\\/]+$/, "")));
    known.set(folders, set);
  }
  return set;
}

const parentOf = (path) =>
  path.slice(0, Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"), 0));

// The dropped folder that `path` is in, or is itself; null for a loose file.
// The nearest one wins, so a folder dropped along with its parent keeps its own
// name.
function dropFolderOf(path, folders) {
  if (!folders || !folders.length) return null;
  const set = folderSet(folders);
  for (let at = path; ; at = parentOf(at)) {
    if (set.has(at)) return at;
    if (at === "") return null;
  }
}

// The group key of a file: its own directory, or null for a loose file.
function dropGroupDir(path, folders) {
  if (dropFolderOf(path, folders) === null) return null;
  return parentOf(path);
}

// The name of the group `dir`: the dropped folder's own name, and the path
// below it when the files are in a subfolder.
function dropGroupName(dir, folders) {
  const parts = (path) => path.split(/[\\/]/).filter(Boolean);
  const folder = dropFolderOf(dir, folders);
  const above = folder === null ? parts(dir).length - 1 : parts(folder).length - 1;
  return parts(dir).slice(Math.max(above, 0)).join("/");
}

export { dropGroupDir, dropGroupName };

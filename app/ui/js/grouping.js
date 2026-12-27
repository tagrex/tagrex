// How the file table buckets rows (#143 split it out of app.js).
//
// Grouping is a view overlay: it decides which bucket a track falls in and what
// that bucket is called, and never touches the order of `tracks` itself. Kept
// apart from the table renderer because GENERATOR reads the same keys when it
// numbers tracks per group, and because the selection is read in the order of
// the groups (`selectedPaths` in state.js).
import { fileName } from "./dom.js";
import { dropGroupDir, dropGroupName } from "./dropgroup.js";
import { t } from "./i18n.js";
import { DROP_LOOSE_KEY } from "./fields.js";
import { columnLabel } from "./columns.js";
import { dropFolders, groupBy, sessionRoot, setGroupView } from "./state.js";

// The grouping-key value for a track under the active `groupBy`.
function groupKeyOf(track) {
  switch (groupBy) {
    case "drop":
      // A file-set drop (#127): bucket under the folder the file is in, when it
      // came with a dropped folder (#1058); loose files go to the Files bucket.
      return dropGroupDir(track.path, dropFolders) ?? DROP_LOOSE_KEY;
    case "folder": {
      const i = Math.max(track.path.lastIndexOf("/"), track.path.lastIndexOf("\\"));
      return i >= 0 ? track.path.slice(0, i) : "";
    }
    case "artist":
      return track.tags.artist || "";
    case "album":
      return track.tags.album || "";
    case "release":
      // Whichever provider id was stored on import (#20). MusicBrainz first;
      // ids don't collide across providers (UUID vs integer).
      return (
        track.tags["custom:MUSICBRAINZ_ALBUMID"] ||
        track.tags["custom:DISCOGS_RELEASE_ID"] ||
        ""
      );
    // Any modeled tag field (#43): group by its value (artist, album, year,
    // composer, …), the same way the built-in groupings work.
    default:
      return track.tags[groupBy] || "";
  }
}

// A folder-group header (#129): the group directory's path relative to the
// session root, starting with the root's own name (e.g. "Album/CD1"), so nested
// folders read as a tree rather than a bare leaf. Falls back to the leaf name
// for a folder outside the root (shouldn't happen in a normal session).
function folderGroupLabel(key) {
  const root = (sessionRoot || "").replace(/[\\/]+$/, "");
  const rootLeaf = fileName(root);
  if (root && key === root) return rootLeaf;
  if (root && (key.startsWith(root + "/") || key.startsWith(root + "\\"))) {
    const rel = key.slice(root.length).replace(/^[\\/]+/, "").replace(/\\/g, "/");
    return `${rootLeaf}/${rel}`;
  }
  return fileName(key);
}

// Human label for a group header ("(no artist)" etc.; folder shows its path).
function groupLabel(key) {
  if (groupBy === "drop") {
    return key === DROP_LOOSE_KEY ? t("grouping.files") : dropGroupName(key, dropFolders);
  }
  if (key === "") {
    if (groupBy === "folder") return t("grouping.noFolder");
    if (groupBy === "release") return t("grouping.noRelease");
    return t("grouping.noValue", { column: columnLabel(groupBy) });
  }
  if (groupBy === "folder") return folderGroupLabel(key);
  // Release ids (esp. MusicBrainz UUIDs) are long; show a short, stable prefix.
  if (groupBy === "release") {
    return t("grouping.release", { id: key.length > 12 ? `${key.slice(0, 8)}…` : key });
  }
  return key;
}

setGroupView({ keyOf: groupKeyOf, labelOf: groupLabel });

export { groupKeyOf, folderGroupLabel, groupLabel };

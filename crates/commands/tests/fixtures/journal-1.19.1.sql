-- The tables of an undo journal as version 1.19.1 made them, for the tests of
-- batches that an older version recorded (#1081). Never add a newer column here.
CREATE TABLE batches (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    description TEXT NOT NULL,
    applied_at  INTEGER NOT NULL,
    message TEXT, interrupted INTEGER NOT NULL DEFAULT 0, portable_lyrics INTEGER NOT NULL DEFAULT 0);
CREATE TABLE file_changes (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id  INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path      TEXT NOT NULL,
    rename_to TEXT,
    copied INTEGER NOT NULL DEFAULT 0);
CREATE TABLE field_changes (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    field          TEXT NOT NULL,
    old_value      TEXT,
    new_value      TEXT
);
CREATE TABLE created_dirs (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL
);
CREATE TABLE cover_changes (
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    old_mime       TEXT,
    old_data       BLOB,
    new_mime       TEXT,
    new_data       BLOB
);
CREATE TABLE sidecar_renames (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    from_path      TEXT NOT NULL,
    to_path        TEXT NOT NULL
);
CREATE TABLE cover_images (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    side           TEXT NOT NULL,
    kind           TEXT NOT NULL,
    description    TEXT NOT NULL,
    mime           TEXT NOT NULL,
    data           BLOB NOT NULL
);
CREATE TABLE removed_dirs (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL
);
CREATE TABLE allowed_roots (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL
);
CREATE TABLE block_removals (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL
);
CREATE TABLE block_removal_fields (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    block_removal_id INTEGER NOT NULL REFERENCES block_removals(id) ON DELETE CASCADE,
    field            TEXT NOT NULL,
    value            TEXT NOT NULL
);
CREATE TABLE block_removal_images (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    block_removal_id INTEGER NOT NULL REFERENCES block_removals(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL,
    description      TEXT NOT NULL,
    mime             TEXT NOT NULL,
    data             BLOB NOT NULL
);
CREATE TABLE block_changes (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    file_change_id INTEGER NOT NULL REFERENCES file_changes(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL,
    revision       TEXT,
    old_revision   TEXT,
    old_bytes      BLOB,
    has_old        INTEGER NOT NULL,
    has_new        INTEGER NOT NULL,
    text_to_unicode INTEGER NOT NULL DEFAULT 0);
CREATE TABLE block_change_fields (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    block_change_id INTEGER NOT NULL REFERENCES block_changes(id) ON DELETE CASCADE,
    side            TEXT NOT NULL,
    field           TEXT NOT NULL,
    value           TEXT NOT NULL
);
CREATE TABLE block_change_images (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    block_change_id INTEGER NOT NULL REFERENCES block_changes(id) ON DELETE CASCADE,
    side            TEXT NOT NULL,
    kind            TEXT NOT NULL,
    description     TEXT NOT NULL,
    mime            TEXT NOT NULL,
    data            BLOB NOT NULL
);
CREATE TABLE copy_stamps (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id    INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    len         INTEGER NOT NULL,
    modified_ns INTEGER NOT NULL
);
CREATE TABLE applied_values (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    field    TEXT NOT NULL,
    value    TEXT
);
CREATE TABLE applied_covers (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    digest   TEXT NOT NULL
);
CREATE TABLE id3v2_revisions (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    revision TEXT NOT NULL
);
CREATE TABLE stored_items (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    field    TEXT NOT NULL,
    position INTEGER NOT NULL,
    value    TEXT NOT NULL
);
CREATE TABLE id3v1_tags (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path     TEXT NOT NULL,
    tag      BLOB NOT NULL
);
CREATE TABLE lyrics_frames (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id    INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    language    BLOB NOT NULL,
    description TEXT NOT NULL
);
CREATE TABLE folder_renames (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_id  INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    from_path TEXT NOT NULL,
    to_path   TEXT NOT NULL
);
CREATE INDEX idx_file_changes_batch ON file_changes(batch_id);
CREATE INDEX idx_field_changes_file ON field_changes(file_change_id);
CREATE INDEX idx_cover_changes_file ON cover_changes(file_change_id);
CREATE INDEX idx_cover_images_file ON cover_images(file_change_id);
CREATE INDEX idx_sidecar_renames_file ON sidecar_renames(file_change_id);
CREATE INDEX idx_block_changes_file ON block_changes(file_change_id);
CREATE INDEX idx_block_change_fields_block ON block_change_fields(block_change_id);
CREATE INDEX idx_block_change_images_block ON block_change_images(block_change_id);
CREATE INDEX idx_block_removals_file ON block_removals(file_change_id);
CREATE INDEX idx_block_removal_fields_block ON block_removal_fields(block_removal_id);
CREATE INDEX idx_block_removal_images_block ON block_removal_images(block_removal_id);
CREATE INDEX idx_created_dirs_batch ON created_dirs(batch_id);
CREATE INDEX idx_removed_dirs_batch ON removed_dirs(batch_id);
CREATE INDEX idx_allowed_roots_batch ON allowed_roots(batch_id);
CREATE INDEX idx_copy_stamps_batch ON copy_stamps(batch_id);
CREATE INDEX idx_applied_values_batch ON applied_values(batch_id);
CREATE INDEX idx_applied_covers_batch ON applied_covers(batch_id);
CREATE INDEX idx_id3v2_revisions_batch ON id3v2_revisions(batch_id);
CREATE INDEX idx_stored_items_batch ON stored_items(batch_id);
CREATE INDEX idx_id3v1_tags_batch ON id3v1_tags(batch_id);
CREATE INDEX idx_lyrics_frames_batch ON lyrics_frames(batch_id);
CREATE INDEX idx_folder_renames_batch ON folder_renames(batch_id);

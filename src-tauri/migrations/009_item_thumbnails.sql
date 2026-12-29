-- Thumbnails (~50 KB each) used to sit in the middle of every clipboard_items row,
-- in front of image_path, file_name, updated_at and note_title. Listing or searching
-- had to walk each blob's overflow chain to reach those columns, which costs hundreds
-- of milliseconds whenever the file is not in the OS cache.
--
-- Only the table is created here. Existing blobs move in small batches after startup
-- (queries::move_inline_thumbnails), so an upgrade never blocks on a large history.
-- clipboard_items.thumbnail stays: older builds still write it, and the next start of
-- this build moves those rows too.
CREATE TABLE IF NOT EXISTS item_thumbnails (
    item_id TEXT PRIMARY KEY NOT NULL REFERENCES clipboard_items(id) ON DELETE CASCADE,
    data    BLOB NOT NULL
);

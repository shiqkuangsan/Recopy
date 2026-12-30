-- What a file item is and where its content lives, recorded at capture so that it
-- stays known after the source file is gone.
--
-- file_kind    '' until known; see clipboard::file_kind::FileKind. Rows from older
--              builds are filled in after startup (queries::backfill_file_kinds).
-- file_paths   JSON array of every path when more than one file was copied together.
-- snapshot_dir Directory below app_data/files holding copies of files whose source is
--              temporary. Owned by the row, like image_path.
-- pixel_hash   Identity of an image's pixels, whatever container it arrived in.
ALTER TABLE clipboard_items ADD COLUMN file_kind TEXT NOT NULL DEFAULT '';
ALTER TABLE clipboard_items ADD COLUMN file_paths TEXT;
ALTER TABLE clipboard_items ADD COLUMN snapshot_dir TEXT;
ALTER TABLE clipboard_items ADD COLUMN pixel_hash TEXT;

-- The image filter also lists image files. Queries must repeat this exact condition
-- (queries::image_condition!) for the planner to use the index.
CREATE INDEX IF NOT EXISTS idx_clipboard_items_image_like
    ON clipboard_items(updated_at DESC, id DESC)
    WHERE (content_type = 'image' OR (content_type = 'file' AND file_kind = 'image'));

CREATE INDEX IF NOT EXISTS idx_clipboard_items_snapshot_dir
    ON clipboard_items(snapshot_dir)
    WHERE snapshot_dir IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_clipboard_items_pixel_hash
    ON clipboard_items(pixel_hash)
    WHERE pixel_hash IS NOT NULL;

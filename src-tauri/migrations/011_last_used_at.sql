-- When the item was last pasted or copied from Recopy ('' = never). Kept apart from
-- updated_at, which orders the list: using an item must not move it.
ALTER TABLE clipboard_items ADD COLUMN last_used_at TEXT NOT NULL DEFAULT '';

-- Retention by days now goes by last use and searches
-- idx_clipboard_items_favorited_updated_at_id instead.
DROP INDEX IF EXISTS idx_clipboard_items_favorited_created_at;
